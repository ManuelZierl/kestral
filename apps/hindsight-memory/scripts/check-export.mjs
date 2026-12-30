// Shows what the importer would make of a real export, without sending
// anything anywhere and without printing any of its content.
//
//   node scripts/check-export.mjs conversations.json
//   node scripts/check-export.mjs conversations.json --rehearse
//   node scripts/check-export.mjs --synthetic 5000 --rehearse
//
// --rehearse also runs the whole import against an in-memory stand-in for
// Hindsight on this computer, stops it half-way, restarts the app and imports
// the same file again.

import { mkdtemp, readFile, rm, stat } from "node:fs/promises";
import { tmpdir } from "node:os";
import { basename, join } from "node:path";
import { parseArgs } from "node:util";

import { readJsonExport, summarize } from "../src/backend/adapters.mjs";
import { createServer } from "../src/backend/server.mjs";
import { STATE_FILE } from "../src/backend/store.mjs";
import { startFakeHindsight } from "../test/fake-hindsight.mjs";

// The dashboard's own batch limits.
const BATCH_ITEMS = 25;
const BATCH_CHARS = 600000;

const { values, positionals } = parseArgs({
  allowPositionals: true,
  options: { rehearse: { type: "boolean" }, synthetic: { type: "string" } },
});
if ((positionals.length === 0) === (values.synthetic === undefined)) {
  console.error("Usage: node scripts/check-export.mjs <export.json> [--rehearse]\n       node scripts/check-export.mjs --synthetic <conversations> [--rehearse]");
  process.exit(2);
}

let peakMemory = 0;
const sample = () => { peakMemory = Math.max(peakMemory, process.memoryUsage().rss); };
const sampler = setInterval(sample, 50);
const seconds = (start) => `${((performance.now() - start) / 1000).toFixed(1)} s`;

function synthetic(count) {
  return Array.from({ length: count }, (_, index) => {
    const mapping = { root: { id: "root", parent: null, children: [], message: null } };
    let parent = "root";
    const length = 4 + (index % 5) * 8;
    for (let turn = 0; turn < length; turn += 1) {
      const id = `c${index}-m${turn}`;
      mapping[parent].children.push(id);
      mapping[id] = {
        id,
        parent,
        children: [],
        message: { id, author: { role: turn % 2 ? "assistant" : "user" }, create_time: 1.6e9 + index * 9000 + turn * 60, content: { content_type: "text", parts: [`Synthetic turn ${turn} of conversation ${index}. ${"Lorem ipsum dolor sit amet. ".repeat(turn % 2 ? 40 : 6)}`] } },
      };
      parent = id;
    }
    return { conversation_id: `synthetic-${index}`, title: `Conversation ${index}`, create_time: 1.6e9 + index * 9000, update_time: 1.6e9 + index * 9000 + 3600, current_node: parent, mapping };
  });
}

let started = performance.now();
let data;
if (values.synthetic === undefined) {
  const text = await readFile(positionals[0], "utf8");
  console.log(`File: ${(Buffer.byteLength(text) / 1e6).toFixed(1)} MB`);
  data = JSON.parse(text);
} else {
  data = synthetic(Number(values.synthetic));
  console.log(`Synthetic export: ${(JSON.stringify(data).length / 1e6).toFixed(1)} MB`);
}
const parsed = readJsonExport(data);
data = null;
const parseTime = seconds(started);

const { items, failures, format } = parsed;
const summary = summarize(items);
const conversations = items.filter((item) => item.kind === "conversation");
const reasons = new Map();
for (const { reason } of failures) reasons.set(reason, (reasons.get(reason) ?? 0) + 1);
console.log(`Format: ${format ?? "not supported"} (read in ${parseTime})`);
console.log(`Conversations: ${summary.conversations} with ${summary.messages} messages`);
console.log(`Messages on branches that are not visible, left out: ${conversations.reduce((total, item) => total + item.omitted_branch_messages, 0)}`);
console.log(`Attachments, names only: ${summary.attachments}`);
console.log(`Saved memories: ${summary.memories}; instruction sets: ${summary.instructions}`);
console.log(`Without a date: ${items.filter((item) => !item.updated_at && !item.created_at).length}`);
console.log(`Records that cannot be read: ${failures.length}`);
for (const [reason, count] of reasons) console.log(`  ${count} × ${reason}`);

const sizes = new Map(items.map((item) => [item, JSON.stringify(item).length]));
const sendable = items.filter((item) => sizes.get(item) <= BATCH_CHARS);
console.log(`Too large for one batch: ${items.length - sendable.length}`);

if (values.rehearse && sendable.length > 0) {
  const batches = [[]];
  let size = 0;
  for (const item of sendable) {
    if (batches.at(-1).length >= BATCH_ITEMS || (batches.at(-1).length > 0 && size + sizes.get(item) > BATCH_CHARS)) {
      batches.push([]);
      size = 0;
    }
    batches.at(-1).push(item);
    size += sizes.get(item);
  }
  const fake = await startFakeHindsight();
  const dataDir = await mkdtemp(join(tmpdir(), "hindsight-rehearsal-"));
  try {
    let id = 0;
    let server;
    const call = async (name, args) => {
      const response = await server.handle({ jsonrpc: "2.0", id: ++id, method: "tools/call", params: { name, arguments: args } });
      const result = response.result;
      if (result.isError) throw new Error(result.content[0].text);
      return result.structuredContent;
    };
    const run = async (label, work) => {
      const tally = {};
      const start = performance.now();
      for (const batch of work) {
        const { results } = await call("import_items", { import_id: "rehearsal", namespace: "personal", format, total_items: sendable.length, items: batch });
        for (const { status } of results) tally[status] = (tally[status] ?? 0) + 1;
      }
      console.log(`${label}: ${JSON.stringify(tally)} in ${seconds(start)}`);
    };
    server = createServer({ dataDir });
    await call("configure", { server_url: fake.url, processing: { acknowledged: true, location: "local", description: "Rehearsal without a real server" } });
    await run("Import, first half", batches.slice(0, Math.ceil(batches.length / 2)));
    server = createServer({ dataDir });
    await run("After a restart, same file from the start", batches);
    await run("Same file again", batches);
    const stored = fake.banks.get("kestral-personal")?.documents.size ?? 0;
    console.log(`Stored sources: ${stored} (${stored === new Set(sendable.map((item) => `${item.kind} ${item.source_id}`)).size ? "each once" : "NOT one per item"})`);
    console.log(`App state file (${basename(STATE_FILE)}): ${((await stat(join(dataDir, STATE_FILE))).size / 1e6).toFixed(1)} MB`);
  } finally {
    await fake.close();
    await rm(dataDir, { recursive: true, force: true });
  }
}
clearInterval(sampler);
sample();
console.log(`Peak memory: ${Math.round(peakMemory / 1e6)} MB`);
