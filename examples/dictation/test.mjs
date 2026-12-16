import test from "node:test";
import assert from "node:assert/strict";
import { transcribe } from "./dist/backend/server.mjs";

const input = { audio_base64: "YWJj", mime_type: "audio/webm", language: "auto" };
const signal = new AbortController().signal;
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
