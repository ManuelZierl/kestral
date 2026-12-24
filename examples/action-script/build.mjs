// Builds the installable package: node build.mjs [destination]
// Needs Rust with the wasm32-unknown-unknown target, and Node.js 22 or newer.
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdir, readFile, rm, writeFile } from "node:fs/promises";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const root = dirname(fileURLToPath(import.meta.url));
const TARGET = "wasm32-unknown-unknown";
const MAX_MEMORY = 128 * 1024 * 1024;

const sha256 = (bytes) => `sha256-${createHash("sha256").update(bytes).digest("hex")}`;
const text = async (path) => (await readFile(join(root, path), "utf8")).replaceAll("\r\n", "\n");

function buildEngine() {
  const cargo = ["rustc", "--locked", "--release", "--lib", "--crate-type", "cdylib", "--target", TARGET];
  const options = ["--message-format", "json-render-diagnostics"];
  const linker = ["--", "-C", `link-arg=--max-memory=${MAX_MEMORY}`];
  const output = execFileSync("cargo", [...cargo, ...options, ...linker], {
    cwd: root,
    encoding: "utf8",
    maxBuffer: 64 * 1024 * 1024,
    stdio: ["ignore", "pipe", "inherit"],
  });
  const files = output.split("\n").filter(Boolean).flatMap((line) => JSON.parse(line).filenames ?? []);
  return files.findLast((file) => file.endsWith("kestral_action_script.wasm"));
}

export async function build(destination = join(root, "dist")) {
  const engine = await readFile(buildEngine());
  const imports = WebAssembly.Module.imports(new WebAssembly.Module(engine));
  if (imports.length) throw new Error(`The engine must import nothing: ${JSON.stringify(imports)}`);
  const runs = (await text("app/ui/runs.mjs")).replaceAll(/^export /gm, "");
  const files = {
    "backend/engine.wasm": engine,
    "backend/worker.mjs": Buffer.from(await text("app/worker.mjs")),
    "ui/index.html": Buffer.from((await text("app/ui/index.html")).replace("/* runs.mjs */", () => runs)),
  };
  const manifest = JSON.parse(await text("app/app.json"));
  manifest.integrity = {
    algorithm: "sha256",
    assets: Object.fromEntries(Object.entries(files).map(([path, bytes]) => [path, sha256(bytes)])),
  };
  await rm(destination, { recursive: true, force: true });
  for (const [path, bytes] of Object.entries(files)) {
    await mkdir(dirname(join(destination, path)), { recursive: true });
    await writeFile(join(destination, path), bytes);
  }
  await writeFile(join(destination, "app.json"), `${JSON.stringify(manifest, null, 2)}\n`);
  return destination;
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  console.log(await build(process.argv[2] && resolve(process.argv[2])));
}
