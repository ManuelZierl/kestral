import { createHash } from "node:crypto";
import { readFile, writeFile } from "node:fs/promises";
import { pathToFileURL } from "node:url";
import { API_KEY, defaults, settingsSchema, tools } from "./dist/backend/server.mjs";

const id = "com.ma-zierl.images";
const files = ["backend/migrate.mjs", "backend/server.mjs"];
const why = {
  "images.generate": "Send a description to the image server in the Images settings, and keep the picture as an artifact.",
  "images.edit": "Send the named pictures of this chat and a description to the image server in the Images settings, and keep the result as an artifact.",
};

export async function packageManifest() {
  const assets = Object.fromEntries(await Promise.all(files.map(async file =>
    [file, `sha256-${createHash("sha256").update(await readFile(new URL(`dist/${file}`, import.meta.url))).digest("hex")}`])));
  return {
    format_version: 1, id, version: "0.1.0", display_name: "Images",
    description: "Creates and edits pictures with an image server you run, or one you choose.",
    license: "MIT", min_host_version: "0.1.0-alpha.2",
    manifest: {
      capabilities: tools.map(({ name, description, inputSchema }) => ({ name, description, input_schema: inputSchema, effect: "external-write" })),
      artifact_types: [{ name: "image", description: "A picture, with its description and where it was made", json_schema: { type: "object" } }],
      grant_requests: [{
        scope: { kind: "exact-capability", provider: id, capability: "images.generate" },
        data_scope: { kind: "none" }, condition: "requires-approval", duration: { kind: "non-expiring" },
        reason: "Create a picture from the form of this app, through the image server in the Images settings.",
      }],
      surfaces: [{
        name: "create", kind: "form", title: "Create an image",
        description: "Describe a picture. To change one, attach it in Chat and say what should be different.",
        intents: [{ provider: id, capability: "images.generate" }],
      }],
      connectors: [{
        name: "image-server", secret_names: [API_KEY],
        description: "API key for the image server, if it needs one. It is sent only to the server address in the settings.",
      }],
      config_declarations: [{
        name: "images", title: "Image server",
        description: "Where descriptions and pictures go, and what it may cost.",
        json_schema: settingsSchema, default: defaults,
      }],
    },
    // Each image can cost money, so each one is confirmed until the owner decides otherwise.
    consumer_grant_requests: tools.map(({ name }) => ({ holder: "chat", request: {
      scope: { kind: "exact-capability", provider: id, capability: name },
      data_scope: { kind: "none" }, condition: "requires-approval", duration: { kind: "non-expiring" }, reason: why[name],
    } })),
    backend: { kind: "mcp-stdio", authority_mode: "unsandboxed", command: "node", args: ["backend/server.mjs"] },
    data: { kind: "versioned", format_version: 1, migration: {
      protocol_version: 1, command: "node", entry: "backend/migrate.mjs", args: ["backend/migrate.mjs"], transitions: [],
    } },
    integrity: { algorithm: "sha256", assets },
  };
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  await writeFile(new URL("dist/app.json", import.meta.url), `${JSON.stringify(await packageManifest(), null, 2)}\n`);
}
