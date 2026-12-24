import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";
import { fileURLToPath } from "node:url";

import { createEvidence, packageDigest } from "./app-release-evidence.mjs";

const commit = "0123456789abcdef0123456789abcdef01234567";
const directory = fileURLToPath(new URL("../apps/model-profiles/dist", import.meta.url));
const digest = await packageDigest(directory);
const { required } = JSON.parse(await readFile(new URL("../schemas/external-app-release-evidence.schema.json", import.meta.url), "utf8")).properties.lifecycle;

function run(changes = {}) {
  return createEvidence({
    directory,
    observations: {
      tested_at: "2026-08-06T12:00:00Z",
      platforms: ["linux-x86_64"],
      lifecycle: Object.fromEntries(required.map((check) => [check, { status: "passed", observation: `Saw ${check}.` }])),
    },
    expectedDigest: digest,
    hostVersion: "0.1.0-alpha.1",
    hostCommit: commit,
    env: {
      GITHUB_SERVER_URL: "https://github.com",
      GITHUB_REPOSITORY: "ManuelZierl/kestral",
      GITHUB_RUN_ID: "12345",
      GITHUB_SHA: commit,
    },
    git: (command) => (command === "rev-parse" ? commit : ""),
    ...changes,
  });
}

test("the digest matches the one Kestral recorded for the released package", async () => {
  const { apps } = JSON.parse(await readFile(new URL("../release/promoted-apps.json", import.meta.url), "utf8"));
  const released = apps.find((app) => app.id === "com.ma-zierl.kestral-model-profiles");
  const { version } = JSON.parse(await readFile(`${directory}/app.json`, "utf8"));
  if (version === released.package_version) assert.equal(digest, released.package_digest);
});

test("evidence names the app, the commit and the package bytes", async () => {
  const evidence = await run();
  assert.equal(evidence.app.id, "com.ma-zierl.kestral-model-profiles");
  assert.deepEqual(evidence.source, { repository: "https://github.com/ManuelZierl/kestral", commit, clean: true });
  assert.equal(evidence.package.digest, digest);
  assert.equal(evidence.extension_contributions[0].extension_point, "model-profile-editor");
});

test("evidence is refused for other bytes, a changed checkout or a missing observation", async () => {
  await assert.rejects(run({ expectedDigest: `sha256-${"0".repeat(64)}` }), /digest mismatch/);
  await assert.rejects(run({ git: (command) => (command === "rev-parse" ? commit : " M file") }), /uncommitted/);
  await assert.rejects(run({ observations: { tested_at: "2026-08-06T12:00:00Z", platforms: ["linux"], lifecycle: {} } }), /lifecycle/);
});
