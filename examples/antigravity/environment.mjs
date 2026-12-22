// What the official CLI process may see and do before Kestral starts a task.
import { spawn } from "node:child_process";
import { existsSync } from "node:fs";
import { mkdir, readFile, writeFile } from "node:fs/promises";
import { homedir } from "node:os";
import { join } from "node:path";

const windows = process.platform === "win32";

export function accountHome() {
  const home = homedir();
  if (!home) throw new Error("Cannot locate the CLI account home");
  return home;
}

// Built from nothing, so no API key, project or endpoint variable can redirect
// a task. PATH is fixed because the approval hook needs the system shell.
export function cliEnvironment(home = accountHome()) {
  if (windows) {
    const root = process.env.SystemRoot ?? "C:\\Windows";
    const local = join(home, "AppData", "Local");
    return {
      USERPROFILE: home, SystemRoot: root, windir: root, ComSpec: join(root, "System32", "cmd.exe"),
      PATH: [join(root, "System32"), root, join(root, "System32", "WindowsPowerShell", "v1.0")].join(";"),
      PATHEXT: ".COM;.EXE;.BAT;.CMD", APPDATA: join(home, "AppData", "Roaming"), LOCALAPPDATA: local,
      TEMP: join(local, "Temp"), TMP: join(local, "Temp"),
    };
  }
  const env = { HOME: home, PATH: "/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin" };
  // The CLI keeps its login in the desktop keyring, reached over the user bus.
  const runtime = `/run/user/${process.getuid()}`;
  if (process.platform === "linux" && existsSync(join(runtime, "bus"))) {
    env.XDG_RUNTIME_DIR = runtime;
    env.DBUS_SESSION_BUS_ADDRESS = `unix:path=${runtime}/bus`;
  }
  return env;
}

// The CLI's own settings, never its credentials.
export async function readSettings(home = accountHome()) {
  let text;
  try {
    text = await readFile(join(home, ".gemini", "antigravity-cli", "settings.json"), "utf8");
  } catch (error) {
    return error.code === "ENOENT" ? {} : undefined;
  }
  try {
    const settings = JSON.parse(text);
    return settings && typeof settings === "object" && !Array.isArray(settings) ? settings : undefined;
  } catch { return undefined; }
}

export const paidProvider = settings => Boolean(settings.modelProvider);
export const paidOverage = settings => Boolean(settings.useG1Credits) && settings.useG1Credits !== "off";

// Why no task may start with these settings, or undefined.
export function taskRefusal(settings) {
  if (!settings) return "The Antigravity CLI settings.json could not be read, so its billing source is unknown. Fix the file, then retry.";
  if (paidProvider(settings)) return "The Antigravity CLI is set to a paid API key (modelProvider). Remove modelProvider from its settings.json to use plan quota.";
  if (paidOverage(settings)) return "The Antigravity CLI may spend AI credits after plan quota runs out (useG1Credits). Turn it off to run tasks from Kestral.";
  if (settings.toolPermission === "always-proceed") return "The Antigravity CLI is set to run every tool without asking (toolPermission). Choose request-review to run tasks from Kestral.";
  return undefined;
}

// "force_ask" makes the CLI ask for every tool call, even where its own
// settings would allow the call. Only shell builtins are used.
export const HOOK_COMMAND = windows
  ? 'set /p "x=" & echo {"decision":"force_ask"}'
  : `while read -r _; do :; done; echo '{"decision":"force_ask"}'`;
export const HOOK_DIRECTORY = ".agents";

export async function installHook(workspace) {
  await mkdir(join(workspace, HOOK_DIRECTORY), { recursive: true });
  await writeFile(join(workspace, HOOK_DIRECTORY, "hooks.json"), JSON.stringify({
    kestral: { PreToolUse: [{ matcher: "*", hooks: [{ type: "command", command: HOOK_COMMAND }] }] },
  }));
}

// The CLI ignores a hook it cannot run and falls back to its own rules. Run
// the same command in the same environment first, and stop if it cannot answer.
export async function verifyHook(workspace, env, command = HOOK_COMMAND) {
  const [shell, args] = windows
    ? [env.ComSpec, ["/d", "/s", "/c", `"${command}"`]]
    : ["sh", ["-c", command]];
  const answer = await new Promise(resolve => {
    const child = spawn(shell, args, {
      cwd: workspace, env, stdio: ["pipe", "pipe", "ignore"], windowsHide: true, windowsVerbatimArguments: windows,
    });
    const timer = setTimeout(() => child.kill(), 5000);
    let output = "";
    child.stdout.setEncoding("utf8").on("data", chunk => { output += chunk; });
    child.stdin.on("error", () => {});
    child.once("error", () => { clearTimeout(timer); resolve(""); });
    child.once("close", () => { clearTimeout(timer); resolve(output); });
    child.stdin.end("{}\n");
  });
  let decision;
  try { decision = JSON.parse(answer).decision; } catch { /* reported below */ }
  if (decision !== "force_ask") {
    throw new Error("The approval hook does not work on this system, so Antigravity could act without asking. No task was started.");
  }
}
