// Runs as a standard Windows account, started by windows-standard-account.ps1:
//
//   node windows-user.mjs <artifact directory> <output directory>
//
// Installs, uses and removes the exact current-user installer, then does the
// same with the portable archive. Nothing here can elevate.
import { execFileSync, spawnSync } from "node:child_process";
import { existsSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { rm } from "node:fs/promises";
import { basename, dirname, join } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import { fileURLToPath } from "node:url";
import { runContext, sha256, testedArtifact, writeEvidence } from "./evidence.mjs";

const [artifacts, output] = process.argv.slice(2);
const here = dirname(fileURLToPath(import.meta.url));
const context = JSON.parse(readFileSync(join(here, "context.json"), "utf8"));
const { APPDATA, LOCALAPPDATA, USERPROFILE, USERNAME } = process.env;
const profileRoots = [join(APPDATA, "com.ma-zierl.host"), join(LOCALAPPDATA, "com.ma-zierl.host")];

const require = (condition, message) => { if (!condition) throw new Error(message); };
const checks = [];
const record = (name, observed) => {
  checks.push({ name, observed });
  console.log(`ok - ${name}: ${JSON.stringify(observed)}`);
};
/** Runs a script in Windows PowerShell, which every edition ships. */
const powershell = (script) => {
  const text = execFileSync("powershell.exe", ["-NoProfile", "-NonInteractive", "-Command",
    `$ErrorActionPreference = 'Stop'; $ProgressPreference = 'SilentlyContinue'; ${script}`], { encoding: "utf8" }).trim();
  return text ? JSON.parse(text) : null;
};
async function until(probe, label, timeoutMs = 60_000) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    const value = await probe();
    if (value) return value;
    await sleep(500);
  }
  throw new Error(`timed out waiting for ${label}`);
}
const uninstallEntry = () => powershell(`
  $key = 'HKCU:/Software/Microsoft/Windows/CurrentVersion/Uninstall/Kestral'
  if (Test-Path $key) { Get-ItemProperty $key | Select-Object DisplayName, DisplayVersion, Publisher, InstallLocation, UninstallString | ConvertTo-Json }`);
const shortcuts = () => readdirSync(join(APPDATA, "Microsoft/Windows/Start Menu/Programs"), { recursive: true })
  .filter((name) => /kestral.*\.lnk$/i.test(name)).map((name) => join(APPDATA, "Microsoft/Windows/Start Menu/Programs", name));
const unquote = (text) => text.replace(/^"|"$/g, "");

async function profileFiles() {
  const result = {};
  for (const root of profileRoots) {
    if (!existsSync(root)) continue;
    for (const entry of readdirSync(root, { recursive: true, withFileTypes: true })) {
      const path = join(entry.parentPath, entry.name);
      if (entry.isFile()) result[path] = await sha256(path);
    }
  }
  return result;
}
// WebView2 helpers finish writing their profile shortly after the app exits.
async function webviewStopped() {
  // Windows itself and other accounts run WebView2 processes too.
  await until(() => powershell(`@(Get-CimInstance Win32_Process -Filter "Name = 'kestral.exe' OR Name = 'msedgewebview2.exe'" |
    Where-Object { $_.Name -eq 'kestral.exe' -or $_.CommandLine -like '*com.ma-zierl.host*' }).Count -eq 0 | ConvertTo-Json`),
  "Kestral's processes to exit");
}

/** A CreateProcess launch fails with ERROR_ELEVATION_REQUIRED instead of prompting. */
function runUnelevated(file, args) {
  const result = spawnSync(file, args, { encoding: "utf8", timeout: 300_000 });
  if (result.error) throw result.error;
  require(result.status === 0, `${basename(file)} exited with ${result.status}`);
}
function executable(path) {
  const level = readFileSync(path).toString("latin1").match(/requestedExecutionLevel[^>]*level="(\w+)"/)?.[1] ?? "not declared";
  const signature = powershell(`(Get-AuthenticodeSignature -LiteralPath '${path}').Status.ToString() | ConvertTo-Json`);
  require(!/require|highest/i.test(level), `${basename(path)} asks for elevation: ${level}`);
  return { file: basename(path), requested_execution_level: level, authenticode: signature };
}

