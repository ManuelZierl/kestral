import { createHash } from "node:crypto";
import { readFile, writeFile } from "node:fs/promises";
import { tool } from "./dist/backend/server.mjs";

const file = "backend/server.mjs";
const bytes = await readFile(new URL(`dist/${file}`, import.meta.url));
const digest = createHash("sha256").update(bytes).digest("hex");
const id = "com.ma-zierl.dictation";
const app = {
  format_version: 1, id, version: "0.1.0", display_name: "Local Dictation",
  description: tool.description, license: "MIT", min_host_version: "0.1.0-alpha.1",
  manifest: {
    capabilities: [{ name: tool.name, description: tool.description, input_schema: tool.inputSchema, effect: "external-write" }],
    surfaces: [], grant_requests: [],
  },
  consumer_grant_requests: [{ holder: "chat", request: {
    scope: { kind: "exact-capability", provider: id, capability: tool.name },
    data_scope: { kind: "none" }, condition: "requires-approval", duration: { kind: "non-expiring" },
    reason: "Allow Chat to send each approved microphone recording to the local speech server on this host.",
  } }],
  backend: { kind: "mcp-stdio", authority_mode: "unsandboxed", command: "node", args: [file] },
  data: { kind: "none" },
  integrity: { algorithm: "sha256", assets: { [file]: `sha256-${digest}` } },
};
await writeFile(new URL("dist/app.json", import.meta.url), JSON.stringify(app, null, 2) + "\n");
