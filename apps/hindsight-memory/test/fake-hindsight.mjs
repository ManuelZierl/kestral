// In-memory stand-in for the subset of the Hindsight HTTP API this app uses.
// Each retained line becomes one "memory" so tests can assert provenance and
// isolation without a model. It is a contract fake, not a Hindsight emulator.

import { createServer } from "node:http";

export async function startFakeHindsight() {
  const banks = new Map();
  const operations = new Set();
  const requests = [];
  let nextId = 1;
  let down = false;
  let apiKey = null;

  const bank = (id) => {
    if (!banks.has(id)) banks.set(id, { profile: {}, config: {}, documents: new Map(), memories: new Map() });
    return banks.get(id);
  };

  function retainItem(target, item) {
    const docId = item.document_id ?? `doc-${nextId++}`;
    const previous = target.documents.get(docId);
    if (previous) for (const id of previous.memoryIds) target.memories.delete(id);
    const memoryIds = [];
    for (const line of String(item.content).split("\n")) {
      const text = line.trim();
      if (text === "" || text.startsWith("[")) continue;
      const id = `mem-${nextId++}`;
      target.memories.set(id, { id, text, fact_type: "world", document_id: docId, metadata: item.metadata ?? {}, tags: item.tags ?? [], state: "valid", date: item.timestamp === "unset" ? null : item.timestamp ?? null });
      memoryIds.push(id);
    }
    target.documents.set(docId, { id: docId, content: item.content, memoryIds });
  }

  function words(text) {
    return new Set(String(text).toLowerCase().match(/[a-z0-9]{3,}/g) ?? []);
  }

  function recall(target, query) {
    const wanted = words(query);
    return [...target.memories.values()]
      .filter((memory) => memory.state === "valid")
      .map((memory) => ({ memory, score: [...words(memory.text)].filter((word) => wanted.has(word)).length }))
      .filter((entry) => entry.score > 0)
      .sort((a, b) => b.score - a.score)
      .map(({ memory }) => ({ id: memory.id, text: memory.text, type: memory.fact_type, document_id: memory.document_id, metadata: memory.metadata, tags: memory.tags, occurred_start: memory.date, mentioned_at: memory.date }));
  }

  async function body(request) {
    const chunks = [];
    for await (const chunk of request) chunks.push(chunk);
    return chunks.length ? JSON.parse(Buffer.concat(chunks).toString("utf8")) : undefined;
  }

  function reply(response, status, payload) {
    response.writeHead(status, { "content-type": "application/json" });
    response.end(JSON.stringify(payload));
  }

  const server = createServer(async (request, response) => {
    const url = new URL(request.url, "http://fake");
    const payload = await body(request);
    requests.push({ method: request.method, path: url.pathname, body: payload, authorization: request.headers.authorization ?? null });
    if (down) return reply(response, 503, { detail: "database unavailable" });
    if (url.pathname === "/health") return reply(response, 200, { status: "healthy" });
    if (url.pathname === "/version") return reply(response, 200, { api_version: "1.3.2", features: { observations: true } });
    const match = url.pathname.match(/^\/v1\/default\/banks\/([^/]+)(\/.*)?$/);
    if (!match) return reply(response, 404, { detail: "not found" });
    if (apiKey !== null && request.headers.authorization !== `Bearer ${apiKey}`) return reply(response, 401, { detail: "Authentication failed: Invalid API key" });
    const bankId = decodeURIComponent(match[1]);
    const rest = match[2] ?? "";
    const key = `${request.method} ${rest.replace(/\/(mem-\d+)/, "/:memory").replace(/\/documents\/[^/]+/, "/documents/:doc")}`;
    switch (key) {
      case "PUT ":
        bank(bankId).profile = payload;
        return reply(response, 200, { bank_id: bankId, name: payload?.name ?? null });
      case "DELETE ":
        banks.delete(bankId);
        return reply(response, 200, { success: true });
      case "PATCH /config":
        Object.assign(bank(bankId).config, payload.updates);
        return reply(response, 200, { bank_id: bankId, config: bank(bankId).config, overrides: bank(bankId).config });
      case "POST /health/llm":
        return reply(response, 200, { ok: true, model: "fake" });
      case "POST /memories": {
        if (payload.operation_id && operations.has(`${bankId}:${payload.operation_id}`)) {
          return reply(response, 200, { success: true, bank_id: bankId, items_count: payload.items.length, async: true, operation_id: payload.operation_id });
        }
        if (payload.operation_id) operations.add(`${bankId}:${payload.operation_id}`);
        for (const item of payload.items) retainItem(bank(bankId), item);
        return reply(response, 200, { success: true, bank_id: bankId, items_count: payload.items.length, async: true, operation_id: payload.operation_id ?? null });
      }
      case "POST /memories/recall":
        return reply(response, 200, { results: banks.has(bankId) ? recall(bank(bankId), payload.query) : [] });
      case "POST /reflect": {
        const facts = banks.has(bankId) ? recall(bank(bankId), payload.query).slice(0, 3) : [];
        return reply(response, 200, { text: facts.length ? `Based on memory: ${facts.map((fact) => fact.text).join(" ")}` : "I do not know.", based_on: { memories: facts.map(({ metadata, ...fact }) => fact) } });
      }
      case "GET /memories/list": {
        const q = url.searchParams.get("q");
        const state = url.searchParams.get("state");
        const offset = Number(url.searchParams.get("offset") ?? 0);
        const limit = Number(url.searchParams.get("limit") ?? 100);
        const items = [...(banks.get(bankId)?.memories.values() ?? [])].filter((memory) => (!q || memory.text.toLowerCase().includes(q.toLowerCase())) && (!state || memory.state === state));
        return reply(response, 200, { items: items.slice(offset, offset + limit), total: items.length, limit, offset });
      }
      case "GET /memories/:memory": {
        const memory = banks.get(bankId)?.memories.get(rest.split("/").pop());
        return memory ? reply(response, 200, memory) : reply(response, 404, { detail: "memory not found" });
      }
      case "PATCH /memories/:memory": {
        const id = rest.split("/").pop();
        const memory = banks.get(bankId)?.memories.get(id);
        if (!memory) return reply(response, 404, { detail: "memory not found" });
        if (typeof payload.text === "string") memory.text = payload.text;
        if (typeof payload.state === "string") memory.state = payload.state;
        return reply(response, 200, memory);
      }
      case "DELETE /documents/:doc": {
        const docId = decodeURIComponent(rest.split("/").pop());
        const target = banks.get(bankId);
        const document = target?.documents.get(docId);
        if (!document) return reply(response, 404, { detail: "document not found" });
        for (const id of document.memoryIds) target.memories.delete(id);
        target.documents.delete(docId);
        return reply(response, 200, { success: true, message: "deleted", document_id: docId, memory_units_deleted: document.memoryIds.length });
      }
      case "POST /documents/:doc/reprocess":
        return reply(response, 200, { success: true, operation_id: `op-${nextId++}` });
      default:
        return reply(response, 404, { detail: `unhandled ${key}` });
    }
  });

  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  const { port } = server.address();
  return {
    url: `http://127.0.0.1:${port}`,
    banks,
    requests,
    retainCalls: () => requests.filter((entry) => entry.method === "POST" && entry.path.endsWith("/memories")),
    setDown(value) {
      down = value;
    },
    requireKey(value) {
      apiKey = value;
    },
    plantMemory(bankId, memory) {
      bank(bankId).memories.set(memory.id, { fact_type: "world", state: "valid", tags: [], date: null, ...memory });
    },
    close: () => new Promise((resolve) => { server.closeAllConnections?.(); server.close(resolve); }),
  };
}
