import test from "node:test";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { once } from "node:events";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { fileURLToPath } from "node:url";
import { packageManifest } from "./build.mjs";
import { create, fileName, imageType, openCount, settings } from "./dist/backend/server.mjs";

const program = fileURLToPath(new URL("dist/backend/server.mjs", import.meta.url));
const png = Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==", "base64");
const picture = { name: "boat.png", content_base64: png.toString("base64") };
const answer = () => Response.json({ data: [{ b64_json: png.toString("base64") }] });
const cloud = { url: "https://images.example/v1/", model: "painter-1", other_computer: true, images_per_month: 2 };

function counter(images = 0) {
  return { read: () => images, add: change => (images += change) };
}

test("a description becomes one picture from the local server", async () => {
  const result = await create({ prompt: "A \"red\" boat, at dawn", shape: "wide" }, { config: settings({ size: "512" }), request: async (url, options) => {
    assert.equal(url, "http://127.0.0.1:1234/v1/images/generations");
    assert.equal(options.redirect, "error");
    assert.deepEqual(options.headers, { "content-type": "application/json" });
    assert.deepEqual(JSON.parse(options.body), { prompt: "A \"red\" boat, at dawn", n: 1, size: "768x512" });
    return answer();
  } });
  assert.deepEqual(result, {
    files: [{ name: "A red boat at dawn.png", mime_type: "image/png", content_base64: png.toString("base64") }],
    record: { description: "A \"red\" boat, at dawn", server: "127.0.0.1:1234" },
  });
});

test("only the named pictures are sent for an edit, and the record names them", async () => {
  const count = counter();
  const result = await create({ prompt: "Make it blue" }, { files: [picture], count, key: "secret",
    config: settings({ ...cloud, quality: "low", price_per_image: 0.04 }), request: async (url, options) => {
      assert.equal(url, "https://images.example/v1/images/edits");
      assert.equal(options.headers.authorization, "Bearer secret");
      const form = options.body;
      assert.deepEqual([form.get("prompt"), form.get("model"), form.get("quality"), form.get("n"), form.has("size")], ["Make it blue", "painter-1", "low", "1", false]);
      const [file, ...more] = form.getAll("image[]");
      assert.deepEqual([file.name, file.type, more.length], ["boat.png", "image/png", 0]);
      assert.deepEqual(Buffer.from(await file.arrayBuffer()), png);
      return Response.json({ data: [{ b64_json: png.toString("base64") }], usage: { output_tokens: 272 } });
    } });
  assert.equal(result.estimated_price, 0.04);
  assert.deepEqual([result.images_this_month, result.monthly_limit], [1, 2]);
  assert.deepEqual(result.record.usage_reported_by_the_server, { output_tokens: 272 });
  assert.equal(result.record.model, "painter-1");
  assert.deepEqual(result.record.made_from.map(({ name }) => name), ["boat.png"]);
  assert.doesNotMatch(JSON.stringify(result), /secret/);
});

test("nothing leaves this computer, and no model is chosen, without the owner", () => {
  assert.throws(() => settings({ url: "https://images.example/v1", model: "m" }), /another computer/);
  assert.throws(() => settings({ url: "http://images.example/v1", model: "m", other_computer: true }), /https/);
  assert.throws(() => settings({ ...cloud, model: " " }), /Enter a model/);
  for (const url of ["ftp://127.0.0.1", "nonsense", "http://user:pass@127.0.0.1", "http://127.0.0.1/?x=1"]) {
    assert.throws(() => settings({ url }), /address/, url);
  }
  assert.equal(settings({ url: "http://localhost:1234/v1/" }).base, "http://127.0.0.1:1234/v1");
});

test("the monthly limit stops requests to another computer", async () => {
  const count = counter();
  let asked = 0;
  const make = (status, body = {}) => create({ prompt: "x" }, { count, config: settings(cloud), request: async () => {
    asked += 1;
    return status === 200 ? answer() : Response.json(body, { status });
  } });
  // A refusal costs nothing; a broken server may still have charged.
  await assert.rejects(make(400, { error: { message: "Not allowed by\nour rules" } }), /HTTP 400\. It says: Not allowed by our rules/);
  assert.equal(count.read(), 0);
  await assert.rejects(make(500), /HTTP 500/);
  assert.equal(count.read(), 1);
  await make(200);
  await assert.rejects(make(200), /limit of 2 images this month is reached/);
  assert.equal(asked, 3);
});

test("the count survives a restart and starts again each month", () => {
  const directory = mkdtempSync(join(tmpdir(), "images-"));
  try {
    const at = day => openCount(directory, () => new Date(`${day}T12:00:00Z`));
    assert.equal(at("2026-12-30").add(1), 1);
    assert.equal(at("2026-12-31").add(1), 2);
    assert.equal(at("2027-01-01").read(), 0);
    assert.equal(at("2027-01-01").add(-1), 0);
    assert.deepEqual(JSON.parse(readFileSync(join(directory, "sent.json"), "utf8")), { month: "2027-01", images: 0 });
  } finally { rmSync(directory, { recursive: true }); }
});

