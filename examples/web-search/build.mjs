import { createHash } from "node:crypto";
import { readFile, writeFile } from "node:fs/promises";
import { tool } from "./dist/backend/server.mjs";

const id = "com.ma-zierl.web-search";
const intent = { provider: id, capability: tool.name };
const request = {
  scope: { kind: "exact-capability", ...intent }, data_scope: { kind: "none" },
  condition: "requires-approval", duration: { kind: "non-expiring" },
  reason: "Send each approved public search query to Wikipedia or Stack Overflow. Results are saved as artifacts and shared with the requesting app.",
};
const file = "backend/server.mjs";
const bytes = await readFile(new URL(`dist/${file}`, import.meta.url));
const digest = createHash("sha256").update(bytes).digest("hex");
const app = {
  format_version: 1, id, version: "0.1.0", display_name: "Web Search",
  description: "Search public articles and technical questions and retrieve short excerpts.",
  license: "MIT", min_host_version: "0.1.0-alpha.1",
  manifest: {
    capabilities: [{ name: tool.name, description: tool.description, input_schema: tool.inputSchema, effect: "external-write" }],
    grant_requests: [request],
    surfaces: [{ name: "search", kind: "form", title: "Search", description: "Send a public query to the selected service.", intents: [intent] }],
    artifact_types: [{ name: "web-sources", description: "Public search excerpts", json_schema: {
      type: "object", required: ["backend", "sources"], properties: {
        backend: { type: "string" }, sources: { type: "array", maxItems: 5, items: { type: "object" } },
      },
    } }],
  },
  consumer_grant_requests: [{ holder: "chat", request }],
  backend: { kind: "mcp-stdio", authority_mode: "unsandboxed", command: "node", args: [file] },
  data: { kind: "none" },
  integrity: { algorithm: "sha256", assets: { [file]: `sha256-${digest}` } },
};
await writeFile(new URL("dist/app.json", import.meta.url), JSON.stringify(app, null, 2) + "\n");
