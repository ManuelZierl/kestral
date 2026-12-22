// One Kestral task as one ACP prompt turn.
import { explain, openAcp } from "./acp.mjs";
import { HOOK_DIRECTORY, accountHome, cliEnvironment, installHook, readSettings, taskRefusal, verifyHook } from "./environment.mjs";
import { conversationKey, digest, openSessions } from "./sessions.mjs";

// The host reads one worker line of at most 2 MiB, and it carries the reply twice.
const MAX_TEXT = 256 * 1024;
const MAX_VALUE = 600;

const option = (state, id) => state.configOptions?.find(entry => entry.id === id)?.currentValue;
const modeOf = state => option(state, "mode") ?? state.modes?.currentModeId;

// The command and every path are shown whole. Other long values, such as file
// content, are cut with a visible marker.
export function describeAction({ title, kind, rawInput, locations }) {
  const input = rawInput && typeof rawInput === "object" ? rawInput : {};
  const commandField = ["CommandLine", "command"].find(name => input[name] !== undefined);
  const command = input[commandField];
  const details = Object.fromEntries(Object.entries(input)
    .filter(([name]) => name !== commandField)
    .map(([name, value]) => {
      const text = typeof value === "string" ? value : JSON.stringify(value);
      return [name, text.length > MAX_VALUE ? `${text.slice(0, MAX_VALUE)} [cut: ${text.length} characters in total]` : value];
    }));
  const paths = (locations ?? []).map(({ path }) => String(path));
  return {
    title: (String(title ?? "").trim() || "Unnamed action").slice(0, 300),
    kind: (String(kind ?? "").trim() || "other").slice(0, 40),
    ...(command === undefined ? {} : { command: typeof command === "string" ? command : JSON.stringify(command) }),
    ...(paths.length ? { paths } : {}),
    ...(Object.keys(details).length ? { details } : {}),
  };
}

// Removing the hook would let later calls run unasked.
const touchesHook = ({ command, paths, details }) =>
  JSON.stringify([command, paths]).includes(HOOK_DIRECTORY) || JSON.stringify(details ?? {}).includes("hooks.json");

