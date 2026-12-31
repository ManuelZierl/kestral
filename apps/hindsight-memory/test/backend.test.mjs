import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { createServer as createHttpServer } from "node:http";
import { existsSync } from "node:fs";
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

import { readJsonExport, readTextExport } from "../src/backend/adapters.mjs";
import { createHindsightClient } from "../src/backend/hindsight.mjs";
import { migrate } from "../src/backend/migrate.mjs";
import { createServer } from "../src/backend/server.mjs";
import { STATE_FILE } from "../src/backend/store.mjs";
import { startFakeHindsight } from "./fake-hindsight.mjs";

const root = resolve(fileURLToPath(new URL("..", import.meta.url)));
const fixture = async (name) => JSON.parse(await readFile(new URL(`./fixtures/${name}`, import.meta.url), "utf8"));

async function harness(t, { now } = {}) {
  const fake = await startFakeHindsight();
  const dataDir = await mkdtemp(join(tmpdir(), "hindsight-memory-"));
  t.after(async () => {
    await fake.close();
    await rm(dataDir, { recursive: true, force: true });
  });
  const clock = { value: now ?? new Date("2026-01-10T12:00:00Z") };
  let server = createServer({ dataDir, now: () => clock.value });
  let nextId = 1;
  // Kestral adds the app's own stored secrets to each call's `_meta`.
  const secrets = {};
  const call = async (name, args = {}) => {
    const reply = await server.handle({ id: nextId++, method: "tools/call", params: { name, arguments: args, _meta: { "kestral/app-secrets": secrets } } });
    if (reply.error) throw new Error(reply.error.message);
    if (reply.result.isError) throw new Error(reply.result.content[0].text);
    return reply.result.structuredContent;
  };
  const restart = () => {
    server = createServer({ dataDir, now: () => clock.value });
  };
  return { fake, dataDir, call, clock, secrets, restart, handle: (request) => server.handle(request) };
}

// Kestral binds every scoped memory call to its calling principal and Run.
const IDENTITY_A = "identity.6f1d2c3b-4a5e-4f60-8a7b-9c0d1e2f3a4b";
const IDENTITY_B = "identity.0a1b2c3d-4e5f-4a6b-8c7d-8e9f0a1b2c3d";
const bound = (caller, args, extra = {}) => ({ ...args, _kestral: { caller, run_id: "run-index", ...extra } });
const asChat = (args, extra) => bound("chat", args, extra);
const artifact = (id, content, extra = {}) => ({
  artifact_id: id,
  artifact_type: "note",
  title: `Note ${id}`,
  content,
  provenance: { run_id: `run-${id}`, produced_by: "chat", recorded_at: "2026-01-09T10:00:00Z" },
  ...extra,
});

async function setUp(h) {
  await h.call("configure", { server_url: h.fake.url, processing: { acknowledged: true, location: "local", description: "Hindsight with Ollama on this desktop." } });
}

async function importFixtures(h, namespace = "personal", importId = "import-0001") {
  const chatgpt = readJsonExport(await fixture("chatgpt-conversations.json"));
  const claude = readJsonExport(await fixture("claude-conversations.json"));
  const memories = readTextExport(await readFile(new URL("./fixtures/chatgpt-memories.txt", import.meta.url), "utf8"), "memory-text", "chatgpt");
  const items = [...chatgpt.items, ...claude.items, ...memories.items];
  return h.call("import_items", { import_id: importId, namespace, format: "mixed", total_items: items.length, items });
}

test("nothing reaches the server before the owner confirms processing", async (t) => {
  const h = await harness(t);
  await h.call("configure", { server_url: h.fake.url });
  await assert.rejects(importFixtures(h), /not set up yet/);
  await assert.rejects(h.call("memory.query", asChat({ namespace: "personal", thread_id: "t1", query: "hiking" })), /not set up yet/);
  await assert.rejects(
    h.call("configure", { processing: { acknowledged: true, location: "external", description: "  " } }),
    /Describe where/,
  );
  assert.equal(h.fake.retainCalls().length, 0);
  const status = await h.call("status");
  assert.equal(status.server.reachable, true, "a health check is allowed and sends no content");

  await setUp(h);
  await h.call("configure", { server_url: `${h.fake.url}/` });
  assert.equal((await h.call("status")).settings.processing.acknowledged, true, "the same address keeps consent");
  await h.call("configure", { server_url: "http://127.0.0.1:1" });
  assert.equal((await h.call("status")).settings.processing.acknowledged, false, "a new server needs a new decision");
});

test("the server address is exact and a redirect cannot carry content to another server", async (t) => {
  const h = await harness(t);
  for (const address of ["http://user:pw@127.0.0.1:8888", "http://127.0.0.1:8888/?bank=x", "http://127.0.0.1:8888/#x"]) {
    await assert.rejects(h.call("configure", { server_url: address }), /server address/);
  }
  await h.call("configure", { server_url: "HTTP://LOCALHOST:80/hindsight//" });
  assert.equal((await h.call("status")).settings.server_url, "http://localhost/hindsight");

  const redirector = createHttpServer((request, response) => {
    response.writeHead(307, { location: `${h.fake.url}${request.url}` });
    response.end();
  });
  await new Promise((resolve) => redirector.listen(0, "127.0.0.1", resolve));
  t.after(() => new Promise((resolve) => redirector.close(resolve)));
  await h.call("configure", { server_url: `http://127.0.0.1:${redirector.address().port}`, processing: { acknowledged: true, location: "local", description: "Redirecting proxy." } });
  const outcome = await importFixtures(h);
  assert.match(outcome.server_unavailable, /unexpected redirect/);
  assert.equal(h.fake.requests.length, 0, "the redirect target never receives content");
});

