// @ts-nocheck: plain Node, run as a separate process.
// Stands in for a document app. Lines are its pages; "slow" makes it take long.
import { createInterface } from "node:readline";

const documents = new Map();
const tools = {
  "document.add"({ document_id, name, _kestral }) {
    const text = Buffer.from(_kestral.file.content_base64, "base64").toString();
    const known = documents.get(document_id) ?? { name, text: "", steps: 0 };
    documents.set(document_id, { ...known, text: known.text + text, steps: known.steps + 1 });
    const { text: complete, steps } = documents.get(document_id);
    if (complete.startsWith("%broken")) throw new Error("This document needs a password");
    if (complete.startsWith("slow")) return { status: "reading", done: steps, total: 100, unit: "pages" };
    const pages = complete.trim().split("\n");
    return {
      status: "ready", size: pages.length, unit: "pages",
      preview: pages.slice(0, 2).map((page, index) => ({ location: `page ${index + 1}`, text: page })),
      unread: [{ location: "page 2", reason: "1 image region(s) not read" }],
    };
  },
  "document.excerpts"({ document_ids, query }) {
    const words = query.toLowerCase().match(/\w{4,}/g) ?? [];
    return {
      complete: false,
      excerpts: document_ids.flatMap((id) => {
        const { name, text } = documents.get(id);
        return text.trim().split("\n").map((page, index) => ({ text: page, source: `${name}, page ${index + 1}` }))
          .filter((page) => words.some((word) => page.text.toLowerCase().includes(word)));
      }),
    };
  },
  "document.remove"({ document_id }) {
    return { removed: documents.delete(document_id) ? 1 : 0 };
  },
};

for await (const line of createInterface({ input: process.stdin })) {
  const { id, method, params } = JSON.parse(line);
  if (id === undefined) continue;
  let result = {};
  if (method === "initialize") {
    result = { protocolVersion: params.protocolVersion, capabilities: { tools: {} }, serverInfo: { name: "documents", version: "1" } };
  } else if (method === "tools/list") {
    result = { tools: Object.keys(tools).map((name) => ({ name, inputSchema: { type: "object", "x-kestral-memory-v1": true } })) };
  } else if (method === "tools/call") {
    try {
      const answer = tools[params.name](params.arguments);
      if (answer.status === "reading") await new Promise((resolve) => setTimeout(resolve, 300));
      result = { structuredContent: answer, content: [{ type: "text", text: JSON.stringify(answer) }] };
    } catch (error) {
      result = { isError: true, content: [{ type: "text", text: error.message }] };
    }
  }
  process.stdout.write(`${JSON.stringify({ jsonrpc: "2.0", id, result })}\n`);
}
