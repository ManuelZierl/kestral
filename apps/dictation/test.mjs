import test from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { DEFAULT_ENDPOINT, speechEndpoint, transcribe } from "./dist/backend/server.mjs";
import { packageManifest } from "./build.mjs";

const input = { audio_base64: "YWJj", mime_type: "audio/webm", language: "auto" };
const signal = new AbortController().signal;
const server = fileURLToPath(new URL("dist/backend/server.mjs", import.meta.url));

test("sends in-memory audio only to loopback and leaves auto language unset", async () => {
  const result = await transcribe(input, signal, (url, options) => {
    assert.equal(url, "http://127.0.0.1:8080/v1/audio/transcriptions");
    assert.equal(options.redirect, "error");
    assert.equal(options.signal, signal);
    assert.equal(options.body.get("file").size, 3);
    assert.equal(options.body.has("language"), false);
    return Response.json({ text: "hello" });
  });
  assert.deepEqual(result, { text: "hello" });
});
test("invalid formats and local backend failures do not produce text", async () => {
  await assert.rejects(transcribe({ ...input, mime_type: "text/html" }, signal, () => assert.fail()), /Invalid/);
  await assert.rejects(transcribe(input, signal, () => new Response(null, {status:503})), /503/);
  await assert.rejects(transcribe(input, signal, () => Response.json({text:""})), /usable/);
});
test("a configured loopback endpoint receives the recording", async () => {
  const endpoint = speechEndpoint(["--endpoint", "http://[::1]:9000/inference"]);
  assert.equal(endpoint, "http://[::1]:9000/inference");
  await transcribe(input, signal, (url) => {
    assert.equal(url, endpoint);
    return Response.json({ text: "hello" });
  }, endpoint);
});
test("the endpoint defaults to loopback and refuses anything off-host", () => {
  assert.equal(speechEndpoint([]), DEFAULT_ENDPOINT);
  assert.equal(speechEndpoint(["--endpoint", "https://127.0.0.1:8443/v1/audio/transcriptions"]),
    "https://127.0.0.1:8443/v1/audio/transcriptions");
  for (const value of [
    undefined, "not a url", "ftp://127.0.0.1/", "http://localhost:8080/", "http://192.168.1.20:8080/",
    "http://speech.example/", "http://user:secret@127.0.0.1:8080/", "http://127.0.0.1:8080/#x",
  ]) {
    assert.throws(() => speechEndpoint(["--endpoint", value]), /endpoint/i, String(value));
  }
});
test("the server refuses to start with an off-host endpoint", () => {
  const result = spawnSync(process.execPath, [server, "--endpoint", "http://speech.example/"], { input: "" });
  assert.equal(result.status, 1);
  assert.match(result.stderr.toString(), /127\.0\.0\.1/);
});
test("the committed package matches the default build", () => {
  const digest = createHash("sha256").update(readFileSync(server)).digest("hex");
  const committed = JSON.parse(readFileSync(new URL("dist/app.json", import.meta.url)));
  assert.deepEqual(committed, packageManifest(digest));
  assert.deepEqual(packageManifest(digest, ["--endpoint", "http://127.0.0.1:9000/inference"]).backend.args,
    ["backend/server.mjs", "--endpoint", "http://127.0.0.1:9000/inference"]);
  assert.throws(() => packageManifest(digest, ["--endpoint", "http://speech.example/"]), /endpoint/i);
});

test("a server that is not running is named in a plain sentence", async () => {
  await assert.rejects(transcribe(input, signal, () => Promise.reject(new TypeError("fetch failed"))),
    /No speech server answers at http:\/\/127\.0\.0\.1:8080/);
});