test("inherited object names are never namespaces, and an import cannot switch namespace mid-way", async (t) => {
  const h = await harness(t);
  await setUp(h);
  for (const namespace of ["constructor"]) {
    await assert.rejects(h.call("search", { namespace, query: "anything" }), /Unknown memory namespace/);
    await assert.rejects(h.call("set_thread_policy", { thread_id: "t", principal: "chat", namespace }), /Unknown memory namespace/);
  }
  await h.call("set_thread_policy", { thread_id: "__proto__", principal: "chat", excluded: true });
  assert.equal((await h.call("sync_thread", { thread_id: "__proto__", principal: "chat", title: "x", messages: [] })).excluded, true);
  assert.equal((await h.call("sync_thread", { thread_id: "other", principal: "chat", title: "x", messages: [] })).excluded, false);
  h.restart();
  assert.equal((await h.call("status")).threads.excluded, 1, "an unusual thread ID is stored as an ordinary key");

  await h.call("configure_namespace", { namespace: "work", title: "Work", bank_id: "kestral-work", principal: "chat", chat_access: true, retention_days: null, bank_config: {} });
  const items = readTextExport("first fact", "memory-text", "manual").items;
  await h.call("import_items", { import_id: "import-switch", namespace: "personal", format: "memory-text", total_items: 2, items });
  const before = h.fake.retainCalls().length;
  await assert.rejects(
    h.call("import_items", { import_id: "import-switch", namespace: "work", format: "memory-text", total_items: 2, items: readTextExport("second fact", "memory-text", "manual").items }),
    /another namespace/,
  );
  assert.equal(h.fake.retainCalls().length, before, "the refused batch was never sent");
});

test("a malformed normalized item fails alone instead of aborting its batch", async (t) => {
  const h = await harness(t);
  await setUp(h);
  const valid = readJsonExport(await fixture("claude-conversations.json")).items[0];
  const broken = structuredClone(valid);
  broken.source_id = "broken";
  broken.messages[0].attachments = [null];
  const outcome = await h.call("import_items", { import_id: "import-attach", namespace: "personal", format: "claude-conversations", total_items: 2, items: [broken, valid] });
  assert.deepEqual(outcome.results.map((result) => result.status), ["failed", "retained"]);
  assert.match(outcome.results[0].error, /attachment/);
});

test("imports synthetic ChatGPT and Claude history and recalls it with provenance in a new chat", async (t) => {
  const h = await harness(t);
  await setUp(h);
  const first = await importFixtures(h);
  assert.deepEqual(first.results.map((result) => result.status), ["retained", "retained", "retained", "retained"]);
  assert.equal(first.job.status, "complete");

  // A brand-new Chat thread, whatever model provider it uses, recalls from a
  // namespace Chat holds a grant for; the memory is held by this app.
  const recalled = await h.call("memory.query", asChat({ namespace: "personal", thread_id: "new-thread-on-another-provider", query: "Where do I want to go hiking, and what do I eat?" }));
  const hike = recalled.memories.find((memory) => memory.text.includes("Yosemite"));
  assert.ok(hike, "imported ChatGPT context is recalled");
  assert.equal(hike.provenance.origin, "imported-conversation");
  assert.equal(hike.provenance.basis, "conversation-evidence");
  assert.equal(hike.provenance.source, "chatgpt");
  assert.equal(hike.provenance.title, "Planning a hiking trip");
  assert.equal(hike.provenance.source_id, "conv-hike");
  assert.ok(hike.provenance.stored_at);

  const garden = await h.call("memory.query", asChat({ namespace: "personal", thread_id: "another", query: "which herbs tolerate shade on my balcony" }));
  assert.equal(garden.memories[0].provenance.source, "claude");

  const stated = await h.call("memory.query", asChat({ namespace: "personal", thread_id: "another", query: "metric units" }));
  assert.equal(stated.memories[0].provenance.basis, "stated-by-user", "saved memories are distinguished from conversation evidence");

  const reflection = await h.call("memory.summarize", asChat({ namespace: "personal", thread_id: "another", query: "What herbs tolerate shade?" }));
  assert.match(reflection.answer, /shade/);
  assert.equal(reflection.based_on[0].provenance.source, "claude", "reflect evidence resolves provenance from the ledger");

  const sources = await h.call("list_sources", { namespace: "personal" });
  const conversation = sources.sources.find((source) => source.source_id === "conv-hike");
  assert.equal(conversation.message_count, 4);
  assert.equal(conversation.attachment_count, 2);
  assert.equal(conversation.source_created_at, "2024-03-02T09:00:00.500Z");
  const retained = h.fake.retainCalls()[0].body.items[0];
  assert.match(retained.content, /\[attachment: trail-map\.png \(image\/png\); content not imported\]/);
  assert.equal(retained.metadata.kestral_namespace, "personal");
  assert.equal(retained.document_id, "import:chatgpt:conversation:conv-hike");
});

test("reimport is idempotent and malformed records never block valid ones", async (t) => {
  const h = await harness(t);
  await setUp(h);
  await importFixtures(h);
  const calls = h.fake.retainCalls().length;
  const again = await importFixtures(h, "personal", "import-0002");
  assert.deepEqual(again.results.map((result) => result.status), ["unchanged", "unchanged", "unchanged", "unchanged"]);
  assert.equal(h.fake.retainCalls().length, calls, "unchanged items are not resent");

  const valid = readJsonExport(await fixture("claude-conversations.json")).items[0];
  const mixed = await h.call("import_items", {
    import_id: "import-0003",
    namespace: "personal",
    format: "claude-conversations",
    total_items: 2,
    items: [{ kind: "conversation", source: "claude", source_id: "bad", title: "x", created_at: null, updated_at: null, messages: [] }, { ...valid, title: "Balcony garden (renamed)" }],
  });
  assert.deepEqual(mixed.results.map((result) => result.status), ["failed", "updated"]);
  assert.equal(mixed.job.failed, 1);
  assert.equal(mixed.job.status, "complete-with-failures");
  const docs = h.fake.banks.get("kestral-personal").documents;
  assert.equal([...docs.keys()].filter((id) => id.includes("c-garden")).length, 1, "a changed source replaces its document");
});

