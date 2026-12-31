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
      else assert.deepEqual([intent.provider, intent.capability], ["chat", "chat.read_thread"]);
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
  for (const name of ["import_items", "sync_thread", "memory.put", "correct_memory", "configure_namespace", "reindex_source"]) assert.equal(effects[name], "external-write", name);
  for (const name of ["forget_memory", "forget_source", "apply_retention", "delete_namespace", "memory.delete"]) assert.equal(effects[name], "destructive", name);

  const automation = manifest.manifest.config_declarations.find((declaration) => declaration.name === "automation");
  assert.deepEqual(automation.default, { auto_capture: false, auto_recall: false }, "automatic capture and recall are opt-in");

  const own = new Map(manifest.manifest.grant_requests.filter((grant) => grant.scope.provider === manifest.id).map((grant) => [grant.scope.capability, grant.condition]));
  for (const name of ["forget_memory", "forget_source", "apply_retention", "delete_namespace"]) assert.equal(own.get(name), "requires-approval", name);
  // Chat's install-time permissions name one namespace; every other
  // namespace, identity, put, and delete needs its own exact grant.
  const chat = manifest.consumer_grant_requests.map(({ holder, request }) => [holder, request.scope.capability, request.condition, request.data_scope]);
  const personal = { kind: "resources", resource_ids: ["memory-ns:personal"] };
  assert.deepEqual(chat, [["chat", "memory.recall", "silent", personal], ["chat", "memory.query", "notify", personal], ["chat", "memory.summarize", "notify", personal]]);
  const scoped = manifest.manifest.capabilities.filter((entry) => entry.input_schema["x-kestral-memory-v1"] === true);
  assert.deepEqual(scoped.map((entry) => entry.name), ["memory.recall", "memory.query", "memory.summarize", "memory.put", "memory.delete"]);
  for (const capability of scoped) {
    const { properties, required, additionalProperties } = capability.input_schema;
    assert.equal(additionalProperties, false, capability.name);
    assert.ok(required.includes("namespace"), `${capability.name} takes the namespace its grant names`);
    assert.equal(properties._kestral, undefined, `${capability.name} never declares the host binding as user input`);
    if (properties.thread_id) assert.equal(properties.thread_id["x-kestral-host-input"], "current-chat-thread-id", `${capability.name} honours the live conversation's memory switch`);
  }
  // Only this point tells a contributor which identity a conversation has.
  assert.deepEqual(manifest.manifest.extension_contributions, [{ target_app: "chat", extension_point: "thread-principal-actions", contract_version: 1, surface: "conversation-memory" }]);
  assert.deepEqual(manifest.manifest.connectors.flatMap((connector) => connector.secret_names), ["hindsight_api_key"]);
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
