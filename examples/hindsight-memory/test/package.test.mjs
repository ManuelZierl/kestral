import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { cp, mkdtemp, readFile, readdir, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

import { buildPackage } from "../scripts/build.mjs";
import { TOOLS } from "../src/backend/tools.mjs";

const root = resolve(fileURLToPath(new URL("..", import.meta.url)));
const json = async (path) => JSON.parse(await readFile(path, "utf8"));

async function listFiles(directory, prefix = "") {
  const entries = await readdir(directory, { withFileTypes: true });
  const files = [];
  for (const entry of entries) {
    const path = prefix ? `${prefix}/${entry.name}` : entry.name;
    if (entry.isDirectory()) files.push(...(await listFiles(join(directory, entry.name), path)));
    else files.push(path);
  }
  return files.sort();
}

test("tracked dist is reproducible from source and stable across CRLF edits", async () => {
  assert.ok(Number(process.versions.node.split(".")[0]) >= 22);
  const temp = await mkdtemp(join(tmpdir(), "hindsight-memory-build-"));
  try {
    await cp(join(root, "src"), join(temp, "src"), { recursive: true });
    await buildPackage(temp);
    const expected = await listFiles(join(root, "dist"));
    assert.deepEqual(await listFiles(join(temp, "dist")), expected);
    for (const file of expected) assert.deepEqual(await readFile(join(temp, "dist", file)), await readFile(join(root, "dist", file)), file);

    const dashboard = join(temp, "src/ui/dashboard.html");
    await writeFile(dashboard, (await readFile(dashboard, "utf8")).replace(/\n/g, "\r\n") + "\r\n\r\n");
    await buildPackage(temp);
    assert.deepEqual(await json(join(temp, "dist/app.json")), await json(join(root, "dist/app.json")));
  } finally {
    await rm(temp, { recursive: true, force: true });
  }
});

test("integrity covers exactly the payload and the manifest declares the backend's tools", async () => {
  const manifest = await json(join(root, "dist/app.json"));
  const payload = (await listFiles(join(root, "dist"))).filter((file) => file !== "app.json");
  assert.deepEqual(Object.keys(manifest.integrity.assets).sort(), payload);
  for (const file of payload) {
    const digest = `sha256-${createHash("sha256").update(await readFile(join(root, "dist", file))).digest("hex")}`;
    assert.equal(manifest.integrity.assets[file], digest, file);
  }
  assert.deepEqual(manifest.manifest.capabilities.map((capability) => capability.name), TOOLS.map((tool) => tool.name));
  const declared = new Set(manifest.manifest.capabilities.map((capability) => capability.name));
  for (const surface of manifest.manifest.surfaces) {
    for (const intent of surface.intents) {
      if (intent.provider === manifest.id) assert.ok(declared.has(intent.capability), `${surface.name} → ${intent.capability}`);
      else assert.deepEqual([intent.provider, ["chat.read_thread", "chat.inject_user_context"].includes(intent.capability)], ["chat", true]);
    }
  }
});

test("the dashboard runs the same adapters as the backend", async () => {
  const html = await readFile(join(root, "dist/ui/dashboard.html"), "utf8");
  assert.doesNotMatch(html, /@inline/);
  assert.match(html, /function chatgptConversation/);
  const script = html.match(/<script>([\s\S]*?)<\/script>/)[1];
  assert.doesNotMatch(script, /^export /m);
  assert.doesNotThrow(() => new Function(script), "inlined script must parse as a classic script");
});

test("authority defaults are explicit and conservative", async () => {
  const manifest = await json(join(root, "dist/app.json"));
  const effects = Object.fromEntries(manifest.manifest.capabilities.map((capability) => [capability.name, capability.effect]));
  for (const name of ["import_items", "sync_thread", "remember", "correct_memory", "configure_namespace", "reindex_source"]) assert.equal(effects[name], "external-write", name);
  for (const name of ["forget_memory", "forget_source", "apply_retention", "delete_namespace"]) assert.equal(effects[name], "destructive", name);

  const automation = manifest.manifest.config_declarations.find((declaration) => declaration.name === "automation");
  assert.deepEqual(automation.default, { auto_capture: false, auto_recall: false }, "automatic capture and recall are opt-in");

  const own = new Map(manifest.manifest.grant_requests.filter((grant) => grant.scope.provider === manifest.id).map((grant) => [grant.scope.capability, grant.condition]));
  for (const name of ["forget_memory", "forget_source", "apply_retention", "delete_namespace"]) assert.equal(own.get(name), "requires-approval", name);
  const chat = Object.fromEntries(manifest.consumer_grant_requests.map((entry) => [entry.request.scope.capability, entry.request.condition]));
  assert.deepEqual(chat, { recall: "notify", reflect: "notify", remember: "requires-approval" });
  for (const name of ["recall", "remember", "reflect"]) {
    const capability = manifest.manifest.capabilities.find((entry) => entry.name === name);
    assert.equal(capability.input_schema.properties.thread_id["x-kestral-host-input"], "current-chat-thread-id", `${name} is bound to the live conversation, not a model-chosen namespace`);
  }
  assert.equal(manifest.backend.authority_mode, "unsandboxed", "the package does not claim a sandbox the host cannot prove");
  assert.deepEqual(manifest.manifest.surfaces.flatMap((surface) => surface.ui.connect_src), [], "surfaces have no network access");
});

test("authoring path has no checkout-local dependency", async () => {
  const project = await json(join(root, "package.json"));
  assert.deepEqual(project.dependencies ?? {}, {});
  assert.deepEqual(project.devDependencies ?? {}, {});
  for (const file of [...(await listFiles(join(root, "src"))).map((path) => `src/${path}`), "scripts/build.mjs"]) {
    assert.doesNotMatch(await readFile(join(root, file), "utf8"), /(?:\.\.\/){2,}(?:host|crates|scripts|templates)\//, file);
  }
});
