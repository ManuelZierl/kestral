import { createHash } from "node:crypto";
import { mkdir, readFile, readdir, rm, writeFile } from "node:fs/promises";
import { dirname, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const projectRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const INLINE_MARKER = /^[ \t]*\/\/ @inline backend\/adapters\.mjs[ \t]*$/m;

function sha256(bytes) {
  return `sha256-${createHash("sha256").update(bytes).digest("hex")}`;
}

// Canonical LF text with exactly one final newline keeps the package digest
// identical across editors and operating systems.
function canonical(text) {
  return text.replace(/\r\n/g, "\n").replace(/\n*$/, "\n");
}

// The dashboard runs the same export adapters as the backend. Classic inline
// scripts cannot import modules, so the build inlines the adapter source with
// its `export` keywords removed.
export function inlineAdapters(html, adapters) {
  if (!INLINE_MARKER.test(html)) throw new Error("dashboard is missing the adapters inline marker");
  const body = canonical(adapters).replace(/^export /gm, "");
  return html.replace(INLINE_MARKER, () => body.trimEnd());
}

export async function buildPackage(root = projectRoot) {
  const src = resolve(root, "src");
  const dist = resolve(root, "dist");
  const manifest = JSON.parse(await readFile(resolve(src, "app.json"), "utf8"));
  const { capabilityDeclarations } = await import(pathToFileURL(resolve(src, "backend/tools.mjs")).href);

  const files = new Map();
  for (const name of (await readdir(resolve(src, "backend"))).filter((entry) => entry.endsWith(".mjs")).sort()) {
    files.set(`backend/${name}`, canonical(await readFile(resolve(src, "backend", name), "utf8")));
  }
  const adapters = files.get("backend/adapters.mjs");
  for (const name of (await readdir(resolve(src, "ui"))).filter((entry) => entry.endsWith(".html")).sort()) {
    let html = canonical(await readFile(resolve(src, "ui", name), "utf8"));
    if (INLINE_MARKER.test(html)) html = canonical(inlineAdapters(html, adapters));
    files.set(`ui/${name}`, html);
  }

  manifest.manifest = { capabilities: capabilityDeclarations(), ...manifest.manifest };
  manifest.integrity = {
    algorithm: "sha256",
    assets: Object.fromEntries([...files.keys()].sort().map((path) => [path, sha256(Buffer.from(files.get(path), "utf8"))])),
  };

  await rm(dist, { recursive: true, force: true });
  for (const [path, text] of files) {
    await mkdir(dirname(resolve(dist, path)), { recursive: true });
    await writeFile(resolve(dist, path), text, "utf8");
  }
  await writeFile(resolve(dist, "app.json"), `${JSON.stringify(manifest, null, 2)}\n`, "utf8");
  return manifest;
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  await buildPackage();
}
