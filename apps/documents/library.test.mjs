import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";
import { runInNewContext } from "node:vm";

const page = await readFile(new URL("library.html", import.meta.url), "utf8");
const script = page.match(/<script>([\s\S]+?)<\/script>/)[1];
const BROKER = "com.ma-zierl.host.file-broker";
const REPORT = { resource_id: "file-1", display_name: "report.txt", kind: "file", status: "active", operations: ["read"] };
const FOLDER = { resource_id: "folder-1", display_name: "Papers", kind: "directory", status: "active", operations: ["list", "read"] };

const plain = value => JSON.parse(JSON.stringify(value));
const completed = result => ({ result: { kind: "completed", result } });
const held = (sha256, total_bytes = 5) => completed({ resource_id: "file-1", path: "", bytes_read: total_bytes, total_bytes, truncated: false, sha256 });
const preview = token => completed({ token, count: 1, owner: "chat", gaps: [], preview: [["line 1", "utf8", 0, token]] });
const settled = () => new Promise(resolve => setImmediate(resolve));

async function dashboard({ files, ...appHost }, resources = [REPORT]) {
  const controls = new Map();
  const control = () => ({
    value: "", children: [], replaceChildren(...children) { this.children = children; }, append(...children) { this.children.push(...children); }, setAttribute() {},
  });
  const $ = selector => {
    if (!controls.has(selector)) controls.set(selector, control());
    return controls.get(selector);
  };
  $("#format").options = ["pdf", "txt", "md"].map(value => ({ value }));
  runInNewContext(script, {
    document: { querySelector: $, createElement: control },
    window: { appHost: { appId: "com.ma-zierl.documents", getConfig: async () => ({}), ready() {}, ...appHost, files: { resources: async () => resources, ...files } } },
  });
  await settled();
  return $;
}
async function choose($, id) {
  $("#resource").value = id;
  $("#resource").onchange();
}
const submit = $ => $("form").onsubmit({ preventDefault() {} });
const status = $ => $("p[role]").textContent;

test("registered files are offered by name and only the ones Kestral lists", async () => {
  const $ = await dashboard({}, [REPORT, FOLDER, { ...REPORT, resource_id: "gone", display_name: "old.txt", status: "missing" }]);
  assert.deepEqual($("#resource").children.map(({ value, textContent }) => [value, textContent]), [
    ["", "Choose…"], ["file-1", "report.txt"], ["folder-1", "Papers (folder)"], ["gone", "old.txt (missing)"]]);
  assert.equal($("#read").disabled, true);
  await choose($, "file-1");
  assert.equal($("#read").disabled, false);
  assert.equal($("#folder").hidden, true);
  const none = await dashboard({}, []);
  assert.match(status(none), /Settings → File resources/);
});

test("each click of a registered file asks for exactly one action", async () => {
  const actions = [];
  const $ = await dashboard({
    files: { read: async (request, goal) => { actions.push(["file.read", plain(request), goal]); return held("a".repeat(64), 3_000_000); } },
    getConfig: async () => ({ max_file_kib: 4096, chunk_chars: 400, excerpts: 2 }),
    invokeScoped: () => assert.fail("nothing else is read"),
    invoke: async ({ capability }, input) => { actions.push([capability, plain(input)]); return capability === "preview" ? preview("t") : completed({ indexed: 1, removed: 0 }); },
  });
  await choose($, "file-1");
  await $("#read").onclick();
  assert.deepEqual(actions, [["file.read", { resourceId: "file-1", relativePath: "", maxBytes: 4096 * 1024 }, "Read this file for a preview"]]);
  assert.match(status($), /report\.txt is ready \(2930 KiB\)/);
  assert.equal($("#preview").disabled, false);
  await submit($);
  assert.equal(actions.length, 2);
  assert.deepEqual(actions[1], ["preview", { resource_id: "file-1", path: "", file: "a".repeat(64), format: "txt", chunk_chars: 400 }]);
  await $("#index").onclick();
  assert.deepEqual(actions.slice(2), [["index", { token: "t", excerpts: 2 }]]);
});

test("a folder's files are chosen from its listing", async () => {
  const listed = [];
  let read;
  const $ = await dashboard({
    files: { read: async request => { read = plain(request); return held("b".repeat(64)); } },
    invokeScoped: async (target, input, scope) => {
      listed.push([plain(target), plain(input), plain(scope)]);
      const inside = input.relative_path === "2026";
      return completed({ resource_id: "folder-1", resource_kind: "directory", entries: inside
        ? [{ path: "2026/a.md", display_name: "a.md", kind: "file" }]
        : [{ path: "2026", display_name: "2026", kind: "directory" }, { path: "link", display_name: "link", kind: "symlink" }] });
    },
  }, [FOLDER]);
  await choose($, "folder-1");
  assert.equal($("#folder").hidden, false);
  assert.equal($("#read").disabled, true);
  await $("#show").onclick();
  assert.deepEqual($("#path").children.map(({ value }) => value), ["", "2026/"]);
  $("#path").value = "2026/";
  $("#path").onchange();
  assert.equal($("#read").disabled, true);
  await $("#show").onclick();
  assert.deepEqual(listed.map(([target, input, scope]) => [target, input.relative_path, scope]), [null, "2026"].map(path =>
    [{ provider: BROKER, capability: "file.list" }, path, { kind: "resources", resource_ids: ["folder-1"] }]));
  $("#path").value = "2026/a.md";
  $("#path").onchange();
  await $("#read").onclick();
  assert.equal(read.relativePath, "2026/a.md");
  assert.match(status($), /Papers\/2026\/a\.md is ready/);
});

