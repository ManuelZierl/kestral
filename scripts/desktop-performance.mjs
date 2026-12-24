// Release limits, not measurements. Changing a limit requires a source change
// before the candidate freeze, not an edit to the candidate's evidence. The
// reasons for each value are in docs/contributing.md.
const limits = { freshMs: 10000, retainedMs: 5000, idleCpuPercent: 10, idleRssMiB: 768 };
// One launch per machine cannot be a percentile, so it has its own limit.
const firstLaunchLimitMs = 20000;

function summarize(samples, metric, platform) {
  const minimum = metric === "idleCpuPercent" ? 0 : Number.MIN_VALUE;
  if (!Array.isArray(samples) || samples.length < 10 ||
      samples.some(value => !Number.isFinite(value) || value < minimum)) {
    throw new Error(`${platform} ${metric}: need at least ten valid measurements`);
  }
  const sorted = [...samples].sort((a, b) => a - b);
  const percentile = fraction => sorted[Math.ceil(sorted.length * fraction) - 1];
  const p95 = percentile(0.95);
  if (p95 > limits[metric]) {
    throw new Error(`${platform} ${metric}: p95 ${p95} exceeds ${limits[metric]}`);
  }
  return { count: samples.length, p50: percentile(0.5), p95, ceiling: limits[metric] };
}

export function desktopPerformance(section, version) {
  const blocks = [...section.matchAll(/^```desktop-performance-v1\n([\s\S]*?)\n```$/gm)];
  if (blocks.length !== 1) throw new Error("Expected one desktop-performance-v1 evidence block");
  const evidence = JSON.parse(blocks[0][1]);
  const summary = {};
  const formats = { windows: ["-nsis.exe", "-portable.zip"], linux: [".AppImage", ".deb"] };
  for (const [platform, suffixes] of Object.entries(formats)) {
    const row = evidence?.[platform];
    for (const field of ["machine", "os", "artifact", "method"]) {
      if (typeof row?.[field] !== "string" || !row[field].trim()) {
        throw new Error(`${platform}: missing ${field}`);
      }
    }
    if (!suffixes.some(suffix => row.artifact === `kestral-${version}-${platform}-x86_64${suffix}`) ||
        typeof row.sha256 !== "string" || !/^[a-f0-9]{64}$/.test(row.sha256)) {
      throw new Error(`${platform}: invalid desktop artifact or SHA-256`);
    }
    if (row.endpoint !== "chat-input-ready" || !Number.isFinite(row.settleSeconds) || row.settleSeconds < 30) {
      throw new Error(`${platform}: measure to Chat input readiness and settle for at least 30 seconds`);
    }
    if (!Number.isFinite(row.firstLaunchMs) || row.firstLaunchMs <= 0) {
      throw new Error(`${platform}: missing firstLaunchMs`);
    }
    if (row.firstLaunchMs > firstLaunchLimitMs) {
      throw new Error(`${platform} firstLaunchMs: ${row.firstLaunchMs} exceeds ${firstLaunchLimitMs}`);
    }
    summary[platform] = {
      firstLaunchMs: { value: row.firstLaunchMs, ceiling: firstLaunchLimitMs },
      ...Object.fromEntries(Object.keys(limits).map(metric =>
        [metric, summarize(row[metric], metric, platform)])),
    };
  }
  return summary;
}
