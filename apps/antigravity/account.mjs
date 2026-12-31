// The owner's view of the CLI account. Every step is a documented command of
// the official CLI; Kestral never sees, stores or forwards its credentials.
import { spawn } from "node:child_process";
import { AcpError, openAcp } from "./acp.mjs";
import { accountHome, cliEnvironment, paidOverage, paidProvider, readSettings, taskRefusal } from "./environment.mjs";
import { openSessions } from "./sessions.mjs";

// Drop terminal codes, and addresses because Runs are kept.
const clean = (text, limit) => text
  .replace(/\u001b\[[0-9;?]*[A-Za-z]/g, "")
  .replace(/[^\S\n]+$/gm, "")
  .replace(/[\u0000-\u0009\u000b-\u001f\u007f-\u009f\u200e\u200f\u202a-\u202e\u2066-\u2069]/g, " ")
  .replace(/\S+@\S+/g, "[account]")
  .trim().slice(0, limit);

function runCli(executable, args, { env, timeout, launch = spawn, signal }) {
  return new Promise(resolve => {
    const child = launch(executable, args, { env, stdio: ["ignore", "pipe", "ignore"], windowsHide: true });
    const stop = () => child.kill();
    const timer = setTimeout(stop, timeout);
    signal?.addEventListener("abort", stop, { once: true });
    let output = "";
    const end = code => {
      clearTimeout(timer);
      signal?.removeEventListener("abort", stop);
      resolve({ code, output });
    };
    child.stdout.setEncoding("utf8").on("data", chunk => { if (output.length < 65536) output += chunk; });
    child.once("error", () => end(undefined));
    child.once("close", code => end(code));
  });
}

export async function accountStatus(executable, signal, options = {}) {
  const home = options.home ?? accountHome();
  const run = { env: cliEnvironment(home), launch: options.launch, signal };
  const settings = await readSettings(home);
  const login = await runCli(executable, ["login", "--status"], { ...run, timeout: 15_000 });
  signal.throwIfAborted();
  const state = login.code === 0 ? "signed-in" : login.code === 1 ? "signed-out" : "unknown";
  const status = { state, billing_source: "unknown", notes: [] };

  const sessions = await openSessions(home, options.sessionBase);
  const lastModel = await sessions.lastModel();
  if (typeof settings?.model === "string" && settings.model) status.model = `${settings.model.slice(0, 150)} (CLI setting)`;
  else if (lastModel) status.model = `${lastModel} (used by the last task)`;

  if (settings && paidProvider(settings)) {
    status.billing_source = "paid-usage";
    status.billing_detail = "The CLI is set to a Gemini API key (modelProvider), which is billed per use.";
  } else if (settings && paidOverage(settings)) {
    status.billing_source = "paid-usage";
    status.billing_detail = "Plan quota first, then AI credits (useG1Credits is on).";
  } else if (state === "signed-in") {
    const usage = await runCli(executable, ["usage"], { ...run, timeout: 25_000 });
    signal.throwIfAborted();
    const quota = usage.code === 0 ? clean(usage.output, 2000) : "";
    if (quota) status.quota = quota;
    if (settings && /\d\s*%|\b(left|remaining)\b/i.test(quota) && !/pay.as.you.go/i.test(quota)) {
      status.billing_source = "subscription-quota";
      status.billing_detail = "The CLI reports plan quota for this account. AI credit overage is off.";
    } else {
      status.billing_detail = "The CLI did not confirm plan quota. A Workspace or Google Cloud sign-in can be billed per use.";
    }
  }
  const refusal = taskRefusal(settings);
  if (refusal) status.notes.push(`Tasks are refused: ${refusal}`);
  if (state === "signed-in") status.notes.push("This login belongs to the CLI and is shared with every program that uses it on this computer account.");
  return status;
}

export async function connectAccount(executable, signal, options = {}) {
  const home = options.home ?? accountHome();
  const { root } = await openSessions(home, options.sessionBase);
  const acp = openAcp(executable, { cwd: root, env: cliEnvironment(home), launch: options.launch });
  const abort = () => { acp.fail("Sign-in cancelled"); acp.kill(); };
  signal.addEventListener("abort", abort, { once: true });
  try {
    signal.throwIfAborted();
    const { authMethods = [] } = await acp.initialize();
    // The only method Kestral ever requests. The others are billed per use.
    if (!authMethods.some(({ id }) => id === "oauth-personal")) {
      throw new Error("This CLI version does not offer Google account sign-in. Run agy login on the host.");
    }
    await acp.call("authenticate", { methodId: "oauth-personal" });
    await acp.finish();
  } catch (error) {
    if (error instanceof AcpError) throw new Error(`Sign-in did not finish: ${clean(error.message, 400)}`);
    throw error;
  } finally {
    signal.removeEventListener("abort", abort);
    acp.kill();
  }
  return accountStatus(executable, signal, options);
}

export async function disconnectAccount(executable, signal, options = {}) {
  const home = options.home ?? accountHome();
  const { code } = await runCli(executable, ["logout"],
    { env: cliEnvironment(home), launch: options.launch, signal, timeout: 20_000 });
  signal.throwIfAborted();
  if (code !== 0) throw new Error("The CLI could not sign out. Run agy logout on the host.");
  await (await openSessions(home, options.sessionBase)).prune(0);
  return accountStatus(executable, signal, options);
}
