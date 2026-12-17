import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";
import { runInNewContext } from "node:vm";

const page = await readFile(new URL("library.html", import.meta.url), "utf8");
const script = page.match(/<script>([\s\S]+?)<\/script>/)[1];

function dashboard(appHost) {
  const controls = new Map();
  function querySelector(selector) {
    if (!controls.has(selector)) controls.set(selector, { value: "" });
    return controls.get(selector);
  }
  runInNewContext(script, { document: { querySelector }, window: { appHost } });
  querySelector("#resource").value = "fixture";
  return querySelector;
}

const completed = result => ({ result: { kind: "completed", result } });

test("cancel during File Broker read prevents extraction", async () => {
  let calls = 0;
  const $ = dashboard({
    invokeScoped: async () => completed({ truncated: false }),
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
  const preview = token => completed({ token, count: 1, owner: "chat", preview: [["line 1", "utf8", 0, token]] });
  let first = true;
  let indexed;
  const $ = dashboard({
    invokeScoped: async () => completed({ truncated: false }),
    invoke: async ({ capability }, input) => {
      if (capability === "index") {
        indexed = input.token;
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
  assert.match($("pre").textContent, /new/);
  assert.equal($("#index").disabled, false);
  assert.equal(indexed, undefined);
  await $("#index").onclick();
  assert.equal(indexed, "new");
});