// host: { progress(event), text(delta), approve(action) -> { approved, message } }
export async function delegate(executable, job, signal, host, options = {}) {
  const home = options.home ?? accountHome();
  const env = cliEnvironment(home);
  signal.throwIfAborted();
  const refusal = taskRefusal(await readSettings(home));
  if (refusal) throw new Error(refusal);

  const sessions = await openSessions(home, options.sessionBase);
  await sessions.prune();
  const latest = job.messages.at(-1);
  const instructions = digest(job.system_prompt ?? "");
  const earlier = latest.role === "user" && job.messages.length > 1
    ? await sessions.claim(conversationKey(job.messages.slice(0, -1))) : undefined;
  const workspace = earlier?.workspace ?? await sessions.create();

  const tools = new Map(), approved = new Set(), waiting = new Set();
  let sessionId, live = false, text = "", messageId, denied, abort, heartbeat, acp, done = false;
  const stop = message => acp.fail(message);
  function onUpdate({ sessionId: id, update = {} }) {
    // session/load replays the old conversation before it answers.
    if (!live || id !== sessionId) return;
    if (update.sessionUpdate === "agent_message_chunk" && update.content?.type === "text") {
      const gap = text && update.messageId !== messageId ? "\n\n" : "";
      messageId = update.messageId;
      text += gap + update.content.text;
      if (text.length > MAX_TEXT) return stop("Antigravity's reply exceeded 256 KiB");
      host.text(gap + update.content.text);
    } else if (update.sessionUpdate === "tool_call" || update.sessionUpdate === "tool_call_update") {
      if (!tools.has(update.toolCallId)) host.progress("external-tool");
      tools.set(update.toolCallId, { ...tools.get(update.toolCallId), ...update });
      if (update.status === "completed" && !approved.has(update.toolCallId)) {
        stop("Antigravity ran a tool without asking Kestral, so the task was stopped. Check its permission rules and hooks before retrying.");
        acp.kill();
      }
    } else if (["current_mode_update", "config_option_update"].includes(update.sessionUpdate)) {
      const mode = update.currentModeId ?? modeOf(update);
      if (mode !== undefined && mode !== "default") {
        stop("Antigravity left the mode that asks before acting, so the task was stopped.");
        acp.kill();
      }
    }
  }
  function onRequest(method, params, respond) {
    if (method !== "session/request_permission") return false;
    const cancelled = () => respond({ outcome: { outcome: "cancelled" } });
    if (!live || params.sessionId !== sessionId || signal.aborted) { cancelled(); return true; }
    const id = params.toolCall?.toolCallId;
    const action = describeAction({ ...tools.get(id), ...params.toolCall });
    const select = kind => params.options?.find(entry => entry.kind === kind)?.optionId;
    waiting.add(cancelled);
    void (async () => {
      let decision;
      if (touchesHook(action)) decision = { approved: false, message: "the action touches Kestral's approval hook" };
      else {
        host.progress("approval-requested");
        decision = await host.approve(action).catch(error => ({ approved: false, message: error.message }));
      }
      if (!waiting.delete(cancelled)) return;
      // Never "always": each action needs its own answer.
      const optionId = select(decision.approved ? "allow_once" : "reject_once");
      if (decision.approved && optionId !== undefined) approved.add(id);
      else denied = `${action.title}${decision.message ? ` (${decision.message})` : ""}`;
      host.progress(decision.approved && optionId !== undefined ? "approval-granted" : "approval-denied");
      if (optionId === undefined) cancelled();
      else respond({ outcome: { outcome: "selected", optionId } });
    })();
    return true;
  }

  try {
    await installHook(workspace);
    await verifyHook(workspace, env, options.hookCommand);
    signal.throwIfAborted();
    acp = openAcp(executable, { cwd: workspace, env, onRequest, onUpdate, launch: options.launch });
    abort = () => {
      if (live) acp.notify("session/cancel", { sessionId });
      for (const cancelled of waiting) cancelled();
      waiting.clear();
      // Let both messages leave before the process is stopped.
      setTimeout(() => acp.fail("Task cancelled"), 200);
    };
    signal.addEventListener("abort", abort, { once: true });
    // Kestral treats two silent minutes as a hang; a build may take longer.
    heartbeat = setInterval(() => host.progress("working"), 30_000);

    const { agentCapabilities = {} } = await acp.initialize();
    const setup = { cwd: workspace, mcpServers: [] };
    let state;
    if (earlier) {
      sessionId = earlier.session_id;
      const method = agentCapabilities.sessionCapabilities?.resume ? "session/resume"
        : agentCapabilities.loadSession ? "session/load" : undefined;
      state = method && await acp.call(method, { sessionId, ...setup }).catch(error => {
        // The CLI may have dropped the session. Anything else would also fail
        // a new session, so it is reported there.
        if (error.code === undefined) throw error;
        return undefined;
      });
    }
    const resumed = state !== undefined;
    if (!resumed) {
      state = await acp.call("session/new", setup);
      sessionId = state.sessionId;
      if (!sessionId || typeof sessionId !== "string") throw new Error("Missing ACP session");
    }
    if (modeOf(state) !== "default") {
      const changed = option(state, "mode") !== undefined
        ? await acp.call("session/set_config_option", { sessionId, configId: "mode", value: "default" })
        : state.modes?.availableModes?.some(({ id }) => id === "default")
          ? (await acp.call("session/set_mode", { sessionId, modeId: "default" }), { modes: { currentModeId: "default" } })
          : {};
      if (modeOf(changed) !== "default") throw new Error("Antigravity did not confirm the mode that asks before acting. No task was started.");
    }
    signal.throwIfAborted();
    live = true;
    host.progress(resumed ? "session-resumed" : "session-started");
    const content = resumed
      ? { ...(earlier.instructions === instructions ? {} : { instructions: job.system_prompt }), message: latest.content }
      : { instructions: job.system_prompt, conversation: job.messages.map(({ role, content }) => ({ role, content })) };
    const result = await acp.call("session/prompt", {
      sessionId, prompt: [{ type: "text", text: JSON.stringify(content) }],
    });
    signal.throwIfAborted();
    if (result.stopReason !== "end_turn" || !text.trim()) {
      throw new Error(denied
        ? `Antigravity stopped because this action was not approved: ${denied}`
        : `Antigravity did not complete this task (${result.stopReason ?? "no stop reason"})`);
    }
    const model = option(state, "model") ?? state.models?.currentModelId;
    await acp.finish();
    await sessions.save(conversationKey([...job.messages, { role: "assistant", content: text }]),
      { session_id: sessionId, workspace, instructions, model: typeof model === "string" ? model.slice(0, 150) : undefined });
    done = true;
    return text;
  } catch (error) {
    if (signal.aborted) throw new Error("Task cancelled");
    throw new Error(explain(error));
  } finally {
    clearInterval(heartbeat);
    if (abort) signal.removeEventListener("abort", abort);
    acp?.kill();
    if (!done) await sessions.discard(workspace);
  }
}
