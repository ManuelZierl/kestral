import { createHash } from "node:crypto";
import { cp, mkdir, readFile, rm, writeFile } from "node:fs/promises";
import { fileURLToPath, pathToFileURL } from "node:url";
import { build } from "esbuild";

const id = "com.ma-zierl.notifications";
const path = file => fileURLToPath(new URL(file, import.meta.url));
const files = ["backend/THIRD-PARTY-NOTICES.txt", "backend/migrate.mjs", "backend/server.mjs"];

await rm(path("dist"), { recursive: true, force: true });
await mkdir(path("dist/backend"), { recursive: true });
await build({
  entryPoints: [path("src/server.mjs")], outfile: path("dist/backend/server.mjs"),
  bundle: true, platform: "node", format: "esm", legalComments: "none", logLevel: "error",
  // http_ece is CommonJS and loads "crypto" itself.
  banner: { js: 'import { createRequire } from "node:module";\nconst require = createRequire(import.meta.url);' },
});
await cp(path("src/migrate.mjs"), path("dist/backend/migrate.mjs"));
const library = JSON.parse(await readFile(path("node_modules/http_ece/package.json"), "utf8"));
await writeFile(path("dist/backend/THIRD-PARTY-NOTICES.txt"),
  `==== http_ece ${library.version} (${library.license}) ====\n\n${(await readFile(path("licenses/http_ece.txt"), "utf8")).trim()}\n`);

const { defaults, settingsSchema, tools, TOKEN } = await import(pathToFileURL(path("dist/backend/server.mjs")));
const assets = Object.fromEntries(await Promise.all(files.map(async file =>
  [file, `sha256-${createHash("sha256").update(await readFile(path(`dist/${file}`))).digest("hex")}`])));
await writeFile(path("dist/app.json"), `${JSON.stringify({
  format_version: 1, id, version: "0.1.0", display_name: "Push Notifications",
  description: "Tells you how routines went: in the browsers you choose, in the ntfy app, or through a webhook.",
  license: "MIT", min_host_version: "0.1.0-alpha.2",
  manifest: {
    capabilities: tools.map(({ name, description, inputSchema, effect }) => ({ name, description, input_schema: inputSchema, effect })),
    connectors: [{
      name: "notification-address", secret_names: [TOKEN],
      description: "Access token for the ntfy or webhook address, if it needs one. It is sent only to that address.",
    }],
    config_declarations: [{
      name: "notifications", title: "ntfy or webhook",
      description: "Where notifications go besides the browsers you registered under Routines.",
      json_schema: settingsSchema, default: defaults,
    }],
  },
  consumer_grant_requests: tools.map(({ name, description }) => ({ holder: "routines.notices", request: {
    scope: { kind: "exact-capability", provider: id, capability: name },
    data_scope: { kind: "none" }, condition: "silent", duration: { kind: "non-expiring" }, reason: description,
  } })),
  backend: { kind: "mcp-stdio", authority_mode: "unsandboxed", command: "node", args: ["backend/server.mjs"] },
  data: { kind: "versioned", format_version: 1, migration: {
    protocol_version: 1, command: "node", entry: "backend/migrate.mjs", args: ["backend/migrate.mjs"], transitions: [],
  } },
  integrity: { algorithm: "sha256", assets },
}, null, 2)}\n`);
