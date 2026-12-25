import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";

import {
  parseArguments,
  validateEvidenceReport,
} from "./check-alpha-release-evidence.mjs";
import { desktopPerformance } from "./desktop-performance.mjs";

const { version: hostVersion } = JSON.parse(await readFile("host/package.json", "utf8"));
const coreCommit = "a".repeat(40);
const releaseCommit = "b".repeat(40);
const promotion = JSON.parse(await readFile("release/promoted-apps.json", "utf8"));
const contractsReport = await readFile(`release/v${hostVersion}-evidence.md`, "utf8");

function completeReport() {
  return contractsReport
    .replace(/^```desktop-performance-v1\n[\s\S]*?\n```$/gm, "")
    .replaceAll("PENDING", "recorded")
    .replaceAll("- [ ] ", "- [x] ")
    .replace(/^- Tested core commit: `[^`]+`$/m, `- Tested core commit: \`${coreCommit}\``)
    .replace(/^- Candidate source tree: `[^`]+`$/m, "- Candidate source tree: `clean`")
    .replace(/^- Executable\/build source freeze: `[^`]+`$/m, "- Executable/build source freeze: `frozen`")
    .replace(/^- Decision \(`APPROVE` or `HOLD`\): `[^`]+`$/m, "- Decision (`APPROVE` or `HOLD`): `APPROVE`")
    .replace(/^- Remaining blockers or accepted limitations: .*$/m, "- Remaining blockers or accepted limitations: recorded");
}

test("future qualification rejects missing, invalid and over-budget desktop measurements", () => {
  const version = "0.1.0-alpha.2";
  const report = completeReport().replaceAll(hostVersion, version);
  const check = text => validateEvidenceReport(text, { ...promotion, tested_core_commit: coreCommit },
    version, { requireComplete: true, releaseCommit });
  assert.throws(() => check(report), /desktop-performance-v1/);
  const observations = {
    machine: "fixture", os: "test", method: "test fixture", sha256: "a".repeat(64),
    endpoint: "chat-input-ready", settleSeconds: 30, firstLaunchMs: 200,
    freshMs: [40, 20, 10, 30, 50, 80, 60, 70, 90, 100],
    retainedMs: Array(10).fill(10), idleCpuPercent: Array(10).fill(0), idleRssMiB: Array(10).fill(100),
  };
  const measure = overrides => check(report.replace("## Final Decision", [
    "```desktop-performance-v1", JSON.stringify({
      windows: { ...observations, artifact: `kestral-${version}-windows-x86_64-nsis.exe` },
      linux: { ...observations, artifact: `kestral-${version}-linux-x86_64.deb`, ...overrides },
    }), "```", "", "## Final Decision",
  ].join("\n")));
  assert.deepEqual(measure({}).desktop.windows.freshMs, { count: 10, p50: 50, p95: 100, ceiling: 10000 });
  assert.deepEqual(measure({}).desktop.linux.firstLaunchMs, { value: 200, ceiling: 20000 });
  assert.throws(() => measure({ firstLaunchMs: undefined }), /missing firstLaunchMs/);
  assert.throws(() => measure({ firstLaunchMs: 20001 }), /firstLaunchMs: 20001 exceeds/);
  assert.throws(() => measure({ endpoint: "api-status" }), /readiness/);
  assert.throws(() => measure({ artifact: "kestral-0.1.0-alpha.1-linux-x86_64.deb" }), /desktop artifact/);
  assert.throws(() => measure({ idleRssMiB: [1] }), /ten valid/);
  assert.throws(() => measure({ idleCpuPercent: Array(10).fill(null) }), /ten valid/);
  assert.throws(() => measure({ retainedMs: [...Array(9).fill(10), 5001] }), /exceeds/);
});