test("namespaces belong to one principal and scoped memory calls are bound to it", async (t) => {
  const h = await harness(t);
  await setUp(h);
  await importFixtures(h);
  await h.call("configure_namespace", { namespace: "work", title: "Work", bank_id: "kestral-work", principal: IDENTITY_A, chat_access: true, retention_days: null, bank_config: { retain_extraction_mode: "concise" } });
  assert.equal(h.fake.banks.get("kestral-work").config.retain_extraction_mode, "concise");
  await assert.rejects(
    h.call("configure_namespace", { namespace: "other", title: "Other", bank_id: "kestral-work", principal: "chat", chat_access: true, retention_days: null, bank_config: {} }),
    /already belongs/,
  );
  const status = await h.call("status");
  assert.deepEqual(status.namespaces.map(({ namespace, principal, resource_id }) => [namespace, principal, resource_id]), [
    ["personal", "chat", "memory-ns:personal"],
    ["work", IDENTITY_A, "memory-ns:work"],
  ]);

  const work = await h.call("memory.query", bound(IDENTITY_A, { namespace: "work", thread_id: "a-thread", query: "Yosemite hiking vegetarian" }));
  assert.equal(work.namespace, "work");
  assert.equal(work.memories.length, 0, "an identity's namespace cannot see Chat's personal memories");

  // Even a grant issued to the wrong principal recalls nothing.
  const misdirected = [
    bound(IDENTITY_A, { namespace: "personal", thread_id: "a-thread", query: "Yosemite" }),
    bound(IDENTITY_B, { namespace: "work", thread_id: "b-thread", query: "quarterly" }),
    asChat({ namespace: "work", thread_id: "c-thread", query: "quarterly" }),
  ];
  const requests = h.fake.requests.length;
  for (const call of misdirected) {
    await assert.rejects(h.call("memory.query", call), /belongs to another principal/);
    await assert.rejects(h.call("memory.summarize", call), /belongs to another principal/);
  }
  await assert.rejects(h.call("memory.query", { namespace: "personal", thread_id: "c-thread", query: "Yosemite" }), /bound to a memory namespace/, "a call Kestral did not bind is refused");
  assert.equal(h.fake.requests.length, requests, "refused calls send nothing to the server");

  await h.call("memory.put", bound(IDENTITY_A, { namespace: "work", thread_id: "a-thread", artifact_id: "art-report" }, { source: artifact("art-report", "Quarterly report is due on Fridays") }));
  await assert.rejects(
    h.call("memory.put", bound(IDENTITY_B, { namespace: "work", thread_id: "b-thread", artifact_id: "art-b" }, { source: artifact("art-b", "Planted by another identity") })),
    /belongs to another principal/,
  );
  const personal = await h.call("memory.query", asChat({ namespace: "personal", thread_id: "c-thread", query: "quarterly report fridays" }));
  assert.equal(personal.memories.length, 0, "and Chat cannot see the identity's memories");
  const report = await h.call("memory.query", bound(IDENTITY_A, { namespace: "work", thread_id: "a-thread", query: "quarterly report fridays" }));
  assert.equal(report.memories[0].provenance.source_id, "art-report");

  h.fake.plantMemory("kestral-work", { id: "mem-foreign", text: "Quarterly secret from another namespace", document_id: "x", metadata: { kestral_namespace: "personal" } });
  const guarded = await h.call("memory.query", bound(IDENTITY_A, { namespace: "work", thread_id: "a-thread", query: "quarterly" }));
  assert.ok(guarded.memories.every((memory) => memory.id !== "mem-foreign"));
  assert.equal(guarded.rejected_foreign, 1, "a misfiled memory is dropped and counted");
  h.fake.plantMemory("kestral-work", { id: "mem-untagged", text: "Quarterly figures typed into the bank by hand", document_id: "manual-doc", metadata: {} });
  const untagged = await h.call("memory.query", bound(IDENTITY_A, { namespace: "work", thread_id: "a-thread", query: "quarterly figures" }));
  assert.ok(untagged.memories.every((memory) => memory.id !== "mem-untagged"), "a result without namespace evidence is rejected");
  assert.equal(untagged.rejected_foreign, 2);

  // Stored memories never move to another principal, and automatic memory,
  // which cannot tell identities apart, stays with Chat's namespaces.
  await assert.rejects(
    h.call("configure_namespace", { namespace: "work", title: "Work", bank_id: "kestral-work", principal: IDENTITY_B, chat_access: true, retention_days: null, bank_config: {} }),
    /another principal/,
  );
  await assert.rejects(h.call("set_thread_policy", { thread_id: "c-thread", principal: "chat", namespace: "work" }), /belongs to another principal/);
  await assert.rejects(h.call("configure", { default_namespace: "work" }), /named identity/);
  await h.call("configure_namespace", { namespace: "drafts", title: "Drafts", bank_id: "kestral-drafts", principal: "chat", chat_access: true, retention_days: null, bank_config: {} });
  await h.call("set_thread_policy", { thread_id: "c-thread", principal: "chat", namespace: "drafts" });
  await assert.rejects(
    h.call("configure_namespace", { namespace: "drafts", title: "Drafts", bank_id: "kestral-drafts", principal: IDENTITY_A, chat_access: true, retention_days: null, bank_config: {} }),
    /bound to this namespace/,
  );

  await h.call("configure_namespace", { namespace: "work", title: "Work", bank_id: "kestral-work", principal: IDENTITY_A, chat_access: false, retention_days: null, bank_config: {} });
  await assert.rejects(h.call("memory.query", bound(IDENTITY_A, { namespace: "work", thread_id: "a-thread", query: "quarterly" })), /not available to Chat/);
});

