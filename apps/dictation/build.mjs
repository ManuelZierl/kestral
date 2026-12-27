import { createHash } from "node:crypto";
import { readFile, writeFile } from "node:fs/promises";
import { pathToFileURL } from "node:url";
import { DEFAULT_ENDPOINT, speechEndpoint, tool } from "./dist/backend/server.mjs";

const file = "backend/server.mjs";
const id = "com.ma-zierl.dictation";

// `node build.mjs --endpoint http://127.0.0.1:9000/inference` writes a package
// whose backend posts to that loopback URL; without it the default is used.
export function packageManifest(digest, args = []) {
  // Always a launch argument, so the package review shows where audio goes.
  const endpoint = speechEndpoint(args);
  return {
    format_version: 1, id, version: "0.1.1", display_name: "Local Dictation",
    description: tool.description, license: "MIT", min_host_version: "0.1.0-alpha.1",
    manifest: {
      capabilities: [{ name: tool.name, description: tool.description, input_schema: tool.inputSchema, effect: "external-write" }],
      surfaces: [], grant_requests: [],
    },
    consumer_grant_requests: [{ holder: "chat", request: {
      scope: { kind: "exact-capability", provider: id, capability: tool.name },
      data_scope: { kind: "none" }, condition: "requires-approval", duration: { kind: "non-expiring" },
      reason: `Allow Chat to send each approved microphone recording to the speech server at ${endpoint} on this host.`,
    } }],
    backend: {
      kind: "mcp-stdio", authority_mode: "unsandboxed", command: "node",
      args: [file, "--endpoint", endpoint],
    },
    data: { kind: "none" },
    integrity: { algorithm: "sha256", assets: { [file]: `sha256-${digest}` } },
  };
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const bytes = await readFile(new URL(`dist/${file}`, import.meta.url));
  const digest = createHash("sha256").update(bytes).digest("hex");
  const app = packageManifest(digest, process.argv.slice(2));
  await writeFile(new URL("dist/app.json", import.meta.url), JSON.stringify(app, null, 2) + "\n");
}