test("the recorded alpha.1 desktop baseline stays within the release ceilings", async () => {
  const directory = "release/qualification/v0.1.0-alpha.1";
  const report = await readFile(`${directory}/desktop-performance.md`, "utf8");
  const summary = desktopPerformance(report, "0.1.0-alpha.1");
  for (const [platform, file] of [["windows", "windows-nsis"], ["linux", "linux-deb"]]) {
    const { measurement } = JSON.parse(await readFile(`${directory}/performance-${file}.json`, "utf8"));
    assert.equal(summary[platform].firstLaunchMs.value, measurement.firstLaunchMs);
    assert.ok(report.includes(measurement.sha256));
  }
});

test("the current report has the exact required structure", () => {
  const { testedCoreCommit, decision } = validateEvidenceReport(contractsReport, promotion, hostVersion);
  assert.match(testedCoreCommit, /^(?:PENDING|[0-9a-f]{40})$/);
  assert.ok(["PENDING", "HOLD", "APPROVE"].includes(decision));
});

test("structure drift fails closed", () => {
  assert.throws(
    () => validateEvidenceReport(contractsReport.replace("## Recovery", "## Recovery Notes"), promotion, hostVersion),
    /sections differ/,
  );
  assert.throws(
    () => validateEvidenceReport(contractsReport.replace("| App ID |", "| Package |"), promotion, hostVersion),
    /promoted app table header differs/,
  );
  assert.throws(
    () => validateEvidenceReport(`${contractsReport}\n# Extra\n`, promotion, hostVersion),
    /top-level headings differ/,
  );
});

test("complete mode refuses pending markers", () => {
  const pendingReport = completeReport().replace(
    "- Remaining blockers or accepted limitations: recorded",
    "- Remaining blockers or accepted limitations: PENDING",
  );
  assert.throws(
    () => validateEvidenceReport(pendingReport, promotion, hostVersion, { requireComplete: true, releaseCommit }),
    /PENDING markers/,
  );
});

test("complete mode refuses unchecked boxes", () => {
  const uncheckedReport = completeReport().replace("- [x] Core Rust", "- [ ] Core Rust");
  assert.throws(
    () => validateEvidenceReport(uncheckedReport, promotion, hostVersion, { requireComplete: true, releaseCommit }),
    /unchecked boxes/,
  );
});

test("complete mode refuses a hold decision", () => {
  const completePromotion = structuredClone(promotion);
  completePromotion.tested_core_commit = coreCommit;
  const heldReport = completeReport().replace(
    "- Decision (`APPROVE` or `HOLD`): `APPROVE`",
    "- Decision (`APPROVE` or `HOLD`): `HOLD`",
  );
  assert.throws(
    () => validateEvidenceReport(heldReport, completePromotion, hostVersion, { requireComplete: true, releaseCommit }),
    /requires final decision APPROVE/,
  );
});

test("complete mode binds the report to the promoted tested core and approval", () => {
  const completePromotion = structuredClone(promotion);
  completePromotion.tested_core_commit = coreCommit;
  const legacy = "0.1.0-alpha.1";
  const report = completeReport().replaceAll(hostVersion, legacy);
  assert.deepEqual(
    validateEvidenceReport(report, completePromotion, legacy, { requireComplete: true, releaseCommit }),
    { testedCoreCommit: coreCommit, decision: "APPROVE" },
  );
  completePromotion.tested_core_commit = "c".repeat(40);
  assert.throws(
    () => validateEvidenceReport(completeReport(), completePromotion, hostVersion, { requireComplete: true, releaseCommit }),
    /must equal promoted-apps tested_core_commit/,
  );
});

test("complete mode requires a full release commit argument", () => {
  assert.throws(() => parseArguments(["--require-complete"]), /requires --release-commit/);
  assert.throws(() => parseArguments(["--release-commit", "abc"]), /full Git commit/);
  assert.deepEqual(parseArguments(["--require-complete", "--release-commit", releaseCommit]), {
    requireComplete: true,
    releaseCommit,
  });
});
