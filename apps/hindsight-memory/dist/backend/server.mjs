// Hindsight Memory backend: a dependency-free MCP stdio server. Kestral runs
// it with APP_HOST_DATA_DIR pointing at this app's data directory.

import { createInterface } from "node:readline";
import { pathToFileURL } from "node:url";

import { createHindsightClient } from "./hindsight.mjs";
import { createService, UserError } from "./service.mjs";
import { openStore, StateError } from "./store.mjs";
import { mcpTools } from "./tools.mjs";

const SERVER_INFO = { name: "hindsight-memory", version: "0.4.0" };
const PROTOCOL_VERSION = "2025-06-18";
// Kestral sends this app's own stored secrets with every call under this key.
export const SECRETS_META_KEY = "kestral/app-secrets";
export const API_KEY_SECRET = "hindsight_api_key";

function storedApiKey(meta) {
  const value = meta?.[SECRETS_META_KEY]?.[API_KEY_SECRET];
  return typeof value === "string" && value.trim() !== "" ? value.trim() : null;
}

export function createServer({ dataDir, connect = createHindsightClient, now } = {}) {
  let store = null;
  let openError = null;
  try {
    store = openStore(dataDir);
  } catch (error) {
    // Keep answering so the person sees why every call fails, instead of a
    // backend that silently refuses to start.
    openError = error instanceof StateError ? error : new StateError(error.message);
  }
  const tools = mcpTools();
  const toolNames = new Set(tools.map((tool) => tool.name));

  async function callTool({ name, arguments: args, _meta } = {}) {
    if (!toolNames.has(name)) return { error: { code: -32602, message: `unknown tool '${name}'` } };
    if (openError) return { result: errorResult(`Hindsight Memory cannot read its saved state: ${openError.message}`) };
    try {
      // The key belongs to this call, so nothing outlives a change or removal.
      const service = createService({ store, connect, now, apiKey: storedApiKey(_meta) });
      const data = await service.handlers[name](args ?? {});
      return { result: { content: [{ type: "text", text: JSON.stringify(data) }], structuredContent: data } };
    } catch (error) {
      if (error instanceof UserError || error instanceof StateError || error?.name === "HindsightError") {
        return { result: errorResult(error.message) };
      }
      return { result: errorResult(`Hindsight Memory failed unexpectedly: ${error?.message ?? String(error)}`) };
    }
  }

  async function handle(request) {
    const { id, method, params } = request ?? {};
    if (id === undefined || id === null) return null;
    switch (method) {
      case "initialize":
        return { id, result: { protocolVersion: params?.protocolVersion ?? PROTOCOL_VERSION, capabilities: { tools: {} }, serverInfo: SERVER_INFO } };
      case "ping":
        return { id, result: {} };
      case "tools/list":
        return { id, result: { tools } };
      case "tools/call":
        return { id, ...(await callTool(params)) };
      default:
        return { id, error: { code: -32601, message: `method '${method}' not found` } };
    }
  }

  return { handle };
}

function errorResult(message) {
  return { content: [{ type: "text", text: message }], isError: true };
}

function main() {
  const server = createServer({ dataDir: process.env.APP_HOST_DATA_DIR });
  const send = (message) => process.stdout.write(`${JSON.stringify({ jsonrpc: "2.0", ...message })}\n`);
  // Calls are handled one at a time so state updates never interleave.
  let queue = Promise.resolve();
  const lines = createInterface({ input: process.stdin });
  lines.on("line", (line) => {
    if (line.trim() === "") return;
    let request;
    try {
      request = JSON.parse(line);
    } catch {
      return;
    }
    queue = queue.then(async () => {
      const reply = await server.handle(request);
      if (reply) send(reply);
    });
  });
  lines.on("close", () => queue.then(() => process.exit(0)));
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  main();
}