test("wrong input never reaches the server", async () => {
  const request = () => assert.fail("must not be sent");
  await assert.rejects(create({ prompt: " " }, { request }), /description/);
  await assert.rejects(create({ prompt: "x".repeat(4001) }, { request }), /description/);
  await assert.rejects(create({ prompt: "x", shape: "round" }, { request }), /shape/);
  await assert.rejects(create({ prompt: "x" }, { request, files: [] }), /at least one/);
  await assert.rejects(create({ prompt: "x" }, { request, files: [{ name: "notes.png", content_base64: "bm90ZXM=" }] }), /notes\.png is not a PNG/);
});

test("failures say what to do and never count as a picture", async () => {
  const failing = (reply, expected, config = settings()) =>
    assert.rejects(create({ prompt: "x" }, { config, count: counter(), request: async url => reply(url) }), expected);
  await failing(() => { throw new TypeError("fetch failed"); }, /No image server answers at http:\/\/127\.0\.0\.1:1234\/v1/);
  await failing(() => new Response("", { status: 401 }), /refused access/);
  await failing(() => new Response("<html>"), /did not answer like an image server/);
  await failing(() => Response.json({ data: [] }), /did not return an image/);
  await failing(() => Response.json({ data: [{ b64_json: "bm90ZXM=" }] }), /did not return a PNG/);
  await failing(() => new Response(Buffer.alloc(8 * 1024 * 1024)), /larger than 5 MiB/);
  // A link is followed for a provider, but never on behalf of a local server.
  const link = url => Response.json({ data: [{ url }] });
  await failing(() => link("https://files.example/1"), /did not return an image/);
  await failing(() => link("http://files.example/1"), /did not return an image/, settings(cloud));
  await failing(url => url.includes("/v1/") ? link("https://files.example/1") : new Response("", { status: 404 }), /its link returned HTTP 404/, settings(cloud));
  const result = await create({ prompt: "x" }, { config: settings(cloud), key: "secret", count: counter(), request: async (url, options) => {
    if (url.includes("/v1/")) return link("https://files.example/1");
    assert.equal(options.headers, undefined);
    return new Response(png);
  } });
  assert.equal(result.files.length, 1);
});

test("file names come from the description", () => {
  assert.equal(fileName("../../etc: <b>Ein Leuchtturm</b> am Meer!", "png"), "etc b Ein Leuchtturm b am Meer.png");
  assert.equal(fileName("🎨", "jpg"), "image.jpg");
  assert.equal(fileName("one two three four five six seven eight nine ten", "png"), "one two three four five six seven eight.png");
  assert.equal(imageType(Buffer.from("GIF89a")), undefined);
});

test("the process answers over MCP, reports itself and can be cancelled", async () => {
  let arrived;
  const received = new Promise(resolve => { arrived = resolve; });
  const images = createServer((request, response) => {
    if (request.url.endsWith("/edits")) return response.end(JSON.stringify({ data: [{ b64_json: png.toString("base64") }] }));
    arrived();
    request.on("close", () => {});
  }).listen(0, "127.0.0.1");
  await once(images, "listening");
  const directory = mkdtempSync(join(tmpdir(), "images-"));
  const child = spawn(process.execPath, [program], { stdio: ["pipe", "pipe", "inherit"], env: { ...process.env, APP_HOST_DATA_DIR: directory } });
  try {
    const answers = new Map();
    createInterface({ input: child.stdout }).on("line", line => {
      const message = JSON.parse(line);
      answers.get(message.id)?.(message.result);
    });
    const ask = (id, method, params) => new Promise(resolve => {
      answers.set(id, resolve);
      child.stdin.write(`${JSON.stringify({ jsonrpc: "2.0", id, method, params })}\n`);
    });
    const _meta = { "kestral/app-config": { url: `http://127.0.0.1:${images.address().port}/v1` } };
    assert.equal((await ask(1, "initialize", { protocolVersion: "2025-06-18" })).protocolVersion, "2025-06-18");
    assert.deepEqual((await ask(2, "tools/list")).tools.map(({ name }) => name), ["images.generate", "images.edit"]);
    const edited = await ask(3, "tools/call", { name: "images.edit", _meta, arguments: { prompt: "Blue", files: ["boat.png"], _kestral: { files: [picture] } } });
    assert.equal(edited.structuredContent.files[0].name, "Blue.png");
    const waiting = ask(4, "tools/call", { name: "images.generate", _meta, arguments: { prompt: "Slow" } });
    await received;
    child.stdin.write(`${JSON.stringify({ jsonrpc: "2.0", method: "notifications/cancelled", params: { requestId: 4 } })}\n`);
    const cancelled = await waiting;
    assert.equal(cancelled.isError, true);
    assert.match(cancelled.content[0].text, /Cancelled/);
  } finally {
    child.kill();
    images.closeAllConnections();
    images.close();
    rmSync(directory, { recursive: true });
  }
});

test("the committed package matches its source and asks before each picture", async () => {
  const manifest = JSON.parse(readFileSync(new URL("dist/app.json", import.meta.url), "utf8"));
  assert.deepEqual(manifest, JSON.parse(JSON.stringify(await packageManifest())));
  assert.deepEqual(manifest.consumer_grant_requests.map(({ request }) => request.condition), ["requires-approval", "requires-approval"]);
});
