import { createHash } from "node:crypto";
import { readdir, readFile, writeFile } from "node:fs/promises";
import { fileURLToPath } from "node:url";
import { build } from "esbuild";
import { BRAVE_KEY, defaults, settingsSchema, tools } from "./dist/backend/server.mjs";

const id = "com.ma-zierl.web-search";
const purposes = {
  "web.research": "Send the approved searches to the search service selected in Web Search settings, then read the approved addresses and a few of the pages those searches return, without asking for each page.",
  "web.search": "Send each approved public search query to the search service selected in Web Search settings.",
  "web.fetch": "Download each approved page that an earlier search returned.",
};
const intent = name => ({ provider: id, capability: name });
const request = name => ({
  scope: { kind: "exact-capability", ...intent(name) }, data_scope: { kind: "none" },
  condition: "requires-approval", duration: { kind: "non-expiring" },
  reason: `${purposes[name]} Results are saved as artifacts and shared with the requesting app.`,
});
const names = tools.map(tool => tool.name);
const path = file => new URL(file, import.meta.url);
const file = "backend/server.mjs";
const reader = "backend/pdf.mjs";
await build({
  entryPoints: [fileURLToPath(path("src/pdf.mjs"))], outfile: fileURLToPath(path(`dist/${reader}`)),
  bundle: true, minify: true, platform: "node", format: "esm", logLevel: "error",
});
// The reader contains unpdf and the PDF.js it is built from.
const licensed = "backend/THIRD-PARTY-NOTICES.txt";
const licenses = "node_modules/unpdf/dist/licenses/";
const notices = [["unpdf", "node_modules/unpdf/LICENSE"],
  ...(await readdir(path(licenses))).sort().map(name => [name.replace("LICENSE_", ""), licenses + name])];
await writeFile(path(`dist/${licensed}`), (await Promise.all(notices.map(async ([name, from]) =>
  `==== ${name} ====\n\n${(await readFile(path(from), "utf8")).replaceAll("\r\n", "\n").trim()}\n`))).join("\n"));
const assets = Object.fromEntries(await Promise.all([file, reader, licensed].map(async name =>
  [name, `sha256-${createHash("sha256").update(await readFile(path(`dist/${name}`))).digest("hex")}`])));
const app = {
  format_version: 1, id, version: "0.4.0", display_name: "Web Search",
  description: "Search the web through a service you choose, read pages and PDFs, and answer with their sources.",
  license: "MIT", min_host_version: "0.1.0-alpha.1",
  manifest: {
    capabilities: tools.map(tool => ({ name: tool.name, description: tool.description, input_schema: tool.inputSchema, effect: "external-write" })),
    grant_requests: names.map(request),
    surfaces: [
      { name: "research", kind: "form", title: "Research", description: "Answer a question from several searches and pages, or read an address.", intents: [intent("web.research")] },
      { name: "search", kind: "form", title: "Search", description: "Send a public query to the search service selected in settings.", intents: [intent("web.search")] },
      { name: "read", kind: "form", title: "Read a result", description: "Download the text of a page that an earlier search returned.", intents: [intent("web.fetch")] },
    ],
    connectors: [{
      name: "brave-search", secret_names: [BRAVE_KEY],
      description: "API key for the brave search service. It is sent only to https://api.search.brave.com. Brave's standard terms do not allow storing results, and Kestral keeps them as artifacts, so check that your plan includes storage rights.",
    }],
    config_declarations: [{
      name: "search", title: "Search service and limits",
      description: "The service that receives search queries, and the limits for every search and page read. Chat and the model cannot change these settings.",
      json_schema: settingsSchema, default: defaults,
    }],
    artifact_types: [{ name: "web-sources", description: "Public search excerpts and page text", json_schema: {
      type: "object", required: ["backend", "sources"], properties: {
        backend: { type: "string" }, sources: { type: "array", maxItems: 16, items: { type: "object" } },
      },
    } }],
  },
  consumer_grant_requests: names.map(name => ({ holder: "chat", request: request(name) })),
  backend: { kind: "mcp-stdio", authority_mode: "unsandboxed", command: "node", args: [file] },
  data: { kind: "none" },
  integrity: { algorithm: "sha256", assets },
};
await writeFile(new URL("dist/app.json", import.meta.url), JSON.stringify(app, null, 2) + "\n");