test("memory.put remembers an approved artifact and memory.delete removes it", async (t) => {
  const h = await harness(t);
  await setUp(h);
  const put = asChat({ namespace: "personal", thread_id: "t", artifact_id: "art-tea" });
  await assert.rejects(h.call("memory.put", put), /did not supply the approved artifact/);
  await assert.rejects(h.call("memory.put", asChat({ ...put }, { source: artifact("art-other", "x") })), /did not supply the approved artifact/);

  put._kestral.source = artifact("art-tea", "Prefers green tea in the afternoon");
  const stored = await h.call("memory.put", put);
  assert.deepEqual([stored.status, stored.source_run, stored.indexed_run], ["retained", "run-art-tea", "run-index"]);
  assert.equal((await h.call("memory.put", put)).status, "unchanged", "putting the same artifact again is idempotent");
  const [source] = (await h.call("list_sources", { namespace: "personal", origin: "explicit-note" })).sources;
  assert.deepEqual([source.source_id, source.source_run, source.writer, source.indexed_run], ["art-tea", "run-art-tea", "chat", "run-index"]);

  const recalled = await h.call("memory.query", asChat({ namespace: "personal", thread_id: "t", query: "green tea afternoon" }));
  assert.equal(recalled.memories[0].provenance.basis, "stated-by-user");
  assert.match((await h.call("memory.summarize", asChat({ namespace: "personal", thread_id: "t", query: "green tea" }))).answer, /green tea/);

  // A local-only artifact never goes to a server that uses external models.
  await h.call("configure", { processing: { acknowledged: true, location: "external", description: "Hindsight with a hosted model." } });
  const before = h.fake.retainCalls().length;
  await assert.rejects(h.call("memory.put", asChat({ namespace: "personal", thread_id: "t", artifact_id: "art-private" }, { source: artifact("art-private", "Private") })), /local-only/);
  assert.equal(h.fake.retainCalls().length, before);
  const shared = await h.call("memory.put", asChat({ namespace: "personal", thread_id: "t", artifact_id: "art-public" }, { source: artifact("art-public", "Public", { data_class: "standard" }) }));
  assert.equal(shared.status, "retained");

  const removed = await h.call("memory.delete", asChat({ namespace: "personal", thread_id: "t", artifact_id: "art-tea" }));
  assert.equal(removed.deleted, 1);
  assert.ok(removed.memories_deleted > 0);
  assert.equal((await h.call("memory.query", asChat({ namespace: "personal", thread_id: "t", query: "green tea afternoon" }))).memories.length, 0);

  // Hindsight ignores a repeated operation ID, so remembering the same content
  // again after a delete must be a new write, not a silent no-op.
  assert.equal((await h.call("memory.put", asChat({ namespace: "personal", thread_id: "t", artifact_id: "art-tea" }, { source: artifact("art-tea", "Prefers green tea in the afternoon", { data_class: "standard" }) }))).status, "retained");
  assert.ok((await h.call("memory.query", asChat({ namespace: "personal", thread_id: "t", query: "green tea afternoon" }))).memories.some((memory) => memory.text === "Prefers green tea in the afternoon"));
});

test("changing a source and changing it back stores both changes, and a failed write retries as the same operation", async (t) => {
  const h = await harness(t);
  await setUp(h);
  const put = (text) => h.call("memory.put", asChat({ namespace: "personal", thread_id: "t", artifact_id: "art-tea" }, { source: artifact("art-tea", text) }));
  await put("Prefers green tea");
  await put("Prefers black coffee");
  assert.equal((await put("Prefers green tea")).status, "updated");
  assert.ok((await h.call("memory.query", asChat({ namespace: "personal", thread_id: "t", query: "green tea" }))).memories.some((memory) => memory.text === "Prefers green tea"));

  h.fake.setDown(true);
  await assert.rejects(put("Prefers mint tea"), /HTTP 503/);
  await assert.rejects(put("Prefers mint tea"), /HTTP 503/);
  h.fake.setDown(false);
  h.restart();
  assert.equal((await put("Prefers mint tea")).status, "updated");
  const ids = h.fake.retainCalls().slice(-3).map((call) => call.body.operation_id);
  assert.equal(new Set(ids).size, 1, "every retry of one failed write carries its operation ID");
});

test("a namespace never starts on a bank that already holds memories", async (t) => {
  const h = await harness(t);
  await setUp(h);
  const work = { namespace: "work", title: "Work", bank_id: "kestral-work", principal: "chat", chat_access: true, retention_days: null, bank_config: {} };
  await h.call("configure_namespace", work);
  await h.call("memory.put", asChat({ namespace: "work", thread_id: "t", artifact_id: "art-rent" }, { source: artifact("art-rent", "Rent is due on Friday") }));
  await h.call("delete_namespace", { namespace: "work", delete_bank: false });
  for (const namespace of ["work", "finance"]) {
    await assert.rejects(h.call("configure_namespace", { ...work, namespace, principal: IDENTITY_A }), /already holds memories/);
  }
  assert.deepEqual((await h.call("status")).namespaces.map((entry) => entry.namespace), ["personal"]);
  await h.call("configure_namespace", { ...work, bank_id: "kestral-finance", principal: IDENTITY_A });
});

test("owners can inspect, correct, forget, and delete sources", async (t) => {
  const h = await harness(t);
  await setUp(h);
  await importFixtures(h);
  const listed = await h.call("list_memories", { namespace: "personal", filter: "Pixel" });
  assert.equal(listed.memories.length, 1);
  const pixel = listed.memories[0];
  assert.equal(pixel.provenance.origin, "imported-memory");

  await h.call("correct_memory", { namespace: "personal", memory_id: pixel.id, current_text: pixel.text, text: "Has a dog named Pixel, a border collie" });
  assert.match((await h.call("list_memories", { namespace: "personal", filter: "border collie" })).memories[0].text, /border collie/);

  await h.call("forget_memory", { namespace: "personal", memory_id: pixel.id, text: "Has a dog named Pixel, a border collie" });
  assert.equal((await h.call("search", { namespace: "personal", query: "Pixel dog" })).memories.length, 0);
  const withForgotten = await h.call("list_memories", { namespace: "personal", filter: "Pixel", include_forgotten: true });
  assert.equal(withForgotten.memories[0].state, "invalidated");

  const forgotten = await h.call("forget_source", { namespace: "personal", document_id: "import:chatgpt:conversation:conv-hike" });
  assert.ok(forgotten.memories_deleted > 0);
  assert.equal(forgotten.ledger_entry_removed, true);
  assert.equal((await h.call("search", { namespace: "personal", query: "Yosemite" })).memories.length, 0);
  const repeat = await h.call("forget_source", { namespace: "personal", document_id: "import:chatgpt:conversation:conv-hike" });
  assert.equal(repeat.memories_deleted, 0, "forgetting an already deleted source is not an error");

  await h.call("reindex_source", { namespace: "personal", document_id: "import:claude:conversation:c-garden" });
  await assert.rejects(h.call("reindex_source", { namespace: "personal", document_id: "unknown" }), /not in this namespace/);

  await h.call("configure_namespace", { namespace: "archive", title: "Archive", bank_id: "kestral-archive", principal: "chat", chat_access: false, retention_days: null, bank_config: {} });
  await assert.rejects(h.call("delete_namespace", { namespace: "personal", delete_bank: true }), /default namespace/);
  await h.call("delete_namespace", { namespace: "archive", delete_bank: true });
  assert.equal(h.fake.banks.has("kestral-archive"), false);
});

