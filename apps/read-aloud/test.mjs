import test from "node:test";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { once } from "node:events";
import { readFileSync } from "node:fs";
import { createServer } from "node:http";
import { createInterface } from "node:readline";
import { fileURLToPath } from "node:url";
import { packageManifest } from "./build.mjs";
import { detectLanguage, settings, synthesize } from "./dist/backend/server.mjs";

const program = fileURLToPath(new URL("dist/backend/server.mjs", import.meta.url));
const wav = Buffer.from("RIFF0000WAVE");
const voices = { "en_US-lessac": { language: { code: "en_US", family: "en" } }, "de_DE-thorsten": { language: { code: "de_DE", family: "de" } } };

test("a piper server gets an installed voice in the language of the message", async () => {
  const spoken = [];
  const request = async (url, options) => {
    if (url === "http://127.0.0.1:5000/voices") return Response.json(voices);
    assert.equal(url, "http://127.0.0.1:5000/synthesize");
    assert.equal(options.redirect, "error");
    spoken.push(JSON.parse(options.body));
    return new Response(wav);
  };
  const german = "Der Hafen ist nicht groß, und die Schiffe liegen auf Reede.";
  assert.deepEqual(await synthesize({ text: german }, { request }), { mime_type: "audio/wav", audio_base64: wav.toString("base64") });
  // One word says little, so the caller sends a longer sample along.
  await synthesize({ text: "Hamburg.", sample: german }, { request });
  await synthesize({ text: "The harbour is small and the ships wait outside." }, { request });
  await synthesize({ text: "Hamburg." }, { request });
  await synthesize({ text: "x" }, { request, config: settings({ voice: "own" }) });
  assert.deepEqual(spoken.map(body => body.voice), ["de_DE-thorsten", "de_DE-thorsten", "en_US-lessac", undefined, "own"]);
});

test("an openai-compatible server gets the voice, model and key", async () => {
  const config = settings({ server: "openai-compatible", url: "https://speech.example/v1/", voice: "nova", model: "tts", other_computer: true });
  const result = await synthesize({ text: "Hello" }, { config, key: "secret", request: async (url, options) => {
    assert.equal(url, "https://speech.example/v1/audio/speech");
    assert.equal(options.headers.authorization, "Bearer secret");
    assert.deepEqual(JSON.parse(options.body), { input: "Hello", voice: "nova", response_format: "mp3", model: "tts" });
    return new Response(Buffer.from([0xff, 0xfb, 0x90, 0]));
  } });
  assert.equal(result.mime_type, "audio/mpeg");
});

test("text leaves this computer only when the owner allowed it, and only encrypted", () => {
  assert.throws(() => settings({ url: "https://speech.example" }), /another computer/);
  assert.throws(() => settings({ url: "http://speech.example", other_computer: true }), /https/);
  for (const url of ["ftp://127.0.0.1", "nonsense", "http://user:pass@127.0.0.1", "http://127.0.0.1/?x=1"]) {
    assert.throws(() => settings({ url }), /address/, url);
  }
  assert.equal(settings({ url: "http://localhost:5000/" }).base, "http://127.0.0.1:5000");
  assert.throws(() => settings({ server: "openai-compatible" }), /voice/);
});

test("failures say what to do and never count as audio", async () => {
  const failing = (answer, expected) => assert.rejects(synthesize({ text: "x" }, { config: settings({ voice: "v" }), request: async () => answer() }), expected);
  await failing(() => { throw new TypeError("fetch failed"); }, /No speech server answers at http:\/\/127\.0\.0\.1:5000/);
  await failing(() => new Response("", { status: 500 }), /HTTP 500/);
  await failing(() => new Response("", { status: 401 }), /API key/);
  await failing(() => new Response("<html>"), /did not return audio/);
  await failing(() => new Response(Buffer.alloc(5 * 1024 * 1024 + 1)), /more than expected/);
  await assert.rejects(synthesize({ text: "x".repeat(1001) }), /Invalid text/);
});

test("languages are told apart", () => {
  assert.equal(detectLanguage("Le port est petit et les bateaux sont dans la rade."), "fr");
  assert.equal(detectLanguage("El puerto es pequeño y los barcos no entran con marea baja."), "es");
  assert.equal(detectLanguage("4711"), undefined);
});

test("the program answers, uses the sent settings and stops a cancelled request", async (context) => {
  let closed;
  const hanging = new Promise(resolve => { closed = resolve; });
  const server = createServer((request, response) => {
    if (request.headers["x"] || request.url === "/ok/synthesize") return response.end(wav);
    request.resume();
    response.on("close", closed);
  }).listen(0, "127.0.0.1");
  await once(server, "listening");
  const child = spawn(process.execPath, [program], { stdio: ["pipe", "pipe", "inherit"] });
  context.after(() => { child.kill(); server.closeAllConnections(); server.close(); });
  const answers = createInterface({ input: child.stdout })[Symbol.asyncIterator]();
  const send = message => child.stdin.write(`${JSON.stringify({ jsonrpc: "2.0", ...message })}\n`);
  const next = async () => JSON.parse((await answers.next()).value);
  const call = (id, path) => send({ id, method: "tools/call", params: { name: "speech.synthesize", arguments: { text: "x" },
    _meta: { "kestral/app-config": { url: `http://127.0.0.1:${server.address().port}/${path}`, voice: "v" } } } });
  send({ id: 1, method: "initialize", params: { protocolVersion: "2025-06-18" } });
  assert.equal((await next()).result.serverInfo.name, "read-aloud");
  call(2, "ok");
  assert.equal((await next()).result.structuredContent.mime_type, "audio/wav");
  call(3, "hang");
  await once(server, "request");
  send({ method: "notifications/cancelled", params: { requestId: 3 } });
  assert.equal((await next()).result.isError, true);
  await hanging;
});

test("the committed package matches the build", () => {
  const digest = createHash("sha256").update(readFileSync(program)).digest("hex");
  assert.deepEqual(JSON.parse(readFileSync(new URL("dist/app.json", import.meta.url))), packageManifest(digest));
});
