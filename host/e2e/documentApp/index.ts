import { createHash } from "node:crypto";
import { mkdir, readFile, writeFile } from "node:fs/promises";
import { join } from "node:path";

export const DOCUMENT_APP = "com.example.documents";

/** A package that reads plain text as Chat documents, over the public contract. */
export async function writeDocumentApp(directory: string) {
  const server = await readFile(join(import.meta.dirname, "server.mjs"));
  await mkdir(join(directory, "backend"), { recursive: true });
  await writeFile(join(directory, "backend/server.mjs"), server);
  const names = ["document.add", "document.excerpts", "document.remove"];
  const manifest = {
    format_version: 1, id: DOCUMENT_APP, version: "1.0.0", display_name: "Paper Reader", description: "Reads documents.",
    license: "MIT", min_host_version: "0.1.0-alpha.2",
    manifest: {
      capabilities: names.map((name) => ({
        name, description: name, effect: "local-write", input_schema: { type: "object", "x-kestral-memory-v1": true },
      })),
      artifact_types: [{ name: "receipt", description: "Receipt", json_schema: { type: "object" } }],
    },
    consumer_grant_requests: names.map((capability) => ({
      holder: "chat",
      request: {
        scope: { kind: "exact-capability", provider: DOCUMENT_APP, capability },
        data_scope: { kind: "resources", resource_ids: ["memory-ns:chat"] },
        duration: { kind: "non-expiring" }, condition: "silent", reason: "Read documents you attach",
      },
    })),
    backend: { kind: "mcp-stdio", authority_mode: "unsandboxed", command: "node", args: ["backend/server.mjs"] },
    data: { kind: "none" },
    integrity: { algorithm: "sha256", assets: { "backend/server.mjs": `sha256-${createHash("sha256").update(server).digest("hex")}` } },
  };
  await writeFile(join(directory, "app.json"), JSON.stringify(manifest));
  return directory;
}
