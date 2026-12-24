import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";
import { runInNewContext } from "node:vm";

const page = await readFile(new URL("library.html", import.meta.url), "utf8");
const script = page.match(/<script>([\s\S]+?)<\/script>/)[1];
const SEGMENT = 524288;

function dashboard(appHost, file) {
  const controls = new Map();
  function querySelector(selector) {
    if (!controls.has(selector)) controls.set(selector, { value: "" });
    return controls.get(selector);
  }
  querySelector("#file").files = file ? [file] : [];
  runInNewContext(script, { document: { querySelector }, window: { appHost: { getConfig: async () => ({}), ready() {}, ...appHost } }, btoa, crypto });
  querySelector("#resource").value = "fixture";
  return querySelector;
}

const completed = result => ({ result: { kind: "completed", result } });
const read = content => completed({ truncated: false, bytes_read: 5, total_bytes: 5, content_base64: content });

test("cancel during File Broker read prevents extraction", async () => {
  let calls = 0;
  const $ = dashboard({
    invokeScoped: async () => read("aGVsbG8="),
    invoke: () => { calls++; },
  });
  const reading = $("form").onsubmit({ preventDefault() {} });
  $("#cancel").onclick();
  await reading;
  assert.equal(calls, 0);
  assert.equal($("#index").disabled, true);
});

test("a late extraction cannot replace the preview selected after cancellation", async () => {
  const started = Promise.withResolvers();
  const late = Promise.withResolvers();
  const preview = token => completed({ token, count: 1, owner: "chat", gaps: [], preview: [["line 1", "utf8", 0, token]] });
  let first = true;
  let indexed;
  const $ = dashboard({
    invokeScoped: async () => read("aGVsbG8="),
    invoke: async ({ capability }, input) => {
      if (capability === "index") {
        indexed = input;
        return completed({ indexed: 1, removed: 0 });
      }
      if (first) {
        first = false;
        started.resolve();
        return late.promise;
      }
      return preview("new");
    },
  });
  const extracting = $("form").onsubmit({ preventDefault() {} });
  await started.promise;
  $("#cancel").onclick();
  await $("form").onsubmit({ preventDefault() {} });
  late.resolve(preview("old"));
  await extracting;
  assert.match($("#sample").textContent, /new/);
  assert.equal($("#index").disabled, false);
  assert.equal(indexed, undefined);
  await $("#index").onclick();
  assert.equal(indexed.token, "new");
  assert.equal(indexed.excerpts, 6);
});

test("a device file streams in confirmed segments within the configured budget", async () => {
  const bytes = new Uint8Array(2 * SEGMENT + 3).fill(65);
  const file = {
    name: "report.md",
    size: bytes.length,
    slice: (start, end) => ({ arrayBuffer: async () => bytes.slice(start, end).buffer }),
  };
  const calls = [], statuses = [];
  const $ = dashboard({
    getConfig: async () => ({ max_file_kib: 2048, chunk_chars: 400, excerpts: 2 }),
    invokeScoped: () => assert.fail("device files do not use the File Broker"),
    invoke: async ({ capability }, input) => {
      calls.push({ capability, ...input, content_base64: Buffer.from(input.content_base64 ?? "", "base64").length });
      statuses.push($("p[role]").textContent);
      if (capability === "preview") {
        return completed({ token: "t", count: 3, owner: "chat", preview: [], gaps: [["page 2", "1 image region(s) not read"]] });
      }
      return completed({ received: input.offset + SEGMENT });
    },
  }, file);
  await $("form").onsubmit({ preventDefault() {} });
  assert.deepEqual(calls.map(({ capability, offset, content_base64 }) => [capability, offset, content_base64]),
    [["stage", 0, SEGMENT], ["stage", SEGMENT, SEGMENT], ["preview", 2 * SEGMENT, 3]]);
  assert.deepEqual(calls.map(({ resource_id, path, total_bytes }) => [resource_id, path, total_bytes]),
    Array(3).fill(["device", "report.md", bytes.length]));
  assert.ok(calls[0].upload);
  assert.equal(new Set(calls.map(({ upload }) => upload)).size, 1);
  assert.equal(calls[2].chunk_chars, 400);
  assert.deepEqual(statuses, ["Sending part 1 of 3. Confirm each part in Kestral…",
    "Sending part 2 of 3. Confirm each part in Kestral…", "Confirm in Kestral. Text is extracted on this device after that…"]);
  assert.match($("p[role]").textContent, /1 unread region\(s\)/);
  assert.match($("#gaps").textContent, /page 2 · 1 image region\(s\) not read/);
  assert.equal($("progress").hidden, true);
});

test("typing a source drops the chosen file, so remove names the typed copy", async () => {
  let removed;
  const $ = dashboard({ invoke: async (_, input) => { removed = input; return completed({ indexed: 0, removed: 4 }); } });
  const picker = { files: [{ name: "report.md" }], set value(_) { this.files = []; } };
  Object.defineProperties($("#file"), { files: { get: () => picker.files }, value: { set: value => { picker.value = value; } } });
  await $("#remove").onclick();
  assert.equal(JSON.stringify(removed), JSON.stringify({ resource_id: "device", path: "report.md" }));
  $("#path").value = "budget.md";
  $("#path").oninput();
  await $("#remove").onclick();
  assert.equal(JSON.stringify(removed), JSON.stringify({ resource_id: "fixture", path: "budget.md" }));
  assert.equal($("p[role]").textContent, "fixture/budget.md: indexed 0 chunks; removed 4.");
});

test("files over the configured budget are refused before any upload", async () => {
  let calls = 0;
  const $ = dashboard({
    getConfig: async () => ({ max_file_kib: 1 }),
    invoke: () => { calls++; },
  }, { name: "big.pdf", size: 2048, slice() {} });
  await $("form").onsubmit({ preventDefault() {} });
  assert.equal(calls, 0);
  assert.match($("p[role]").textContent, /exceeds the 1 KiB budget/);
});

test("the reason of a failure or refusal is shown", async () => {
  for (const [outcome, expected] of [
    [{ kind: "failed", error: "invocation failed: MCP tool failed: Preview expired or replaced" }, /^Preview expired/],
    [{ kind: "refused", reason: "approval-denied" }, /did not approve/],
    [{ kind: "refused", reason: "no-grant" }, /does not have permission/],
  ]) {
    const $ = dashboard({ invoke: async () => ({ result: outcome }) });
    await $("#remove").onclick();
    assert.match($("p[role]").textContent, expected);
  }
});
