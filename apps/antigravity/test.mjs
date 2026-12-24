import assert from "node:assert/strict";
import { EventEmitter } from "node:events";
import { PassThrough } from "node:stream";
import test from "node:test";
import { delegate } from "./worker.mjs";

const job = { messages: [{ role: "user", content: "Task" }], tools: [{ name: "private" }] };
function fake(reply) {
  return (binary, flags, options) => {
    assert.equal(binary, "agy");
    assert.deepEqual(flags, ["acp", "--process-per-session", "--sandbox"]);
    assert.equal(options.env.GEMINI_API_KEY, undefined);
    assert.equal(options.env.GOOGLE_APPLICATION_CREDENTIALS, undefined);
    const child = Object.assign(new EventEmitter(), { stdin: new PassThrough(), stdout: new PassThrough(), kill() {} });
    const send = body => child.stdout.write(JSON.stringify({ jsonrpc: "2.0", ...body }) + "\n");
    child.stdin.on("data", data => {
      const request = JSON.parse(data);
      queueMicrotask(() => {
        if (request.method === "initialize") send({ id: 1, result: { protocolVersion: 1 } });
        else if (request.method === "session/new") {
          assert.deepEqual(request.params.mcpServers, []);
          send({ id: 2, result: { sessionId: "test" } });
        } else reply(request, send);
      });
    });
    return child;
  };
}
test("supports text updates, declines permission requests and exports no host tools", async () => {
  const updates = [];
  const result = await delegate("agy", job, new AbortController().signal, event => updates.push(event), fake((request, send) => {
    if (request.method === "session/prompt") {
      assert.doesNotMatch(JSON.stringify(request), /private/);
      send({ method: "session/request_permission", id: 99, params: { sessionId: "test" } });
    } else {
      assert.equal(request.result.outcome.outcome, "cancelled");
      send({ method: "session/update", params: { sessionId: "test", update: {
        sessionUpdate: "agent_message_chunk", content: { type: "text", text: "answer" },
      } } });
      send({ id: 3, result: { stopReason: "end_turn" } });
    }
  }));
  assert.equal(result, "answer");
  assert.deepEqual(updates, ["permission-denied", "responding"]);
});
test("login, entitlement and quota failures stop without retry", async () => {
  for (const [code, message, expected] of [[-32000, "auth", /login/], [-32001, "unsupported", /eligibility/], [429, "quota", /quota/]]) {
    let attempts = 0;
    await assert.rejects(delegate("agy", job, new AbortController().signal, () => {}, fake((request, send) => {
      attempts++;
      send({ id: request.id, error: { code, message } });
    })), expected);
    assert.equal(attempts, 1);
  }
});
test("cancels the active ACP session", async () => {
  const controller = new AbortController();
  const methods = [];
  await assert.rejects(delegate("agy", job, controller.signal, () => {}, fake(request => {
    methods.push(request.method);
    if (request.method === "session/prompt") controller.abort();
  })), /cancelled/);
  assert.deepEqual(methods, ["session/prompt", "session/cancel"]);
});