test("a memory changes only when the caller states its stored text", async (t) => {
  const h = await harness(t);
  await setUp(h);
  const long = `Trip notes: ${"packed the blue tent, ".repeat(1500)}é`;
  h.fake.plantMemory("kestral-personal", { id: "mem-901", text: "Likes tea", metadata: { kestral_namespace: "personal" } });
  h.fake.plantMemory("kestral-personal", { id: "mem-902", text: long, metadata: { kestral_namespace: "personal" } });
  const memories = h.fake.banks.get("kestral-personal").memories;
  const writes = () => h.fake.requests.filter((entry) => entry.method === "PATCH" && entry.path.includes("/memories/")).length;

  // Every wrong text is refused before a write, and without quoting the
  // stored text to a caller who may not read memories.
  for (const text of ["Likes coffee", "likes tea", "Likes tea ", "Likes", ""]) {
    for (const [name, input] of [["forget_memory", { text }], ["correct_memory", { current_text: text, text: "Likes water" }]]) {
      await assert.rejects(h.call(name, { namespace: "personal", memory_id: "mem-901", ...input }), (error) => /nothing was changed/.test(error.message) && !error.message.includes("Likes tea"));
    }
  }
  await assert.rejects(h.call("forget_memory", { namespace: "personal", memory_id: "mem-902", text: long.slice(0, 4096) }), /nothing was changed/);
  await assert.rejects(h.call("forget_memory", { namespace: "personal", memory_id: "mem-999", text: "Likes tea" }), /memory not found/);
  assert.equal(writes(), 0);

  await h.call("forget_memory", { namespace: "personal", memory_id: "mem-902", text: long });
  assert.deepEqual([memories.get("mem-901").state, memories.get("mem-902").state], ["valid", "invalidated"]);

  // An approval given before someone else corrected the memory no longer fits.
  await h.call("correct_memory", { namespace: "personal", memory_id: "mem-901", current_text: "Likes tea", text: "Likes green tea" });
  await assert.rejects(h.call("forget_memory", { namespace: "personal", memory_id: "mem-901", text: "Likes tea" }), /nothing was changed/);
  assert.equal(memories.get("mem-901").state, "valid");
});

