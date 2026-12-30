// Notifications for Kestral: an MCP server that tells the owner how routines
// went, through browsers (Web Push) and an ntfy or webhook address.
//
// Kestral calls it for the owner only; no model or agent is offered its tools.
// Browser messages are encrypted for the browser, so the push service of its
// vendor sees when and to which browser something is sent, but not what.
import { createECDH, createHash, createPrivateKey, generateKeyPairSync, randomUUID, sign } from "node:crypto";
import { mkdirSync, readFileSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { pathToFileURL } from "node:url";
import ece from "http_ece";

const VERSION = "0.1.0";
const CONFIG_META_KEY = "kestral/app-config";
const SECRETS_META_KEY = "kestral/app-secrets";
/** Push services use it to reach the operator of a misbehaving sender. */
const CONTACT = "https://github.com/ManuelZierl/kestral";
const TIMEOUT_MS = 15_000;
const MAX_DEVICES = 20;
const REMEMBERED = 200;
const MAX_TTL_SECONDS = 28 * 86_400;

export const TOKEN = "notification_token";
export const defaults = { url: "", format: "ntfy", kestral_address: "" };

export const settingsSchema = {
  type: "object", additionalProperties: false, required: Object.keys(defaults),
  properties: {
    url: {
      type: "string", title: "Address to send to", maxLength: 2048,
      description: "Optional, in addition to browsers. For ntfy the address with the topic, for example https://ntfy.sh/a-long-random-name. Whoever knows an ntfy topic can read it.",
    },
    format: {
      type: "string", title: "Kind of address", enum: ["ntfy", "webhook"],
      description: "ntfy shows the message in the ntfy app. webhook posts JSON to any address.",
    },
    kestral_address: {
      type: "string", title: "Your Kestral address", maxLength: 2048,
      description: "The address you open Kestral with, for example https://kestral.example.net/. Messages to ntfy or a webhook then link to the run. Browsers do not need it.",
    },
  },
};

const text = maxLength => ({ type: "string", minLength: 1, maxLength });
const tool = (name, description, properties, effect) => ({
  name, description, effect,
  inputSchema: { type: "object", additionalProperties: false, required: Object.keys(properties), properties },
});
export const tools = [
  tool("notification.send", "Send one notification about a routine to the browsers and the address you chose.", {
    id: text(200), event: { type: "string", enum: ["completed", "failed", "approval-needed", "test"] },
    title: text(200), body: text(1000), link: { type: "string", pattern: "^#/", maxLength: 500 }, expires_at: text(64),
  }, "external-write"),
  tool("notification.push-status", "List the browsers that receive notifications.", {}, "read-only"),
  tool("notification.push-add", "Notify one more browser.", {
    name: text(100),
    subscription: {
      type: "object", additionalProperties: false, required: ["endpoint", "p256dh", "auth"],
      properties: { endpoint: text(2048), p256dh: text(200), auth: text(100) },
    },
  }, "local-write"),
  tool("notification.push-remove", "Stop notifying one browser.", { id: text(64) }, "local-write"),
];

const isLoopback = host => host === "localhost" || host === "[::1]" || /^127\.\d+\.\d+\.\d+$/.test(host);

function address(value, what) {
  let url;
  try { url = new URL(value); } catch { throw new Error(`${what} is not a web address.`); }
  if (!["https:", "http:"].includes(url.protocol) || url.username || url.password) throw new Error(`${what} must start with https:// or http:// and hold no password.`);
  return url;
}

export function settings(raw, secrets) {
  const config = { ...defaults, ...raw };
  if (Object.keys(config).length !== 3 || Object.values(config).some(value => typeof value !== "string") || !["ntfy", "webhook"].includes(config.format)) {
    throw new Error("The Push Notifications settings are invalid. Open them and save them again.");
  }
  const url = config.url.trim() ? address(config.url.trim(), "The address to send to") : null;
  const kestral = config.kestral_address.trim() ? address(config.kestral_address.trim(), "Your Kestral address") : null;
  const token = secrets?.[TOKEN];
  if (token && url && url.protocol !== "https:" && !isLoopback(url.hostname)) throw new Error("The access token is only sent over https://. Change the address or clear the token.");
  if (url && config.format === "ntfy" && !/^[-_A-Za-z0-9]{1,64}$/.test(url.pathname.split("/").at(-1))) throw new Error("The ntfy address must end with a topic, for example https://ntfy.sh/a-long-random-name.");
  return { url, kestral, token, format: config.format };
}

/** Keys, browsers and what was sent, in one file of the app's data directory. */
export function openStore(directory) {
  const file = join(directory, "push.json");
  let state;
  const save = () => {
    const temporary = `${file}.${randomUUID()}.tmp`;
    try {
      writeFileSync(temporary, JSON.stringify(state), { mode: 0o600, flush: true });
      renameSync(temporary, file);
    } catch (error) {
      rmSync(temporary, { force: true });
      throw error;
    }
  };
  try {
    state = JSON.parse(readFileSync(file, "utf8"));
    if (state.version !== 1 || !state.key?.d || !Array.isArray(state.devices) || !Array.isArray(state.sent)) throw new Error("The stored browsers cannot be read. Remove the data of this app and register them again.");
  } catch (error) {
    if (error.code !== "ENOENT") throw error;
    mkdirSync(directory, { recursive: true });
    const { privateKey } = generateKeyPairSync("ec", { namedCurve: "P-256" });
    state = { version: 1, key: privateKey.export({ format: "jwk" }), devices: [], sent: [] };
    save();
  }
  return {
    key: state.key,
    devices: () => state.devices,
    add(device) {
      const others = state.devices.filter(({ id }) => id !== device.id);
      if (others.length >= MAX_DEVICES) throw new Error(`Up to ${MAX_DEVICES} browsers can be notified. Remove one first.`);
      state.devices = [...others, device];
      save();
    },
    remove(id) {
      state.devices = state.devices.filter(device => device.id !== id);
      save();
    },
    wasSent: (id, target) => state.sent.some(entry => entry[0] === id && entry[1] === target),
    markSent(id, target) {
      state.sent = [...state.sent, [id, target]].slice(-REMEMBERED);
      save();
    },
  };
}

const base64url = value => Buffer.from(value).toString("base64url");
export const publicKey = key => Buffer.concat([Buffer.of(4), Buffer.from(key.x, "base64url"), Buffer.from(key.y, "base64url")]).toString("base64url");

/** Proves to a push service that the sender is the one the browser chose (RFC 8292). */
export function authorization(key, origin, now = Date.now()) {
  const content = [{ typ: "JWT", alg: "ES256" }, { aud: origin, exp: Math.floor(now / 1000) + 12 * 3600, sub: CONTACT }]
    .map(part => base64url(JSON.stringify(part))).join(".");
  const signature = sign("sha256", Buffer.from(content), { key: createPrivateKey({ key, format: "jwk" }), dsaEncoding: "ieee-p1363" });
  return `vapid t=${content}.${signature.toString("base64url")}, k=${publicKey(key)}`;
}

function device({ name, subscription }) {
  const { endpoint, p256dh, auth } = subscription;
  const url = address(endpoint, "The push service of this browser");
  if (url.protocol !== "https:" && !isLoopback(url.hostname)) throw new Error("The push service of this browser must use https://.");
  const point = Buffer.from(p256dh, "base64url");
  if (point.length !== 65 || point[0] !== 4 || Buffer.from(auth, "base64url").length !== 16) throw new Error("This browser sent unusable keys. Turn its notifications off and on again.");
  return { id: createHash("sha256").update(endpoint).digest("hex"), name: name.trim(), added_at: new Date().toISOString(), endpoint, p256dh, auth };
}

/** Post, and sort the answer: taken, refused for good, or worth another try. */
async function post(url, options) {
  let response;
  try {
    response = await fetch(url, { method: "POST", redirect: "error", signal: AbortSignal.timeout(TIMEOUT_MS), ...options });
  } catch (error) {
    return { again: error.name === "TimeoutError" ? "no answer in time" : `not reachable (${error.cause?.code ?? error.message})` };
  }
  await response.body?.cancel();
  if (response.ok) return {};
  const problem = `refused with status ${response.status}`;
  return response.status === 429 || response.status >= 500 ? { again: problem } : { refused: problem, status: response.status };
}

function toBrowser(target, notice, key) {
  const seconds = Math.floor((Date.parse(notice.expires_at) - Date.now()) / 1000);
  const { id, title, body, link } = notice;
  const topic = createHash("sha256").update(id).digest("base64url").slice(0, 32);
  const privateKey = createECDH("prime256v1");
  privateKey.generateKeys();
  return post(target.endpoint, {
    headers: {
      Authorization: authorization(key, new URL(target.endpoint).origin), "Content-Encoding": "aes128gcm", "Content-Type": "application/octet-stream",
      TTL: String(Math.min(Math.max(seconds, 0), MAX_TTL_SECONDS)), Urgency: notice.event === "approval-needed" ? "high" : "normal",
      // A repetition replaces a message that still waits for the browser.
      Topic: topic,
    },
    body: ece.encrypt(Buffer.from(JSON.stringify({ id: topic, title, body, link })), { version: "aes128gcm", dh: target.p256dh, authSecret: target.auth, privateKey }),
  });
}

function toAddress({ url, kestral, token, format }, notice) {
  const link = kestral ? new URL(notice.link, kestral).href : undefined;
  const headers = { "Content-Type": "application/json", ...(token && { Authorization: `Bearer ${token}` }) };
  if (format === "webhook") {
    const { id, event, title, body, expires_at } = notice;
    return post(url, { headers: { ...headers, "Idempotency-Key": id }, body: JSON.stringify({ id, event, title, body, url: link, expires_at }) });
  }
  const topic = url.pathname.split("/").at(-1);
  return post(new URL(".", url), {
    headers, body: JSON.stringify({ topic, title: notice.title, message: notice.body, click: link, priority: notice.event === "approval-needed" ? 4 : 3 }),
  });
}

async function send(notice, store, config) {
  if (!(Date.parse(notice.expires_at) > Date.now())) return { status: "not-sent", reason: "It was too late." };
  const targets = store.devices().map(entry => ({ key: entry.id, name: entry.name, run: () => toBrowser(entry, notice, store.key), gone: () => store.remove(entry.id) }));
  if (config.url) targets.push({ key: "address", name: config.url.host, run: () => toAddress(config, notice) });
  if (!targets.length) return { status: "not-sent", reason: "No browser is registered, and no address is set in the Push Notifications settings." };
  const accepted = [], refused = [], again = [];
  await Promise.all(targets.map(async target => {
    // An earlier attempt reached some targets already.
    if (store.wasSent(notice.id, target.key)) return void accepted.push(target.name);
    const result = await target.run();
    if (result.again) return void again.push(`${target.name}: ${result.again}`);
    if (result.refused) {
      // The browser withdrew its permission or was removed.
      if (target.gone && [404, 410].includes(result.status)) {
        target.gone();
        return void refused.push(`${target.name} no longer accepts notifications and was removed`);
      }
      return void refused.push(`${target.name}: ${result.refused}`);
    }
    store.markSent(notice.id, target.key);
    accepted.push(target.name);
  }));
  // Failing makes Kestral repeat the whole call.
  if (again.length) throw new Error([...again, ...refused, ...(accepted.length ? [`accepted for ${accepted.join(", ")}`] : [])].join("; "));
  if (!accepted.length) return { status: "not-sent", reason: `${refused.join("; ")}.` };
  return { status: "accepted", detail: [`Accepted for ${accepted.join(", ")}`, ...refused].join("; ") };
}

const status = store => ({ public_key: publicKey(store.key), devices: store.devices().map(({ id, name, added_at }) => ({ id, name, added_at })) });

export async function call(name, args, meta, store) {
  if (name === "notification.push-status") return status(store);
  if (name === "notification.push-add") {
    store.add(device(args));
    return status(store);
  }
  if (name === "notification.push-remove") {
    store.remove(args.id);
    return status(store);
  }
  return send(args, store, settings(meta?.[CONFIG_META_KEY], meta?.[SECRETS_META_KEY]));
}

function serve() {
  let store;
  const send = message => process.stdout.write(`${JSON.stringify({ jsonrpc: "2.0", ...message })}\n`);
  createInterface({ input: process.stdin }).on("line", async line => {
    let message;
    try { message = JSON.parse(line); } catch { return; }
    const { id, method, params = {} } = message;
    if (id === undefined) return;
    if (method === "initialize") return send({ id, result: { protocolVersion: params.protocolVersion, capabilities: { tools: {} }, serverInfo: { name: "notifications", version: VERSION } } });
    if (method === "ping") return send({ id, result: {} });
    if (method === "tools/list") return send({ id, result: { tools: tools.map(({ effect, ...definition }) => definition) } });
    if (method !== "tools/call" || !tools.some(({ name }) => name === params.name)) return send({ id, error: { code: -32601, message: "Unknown method" } });
    try {
      store ??= openStore(process.env.APP_HOST_DATA_DIR);
      const result = await call(params.name, params.arguments ?? {}, params._meta, store);
      send({ id, result: { structuredContent: result, content: [{ type: "text", text: result.detail ?? result.reason ?? "Done." }] } });
    } catch (error) {
      send({ id, result: { isError: true, content: [{ type: "text", text: error.message }] } });
    }
  }).on("close", () => process.exit(0));
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) serve();
