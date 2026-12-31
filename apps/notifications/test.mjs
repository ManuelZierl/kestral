import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { createECDH, createHash, createPublicKey, randomBytes, verify } from "node:crypto";
import { once } from "node:events";
import { mkdtemp, readdir, readFile, rm, stat } from "node:fs/promises";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";
import test from "node:test";
import { fileURLToPath } from "node:url";
import ece from "http_ece";
import { call, openStore, settings, TOKEN } from "./dist/backend/server.mjs";

/** A server that records requests and answers with the next status. */
async function service(t, statuses = []) {
  const requests = [];
  const server = createServer(async (request, response) => {
    const chunks = [];
    for await (const chunk of request) chunks.push(chunk);
    requests.push({ url: request.url, headers: request.headers, body: Buffer.concat(chunks) });
    response.writeHead(statuses.shift() ?? 201).end();
  }).listen(0, "127.0.0.1");
  await once(server, "listening");
  t.after(() => server.close());
  return { requests, statuses, origin: `http://127.0.0.1:${server.address().port}` };
}

async function store(t) {
  const directory = await mkdtemp(join(tmpdir(), "notifications-"));
  t.after(() => rm(directory, { recursive: true, force: true }));
  return { directory, store: openStore(directory) };
}

/** What a browser keeps and what it hands out when it subscribes. */
function browser(origin, path = "/push/1") {
  const ecdh = createECDH("prime256v1");
  ecdh.generateKeys();
  const auth = randomBytes(16);
  return {
    subscription: { endpoint: origin + path, p256dh: ecdh.getPublicKey("base64url"), auth: auth.toString("base64url") },
    read: body => JSON.parse(ece.decrypt(body, { version: "aes128gcm", privateKey: ecdh, authSecret: auth })),
  };
}

const notice = (extra = {}) => ({
  id: "completed:run-1", event: "completed", title: "Kestral", body: "A routine finished. Größe ✓", link: "#/run/run-1",
  expires_at: new Date(Date.now() + 3_600_000).toISOString(), ...extra,
});
const send = (value, { store }, config, token) =>
  call("notification.send", value, { "kestral/app-config": config, "kestral/app-secrets": token ? { [TOKEN]: token } : {} }, store);

test("a browser gets an encrypted message from a sender it can check", async t => {
  const push = await service(t);
  const app = await store(t);
  const phone = browser(push.origin);
  const status = await call("notification.push-add", { name: "Phone", subscription: phone.subscription }, {}, app.store);
  assert.equal(Buffer.from(status.public_key, "base64url").length, 65);
  assert.deepEqual(status.devices.map(({ id, name }) => [id, name]), [[createHash("sha256").update(phone.subscription.endpoint).digest("hex"), "Phone"]]);
  assert.doesNotMatch(JSON.stringify(status), /p256dh|push\/1/);

  assert.deepEqual(await send(notice({ event: "approval-needed" }), app), { status: "accepted", detail: "Accepted for Phone" });
  const [{ url, headers, body }] = push.requests;
  assert.equal(url, "/push/1");
  assert.equal(headers["content-encoding"], "aes128gcm");
  assert.equal(headers.urgency, "high");
  assert.ok(Number(headers.ttl) > 3500 && Number(headers.ttl) <= 3600);
  assert.match(headers.topic, /^[-_A-Za-z0-9]{32}$/);
  assert.ok(!body.includes("Größe"));
  assert.deepEqual(phone.read(body), { id: headers.topic, title: "Kestral", body: "A routine finished. Größe ✓", link: "#/run/run-1" });

  const [, token, key] = /^vapid t=(.+), k=(.+)$/.exec(headers.authorization);
  assert.equal(key, status.public_key);
  const [head, claims, signature] = token.split(".");
  const point = Buffer.from(key, "base64url");
  const jwk = { kty: "EC", crv: "P-256", x: point.subarray(1, 33).toString("base64url"), y: point.subarray(33).toString("base64url") };
  assert.ok(verify("sha256", Buffer.from(`${head}.${claims}`), { key: createPublicKey({ key: jwk, format: "jwk" }), dsaEncoding: "ieee-p1363" }, Buffer.from(signature, "base64url")));
  const { aud, exp, sub } = JSON.parse(Buffer.from(claims, "base64url"));
  assert.equal(aud, push.origin);
  assert.ok(exp * 1000 > Date.now() && exp * 1000 < Date.now() + 86_400_000);
  assert.match(sub, /^https:/);
});

test("a repeated attempt reaches only who is still missing, also after a restart", async t => {
  const push = await service(t);
  const app = await store(t);
  for (const name of ["Phone", "Laptop"]) await call("notification.push-add", { name, subscription: browser(push.origin, `/${name}`).subscription }, {}, app.store);
  push.statuses.push(201, 503);
  await assert.rejects(send(notice(), app), /refused with status 503.*accepted for/);
  app.store = openStore(app.directory);
  assert.equal((await send(notice(), app)).status, "accepted");
  assert.equal(push.requests.length, 3);
  assert.equal(push.requests[0].headers.topic, push.requests[2].headers.topic);
  assert.equal((await send(notice(), app)).status, "accepted");
  assert.equal(push.requests.length, 3);
});