let journeys = 0;
function journey(label, binary, phase) {
  journeys += 1;
  const directory = join(output, "journey");
  const file = join(directory, `${phase}.json`);
  const { status, stdout, stderr } = spawnSync(process.execPath, [join(here, "journey.mjs"), binary, file, phase], { encoding: "utf8" });
  console.log(stdout);
  for (const name of existsSync(directory) ? readdirSync(directory).filter((name) => name.endsWith(".png")) : []) {
    writeFileSync(join(output, `${journeys}-${label}-${name}`), readFileSync(join(directory, name)));
    rmSync(join(directory, name));
  }
  require(status === 0, `${label} ${phase} journey failed\n${stderr}`);
  for (const { name, observed } of JSON.parse(readFileSync(file, "utf8")).checks) checks.push({ name: `${label}: ${name}`, observed });
}

const find = (suffix) => join(artifacts, readdirSync(artifacts).find((name) => name.endsWith(suffix)));
const sums = readFileSync(join(artifacts, "SHA256SUMS.txt"), "utf8");
const published = (path) => sums.split("\n").find((line) => line.endsWith(`  ${basename(path)}`))?.split(" ")[0];
const installer = find("-nsis.exe");
const archive = find("-portable.zip");
const tested = [];
for (const path of [installer, archive]) tested.push(await testedArtifact(path, published(path), context.source));

const system = powershell(`
  function Value($path, $name) { $item = Get-ItemProperty -Path $path -ErrorAction SilentlyContinue; if ($item -and $item.PSObject.Properties[$name]) { $item.$name } else { 'not set' } }
  $cv = Get-ItemProperty 'HKLM:/SOFTWARE/Microsoft/Windows NT/CurrentVersion'
  $identity = [Security.Principal.WindowsIdentity]::GetCurrent()
  $webview = '{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}'
  @{
    os = (Get-CimInstance Win32_OperatingSystem).Caption
    edition = $cv.EditionID; version = $cv.DisplayVersion; build = "$($cv.CurrentBuild).$($cv.UBR)"; installation_type = $cv.InstallationType
    architecture = $env:PROCESSOR_ARCHITECTURE
    account = @{
      kind = 'local'
      administrators_member = @($identity.Groups.Value) -contains 'S-1-5-32-544'
      groups = @($identity.Groups | ForEach-Object { try { $_.Translate([Security.Principal.NTAccount]).Value } catch { $_.Value } })
      integrity = (whoami /groups /fo csv | ConvertFrom-Csv | Where-Object SID -like 'S-1-16-*').SID
    }
    webview2 = @{
      machine_wide = Value "HKLM:/SOFTWARE/WOW6432Node/Microsoft/EdgeUpdate/Clients/$webview" 'pv'
      per_user = Value "HKCU:/Software/Microsoft/EdgeUpdate/Clients/$webview" 'pv'
    }
    policy = @{
      uac_enabled = Value 'HKLM:/SOFTWARE/Microsoft/Windows/CurrentVersion/Policies/System' 'EnableLUA'
      uac_prompt_for_standard_users = Value 'HKLM:/SOFTWARE/Microsoft/Windows/CurrentVersion/Policies/System' 'ConsentPromptBehaviorUser'
      smartscreen_policy = Value 'HKLM:/SOFTWARE/Policies/Microsoft/Windows/System' 'EnableSmartScreen'
      smartscreen_explorer = Value 'HKLM:/SOFTWARE/Microsoft/Windows/CurrentVersion/Explorer' 'SmartScreenEnabled'
      applocker_service = (Get-Service AppIDSvc).Status.ToString()
    }
  } | ConvertTo-Json -Depth 5`);
system.policy.user_mode_code_integrity = context.code_integrity_policy_enforcement;
require(!system.account.administrators_member && system.account.integrity === "S-1-16-8192", "the account is not a standard account at medium integrity");
require([APPDATA, LOCALAPPDATA].every((path) => path.startsWith(USERPROFILE)), "the account's own profile is not loaded");
let programFilesDenied = false;
try { writeFileSync(join(process.env.ProgramFiles, "kestral-probe.txt"), ""); } catch (error) { programFilesDenied = ["EPERM", "EACCES"].includes(error.code); }
require(programFilesDenied, "the account can write to Program Files");
record("standard account cannot write to Program Files", { user: USERNAME, integrity: "medium" });
require(system.webview2.machine_wide !== "not set" || system.webview2.per_user !== "not set", "no WebView2 runtime is installed");

