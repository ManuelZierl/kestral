// The dependency between Kestral and the apps in `apps/` goes one way. The
// product must not know a single app, neither by folder nor by ID. Tests may.

import { execFileSync } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";

const root = resolve(fileURLToPath(new URL("..", import.meta.url)));
const PRODUCT = [
  "Cargo.toml",
  "crates",
  "host",
  "packages",
  "scripts/create-app.mjs",
  "scripts/generate-third-party-notices.mjs",
  "scripts/package-linux-release.sh",
  "scripts/package-windows-release.ps1",
];
const TEST = /(?:^|\/)(?:tests?|test-fixtures)(?:\/|\.rs$)|\.(?:test|spec)\.(?:ts|mjs)$/;

const tracked = (...paths) =>
  execFileSync("git", ["ls-files", "-z", "--", ...paths], { cwd: root, encoding: "utf8" })
    .split("\0")
    .filter((path) => path && existsSync(resolve(root, path)));
const read = (path) => readFileSync(resolve(root, path), "utf8");

const names = [...new Set(tracked("apps").map((path) => path.split("/")).filter((parts) => parts.length > 2).map((parts) => parts[1]))];
if (names.length === 0) throw new Error("no apps found in apps/");
const ids = tracked(...names.map((name) => `apps/${name}/dist/app.json`)).map((path) => JSON.parse(read(path)).id);
const forbidden = [...names.map((name) => `apps/${name}/`), "reference-apps/", ...ids];

const violations = tracked(...PRODUCT)
  .filter((path) => !TEST.test(path))
  .flatMap((path) => {
    const source = read(path);
    return forbidden.filter((text) => source.includes(text)).map((text) => `- ${path} mentions ${text}`);
  });
if (violations.length > 0) {
  throw new Error(`Kestral must not depend on an app in apps/:\n${violations.join("\n")}`);
}
console.log(`Kestral's product code is independent of the ${names.length} apps in apps/.`);