test("a browser that withdrew its permission is forgotten and nothing is claimed", async t => {
  const push = await service(t, [410, 403]);
  const app = await store(t);
  assert.match((await send(notice(), app)).reason, /No browser is registered/);
  await call("notification.push-add", { name: "Old phone", subscription: browser(push.origin).subscription }, {}, app.store);
  const answer = await send(notice(), app);
  assert.equal(answer.status, "not-sent");
  assert.match(answer.reason, /Old phone no longer accepts/);
  assert.deepEqual((await call("notification.push-status", {}, {}, app.store)).devices, []);

  const { devices: [{ id }] } = await call("notification.push-add", { name: "Phone", subscription: browser(push.origin).subscription }, {}, app.store);
  assert.match((await send(notice(), app)).reason, /Phone: refused with status 403/);
  assert.deepEqual((await call("notification.push-remove", { id }, {}, app.store)).devices, []);
  assert.deepEqual(await send(notice({ expires_at: new Date(Date.now() - 1).toISOString() }), app), { status: "not-sent", reason: "It was too late." });
  assert.equal(push.requests.length, 2);
});

test("ntfy and a webhook get a link and the token", async t => {
  const target = await service(t);
  const app = await store(t);
  const config = { url: `${target.origin}/base/my-topic`, format: "ntfy", kestral_address: "https://kestral.example.net/home/" };
  assert.match((await send(notice(), app, config, "secret")).detail, /Accepted for 127\.0\.0\.1/);
  assert.equal(target.requests[0].url, "/base/");
  assert.equal(target.requests[0].headers.authorization, "Bearer secret");
  assert.deepEqual(JSON.parse(target.requests[0].body), {
    topic: "my-topic", title: "Kestral", message: "A routine finished. Größe ✓", click: "https://kestral.example.net/home/#/run/run-1", priority: 3,
  });
  await send(notice({ id: "failed:run-2", event: "failed" }), app, { url: `${target.origin}/hook?a=1`, format: "webhook", kestral_address: "" });
  assert.equal(target.requests[1].url, "/hook?a=1");
  assert.equal(target.requests[1].headers["idempotency-key"], "failed:run-2");
  assert.equal(target.requests[1].headers.authorization, undefined);
  assert.equal(JSON.parse(target.requests[1].body).event, "failed");

  target.statuses.push(302);
  await assert.rejects(send(notice({ id: "x" }), app, config), /not reachable/);
});

test("unusable settings and subscriptions are refused", async t => {
  const app = await store(t);
  const config = extra => ({ url: "https://ntfy.sh/topic", format: "ntfy", kestral_address: "", ...extra });
  assert.throws(() => settings(config({ url: "https://ntfy.sh/" })), /topic/);
  assert.throws(() => settings(config({ url: "file:///etc/passwd" })), /https/);
  assert.throws(() => settings(config({ url: "http://ntfy.example/topic" }), { [TOKEN]: "a" }), /only sent over https/);
  assert.throws(() => settings(config({ format: "email" })), /invalid/);
  assert.equal(settings(config({ url: "http://ntfy.example/topic" })).url.hostname, "ntfy.example");
  const good = browser("https://push.example").subscription;
  for (const [change, expected] of [[{ endpoint: "http://push.example/1" }, /https/], [{ endpoint: "x" }, /web address/], [{ p256dh: "AAAA" }, /unusable keys/], [{ auth: "AAAA" }, /unusable keys/]]) {
    await assert.rejects(call("notification.push-add", { name: "Phone", subscription: { ...good, ...change } }, {}, app.store), expected);
  }
  for (let index = 0; index < 20; index++) await call("notification.push-add", { name: "Phone", subscription: browser("https://push.example", `/${index}`).subscription }, {}, app.store);
  await assert.rejects(call("notification.push-add", { name: "Phone", subscription: good }, {}, app.store), /Up to 20/);
});

test("the server keeps its key private and speaks MCP", async t => {
  const { directory } = await store(t);
  if (process.platform !== "win32") assert.equal((await stat(join(directory, "push.json"))).mode & 0o777, 0o600);
  const child = spawn(process.execPath, [fileURLToPath(new URL("dist/backend/server.mjs", import.meta.url))], { env: { APP_HOST_DATA_DIR: directory }, stdio: ["pipe", "pipe", "inherit"] });
  t.after(() => child.kill());
  const lines = createInterface({ input: child.stdout })[Symbol.asyncIterator]();
  let id = 0;
  const ask = async (method, params) => {
    child.stdin.write(`${JSON.stringify({ jsonrpc: "2.0", id: ++id, method, params })}\n`);
    return JSON.parse((await lines.next()).value).result;
  };
  await ask("initialize", { protocolVersion: "2025-06-18" });
  assert.equal((await ask("tools/list")).tools.length, 4);
  const { structuredContent } = await ask("tools/call", { name: "notification.push-status", arguments: {} });
  assert.deepEqual(structuredContent.devices, []);
  assert.doesNotMatch(JSON.stringify(structuredContent), /"d"/);
  assert.equal((await ask("tools/call", { name: "notification.send", arguments: notice() })).structuredContent.status, "not-sent");
});

test("the package lists the right checksums", async () => {
  const manifest = JSON.parse(await readFile(new URL("dist/app.json", import.meta.url), "utf8"));
  const files = (await readdir(new URL("dist/backend/", import.meta.url))).map(name => `backend/${name}`).sort();
  assert.deepEqual(Object.keys(manifest.integrity.assets).sort(), files);
  for (const [file, digest] of Object.entries(manifest.integrity.assets)) {
    assert.equal(digest, `sha256-${createHash("sha256").update(await readFile(new URL(`dist/${file}`, import.meta.url))).digest("hex")}`);
  }
});