// Current-user installer.
record("installer", executable(installer));
runUnelevated(installer, ["/S"]);
const entry = uninstallEntry();
const location = unquote(entry.InstallLocation);
const binary = join(location, "kestral.exe");
require(location.toLowerCase().startsWith(LOCALAPPDATA.toLowerCase()), `installed outside the user's profile: ${location}`);
require(existsSync(binary), `${binary} is missing`);
const [shortcut] = shortcuts();
require(shortcut, "the Start menu entry is missing");
record("silent install completes without elevation", { install_path: location, installed_apps_entry: entry, start_menu: shortcut });
record("installed executable", executable(binary));
journey("installer", binary, "first");

const opened = powershell(`
  Start-Process -FilePath '${shortcut}'
  $deadline = (Get-Date).AddSeconds(60)
  do { Start-Sleep -Milliseconds 500; $app = Get-Process kestral -ErrorAction SilentlyContinue | Where-Object MainWindowTitle } until ($app -or (Get-Date) -gt $deadline)
  if (-not $app) { throw 'the Start menu entry opened no window' }
  $seen = @{ window = $app.MainWindowTitle; executable = $app.Path }
  $null = $app.CloseMainWindow(); $app.WaitForExit(20000) | Out-Null
  if (-not $app.HasExited) { throw 'Kestral did not exit after its window was closed' }
  $seen | ConvertTo-Json`);
require(opened.executable.toLowerCase() === binary.toLowerCase(), `the Start menu opened ${opened.executable}`);
record("Start menu entry opens the Kestral window", opened);

await webviewStopped();
const beforeUninstall = await profileFiles();
runUnelevated(unquote(entry.UninstallString), ["/S"]);
// NSIS continues from a temporary copy after the first process returns.
await until(() => !existsSync(location) && !uninstallEntry() && shortcuts().length === 0, "the uninstaller to finish");
require(JSON.stringify(beforeUninstall) === JSON.stringify(await profileFiles()), "uninstalling changed the user's profile");
record("silent uninstall completes without elevation", {
  removed: [location, "Installed apps entry", "Start menu entry"],
  retained_profile: { directories: profileRoots, files: Object.keys(beforeUninstall).length, unchanged: true },
});

// Portable archive, first on the retained profile and then on a new one.
const portable = join(USERPROFILE, "Kestral portable");
powershell(`Expand-Archive -LiteralPath '${archive}' -DestinationPath '${portable}'`);
const portableBinary = join(portable, "kestral.exe");
record("portable executable", { ...executable(portableBinary), directory: portable });
journey("portable", portableBinary, "returning");
await webviewStopped();
for (const root of profileRoots) await rm(root, { recursive: true, maxRetries: 40, retryDelay: 250 });
record("the user can delete the retained profile", profileRoots);
journey("portable", portableBinary, "first");
journey("portable", portableBinary, "returning");
await webviewStopped();
require(!uninstallEntry() && shortcuts().length === 0, "the portable archive registered itself with Windows");
await rm(portable, { recursive: true, maxRetries: 40, retryDelay: 250 });
record("deleting the portable directory removes the application", {
  installed_apps_entry: false, start_menu_entry: false,
  retained_profile: profileRoots.filter((root) => existsSync(root)),
});

const { account, webview2, policy, ...environment } = system;
await writeEvidence(join(output, `windows-standard-account-${environment.build.split(".")[0]}-${environment.architecture.toLowerCase()}.json`), "windows-standard-account", {
  result: "passed",
  artifacts: tested,
  run: runContext(context.env),
  environment: { ...environment, kind: "GitHub-hosted virtual machine" },
  account,
  webview2,
  policy,
  checks,
  not_verified: [
    "The interactive SmartScreen or unknown-publisher prompt after a browser download. The recorded policy values are configuration, not an observed prompt.",
    "The interactive installer and uninstaller pages; both ran with /S.",
    "Installation on a machine without a WebView2 runtime.",
    "A clean consumer Windows edition, a managed device, or a physical desktop session.",
    "Real provider accounts; the provider is a loopback fixture with a disposable credential.",
  ],
});