test("a device file is handed over without an action and previewed in one", async () => {
  const actions = [], file = { name: "report.md", size: 1_500_000 };
  const $ = await dashboard({
    files: { put: async given => { assert.equal(given, file); return { sha256: "c".repeat(64) }; }, read: () => assert.fail("not a registered file") },
    invoke: async ({ capability }, input) => {
      actions.push([capability, plain(input), status($)]);
      return completed({ token: "t", count: 3, owner: "chat", preview: [], gaps: [["page 2", "1 image region(s) not read"]] });
    },
  });
  $("#file").files = [file];
  await $("#file").onchange();
  assert.deepEqual(actions, []);
  await submit($);
  assert.equal(actions.length, 1);
  const [[capability, input, waiting]] = actions;
  assert.deepEqual([capability, input.resource_id, input.path, input.file, input.format], ["preview", "device", "report.md", "c".repeat(64), "md"]);
  assert.match(waiting, /^Confirm in Kestral/);
  assert.match(status($), /1 unread region\(s\)/);
  assert.match($("#gaps").textContent, /page 2 · 1 image region\(s\) not read/);
});

test("a late read or extraction cannot replace a newer choice", async () => {
  const late = Promise.withResolvers(), extraction = Promise.withResolvers();
  let reads = 0, previews = 0, indexed;
  const $ = await dashboard({
    files: { read: () => reads++ ? held("d".repeat(64)) : late.promise },
    invoke: async ({ capability }, input) => {
      if (capability === "index") { indexed = input; return completed({ indexed: 1, removed: 0 }); }
      return previews++ ? preview("new") : extraction.promise;
    },
  });
  await choose($, "file-1");
  const reading = $("#read").onclick();
  $("#cancel").onclick();
  late.resolve(held("e".repeat(64)));
  await reading;
  assert.equal($("#preview").disabled, true);
  await $("#read").onclick();
  const extracting = submit($);
  await settled();
  $("#cancel").onclick();
  await submit($);
  extraction.resolve(preview("old"));
  await extracting;
  assert.match($("#sample").textContent, /new/);
  await $("#index").onclick();
  assert.equal(indexed.token, "new");
  assert.equal(indexed.excerpts, 6);
});

test("a file over the budget is refused with its size", async () => {
  const $ = await dashboard({
    getConfig: async () => ({ max_file_kib: 1 }),
    files: { read: async () => completed({ total_bytes: 4096, truncated: true, sha256: "f" }), put: () => assert.fail("never handed over") },
    invoke: () => assert.fail("never previewed"),
  });
  await choose($, "file-1");
  await $("#read").onclick();
  assert.match(status($), /has 4 KiB\. The Documents settings allow 1 KiB/);
  $("#file").files = [{ name: "big.pdf", size: 2048 }];
  await $("#file").onchange();
  assert.match(status($), /has 2 KiB/);
  assert.equal($("#preview").disabled, true);
});

test("choosing a registered file drops the chosen device file, so remove names what is shown", async () => {
  const removed = [];
  const $ = await dashboard({
    files: { put: async () => ({ sha256: "a".repeat(64) }) },
    invoke: async (_, input) => { removed.push(plain(input)); return completed({ indexed: 0, removed: 4 }); },
  });
  let files = [{ name: "report.md", size: 3 }];
  Object.defineProperties($("#file"), { files: { get: () => files }, value: { set: () => { files = []; } } });
  await $("#file").onchange();
  await $("#remove").onclick();
  await choose($, "file-1");
  await $("#remove").onclick();
  assert.deepEqual(removed, [{ resource_id: "device", path: "report.md" }, { resource_id: "file-1", path: "" }]);
  assert.equal(status($), "report.txt: indexed 0 chunks; removed 4.");
});

test("the reason of a failure or refusal is shown", async () => {
  for (const [outcome, expected] of [
    [{ kind: "failed", error: "invocation failed: MCP tool failed: Preview expired or replaced" }, /^Preview expired/],
    [{ kind: "refused", reason: "approval-denied" }, /did not approve/],
    [{ kind: "refused", reason: "no-grant" }, /“Read” for this resource in Settings → File resources/],
  ]) {
    const $ = await dashboard({ files: { read: async () => ({ result: outcome }) } });
    await choose($, "file-1");
    await $("#read").onclick();
    assert.match(status($), expected);
    assert.equal($("#preview").disabled, true);
  }
});
