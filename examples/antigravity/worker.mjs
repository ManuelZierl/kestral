// Kestral agent-worker protocol 2 to the official Antigravity CLI over ACP v1.
// The CLI owns its login, model and account policy.
import { createInterface } from "node:readline";
import { accountStatus, connectAccount, disconnectAccount } from "./account.mjs";
import { executable } from "./cli.mjs";
import { delegate } from "./task.mjs";

const emit = message => process.stdout.write(JSON.stringify(message) + "\n");
const account = {
  "agent.account-status": accountStatus,
  "agent.connect": connectAccount,
  "agent.disconnect": disconnectAccount,
};
const approvals = new Map();
let active;

async function runTask(job, signal) {
  const { request_id } = job;
  let next = 0;
  const text = await delegate(executable, job, signal, {
    progress: event => emit({ type: "agent-event", request_id, event }),
    text: delta => emit({ type: "text-delta", request_id, text: delta }),
    approve: action => new Promise(resolve => {
      const approval_id = `action-${++next}`;
      approvals.set(approval_id, resolve);
      emit({ type: "approval-request", request_id, approval_id, action });
    }),
  });
  emit({ type: "completed", request_id, text, finish_reason: "stop", turns: 1,
    transcript: [{ role: "assistant", content: text }] });
}

async function runAccount({ request_id, capability }, signal) {
  if (!Object.hasOwn(account, capability)) throw new Error(`Unsupported capability ${capability}`);
  emit({ type: "result", request_id, output: await account[capability](executable, signal) });
}

const input = createInterface({ input: process.stdin });
input.on("close", () => active?.controller.abort());
input.on("line", async line => {
  const message = JSON.parse(line);
  const { command, request_id } = message;
  if (command === "agent-run" || command === "invoke") {
    if (active) return emit({ type: "failed", request_id, code: "busy", message: "Another request is running" });
    const controller = new AbortController();
    active = { request_id, controller };
    try {
      await (command === "agent-run" ? runTask : runAccount)(message, controller.signal);
    } catch (error) {
      emit({ type: "failed", request_id, code: "antigravity", message: error.message });
    } finally {
      active = undefined;
      approvals.clear();
    }
  } else if (command === "approval-result") {
    const { approval_id, approved, message: reason } = message;
    approvals.get(approval_id)?.({ approved: approved === true, message: reason });
    approvals.delete(approval_id);
  } else if (command === "cancel") {
    if (active && message.target_request_id === active.request_id) active.controller.abort();
    emit({ type: "acknowledged", request_id, command: "cancel", target_request_id: message.target_request_id });
  } else if (command === "shutdown") {
    emit({ type: "acknowledged", request_id, command: "shutdown" });
    input.close();
    process.stdin.unref();
  }
});
emit({ type: "ready", protocol_version: 2 });
