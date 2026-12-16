// Kestral agent-worker v1 to Antigravity ACP v1. One new, disposable
// workspace per task. The CLI owns its own login, model and account policy.
import { spawn } from "node:child_process";
import { mkdtemp, rm } from "node:fs/promises";
import { homedir, tmpdir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { pathToFileURL } from "node:url";

const emit = message => process.stdout.write(JSON.stringify(message) + "\n");
const MAX_BYTES = 2 * 1024 * 1024;
export function cliEnvironment() {
  const home = homedir();
  if (!home) throw new Error("Cannot locate the CLI account home");
  return process.platform === "win32"
    ? { USERPROFILE: home, SystemRoot: process.env.SystemRoot, APPDATA: join(home, "AppData", "Roaming"), LOCALAPPDATA: join(home, "AppData", "Local") }
    : { HOME: home };
}

export async function delegate(executable, job, signal, progress, launch = spawn) {
  const cwd = await mkdtemp(join(tmpdir(), "kestral-acp-"));
  let child, abort;
  try {
    signal.throwIfAborted();
    child = launch(executable, ["acp", "--process-per-session", "--sandbox"], {
      cwd, env: cliEnvironment(), stdio: ["pipe", "pipe", "ignore"], windowsHide: true,
    });
    return await new Promise((resolve, reject) => {
      let sessionId, text = "", buffered = "", received = 0, expected = 1;
      const send = body => child.stdin.write(JSON.stringify({ jsonrpc: "2.0", ...body }) + "\n");
      const fail = message => reject(new Error(message));
      abort = () => {
        if (sessionId) send({ method: "session/cancel", params: { sessionId } });
        fail("Task cancelled");
      };
      signal.addEventListener("abort", abort, { once: true });
      child.once("error", () => fail("Could not launch the configured Antigravity CLI"));
      child.once("exit", () => fail("Antigravity ended before completing the task"));
      child.stdin.on("error", () => fail("Antigravity input unavailable"));
      child.stdout.on("error", () => fail("Antigravity output unavailable"));
      child.stdout.setEncoding("utf8");
      function receive(message) {
        const { id, method, params, error, result } = message;
        if (method === "session/request_permission" && id != null) {
          progress("permission-denied");
          return send({ id, result: { outcome: { outcome: "cancelled" } } });
        }
        if (method && id != null) return send({ id, error: { code: -32601, message: "Client capability unavailable" } });
        if (method === "session/update" && sessionId && params.sessionId === sessionId) {
          const update = params.update;
          if (update.sessionUpdate === "agent_message_chunk" && update.content?.type === "text") {
            text += update.content.text;
            progress("responding");
          } else if (update.sessionUpdate === "tool_call") progress("external-tool");
          return;
        }
        if (method) return;
        if (id !== expected) return fail("Unexpected ACP response");
        if (error) {
          if (error.code === -32000) return fail("Sign in with agy acp --login on the host");
          if (/quota|rate limit|exhausted/i.test(error.message)) return fail("Antigravity quota exhausted");
          return fail(`Antigravity refused this task (ACP ${error.code}). Check account eligibility and CLI settings.`);
        }
        if (id === 1) {
          if (result.protocolVersion !== 1) return fail("Unsupported ACP version");
          expected = 2;
          return send({ id: 2, method: "session/new", params: { cwd, mcpServers: [] } });
        }
        if (id === 2) {
          sessionId = result.sessionId;
          if (!sessionId || typeof sessionId !== "string") return fail("Missing ACP session");
          expected = 3;
          const prompt = [{ type: "text", text: JSON.stringify({
            instructions: job.system_prompt, conversation: job.messages.map(({ role, content }) => ({ role, content })),
          }) }];
          return send({ id: 3, method: "session/prompt", params: { sessionId, prompt } });
        }
        if (result.stopReason !== "end_turn" || !text.trim()) return fail("Antigravity did not complete this task");
        resolve(text);
      }
      child.stdout.on("data", chunk => {
        received += Buffer.byteLength(chunk);
        if (received > MAX_BYTES) return fail("ACP response exceeded 2 MiB");
        buffered += chunk;
        let line;
        while ((line = buffered.indexOf("\n")) !== -1) {
          try { receive(JSON.parse(buffered.slice(0, line))); }
          catch { return fail("Malformed ACP message"); }
          buffered = buffered.slice(line + 1);
        }
      });
      send({ id: 1, method: "initialize", params: { protocolVersion: 1, clientCapabilities: {}, clientInfo: { name: "Kestral", version: "0.1.0" } } });
    });
  } finally {
    if (abort) signal.removeEventListener("abort", abort);
    child?.kill();
    await rm(cwd, { force: true, recursive: true });
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const { executable } = await import("./cli.mjs");
  const input = createInterface({ input: process.stdin });
  let active;
  input.on("close", () => active?.controller.abort());
  input.on("line", async line => {
    const job = JSON.parse(line);
    const request_id = job.request_id;
    if (job.command === "agent-run") {
      if (active) return emit({ type: "failed", request_id, code: "busy", message: "Another task is running" });
      const controller = new AbortController();
      active = { request_id, controller };
      try {
        const text = await delegate(executable, job, controller.signal,
          event => emit({ type: "agent-event", request_id, event }));
        emit({ type: "completed", request_id, text, finish_reason: "stop", turns: 1,
          transcript: [{ role: "assistant", content: text }] });
      } catch (error) {
        emit({ type: "failed", request_id, code: "antigravity", message: error.message });
      } finally { active = undefined; }
    } else if (job.command === "cancel") {
      if (active && job.target_request_id === active.request_id) active.controller.abort();
      emit({ type: "acknowledged", request_id, command: "cancel", target_request_id: job.target_request_id });
    } else if (job.command === "shutdown") {
      emit({ type: "acknowledged", request_id, command: "shutdown" });
      input.close();
      process.stdin.unref();
    }
  });
  emit({ type: "ready", protocol_version: 1 });
}
