// Checks apps from `apps/` the way an outside developer would: each one is
// copied to an empty directory and has to build and test there on its own.
//
//   node scripts/check-app.mjs            every app
//   node scripts/check-app.mjs pi         one or more named apps

import { execFileSync } from "node:child_process";
import { cpSync, existsSync, mkdtempSync, readFileSync, readdirSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const root = resolve(fileURLToPath(new URL("..", import.meta.url)));
const schema = join(root, "schemas/app.schema.json");
const windows = process.platform === "win32";

const available = readdirSync(join(root, "apps"), { withFileTypes: true })
  .filter((entry) => entry.isDirectory())
  .map((entry) => entry.name);
const names = process.argv.slice(2).length > 0 ? process.argv.slice(2) : available;
for (const name of names) {
  if (!available.includes(name)) throw new Error(`apps/${name} does not exist; choose from ${available.join(", ")}`);
}

function sourceFiles(app) {
  return execFileSync("git", ["ls-files", "-z", "--cached", "--others", "--exclude-standard"], { cwd: app, encoding: "utf8" })
    .split("\0")
    .filter((file) => file && existsSync(join(app, file)));
}

function check(name) {
  const app = join(root, "apps", name);
  const files = sourceFiles(app);
  for (const required of ["LICENSE", "README.md", "package.json"]) {
    if (!files.includes(required)) throw new Error(`${required} is missing`);
  }

  const copy = mkdtempSync(join(tmpdir(), `kestral-app-${name}-`));
  try {
    for (const file of files) cpSync(join(app, file), join(copy, file));
    const npm = (...args) => execFileSync("npm", args, { cwd: copy, stdio: "inherit", shell: windows });
    const { scripts, version } = JSON.parse(readFileSync(join(copy, "package.json"), "utf8"));

    if (files.includes("package-lock.json")) {
      npm("ci", "--no-fund");
      npm("audit", "--audit-level=high");
    }
    npm("run", "check", "--if-present");
    npm("test");
    if (scripts["test:package-schema"]) npm("run", "test:package-schema", "--", schema);
    npm("run", "test:reproducible", "--if-present");
    if (scripts.build && files.includes("dist/app.json")) npm("run", "build");

    // Building and testing must reproduce the committed package exactly.
    const changed = files.filter((file) => {
      const built = join(copy, file);
      return !existsSync(built) || !readFileSync(built).equals(readFileSync(join(app, file)));
    });
    if (changed.length > 0) throw new Error(`the build changed committed files: ${changed.join(", ")}`);
    if (files.includes("dist/app.json")) {
      const packaged = JSON.parse(readFileSync(join(copy, "dist/app.json"), "utf8")).version;
      if (packaged !== version) throw new Error(`package.json says ${version}, dist/app.json says ${packaged}`);
    }
  } finally {
    // Windows keeps a program that has just ended locked for a moment.
    rmSync(copy, { recursive: true, force: true, maxRetries: 40, retryDelay: 250 });
  }
}

const failures = [];
for (const name of names) {
  console.log(`\n=== apps/${name}`);
  try {
    check(name);
  } catch (error) {
    failures.push(`apps/${name}: ${error.message}`);
  }
}
if (failures.length > 0) {
  console.error(`\n${failures.join("\n")}`);
  process.exitCode = 1;
} else {
  console.log(`\n${names.length} app(s) build and pass their tests outside this repository.`);
}
