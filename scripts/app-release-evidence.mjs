// Writes the lifecycle evidence for one app in `apps/`. It binds what a person
// observed in a real Kestral run to the exact commit and package bytes. The
// result is checked against `validateExternalEvidence` before it is written.

import { createHash } from "node:crypto";
import { execFileSync } from "node:child_process";
import { lstat, readFile, writeFile } from "node:fs/promises";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import { validateExternalEvidence } from "./check-promoted-app-contracts.mjs";

const ROOT = resolve(fileURLToPath(new URL("..", import.meta.url)));
const PACKAGE_PATH = /^(?:ui|backend)(?:\/[^\\/:*?"<>|]+)+$/;

/** Kestral's canonical digest over `app.json` and every declared asset. */
export async function packageDigest(directory) {
  const { integrity } = JSON.parse(await readFile(join(directory, "app.json"), "utf8"));
  if (integrity?.algorithm !== "sha256") throw new Error("package integrity algorithm must be sha256");
  const paths = ["app.json", ...Object.keys(integrity.assets)]
    .sort((left, right) => Buffer.compare(Buffer.from(left), Buffer.from(right)));
  const length = (value) => {
    const bytes = Buffer.alloc(8);
    bytes.writeBigUInt64LE(BigInt(value));
    return bytes;
  };
  const digest = createHash("sha256");
  for (const path of paths) {
    if (path !== "app.json" && (!PACKAGE_PATH.test(path) || path.split("/").some((part) => part === "." || part === ".."))) {
      throw new Error(`unsafe package path '${path}'`);
    }
    const file = join(directory, path);
    if (!(await lstat(file)).isFile()) throw new Error(`package entry '${path}' is not a regular file`);
    const content = await readFile(file);
    if (path !== "app.json" && integrity.assets[path] !== `sha256-${createHash("sha256").update(content).digest("hex")}`) {
      throw new Error(`package entry '${path}' does not match its declared hash`);
    }
    const name = Buffer.from(path);
    digest.update(length(name.length)).update(name).update(length(content.length)).update(content);
  }
  return `sha256-${digest.digest("hex")}`;
}

export async function createEvidence({ directory, observations, expectedDigest, hostVersion, hostCommit, env, git }) {
  const commit = git("rev-parse", "HEAD");
  if (env.GITHUB_SHA !== commit) throw new Error(`the workflow runs for ${env.GITHUB_SHA}, but ${commit} is checked out`);
  if (git("status", "--porcelain", "--untracked-files=all") !== "") throw new Error("the checkout has uncommitted changes");

  const app = JSON.parse(await readFile(join(directory, "app.json"), "utf8"));
  const digest = await packageDigest(directory);
  if (digest !== expectedDigest) throw new Error(`package digest mismatch: expected ${expectedDigest}, got ${digest}`);

  const repository = `${env.GITHUB_SERVER_URL}/${env.GITHUB_REPOSITORY}`;
  const contributions = (app.manifest.extension_contributions ?? [])
    .map(({ target_app, extension_point, contract_version }) => ({ target_app, extension_point, contract_version }));
  const { tested_at, platforms, lifecycle, ...unknown } = observations;
  if (Object.keys(unknown).length > 0) throw new Error(`unknown observations: ${Object.keys(unknown).join(", ")}`);
  const evidence = {
    format_version: 1,
    app: { id: app.id, version: app.version },
    source: { repository, commit, clean: true },
    package: { digest },
    host: { version: hostVersion, commit: hostCommit },
    run: { workflow_url: `${repository}/actions/runs/${env.GITHUB_RUN_ID}`, tested_at, platforms },
    extension_contributions: contributions,
    lifecycle,
  };
  validateExternalEvidence(evidence, {
    id: app.id,
    package_version: app.version,
    repository,
    source_commit: commit,
    package_digest: digest,
    extension_contributions: contributions,
  }, hostVersion, hostCommit);
  return evidence;
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const [, , name, output] = process.argv;
  if (!/^[a-z0-9-]+$/.test(name ?? "")) throw new Error("usage: node scripts/app-release-evidence.mjs <app folder> [output file]");
  const directory = join(ROOT, "apps", name, "dist");
  if (!output) {
    console.log(await packageDigest(directory));
  } else {
    const evidence = await createEvidence({
      directory,
      observations: JSON.parse(process.env.OBSERVATIONS_JSON),
      expectedDigest: process.env.EXPECTED_PACKAGE_DIGEST,
      hostVersion: process.env.HOST_VERSION,
      hostCommit: process.env.HOST_COMMIT,
      env: process.env,
      git: (...args) => execFileSync("git", args, { cwd: ROOT, encoding: "utf8" }).trim(),
    });
    await writeFile(output, `${JSON.stringify(evidence, null, 2)}\n`, { flag: "wx" });
  }
}
