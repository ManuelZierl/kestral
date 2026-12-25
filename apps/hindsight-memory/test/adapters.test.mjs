import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";

import { detectFormat, readJsonExport, readTextExport, summarize, validateItem } from "../src/backend/adapters.mjs";

const fixture = async (name) => JSON.parse(await readFile(new URL(`./fixtures/${name}`, import.meta.url), "utf8"));

test("ChatGPT export keeps the visible branch, roles, timestamps, parents, and attachments", async () => {
  const data = await fixture("chatgpt-conversations.json");
  assert.equal(detectFormat(data), "chatgpt-conversations");
  const { format, items, failures } = readJsonExport(data);
  assert.equal(format, "chatgpt-conversations");
  assert.equal(items.length, 1);
  const [conversation] = items;
  assert.equal(conversation.source, "chatgpt");
  assert.equal(conversation.source_id, "conv-hike");
  assert.equal(conversation.created_at, "2024-03-02T09:00:00.500Z");
  assert.deepEqual(conversation.messages.map((message) => [message.source_id, message.parent_id, message.role]), [
    ["m1", null, "user"],
    ["m2", "m1", "assistant"],
    ["m3", "m2", "user"],
    ["m4", "m3", "assistant"],
  ]);
  assert.equal(conversation.omitted_branch_messages, 1, "the regenerated draft is counted, not merged");
  assert.equal(conversation.messages[0].created_at, "2024-03-02T09:00:01.000Z");
  assert.deepEqual(conversation.messages[2].attachments.map((attachment) => attachment.name).sort(), ["file-service://file-trailmap", "trail-map.png"]);
  assert.ok(!conversation.messages.some((message) => message.text.includes("regenerated")));
  assert.deepEqual(failures.map((failure) => [failure.source_id, failure.reason]), [
    ["conv-broken", "missing mapping"],
    ["conv-empty", "conversation has no readable messages"],
  ]);
  assert.equal(validateItem(conversation), null);
});

test("Claude conversations and projects map senders, attachments, and instructions", async () => {
  const conversations = readJsonExport(await fixture("claude-conversations.json"));
  assert.equal(conversations.format, "claude-conversations");
  assert.equal(conversations.items.length, 1);
  const [garden] = conversations.items;
  assert.deepEqual(garden.messages.map((message) => [message.role, message.parent_id]), [["user", null], ["assistant", "cm1"]]);
  assert.equal(garden.messages[0].attachments[0].name, "balcony.txt");
  assert.equal(garden.updated_at, "2024-05-01T09:30:00.000Z");
  assert.equal(conversations.failures.length, 2, "malformed and non-object records are reported, valid ones kept");

  const projects = readJsonExport(await fixture("claude-projects.json"));
  assert.equal(projects.format, "claude-projects");
  assert.equal(projects.items[0].kind, "instructions");
  assert.match(projects.items[0].text, /British English/);
});

test("Gemini Takeout activity becomes one prompt/response pair per activity", async () => {
  const { format, items, failures } = readJsonExport(await fixture("gemini-activity.json"));
  assert.equal(format, "gemini-activity");
  assert.equal(items.length, 1);
  assert.equal(items[0].messages[0].text, "What is a good sourdough hydration for beginners?");
  assert.equal(items[0].messages[1].text, "Start with about 70% hydration & adjust.");
  assert.equal(failures.length, 1);
  const again = readJsonExport(await fixture("gemini-activity.json"));
  assert.equal(again.items[0].source_id, items[0].source_id, "identity is stable across reads");
});

test("text memories are deduplicated and attributed to the chosen provider", async () => {
  const text = await readFile(new URL("./fixtures/chatgpt-memories.txt", import.meta.url), "utf8");
  const { items, failures } = readTextExport(text, "memory-text", "chatgpt");
  assert.deepEqual(items.map((item) => item.text), ["Prefers metric units", "Has a dog named Pixel"]);
  assert.ok(items.every((item) => item.kind === "memory" && item.source === "chatgpt"));
  assert.equal(failures.length, 1);
  assert.match(failures[0].reason, /duplicate/);
  assert.equal(readTextExport("x", "memory-text", "unknown").failures.length, 1);
});

test("unsupported exports are refused as a whole and summaries count content", async () => {
  assert.equal(readJsonExport({ not: "an array" }).format, null);
  assert.equal(readJsonExport([{ random: true }]).failures[0].reason.startsWith("unsupported export format"), true);
  const { items } = readJsonExport(await fixture("chatgpt-conversations.json"));
  const summary = summarize(items);
  assert.equal(summary.conversations, 1);
  assert.equal(summary.messages, 4);
  assert.equal(summary.attachments, 2);
});

test("the backend boundary rejects malformed normalized items", () => {
  assert.equal(validateItem({ kind: "conversation", source: "chatgpt", source_id: "x", title: "t", created_at: null, updated_at: null, messages: [] }), "conversation has no readable messages");
  assert.equal(validateItem({ kind: "memory", source: "nowhere", source_id: "x", title: "t", created_at: null, updated_at: null, text: "a" }), "unknown source");
  assert.equal(validateItem({ kind: "memory", source: "claude", source_id: "x", title: "t", created_at: "yesterday", updated_at: null, text: "a" }), "invalid created_at");
});
