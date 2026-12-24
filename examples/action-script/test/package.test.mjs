// The built package: `node build.mjs` first. Talks to the real worker process.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { readFile } from "node:fs/promises";
import test from "node:test";
import { fileURLToPath } from "node:url";

const dist = new URL("../dist/", import.meta.url);
const file = (path) => readFile(new URL(path, dist));

const text = { type: "string" };
const definition = (name, properties) => ({
  type: "function",
  function: { name, description: name, parameters: { type: "object", properties, required: Object.keys(properties) } },
});
const contract = (provider, capability, effect, condition, output) => ({
  provider, capability, effect, condition,
  output_schema: { type: "object", properties: output, required: Object.keys(output) },
});
const tools = [definition("notes__read", { name: text }), definition("mail__send", { body: text, id: { type: "integer" } })];
const tool_contracts = {
  notes__read: contract("notes", "read", "read-only", "silent", { body: text, id: { type: "integer" } }),
  mail__send: contract("mail", "send", "external-write", "requires-approval", { sent: { type: "boolean" } }),
};
const source = 'let note = notes.read("a");\nreturn mail.send(note.body, note.id);';

/** Starts a worker. `lines()` yields raw event lines. */
function start() {
  const child = spawn(process.execPath, [fileURLToPath(new URL("backend/worker.mjs", dist))]);
  const lines = (async function* () {
    let rest = "";
    child.stdout.setEncoding("utf8");
    for await (const chunk of child.stdout) {
      const parts = (rest + chunk).split("\n");
      rest = parts.pop();
      yield* parts;
    }
  })();
  return {
    child,
    line: async () => (await lines.next()).value,
    event: async () => JSON.parse((await lines.next()).value),
    send: (command) => child.stdin.write(typeof command === "string" ? `${command}\n` : `${JSON.stringify(command)}\n`),
  };
}

const run = (job) => ({
  command: "agent-run", request_id: "r", max_turns: 10, tools, tool_contracts,
  messages: [{ role: "user", content: JSON.stringify(job) }],
});

test("the package pins every file it ships and the engine has no imports", async () => {
  const manifest = JSON.parse(await file("app.json"));
  assert.deepEqual(Object.keys(manifest.integrity.assets), ["backend/engine.wasm", "backend/worker.mjs", "ui/index.html"]);
  for (const [path, hash] of Object.entries(manifest.integrity.assets)) {
    assert.equal(hash, `sha256-${createHash("sha256").update(await file(path)).digest("hex")}`);
  }
  assert.deepEqual(WebAssembly.Module.imports(new WebAssembly.Module(await file("backend/engine.wasm"))), []);
  const page = (await file("ui/index.html")).toString();
  assert.match(page, /^class ScriptRun/m);
  assert.doesNotMatch(page, /^(import|export) |runs\.mjs|#[0-9a-f]{3,8}\b/m);
});

test("numbers and line separators pass between two tools unchanged", async () => {
  const worker = start();
  assert.deepEqual(await worker.event(), { type: "ready", protocol_version: 1, tool_contracts: true });
  worker.send(run({ job: "run", key: "k", source }));
  assert.equal((await worker.event()).tool_name, "notes__read");
  // 2^53 + 1 does not survive JavaScript numbers, U+2028 not `readline`.
  worker.send(
    '{"command":"tool-result","request_id":"x","target_request_id":"r","tool_call_id":"k-1","outcome":"completed",' +
      '"content":"","value":{"body":"a\u2028b","id":9007199254740993},"dispatched":true}',
  );
  const line = await worker.line();
  assert.match(line, /"id":9007199254740993/);
  assert.equal(JSON.parse(line).arguments.body, "a\u2028b");
  worker.child.kill();
});

test("a result split over many chunks arrives whole, and shutdown ends the process", async () => {
  const worker = start();
  await worker.event();
  const command = Buffer.from(`${JSON.stringify(run({ job: "start", key: "k", source: `${source} // é` }))}\n`);
  for (let index = 0; index < command.length; index += 700) {
    worker.child.stdin.write(command.subarray(index, index + 700));
    await new Promise((resolve) => setImmediate(resolve));
  }
  const report = JSON.parse((await worker.event()).text);
  assert.equal(report.next.alias, "notes.read");
  worker.send({ command: "shutdown", request_id: "s" });
  assert.deepEqual(await worker.event(), { type: "acknowledged", request_id: "s", command: "shutdown" });
  const code = await new Promise((resolve) => worker.child.once("exit", resolve));
  assert.equal(code, 0);
});

test("the largest report fits one protocol line", async () => {
  const worker = start();
  await worker.event();
  // Quotes double in size each time they are written into another string.
  const value = { body: '"'.repeat(16_000), id: 1 };
  const steps = ['let a = notes.read("a");', 'let b = notes.read("b");', 'let c = notes.read("c");'];
  worker.send(run({ job: "run", key: "k", source: `${steps.join("\n")}\nreturn b;` }));
  for (const call of ["k-1", "k-2", "k-3"]) {
    assert.equal((await worker.event()).tool_call_id, call);
    worker.send({
      command: "tool-result", request_id: "x", target_request_id: "r", tool_call_id: call,
      outcome: "completed", content: "", value: call === "k-3" ? { body: "", id: 1 } : value, dispatched: true,
    });
  }
  const line = await worker.line();
  assert.equal(JSON.parse(JSON.parse(line).text).next.kind, "done");
  assert.ok(Buffer.byteLength(line) < 2 * 1024 * 1024, `${Buffer.byteLength(line)} bytes`);
  worker.child.kill();
});
