import { createHash } from "node:crypto";
import { readFile, writeFile } from "node:fs/promises";
import { tools } from "./dist/backend/server.mjs";

const assets = {};
for (const path of ["backend/server.mjs", "backend/migrate.mjs"]) {
  const bytes = await readFile(new URL(`dist/${path}`, import.meta.url));
  assets[path] = `sha256-${createHash("sha256").update(bytes).digest("hex")}`;
}
const app = {
  format_version: 1, id: "com.ma-zierl.scoped-memory", version: "0.1.1", display_name: "Scoped Memory",
  description: "Local full-text recall of approved artifact copies by namespace. Next step: open Artifacts and choose Add to memory.",
  license: "MIT", min_host_version: "0.1.0-alpha.1",
  manifest: {
    capabilities: tools.map(({ name, description, inputSchema }) => ({
      name, description, input_schema: inputSchema,
      effect: name === "memory.delete" ? "destructive" : name === "memory.put" ? "local-write" : "read-only",
    })),
    surfaces: [], grant_requests: [],
  },
  backend: { kind: "mcp-stdio", authority_mode: "unsandboxed", command: "node", args: ["backend/server.mjs"] },
  data: { kind: "versioned", format_version: 1, migration: {
    protocol_version: 1, command: "node", entry: "backend/migrate.mjs", args: ["backend/migrate.mjs"], transitions: [],
  } },
  integrity: { algorithm: "sha256", assets },
};
await writeFile(new URL("dist/app.json", import.meta.url), JSON.stringify(app, null, 2) + "\n");
