// Shared envelope for machine-written qualification evidence.
import { createHash } from "node:crypto";
import { createReadStream } from "node:fs";
import { writeFile } from "node:fs/promises";
import { basename } from "node:path";
import { pipeline } from "node:stream/promises";

export async function sha256(path) {
  const hash = createHash("sha256");
  await pipeline(createReadStream(path), hash);
  return hash.digest("hex");
}

/** Identify the exact tested bytes and refuse any other file. */
export async function testedArtifact(path, expectedSha256, source) {
  const actual = await sha256(path);
  if (actual !== expectedSha256) {
    throw new Error(`${basename(path)} has SHA-256 ${actual}, expected ${expectedSha256}`);
  }
  return { name: basename(path), sha256: actual, source };
}

/** GitHub sets these in every job; a local run says so instead of guessing. */
export function runContext(env = process.env) {
  if (!env.GITHUB_RUN_ID) return { url: null, note: "local run, not release evidence" };
  return {
    url: `${env.GITHUB_SERVER_URL}/${env.GITHUB_REPOSITORY}/actions/runs/${env.GITHUB_RUN_ID}/attempts/${env.GITHUB_RUN_ATTEMPT}`,
    harness_commit: env.QUALIFICATION_COMMIT || env.GITHUB_SHA,
    runner_image: env.ImageOS,
    runner_image_version: env.ImageVersion,
    runner_arch: env.RUNNER_ARCH,
  };
}

export async function writeEvidence(path, scenario, body) {
  const evidence = { format: "kestral-qualification-v1", scenario, recorded_at: new Date().toISOString(), ...body };
  await writeFile(path, `${JSON.stringify(evidence, null, 2)}\n`);
}
