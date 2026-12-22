// Measures one exact desktop artifact with the desktop-performance-v1 method:
//
//   node performance.mjs <kestral binary> <artifact> <sha256> <source> <output.json>
//
// It creates and deletes the current user's Kestral profile, so it refuses to
// start when one exists. Run it only on a disposable machine.
import { execFileSync } from "node:child_process";
import { existsSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { rm } from "node:fs/promises";
import { cpus, homedir, release, totalmem } from "node:os";
import { dirname, join } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import { fileURLToPath } from "node:url";
import { launchDesktop } from "./desktop.mjs";
import { runContext, testedArtifact, writeEvidence } from "./evidence.mjs";

const LAUNCHES = 10;
const SETTLE_SECONDS = 30;
// Kestral refreshes its views every 30 s, so cover several whole cycles.
const IDLE_SAMPLES = 120;

const [binary, artifactPath, expectedSha256, source, output] = process.argv.slice(2);
if (!output) throw new Error("usage: performance.mjs <kestral binary> <artifact> <sha256> <source> <output.json>");
const here = dirname(fileURLToPath(import.meta.url));
const windows = process.platform === "win32";
const powershell = (...args) => execFileSync("powershell.exe", ["-NoProfile", "-ExecutionPolicy", "Bypass", ...args], { encoding: "utf8" });
const profileRoots = (windows
  ? [process.env.APPDATA, process.env.LOCALAPPDATA]
  : [join(homedir(), ".config"), join(homedir(), ".local/share"), join(homedir(), ".cache")]
).map((parent) => join(parent, "com.ma-zierl.host"));

async function dropFileCache() {
  if (!windows) {
    execFileSync("sudo", ["-n", "sh", "-c", "sync; echo 3 > /proc/sys/vm/drop_caches"]);
    return;
  }
  // windows-performance.ps1 answers from its elevated shell by deleting the file.
  const request = join(dirname(output), "drop-file-cache.request");
  writeFileSync(request, "");
  for (let waited = 0; existsSync(request); waited += 100) {
    if (waited > 30_000) throw new Error("the file cache was not dropped");
    await sleep(100);
  }
}

async function deleteProfile() {
  // WebView2 helper processes release their files shortly after the window closes.
  for (const root of profileRoots) await rm(root, { recursive: true, force: true, maxRetries: 40, retryDelay: 250 });
}

async function sampleLinux(rootPid) {
  const ticksPerSecond = Number(execFileSync("getconf", ["CLK_TCK"], { encoding: "utf8" }));
  const pageSize = Number(execFileSync("getconf", ["PAGESIZE"], { encoding: "utf8" }));
  const read = () => {
    const all = new Map();
    for (const pid of readdirSync("/proc").filter((name) => /^\d+$/.test(name))) {
      try {
        const stat = readFileSync(`/proc/${pid}/stat`, "utf8");
        const fields = stat.slice(stat.lastIndexOf(")") + 2).split(" ");
        all.set(Number(pid), { parent: Number(fields[1]), ticks: Number(fields[11]) + Number(fields[12]), pages: Number(fields[21]) });
      } catch { /* the process ended between readdir and read */ }
    }
    if (!all.has(rootPid)) throw new Error(`process ${rootPid} is gone`);
    const inTree = (pid) => pid === rootPid || (all.has(pid) && inTree(all.get(pid).parent));
    return { at: performance.now(), tree: new Map([...all].filter(([pid]) => inTree(pid))) };
  };
  const samples = [];
  let previous = read();
  while (samples.length < IDLE_SAMPLES) {
    await sleep(1000);
    const current = read();
    let ticks = 0;
    let pages = 0;
    for (const [pid, process] of current.tree) {
      ticks += process.ticks - (previous.tree.get(pid)?.ticks ?? 0);
      pages += process.pages;
    }
    samples.push({
      cpuPercent: (100 * ticks / ticksPerSecond) / ((current.at - previous.at) / 1000),
      rssMiB: pages * pageSize / 2 ** 20,
      processes: current.tree.size,
    });
    previous = current;
  }
  return samples;
}

function describeMachine() {
  const [cpu] = cpus();
  const memory = `${(totalmem() / 2 ** 30).toFixed(1)} GiB RAM`;
  const host = process.env.RUNNER_ENVIRONMENT === "github-hosted" ? "GitHub-hosted virtual machine without GPU, " : "";
  const base = `${host}${cpus().length} logical CPUs ${cpu.model.trim()}, ${memory}`;
  if (windows) {
    const os = JSON.parse(powershell("-Command", `
      $cv = Get-ItemProperty 'HKLM:/SOFTWARE/Microsoft/Windows NT/CurrentVersion'
      $id = '{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}'
      $wv = @("HKLM:/SOFTWARE/WOW6432Node/Microsoft/EdgeUpdate/Clients/$id", "HKCU:/Software/Microsoft/EdgeUpdate/Clients/$id") |
        Where-Object { Test-Path $_ } | Select-Object -First 1
      @{ name = (Get-CimInstance Win32_OperatingSystem).Caption; display = $cv.DisplayVersion
         build = "$($cv.CurrentBuild).$($cv.UBR)"; webview = if ($wv) { (Get-ItemProperty $wv).pv } else { 'unknown' } } | ConvertTo-Json`));
    return { machine: base, os: `${os.name} ${os.display} build ${os.build}, WebView2 ${os.webview}` };
  }
  const name = readFileSync("/etc/os-release", "utf8").match(/^PRETTY_NAME="(.*)"$/m)[1];
  const webkit = artifactPath.endsWith(".AppImage")
    ? "bundled in the AppImage"
    : execFileSync("dpkg-query", ["-W", "-f=${Version}", "libwebkit2gtk-4.1-0"], { encoding: "utf8" });
  return { machine: base, os: `${name}, kernel ${release()}, WebKitGTK ${webkit}, Xvfb display` };
}

const existing = profileRoots.filter((root) => existsSync(root));
if (existing.length) throw new Error(`refusing to delete an existing Kestral profile: ${existing.join(", ")}`);
const artifact = await testedArtifact(artifactPath, expectedSha256, source);

const round = (values, digits) => values.map((value) => Number(value.toFixed(digits)));
async function freshLaunch(label) {
  await deleteProfile();
  await dropFileCache();
  const app = await launchDesktop(binary);
  const { ms, permissionReviews } = await app.chatInputReady();
  if (permissionReviews === 0) throw new Error("a fresh profile did not ask for its first permissions");
  await app.close();
  console.log(`${label}: ${ms.toFixed(0)} ms`);
  return ms;
}

// Nothing on this machine has run Kestral or its web view before this launch.
const firstLaunchMs = await freshLaunch("first launch");
const freshMs = [];
const retainedMs = [];
let idle;
for (let index = 0; index < LAUNCHES; index += 1) freshMs.push(await freshLaunch(`fresh ${index + 1}`));
for (let index = 0; index < LAUNCHES; index += 1) {
  const app = await launchDesktop(binary);
  const { ms, permissionReviews } = await app.chatInputReady();
  if (permissionReviews !== 0) throw new Error("a retained profile asked for permissions again");
  retainedMs.push(ms);
  console.log(`retained ${index + 1}: ${ms.toFixed(0)} ms`);
  if (index === LAUNCHES - 1) {
    await sleep(SETTLE_SECONDS * 1000);
    idle = windows
      ? JSON.parse(powershell("-File", join(here, "processes.ps1"), "-RootId", String(app.pid), "-Samples", String(IDLE_SAMPLES)))
      : await sampleLinux(app.pid);
  }
  await app.close();
}
await deleteProfile();

const method = [
  `Time from process start to an enabled Send button after typing into the Chat composer, polled every 25 ms through ${windows ? "WebView2 DevTools" : "WebKitWebDriver, including its session start"}.`,
  "The first launch directly follows installation on a virtual machine that never ran Kestral.",
  "It and the fresh launches use a new profile and new web-view data with the operating-system file cache dropped; the first permission review is approved automatically as soon as it appears, so no reading time is included.",
  "Retained launches reopen the last profile with a warm file cache.",
  `Idle samples cover the Kestral process and all descendants once per second after ${SETTLE_SECONDS} s without input: CPU from ${windows ? "Win32_Process kernel and user time" : "/proc/<pid>/stat"}, memory as summed ${windows ? "working sets" : "resident pages"}, so shared pages count more than once.`,
].join(" ");

await writeEvidence(output, "desktop-performance", {
  run: runContext(),
  artifact,
  idle_process_count: Math.max(...idle.map(({ processes }) => processes)),
  measurement: {
    ...describeMachine(),
    artifact: artifact.name,
    sha256: artifact.sha256,
    method,
    endpoint: "chat-input-ready",
    settleSeconds: SETTLE_SECONDS,
    firstLaunchMs: Math.round(firstLaunchMs),
    freshMs: round(freshMs, 0),
    retainedMs: round(retainedMs, 0),
    idleCpuPercent: round(idle.map(({ cpuPercent }) => cpuPercent), 2),
    idleRssMiB: round(idle.map(({ rssMiB }) => rssMiB), 1),
  },
});