test("automatic capture respects exclusion and keeps the newest messages", async (t) => {
  const h = await harness(t);
  await setUp(h);
  await importFixtures(h);
  const before = h.fake.retainCalls().length;
  const messages = [
    { message_id: "u1", sequence: 0, role: "user", text: "Help me pack for hiking in Yosemite", created_at: "2026-01-10T11:00:00Z" },
    { message_id: "a1", sequence: 1, role: "assistant", text: "Bring layers and water.", created_at: "2026-01-10T11:00:05Z" },
  ];
  const on = await h.call("sync_thread", { thread_id: "t-live", principal: "chat", title: "Packing", messages });
  assert.equal(on.capture.status, "retained");
  assert.equal(h.fake.retainCalls().length, before + 1);
  assert.equal((await h.call("sync_thread", { thread_id: "t-live", principal: "chat", title: "Packing", messages })).capture.status, "unchanged");

  await h.call("set_thread_policy", { thread_id: "t-temp", principal: "chat", excluded: true });
  const calls = h.fake.requests.length;
  const excluded = await h.call("sync_thread", { thread_id: "t-temp", principal: "chat", title: "Temporary", messages });
  assert.equal(excluded.capture.status, "excluded");
  assert.equal(h.fake.requests.length, calls, "an excluded conversation sends nothing at all");
  await assert.rejects(h.call("memory.query", asChat({ namespace: "personal", thread_id: "t-temp", query: "hiking" })), /turned off for this conversation/);
  await assert.rejects(h.call("memory.put", asChat({ namespace: "personal", thread_id: "t-temp", artifact_id: "a" }, { source: artifact("a", "x") })), /turned off/);
  await assert.rejects(h.call("memory.delete", asChat({ namespace: "personal", thread_id: "t-temp", artifact_id: "a" })), /turned off/);

  const long = Array.from({ length: 40 }, (_, index) => ({ message_id: `l${index}`, sequence: index, role: index % 2 ? "assistant" : "user", text: `${"x".repeat(19980)} turn ${index}`, created_at: "2026-01-10T11:00:00Z" }));
  await h.call("sync_thread", { thread_id: "t-long", principal: "chat", title: "Long", messages: long });
  const stored = h.fake.retainCalls().at(-1).body.items[0].content;
  assert.match(stored, /turn 39$/, "a transcript over the size limit keeps its newest messages");
  assert.match(stored, /^Kestral Chat conversation: Long\n\[earlier messages truncated/);

  const captured = (await h.call("list_sources", { namespace: "personal", origin: "chat-capture" })).sources;
  assert.deepEqual(captured.map((source) => source.thread_id).sort(), ["t-live", "t-long"]);
});

test("recall answers the message just sent, for one namespace, and says why it does not", async (t) => {
  const h = await harness(t);
  await setUp(h);
  await importFixtures(h);
  const recall = (query, { namespace = "personal", thread_id = "t", recent = "", caller = "chat" } = {}) => h.call("memory.recall", { ...asChat({ namespace, thread_id, query, recent }), _kestral: { caller, run_id: "run-1" } });

  // The very first message of a new conversation.
  const first = await recall("Where do I want to go hiking in the summer holidays, do you remember?");
  assert.equal(first.status, "ok");
  const hike = first.memories.find((memory) => memory.text.includes("Yosemite"));
  assert.match(hike.source, /from ChatGPT conversation "/);

  // A short follow-up is also looked up together with the exchange before it.
  const queries = () => h.fake.requests.filter((request) => request.path.endsWith("/memories/recall")).map((request) => request.body.query);
  const before = queries().length;
  const followUp = await recall("And with whom?", { recent: "Tell me about hiking in Yosemite\nIt is a park." });
  assert.ok(followUp.memories.some((memory) => memory.text.includes("Yosemite")));
  assert.equal(queries().length, before + 2);
  assert.ok(queries().includes("And with whom?"), "a new topic is also looked up without the old one");

  // The conversation itself is already in front of the model.
  await h.call("sync_thread", { thread_id: "t-own", principal: "chat", title: "Zeppelin", messages: turns("The zeppelin museum opens at nine") });
  const zeppelin = async (thread_id) => (await recall("When does the zeppelin museum open?", { thread_id })).memories.filter((memory) => memory.text.includes("zeppelin"));
  assert.equal((await zeppelin("t-own")).length, 0);
  assert.ok((await zeppelin("t-other")).length > 0);

  const sent = h.fake.requests.length;
  await h.call("set_thread_policy", { thread_id: "t-temp", principal: "chat", excluded: true });
  assert.deepEqual(await recall("hiking", { thread_id: "t-temp" }), { status: "skipped", reason: "Memory is off for this chat." });
  await h.call("configure_namespace", namespaceOf("chat", "work"));
  assert.match((await recall("hiking", { namespace: "work" })).reason, /uses the namespace "Personal"/);
  await assert.rejects(recall("hiking", { caller: IDENTITY_A }), /belongs to another principal/);
  assert.ok(!h.fake.requests.slice(sent).some((request) => request.path.endsWith("/memories/recall")), "none of these reached the server's memories");

  h.fake.setDown(true);
  await assert.rejects(recall("hiking"), /HTTP 503/);
});

const turns = (...texts) => texts.map((text, sequence) => ({ message_id: `m${sequence}`, sequence, role: sequence % 2 ? "assistant" : "user", text, created_at: "2026-01-10T11:00:00Z" }));
const namespaceOf = (principal, namespace, extra = {}) => ({ namespace, title: namespace, bank_id: `kestral-${namespace}`, principal, chat_access: true, retention_days: null, bank_config: {}, ...extra });

test("automatic memory in an identity's conversation uses only that identity's namespace or nothing", async (t) => {
  const h = await harness(t);
  await setUp(h);
  await importFixtures(h);
  const sync = (principal, thread_id, text, extra = {}) => h.call("sync_thread", { thread_id, principal, title: "Trip", messages: turns(text), ...extra });

  const requests = h.fake.requests.length;
  const skipped = await sync(IDENTITY_A, "a-1", "Plan hiking in Yosemite with project Larch");
  assert.deepEqual([skipped.namespace, skipped.capture.status, skipped.available_namespaces], [null, "no-namespace", 0]);
  assert.equal(h.fake.requests.length, requests, "nothing is sent for an identity without a namespace");

  await h.call("configure_namespace", namespaceOf(IDENTITY_A, "work"));
  await h.call("configure_namespace", namespaceOf(IDENTITY_B, "clinic"));
  const stored = await sync(IDENTITY_A, "a-1", "Plan hiking in Yosemite with project Larch");
  assert.deepEqual([stored.namespace, stored.capture.status], ["work", "retained"]);
  const chat = await sync("chat", "c-1", "What is project Larch about?");
  assert.equal(chat.namespace, "personal");
  const other = await sync(IDENTITY_B, "b-1", "What is project Larch about?");
  assert.equal(other.namespace, "clinic");
  const holding = [...h.fake.banks].filter(([, bank]) => bank.documents.has("kestral-chat:a-1")).map(([id]) => id);
  assert.deepEqual(holding, ["kestral-work"], "the conversation is stored in one bank only");

  // With several namespaces the owner chooses; Kestral does not guess.
  await h.call("configure_namespace", namespaceOf(IDENTITY_A, "drafts"));
  const unclear = await sync(IDENTITY_A, "a-2", "Another plan");
  assert.deepEqual([unclear.capture.status, unclear.available_namespaces], ["no-namespace", 2]);
  for (const namespace of ["personal", "clinic"]) {
    await assert.rejects(h.call("set_thread_policy", { thread_id: "a-2", principal: IDENTITY_A, namespace }), /belongs to another principal/);
  }
  assert.equal((await h.call("set_thread_policy", { thread_id: "a-2", principal: IDENTITY_A, namespace: "drafts" })).namespace, "drafts");
  assert.equal((await sync(IDENTITY_A, "a-2", "Another plan")).namespace, "drafts");
  await h.call("configure_namespace", namespaceOf(IDENTITY_A, "drafts", { title: "Draft ideas" }));
  await assert.rejects(h.call("configure_namespace", namespaceOf("chat", "drafts")), /another principal/);

  // The call must name its principal; there is no silent fallback to Chat.
  const tool = (await h.handle({ id: 1, method: "tools/list" })).result.tools.find((entry) => entry.name === "sync_thread");
  assert.ok(tool.inputSchema.required.includes("principal"));
  assert.equal((await sync(undefined, "a-3", "No principal")).capture.status, "no-namespace");
});

test("state from 0.2.0 keeps working and an identity's old copy in Chat's memory is reported, not reused", async (t) => {
  const h = await harness(t);
  await setUp(h);
  // 0.2.0 stored every conversation as Chat's and could bind it explicitly.
  await h.call("sync_thread", { thread_id: "old", principal: "chat", title: "Old", messages: turns("Project Larch budget") });
  await h.call("set_thread_policy", { thread_id: "old", principal: "chat", namespace: "personal" });
  const saved = JSON.parse(await readFile(join(h.dataDir, STATE_FILE), "utf8"));
  assert.equal(saved.format_version, 1);
  assert.equal(JSON.stringify(saved.threads).includes("principal"), false, "the saved format is unchanged");
  h.restart();

  const chat = await h.call("sync_thread", { thread_id: "old", principal: "chat", title: "Old", messages: turns("Project Larch budget") });
  assert.deepEqual([chat.capture.status, chat.foreign_captures], ["unchanged", []]);

  await h.call("configure_namespace", namespaceOf(IDENTITY_A, "work"));
  const sync = () => h.call("sync_thread", { thread_id: "old", principal: IDENTITY_A, title: "Old", messages: turns("Project Larch budget") });
  const moved = await sync();
  assert.equal(moved.namespace, "work", "the old binding to Chat's namespace no longer applies");
  assert.deepEqual(moved.foreign_captures, [{ namespace: "personal", namespace_title: "Personal", document_id: "kestral-chat:old" }]);
  assert.ok(h.fake.banks.get("kestral-personal").documents.has("kestral-chat:old"), "the owner decides about deletion");
  await h.call("forget_source", { namespace: "personal", document_id: "kestral-chat:old" });
  assert.deepEqual((await sync()).foreign_captures, []);
});

test("the API key goes only to the confirmed server's bank requests and never into state or errors", async (t) => {
  const key = "synthetic-hindsight-key-01";
  const h = await harness(t);
  h.fake.requireKey(key);
  h.secrets.hindsight_api_key = key;
  await h.call("configure", { server_url: h.fake.url });
  const status = await h.call("status");
  assert.deepEqual([status.server.reachable, status.settings.api_key_saved], [true, true]);
  await assert.rejects(importFixtures(h), /not set up yet/);
  assert.deepEqual(h.fake.requests.map((entry) => entry.authorization), [null, null], "health and version checks carry no key");

  await setUp(h);
  assert.equal((await importFixtures(h)).job.failed, 0);
  assert.ok(h.fake.retainCalls().every((entry) => entry.authorization === `Bearer ${key}`));

  // Every call uses the key it was given, so a change or removal is immediate.
  for (const [value, expected] of [[undefined, /requires an API key.*Settings → Apps/], ["wrong-key-value", /refused the saved API key/], ["bad\nkey", /not valid/]]) {
    h.secrets.hindsight_api_key = value;
    await assert.rejects(h.call("search", { namespace: "personal", query: "hiking" }), (error) => {
      assert.match(error.message, expected);
      assert.ok(!value || !error.message.includes(value), "an error never quotes the key");
      return true;
    });
  }
  const items = readTextExport("one\ntwo\nthree", "memory-text", "chatgpt").items;
  const retains = h.fake.retainCalls().length;
  h.secrets.hindsight_api_key = "wrong-key-value";
  const paused = await h.call("import_items", { import_id: "import-0002", namespace: "personal", format: "memory-text", total_items: items.length, items });
  assert.equal(paused.job.status, "interrupted");
  assert.equal(h.fake.retainCalls().length, retains + 1, "a refused key stops the batch at its first item");

  assert.equal((await readFile(join(h.dataDir, STATE_FILE), "utf8")).includes(key), false);
});

test("the API key is refused over unencrypted http to another machine and never follows a redirect", async (t) => {
  const seen = [];
  const fetchImpl = async (url, options) => {
    seen.push([url.origin, options.headers.authorization ?? null, options.redirect]);
    return new Response("{}", { status: 200 });
  };
  for (const url of ["http://192.168.1.20:8888", "http://hindsight.lan", "http://localhost.example", "http://127.0.0.1.example"]) {
    const client = createHindsightClient(url, { apiKey: "synthetic-key", fetchImpl });
    await assert.rejects(client.listMemories("bank", {}), /only over https/);
    await client.health();
    await createHindsightClient(url, { fetchImpl }).listMemories("bank", {});
  }
  assert.ok(seen.every(([, authorization]) => authorization === null));
  seen.length = 0;
  for (const url of ["https://memory.example", "http://localhost:8888", "http://127.0.0.1:8888", "http://[::1]:8888"]) {
    await createHindsightClient(url, { apiKey: "synthetic-key", fetchImpl }).listMemories("bank", {});
  }
  assert.ok(seen.every(([, authorization, redirect]) => authorization === "Bearer synthetic-key" && redirect === "error"));

  const received = [];
  const target = createHttpServer((request, response) => { received.push(request.headers.authorization ?? null); response.end("{}"); });
  await new Promise((done) => target.listen(0, "127.0.0.1", done));
  const redirecting = createHttpServer((_request, response) => { response.writeHead(307, { location: `http://127.0.0.1:${target.address().port}/` }); response.end(); });
  await new Promise((done) => redirecting.listen(0, "127.0.0.1", done));
  t.after(() => { target.close(); redirecting.close(); });
  await assert.rejects(createHindsightClient(`http://127.0.0.1:${redirecting.address().port}`, { apiKey: "synthetic-key" }).recall("bank", { query: "x" }), /unreachable/);
  assert.deepEqual(received, [], "the redirect target is never contacted");
});

test("a server outage is reported, preserves progress, and the import resumes", async (t) => {
  const h = await harness(t);
  await setUp(h);
  const items = [
    ...readJsonExport(await fixture("claude-conversations.json")).items,
    ...readTextExport("one\ntwo\nthree", "memory-text", "claude").items,
  ];
  await h.call("import_items", { import_id: "import-outage", namespace: "personal", format: "mixed", total_items: 4, items: items.slice(0, 1) });

  h.fake.setDown(true);
  const before = h.fake.retainCalls().length;
  const failed = await h.call("import_items", { import_id: "import-outage", namespace: "personal", format: "mixed", total_items: 4, items: items.slice(1) });
  assert.match(failed.server_unavailable, /HTTP 503/);
  assert.ok(failed.results.every((result) => result.status === "failed"));
  assert.equal(h.fake.retainCalls().length, before + 1, "after an outage the batch stops calling the server");
  assert.equal(failed.job.status, "interrupted");
  assert.equal(failed.job.stored, 1, "progress made before the outage is kept");
  const sync = await h.call("sync_thread", { thread_id: "t", principal: "chat", title: "x", messages: [{ message_id: "m", sequence: 0, role: "user", text: "hello there", created_at: "2026-01-10T11:00:00Z" }] });
  assert.equal(sync.capture.status, "failed");
  assert.equal(failed.job.failed, 3);
  const ledger = (await h.call("list_sources", { namespace: "personal" })).sources;
  assert.equal(ledger.filter((source) => source.status === "failed").length, 2, "the attempted import item and the chat capture are recorded as failed");

  h.fake.setDown(false);
  const resumed = await h.call("import_items", { import_id: "import-outage", namespace: "personal", format: "mixed", total_items: 4, items });
  assert.deepEqual(resumed.results.map((result) => result.status), ["unchanged", "retained", "retained", "retained"]);
  assert.equal(resumed.job.status, "complete");
  assert.deepEqual([resumed.job.processed, resumed.job.stored, resumed.job.unchanged, resumed.job.failed], [4, 3, 1, 0]);

  await h.fake.close();
  const status = await h.call("status");
  assert.equal(status.server.reachable, false);
  assert.match(status.server.error, /unreachable/);
  await assert.rejects(h.call("memory.query", asChat({ namespace: "personal", thread_id: "t", query: "hello" })), /unreachable/);
});

test("retention deletes only sources stored before the cutoff", async (t) => {
  const h = await harness(t);
  await setUp(h);
  await h.call("configure_namespace", { namespace: "personal", title: "Personal", bank_id: "kestral-personal", principal: "chat", chat_access: true, retention_days: 30, bank_config: {} });
  await importFixtures(h);
  h.clock.value = new Date("2026-02-01T12:00:00Z");
  await h.call("memory.put", asChat({ namespace: "personal", thread_id: "t", artifact_id: "art-fresh" }, { source: artifact("art-fresh", "Fresh note about tea") }));
  h.clock.value = new Date("2026-02-15T12:00:00Z");
  assert.equal((await h.call("status")).namespaces[0].retention_due, 4);
  const applied = await h.call("apply_retention", { namespace: "personal" });
  assert.equal(applied.deleted.length, 4);
  const remaining = (await h.call("list_sources", { namespace: "personal" })).sources;
  assert.deepEqual(remaining.map((source) => source.origin), ["explicit-note"]);
});

test("state survives restarts, interrupted writes, and refuses corrupt or newer files", async (t) => {
  const h = await harness(t);
  await setUp(h);
  await importFixtures(h);
  const path = join(h.dataDir, STATE_FILE);
  await writeFile(`${path}.tmp`, "{ half written");
  h.restart();
  assert.equal((await h.call("list_sources", { namespace: "personal" })).total, 4, "the last complete state is authoritative");
  assert.equal(existsSync(`${path}.tmp`), false);

  const good = await readFile(path, "utf8");
  await writeFile(path, "{ not json");
  h.restart();
  await assert.rejects(h.call("status"), /cannot read its saved state/);
  assert.equal(await readFile(path, "utf8"), "{ not json", "a corrupt file is never overwritten");

  const structurallyBroken = JSON.parse(good);
  structurallyBroken.settings.namespaces.personal = { title: "Personal" };
  await writeFile(path, JSON.stringify(structurallyBroken));
  h.restart();
  await assert.rejects(h.call("list_sources", { namespace: "personal" }), /invalid settings\.namespaces\.personal\.bank_id/);
  assert.deepEqual(JSON.parse(await readFile(path, "utf8")), structurallyBroken, "parseable but malformed state is refused, not rewritten");

  await writeFile(path, good.replace('"format_version": 1', '"format_version": 2'));
  h.restart();
  await assert.rejects(h.call("status"), /unsupported state format_version 2/);
  assert.throws(() => migrate({ protocol_version: 1, from_format_version: 2, to_format_version: 1 }, h.dataDir), /no migration/);

  await writeFile(path, good);
  assert.deepEqual(migrate({ protocol_version: 1, from_format_version: 1, to_format_version: 1 }, h.dataDir), { protocol_version: 1, format_version: 1 });
  h.restart();
  assert.equal((await h.call("status")).settings.processing.acknowledged, true);
});

test("the MCP server advertises exactly the declared tools and runs over stdio", async (t) => {
  const { TOOLS } = await import("../src/backend/tools.mjs");
  const h = await harness(t);
  const listed = await h.handle({ id: 1, method: "tools/list" });
  assert.deepEqual(listed.result.tools.map((tool) => tool.name), TOOLS.map((tool) => tool.name));
  const unknown = await h.handle({ id: 2, method: "tools/call", params: { name: "nope", arguments: {} } });
  assert.equal(unknown.error.code, -32602);

  const child = spawn(process.execPath, [join(root, "src/backend/server.mjs")], { env: { ...process.env, APP_HOST_DATA_DIR: h.dataDir }, stdio: ["pipe", "pipe", "inherit"] });
  t.after(() => child.kill());
  const replies = [];
  child.stdout.setEncoding("utf8");
  let buffer = "";
  const next = () => new Promise((resolve) => {
    const check = () => {
      const index = buffer.indexOf("\n");
      if (index >= 0) {
        const line = buffer.slice(0, index);
        buffer = buffer.slice(index + 1);
        child.stdout.off("data", onData);
        resolve(JSON.parse(line));
      }
    };
    const onData = (chunk) => { buffer += chunk; check(); };
    child.stdout.on("data", onData);
    check();
  });
  child.stdin.write(`${JSON.stringify({ jsonrpc: "2.0", id: 1, method: "initialize", params: { protocolVersion: "2025-06-18" } })}\n`);
  replies.push(await next());
  child.stdin.write(`${JSON.stringify({ jsonrpc: "2.0", method: "notifications/initialized" })}\n`);
  child.stdin.write(`${JSON.stringify({ jsonrpc: "2.0", id: 2, method: "tools/call", params: { name: "list_sources", arguments: { namespace: "personal" } } })}\n`);
  replies.push(await next());
  assert.equal(replies[0].result.serverInfo.name, "hindsight-memory");
  assert.equal(replies[1].result.structuredContent.total, 0);
});

test("the migration command speaks the Kestral protocol", async (t) => {
  const dataDir = await mkdtemp(join(tmpdir(), "hindsight-migrate-"));
  t.after(() => rm(dataDir, { recursive: true, force: true }));
  const run = (params) => new Promise((resolveRun, reject) => {
    const child = spawn(process.execPath, [join(root, "src/backend/migrate.mjs")], { env: { ...process.env, APP_HOST_DATA_DIR: dataDir } });
    let output = "";
    child.stdout.on("data", (chunk) => { output += chunk; });
    child.on("error", reject);
    child.on("close", () => resolveRun(JSON.parse(output)));
    child.stdin.end(`${JSON.stringify({ jsonrpc: "2.0", id: 1, method: "kestral/app-data/migrate", params })}\n`);
  });
  assert.deepEqual((await run({ protocol_version: 1, from_format_version: 1, to_format_version: 1 })).result, { protocol_version: 1, format_version: 1 });
  assert.match((await run({ protocol_version: 1, from_format_version: 1, to_format_version: 2 })).error.message, /no migration/);
});

test("a server error is a plain sentence without request paths", async () => {
  const answer = async (body, init) => {
    const client = createHindsightClient("http://127.0.0.1:1", { fetchImpl: async () => new Response(body, init) });
    return client.recall("bank", {}).then(() => assert.fail("the request must fail"), (error) => error.message);
  };
  assert.equal(await answer('{"detail":"The database is locked"}', { status: 500 }),
    "The Hindsight server had a problem (HTTP 500). Check its log, then try again. Details: The database is locked");
  assert.equal(await answer("<html>Bad gateway</html>", { status: 502 }),
    "The Hindsight server had a problem (HTTP 502). Check its log, then try again.");
  assert.match(await answer('{"detail":[{"msg":"query is too long"}]}', { status: 422 }), /^The Hindsight server refused the request \(HTTP 422\)\..*query is too long/);
  assert.equal(await answer("<html>Router</html>", { status: 200 }),
    "The server at http://127.0.0.1:1 did not answer like a Hindsight server. Check its address in the app.");
});
