import { createHash } from "node:crypto";
import { cp, mkdir, readdir, readFile, rm, writeFile } from "node:fs/promises";
import { fileURLToPath, pathToFileURL } from "node:url";
import { build } from "esbuild";

const id = "com.ma-zierl.analysis";
const path = file => fileURLToPath(new URL(file, import.meta.url));
const backend = path("dist/backend/");

await rm(backend, { recursive: true, force: true });
await mkdir(`${backend}fonts`, { recursive: true });
const shared = { bundle: true, minify: true, legalComments: "none", logLevel: "error", metafile: true };
const results = [
  await build({ ...shared, minify: false, entryPoints: [path("src/server.mjs")], outdir: backend, outExtension: { ".js": ".mjs" }, platform: "node", format: "esm" }),
  await build({ ...shared, entryPoints: [path("src/engine.mjs")], outdir: backend, outExtension: { ".js": ".mjs" }, platform: "node", format: "esm" }),
  await build({
    ...shared, entryPoints: ["runtime", "chart", "sheet", "pdf"].map(name => path(`src/guest/${name}.js`)), outdir: `${backend}guest`,
    platform: "browser", format: "iife", target: "es2023", define: { "process.env.NODE_ENV": '"production"' },
  }),
];
await cp(path("node_modules/@jitl/quickjs-wasmfile-release-sync/dist/emscripten-module.wasm"), `${backend}quickjs.wasm`);
await cp(path("node_modules/pdfmake/build/fonts/Roboto"), `${backend}fonts`, { recursive: true });

// Every package whose code ended up in the files above, with its license.
// pdfmake comes as a finished bundle; its map names the packages in it.
const bundled = JSON.parse(await readFile(path("node_modules/pdfmake/build/pdfmake.js.map"), "utf8")).sources;
const packages = new Set([...results.flatMap(({ metafile }) => Object.keys(metafile.inputs)), ...bundled]
  .map(file => /^(?:.*node_modules\/)((?:@[^/]+\/)?[^/]+)\//.exec(file)?.[1]).filter(Boolean));
const notices = [];
const own = (await readdir(path("licenses"))).sort();
for (const name of [...packages].sort()) {
  if (own.includes(`${name}.txt`)) continue;
  const folder = path(`node_modules/${name}/`);
  const { version, license } = JSON.parse(await readFile(`${folder}package.json`, "utf8"));
  const file = (await readdir(folder)).find(entry => /^(licen[cs]e|copying)/i.test(entry));
  if (!file && !/^(MIT|ISC)$/.test(license)) throw new Error(`${name} has no license text`);
  notices.push(`==== ${name} ${version} (${license}) ====\n\n${file ? (await readFile(folder + file, "utf8")).replaceAll("\r\n", "\n").trim() : `License: ${license}`}\n`);
}
for (const file of own) {
  notices.push(`==== ${file.replace(/\.txt$/, "")} ====\n\n${(await readFile(path(`licenses/${file}`), "utf8")).replaceAll("\r\n", "\n").trim()}\n`);
}
await writeFile(`${backend}THIRD-PARTY-NOTICES.txt`, notices.join("\n"));

const { defaults, limits, tools: [tool] } = await import(pathToFileURL(`${backend}server.mjs`));
const files = (await readdir(backend, { recursive: true, withFileTypes: true })).filter(entry => entry.isFile())
  .map(entry => `${entry.parentPath}/${entry.name}`.replaceAll("\\", "/").split("/dist/").at(-1).replaceAll("//", "/")).sort();
const assets = Object.fromEntries(await Promise.all(files.map(async file =>
  [file, `sha256-${createHash("sha256").update(await readFile(path(`dist/${file}`))).digest("hex")}`])));
const setting = (key, title, description) => [key, { type: "integer", title, description, minimum: limits[key][0], maximum: limits[key][1] }];
await writeFile(path("dist/app.json"), `${JSON.stringify({
  format_version: 1, id, version: "0.1.0", display_name: "Analysis",
  description: "Calculates and creates charts, spreadsheets, PDFs and other files for Chat, in an isolated workspace without network.",
  license: "MIT", min_host_version: "0.1.0-alpha.2",
  manifest: {
    capabilities: [{ name: tool.name, description: tool.description, input_schema: tool.inputSchema, effect: "local-write" }],
    artifact_types: [{ name: "analysis-files", description: "Files created by a program, with the program and its inputs", json_schema: { type: "object" } }],
    config_declarations: [{
      name: "limits", title: "Limits of a run", description: "A program that reaches a limit is stopped and leaves no files.",
      json_schema: {
        type: "object", additionalProperties: false, required: Object.keys(defaults),
        properties: Object.fromEntries([
          setting("max_seconds", "Time limit in seconds", "Longest time one program may run"),
          setting("max_memory_mib", "Memory limit in MiB", "Most memory one program may use"),
        ]),
      },
      default: defaults,
    }],
  },
  consumer_grant_requests: [{ holder: "chat", request: {
    scope: { kind: "exact-capability", provider: id, capability: tool.name },
    data_scope: { kind: "none" }, condition: "notify", duration: { kind: "non-expiring" },
    reason: "Run programs that the model writes, with the attached files it names, and keep the files they create as artifacts. The programs have no network and no access to other files.",
  } }],
  backend: { kind: "mcp-stdio", authority_mode: "sandboxed", command: "node", args: ["backend/server.mjs"] },
  data: { kind: "none" },
  integrity: { algorithm: "sha256", assets },
}, null, 2)}\n`);
