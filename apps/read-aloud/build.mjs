import { createHash } from "node:crypto";
import { readFile, writeFile } from "node:fs/promises";
import { pathToFileURL } from "node:url";
import { API_KEY, defaults, settingsSchema, tool } from "./dist/backend/server.mjs";

const id = "com.ma-zierl.read-aloud";
const file = "backend/server.mjs";

export function packageManifest(digest) {
  return {
    format_version: 1, id, version: "0.1.0", display_name: "Read Aloud",
    description: "Reads Chat messages aloud through a speech server you run, or one you choose.",
    license: "MIT", min_host_version: "0.1.0-alpha.2",
    manifest: {
      capabilities: [{ name: tool.name, description: tool.description, input_schema: tool.inputSchema, effect: "external-write" }],
      connectors: [{
        name: "speech-server", secret_names: [API_KEY],
        description: "API key for the speech server, if it needs one. It is sent only to the server address in the settings.",
      }],
      config_declarations: [{
        name: "speech", title: "Speech server",
        description: "Where the text of a message goes when you have it read aloud.",
        json_schema: settingsSchema, default: defaults,
      }],
    },
    consumer_grant_requests: [{ holder: "chat", request: {
      scope: { kind: "exact-capability", provider: id, capability: tool.name },
      data_scope: { kind: "none" }, condition: "silent", duration: { kind: "non-expiring" },
      reason: "Send a message to the speech server in the Read Aloud settings each time you press Read aloud.",
    } }],
    backend: { kind: "mcp-stdio", authority_mode: "unsandboxed", command: "node", args: [file] },
    data: { kind: "none" },
    integrity: { algorithm: "sha256", assets: { [file]: `sha256-${digest}` } },
  };
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const bytes = await readFile(new URL(`dist/${file}`, import.meta.url));
  const digest = createHash("sha256").update(bytes).digest("hex");
  await writeFile(new URL("dist/app.json", import.meta.url), JSON.stringify(packageManifest(digest), null, 2) + "\n");
}
