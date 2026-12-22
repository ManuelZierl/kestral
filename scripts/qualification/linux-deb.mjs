// Qualifies one exact Debian package on a clean, disposable Ubuntu system:
//
//   node linux-deb.mjs <package.deb> <sha256> <source> <output directory>
//
// Run it as root inside a throwaway container. Root only prepares the machine
// (account and test tools). Every product step runs as an ordinary user, and
// the three package transactions are that user's only `sudo` commands.
import { spawnSync } from "node:child_process";
import { chownSync, copyFileSync, existsSync, lstatSync, mkdirSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { basename, dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { runContext, sha256, testedArtifact, writeEvidence } from "./evidence.mjs";

const [deb, expectedSha256, source, output] = process.argv.slice(2);
if (!output) throw new Error("usage: linux-deb.mjs <package.deb> <sha256> <source> <output directory>");
if (process.getuid() !== 0) throw new Error("run as root inside a disposable container");

const here = dirname(fileURLToPath(import.meta.url));
const user = "qualifier";
const home = `/home/${user}`;
const profile = `${home}/.config/com.ma-zierl.host`;
const webviewData = `${home}/.local/share/com.ma-zierl.host`;
const binaries = ["/usr/bin/kestral", "/usr/bin/host-server", "/usr/lib/Kestral/provider-worker/runtime/node"];

function exec(command, args, { allowFailure = false, env, input } = {}) {
  const result = spawnSync(command, args, { encoding: "utf8", env, input, maxBuffer: 64 * 1024 * 1024 });
  if (result.error) throw result.error;
  if (result.status !== 0 && !allowFailure) {
    throw new Error(`${command} ${args.join(" ")} exited with ${result.status}\n${result.stdout}\n${result.stderr}`);
  }
  return { status: result.status, output: `${result.stdout}${result.stderr}`.trim(), stdout: result.stdout };
}
const asUser = (command, args, options = {}) => exec("runuser", ["-u", user, "--", "env", "-i",
  `HOME=${home}`, `USER=${user}`, `XDG_RUNTIME_DIR=/run/user/${uid}`, "LANG=C.UTF-8",
  "PATH=/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin", command, ...args], options);
const apt = (...args) => exec("apt-get", ["-y", "-qq", ...args], { env: { ...process.env, DEBIAN_FRONTEND: "noninteractive" } });
const require = (condition, message) => { if (!condition) throw new Error(message); };
const lines = (text) => text.split("\n").filter(Boolean);

const checks = [];
const record = (name, observed) => {
  checks.push({ name, observed });
  console.log(`ok - ${name}`);
};

/** Every path outside volatile and home directories, with its mode bits. */
function snapshot() {
  const found = new Map();
  const visit = (directory) => {
    for (const entry of readdirSync(directory)) {
      const path = join(directory, entry);
      if (["/proc", "/sys", "/dev", "/run", "/tmp", "/home", "/root", "/qualification"].includes(path)) continue;
      const stat = lstatSync(path);
      found.set(path, stat.mode);
      if (stat.isDirectory()) visit(path);
    }
  };
  visit("/");
  return found;
}
const added = (before, after) => [...after.keys()].filter((path) => !before.has(path));
const installedPackages = () => new Set(lines(exec("dpkg-query", ["-W", "-f=${binary:Package}\n"]).stdout));
// Bookkeeping of apt and dpkg themselves, including their logs and caches.
const packageManagerState = /^\/var\/(lib\/(apt|dpkg)|cache\/(apt|debconf|ldconfig)|log)(\/|$)/;

const tree = async (root) => Object.fromEntries(await Promise.all(
  lines(exec("find", [root, "-type", "f"]).stdout).sort().map(async (path) => [path, await sha256(path)])));

function journey(phase) {
  // A login session normally provides the display, session bus and keyring.
  const session = `printf qualification | gnome-keyring-daemon --unlock --components=secrets >/dev/null
    exec "$0" "$@"`;
  const { output: log } = asUser("xvfb-run", ["-a", "dbus-run-session", "--", "sh", "-c", session,
    process.execPath, join(here, "journey.mjs"), "/usr/bin/kestral", `${userOutput}/${phase}.json`, phase]);
  console.log(log.split("\n").filter((line) => line.startsWith("ok - ")).join("\n"));
  for (const file of readdirSync(userOutput)) {
    if (file.endsWith(".png")) copyFileSync(join(userOutput, file), join(output, file));
  }
  return JSON.parse(readFileSync(`${userOutput}/${phase}.json`, "utf8")).checks;
}

const artifact = await testedArtifact(deb, expectedSha256, source);
mkdirSync(output, { recursive: true });
const os = Object.fromEntries(lines(readFileSync("/etc/os-release", "utf8")).map((line) => line.split("=")).map(([key, value]) => [key, value.replaceAll('"', "")]));

// Machine preparation, not part of the product: a sudo-capable account.
apt("update");
apt("install", "--no-install-recommends", "sudo", "adduser");
exec("adduser", ["--disabled-password", "--gecos", "", user]);
const uid = Number(exec("id", ["-u", user]).stdout);
writeFileSync(`/etc/sudoers.d/${user}`, `${user} ALL=(root) NOPASSWD: /usr/bin/apt\n`, { mode: 0o440 });
mkdirSync(`/run/user/${uid}`, { recursive: true, mode: 0o700 });
chownSync(`/run/user/${uid}`, uid, uid);
const userDeb = `${home}/${basename(deb)}`;
copyFileSync(deb, userDeb);
chownSync(userDeb, uid, uid);
const userOutput = `${home}/qualification`;
mkdirSync(userOutput);
chownSync(userOutput, uid, uid);

const environment = {
  os: os.PRETTY_NAME, kernel: exec("uname", ["-r"]).stdout.trim(), architecture: exec("dpkg", ["--print-architecture"]).stdout.trim(),
  apt: exec("apt", ["--version"]).stdout.trim(),
  kind: "disposable container from the official Ubuntu image; no desktop session or systemd",
  account: { name: user, uid, groups: exec("id", ["-Gn", user]).stdout.trim(), sudo: "apt only" },
  packages_before: installedPackages().size,
};

// What the package itself asks root to do.
const packaged = lines(exec("dpkg-deb", ["--contents", deb]).stdout).map((line) => {
  const [mode, owner] = line.split(/\s+/);
  return { mode, owner, path: line.replace(/^.*?\s\.?\/?(?=usr|etc|opt|lib|var|bin|sbin)/, "/").replace(/\/$/, "") };
});
const files = packaged.filter(({ mode }) => !mode.startsWith("d")).map(({ path }) => path);
const control = lines(exec("sh", ["-c", 'dpkg-deb --ctrl-tarfile "$0" | tar -t', deb]).stdout)
  .map((name) => name.replace(/^\.\//, "")).filter(Boolean);
const packageBoundary = {
  control_members: control,
  maintainer_scripts: control.filter((name) => /^(pre|post)(inst|rm)$|^config$|^triggers$/.test(name)),
  configuration_files: control.includes("conffiles"),
  depends: exec("dpkg-deb", ["--field", deb, "Depends"]).stdout.trim(),
  files,
  outside_usr: packaged.filter(({ path }) => !/^\/usr(\/|$)/.test(path)).map(({ path }) => path),
  setuid_setgid_or_world_writable: packaged.filter(({ mode }) => /s|t/i.test(mode.slice(1)) || (mode[8] === "w" && !mode.startsWith("l"))).map(({ path }) => path),
  not_owned_by_root: packaged.filter(({ owner }) => !["root/root", "0/0"].includes(owner)).map(({ path }) => path),
  services_or_autostart: files.filter((path) => /systemd|init\.d|autostart|dbus|polkit|cron|udev/.test(path)),
};
for (const key of ["maintainer_scripts", "outside_usr", "setuid_setgid_or_world_writable", "not_owned_by_root", "services_or_autostart"]) {
  require(packageBoundary[key].length === 0, `unexpected ${key}: ${packageBoundary[key]}`);
}
record("package contents requested of root", packageBoundary);

// Installation.
const before = snapshot();
const packagesBefore = installedPackages();
const refused = asUser("apt", ["install", "-y", userDeb], { allowFailure: true });
require(refused.status !== 0 && !existsSync("/usr/bin/kestral"), "apt installed the package without root");
record("install without sudo is refused", { command: `apt install ./${basename(deb)}`, exit: refused.status, message: lines(refused.output).filter((line) => /^(E|Error):/.test(line)) });

const install = `sudo apt install -y ${userDeb}`.split(" ");
const installLog = asUser(install[0], install.slice(1)).output;
const afterInstall = snapshot();
const addedPackages = [...installedPackages()].filter((name) => !packagesBefore.has(name));
for (const file of files) require(existsSync(file), `${file} was not installed`);
const newPaths = added(before, afterInstall);
const owned = new Set(lines(exec("sh", ["-c", "cat /var/lib/dpkg/info/*.list"]).stdout));
// usrmerge: dpkg lists some files under /lib or /bin that resolve below /usr.
const listed = (path) => (owned.has(path) ? path : path.replace(/^\/usr/, ""));
const isOwned = (path) => owned.has(listed(path));
const newSetuid = newPaths.filter((path) => (afterInstall.get(path) & 0o6000) !== 0 && !lstatSync(path).isDirectory());
const mentioningKestral = (paths) => paths.filter((path) => lstatSync(path).isFile() && /kestral/i.test(path + readFileSync(path, "latin1")));
const generated = newPaths.filter((path) => !isOwned(path) && !packageManagerState.test(path));
record("install with sudo", {
  command: `sudo apt install ./${basename(deb)}`,
  kestral_files: files.length,
  dependency_packages: addedPackages.length - 1,
  // Caches that dependencies' own scripts generate; Kestral ships no scripts.
  generated_files: generated.length,
  generated_files_mentioning_kestral: mentioningKestral(generated),
  setuid_files_from_dependencies: newSetuid.map((path) => ({ path, package: exec("dpkg", ["-S", listed(path)]).stdout.split(":")[0] })),
  apt_notices: lines(installLog).filter((line) => /^(N|W|Notice|Warning):/.test(line)),
});
const missing = binaries.flatMap((path) => lines(exec("ldd", [path]).stdout).filter((line) => line.includes("not found")).map((line) => `${path}: ${line.trim()}`));
require(missing.length === 0, `declared dependencies are incomplete: ${missing}`);
record("declared dependencies resolve every shared library", binaries);

// Test tools come after that check so they cannot hide a missing dependency.
rmSync(`/etc/sudoers.d/${user}`);
// Ubuntu 26.04 renamed the WebKitGTK driver package.
const driverPackage = ["webkit2gtk-driver", "webkitgtk-webdriver"]
  .find((name) => /Candidate: \d/.test(exec("apt-cache", ["policy", name], { allowFailure: true }).stdout));
apt("install", "--no-install-recommends", "xvfb", "xauth", driverPackage, "gnome-keyring", "libsecret-tools",
  "dbus", "dbus-x11", "xdotool", "libgtk-3-bin", "fonts-dejavu-core");
require(asUser("sudo", ["-n", "apt", "--version"], { allowFailure: true }).status !== 0, "the desktop user must hold no sudo rights while Kestral runs");
record("Kestral runs without sudo rights", `sudo permission removed from ${user} before the first launch`);
checks.push(...journey("first"));

const menu = asUser("xvfb-run", ["-a", "dbus-run-session", "--", "sh", "-c",
  `gtk-launch Kestral && window=$(timeout 30 xdotool search --sync --onlyvisible --name '^Kestral$' | head -1) &&
   pid=$(xdotool getwindowpid "$window") && echo "opened $(readlink "/proc/$pid/exe") as $(stat -c %U "/proc/$pid")" && kill "$pid"`]);
// xvfb-run mixes unrelated session messages into its output.
require(menu.output.includes(`opened /usr/bin/kestral as ${user}`), `unexpected menu launch: ${menu.output}`);
record("desktop menu entry opens the Kestral window", { entry: "/usr/share/applications/Kestral.desktop", executable: "/usr/bin/kestral", process_user: user });

// Removal and purge must leave the user's data alone.
writeFileSync(`/etc/sudoers.d/${user}`, `${user} ALL=(root) NOPASSWD: /usr/bin/apt\n`, { mode: 0o440 });
const packagedDirectories = packaged.filter(({ mode, path }) => mode.startsWith("d") && /kestral/i.test(path)).map(({ path }) => path);
async function removal(command) {
  const data = { ...(await tree(profile)), ...(await tree(webviewData)) };
  const [program, ...args] = command.split(" ");
  asUser(program, args);
  const leftovers = [...files, ...packagedDirectories].filter((path) => existsSync(path));
  require(leftovers.length === 0, `${command} left ${leftovers}`);
  const retained = { ...(await tree(profile)), ...(await tree(webviewData)) };
  require(JSON.stringify(data) === JSON.stringify(retained), `${command} changed the user's profile`);
  record(command.replace(" -y", ""), {
    package_state: exec("dpkg-query", ["-W", "-f=${db:Status-Status}", "kestral"], { allowFailure: true }).stdout || "not known to dpkg",
    application_files_left: leftovers,
    retained_profile: { directories: [profile, webviewData], files: Object.keys(retained).length, unchanged: true },
  });
}
await removal("sudo apt remove -y kestral");

asUser(install[0], install.slice(1));
rmSync(`/etc/sudoers.d/${user}`);
checks.push(...journey("returning"));
writeFileSync(`/etc/sudoers.d/${user}`, `${user} ALL=(root) NOPASSWD: /usr/bin/apt\n`, { mode: 0o440 });
await removal("sudo apt purge -y kestral");

const stillNew = added(before, snapshot());
record("traces after purge", {
  kestral_named_paths: stillNew.filter((path) => /kestral/i.test(path)),
  generated_files_mentioning_kestral: mentioningKestral(generated.filter((path) => existsSync(path))),
  // apt keeps dependencies until the owner runs autoremove.
  dependency_packages_still_installed: addedPackages.filter((name) => name !== "kestral" && installedPackages().has(name)).length,
  mentions_in_package_manager_logs: lines(exec("grep", ["-rl", "kestral", "/var/log", "/var/lib/dpkg", "/var/lib/apt"], { allowFailure: true }).stdout),
});
asUser("rm", ["-r", profile, webviewData]);
require(!existsSync(profile) && !existsSync(webviewData), "the user could not delete the retained profile");
record("retained profile is deleted by the user without root", [profile, webviewData]);

await writeEvidence(join(output, `linux-deb-ubuntu-${os.VERSION_ID}.json`), "linux-deb", {
  result: "passed",
  artifact,
  run: runContext(),
  environment,
  root_boundaries: [
    { command: `sudo apt install ./${basename(deb)}`, reason: "unpacks the package below /usr and installs its dependencies" },
    { command: "sudo apt remove kestral", reason: "deletes the packaged files" },
    { command: "sudo apt purge kestral", reason: "same files as remove; the package has no system configuration" },
  ],
  checks,
  not_verified: [
    "A physical desktop with a compositor, GPU acceleration or a graphical software installer.",
    "Real provider accounts; the provider is a loopback fixture with a disposable credential.",
  ],
});
