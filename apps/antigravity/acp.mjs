// Agent Client Protocol v1 client over the official CLI's stdio.
import { spawn } from "node:child_process";

const MAX_LINE = 8 * 1024 * 1024;

export class AcpError extends Error {
  constructor({ code, message }) {
    super(String(message ?? "").slice(0, 2000));
    this.code = code;
  }
}

// Turn an ACP error into advice. A task is never retried or rerouted.
export function explain(error) {
  if (!(error instanceof AcpError)) return error.message;
  if (error.code === -32000) return "Antigravity is signed out. Connect it under Settings > Apps, or run agy login on the host.";
  if (error.code === 429 || /quota|rate.?limit|exhausted/i.test(error.message)) {
    return "Antigravity quota exhausted. Kestral did not retry or switch to another provider or API key.";
  }
  return `Antigravity refused this task (ACP ${error.code}). Check account eligibility and CLI settings.`;
}

export function openAcp(executable, { cwd, env, onRequest, onUpdate, launch = spawn }) {
  const child = launch(executable, ["acp", "--process-per-session", "--sandbox"], {
    cwd, env, stdio: ["pipe", "pipe", "ignore"], windowsHide: true,
  });
  const pending = new Map();
  let next = 0, buffered = "", failure;
  let exited;
  const exit = new Promise(resolve => { exited = resolve; });
  const fail = message => {
    failure ??= new Error(message);
    for (const { reject } of pending.values()) reject(failure);
    pending.clear();
  };
  const write = body => {
    if (!failure) child.stdin.write(JSON.stringify({ jsonrpc: "2.0", ...body }) + "\n");
  };
  child.once("error", () => { fail("Could not launch the configured Antigravity CLI"); exited(); });
  child.once("exit", () => { fail("Antigravity ended before completing the task"); exited(); });
  child.stdin.on("error", () => fail("Antigravity input unavailable"));
  child.stdout.on("error", () => fail("Antigravity output unavailable"));
  child.stdout.setEncoding("utf8");
  function receive({ id, method, params, error, result }) {
    if (method && id != null) {
      const respond = result => write({ id, result });
      if (!onRequest?.(method, params ?? {}, respond)) {
        write({ id, error: { code: -32601, message: "Client capability unavailable" } });
      }
    } else if (method === "session/update") onUpdate?.(params ?? {});
    else if (!method) {
      const call = pending.get(id);
      if (!call) return fail("Unexpected ACP response");
      pending.delete(id);
      if (error) call.reject(new AcpError(error)); else call.resolve(result ?? {});
    }
  }
  child.stdout.on("data", chunk => {
    if (failure) return;
    buffered += chunk;
    let line;
    while (!failure && (line = buffered.indexOf("\n")) !== -1) {
      const text = buffered.slice(0, line);
      buffered = buffered.slice(line + 1);
      try { receive(JSON.parse(text)); }
      catch { fail("Malformed ACP message"); }
    }
    if (buffered.length > MAX_LINE) fail("ACP message exceeded 8 MiB");
  });
  return {
    call: (method, params) => new Promise((resolve, reject) => {
      if (failure) return reject(failure);
      const id = ++next;
      pending.set(id, { resolve, reject });
      write({ id, method, params });
    }),
    notify: (method, params) => write({ method, params }),
    fail,
    async initialize() {
      const result = await this.call("initialize", {
        protocolVersion: 1, clientCapabilities: {}, clientInfo: { name: "Kestral", version: "0.2.0" },
      });
      if (result.protocolVersion !== 1) throw new Error("Unsupported ACP version");
      return result;
    },
    // End of input lets the CLI store the session; a kill would lose the turn.
    async finish() {
      child.stdin.end();
      let timer;
      await Promise.race([exit, new Promise(resolve => { timer = setTimeout(resolve, 3000); })]);
      clearTimeout(timer);
      child.kill();
    },
    kill: () => child.kill(),
  };
}
