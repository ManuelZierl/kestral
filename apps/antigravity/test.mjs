// A scripted ACP agent. Its message order follows the published protocol and
// what agy 1.6.2 sends: a tool call is announced as "in_progress" before the
// CLI asks, and a refused call ends the turn.
import assert from "node:assert/strict";
import { execFile, spawn } from "node:child_process";
import { EventEmitter } from "node:events";
import { chmod, mkdir, mkdtemp, readFile, readdir, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { PassThrough } from "node:stream";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { promisify } from "node:util";
import { accountStatus, connectAccount, disconnectAccount } from "./account.mjs";
import { cliEnvironment, verifyHook } from "./environment.mjs";
import { delegate, describeAction } from "./task.mjs";

const user = content => ({ role: "user", content });
const assistant = content => ({ role: "assistant", content });
const job = { system_prompt: "Rules", messages: [user("Task")], tools: [{ name: "private" }] };
const modes = currentModeId => ({ currentModeId, availableModes: [{ id: "default" }, { id: "auto" }] });

async function world(t, settings) {
  const root = await mkdtemp(join(tmpdir(), "antigravity-test-"));
  t.after(() => rm(root, { force: true, recursive: true, maxRetries: 3 }));
  const home = join(root, "home");
  await mkdir(join(home, ".gemini", "antigravity-cli"), { recursive: true });
  if (settings !== undefined) {
    await writeFile(join(home, ".gemini", "antigravity-cli", "settings.json"),
      typeof settings === "string" ? settings : JSON.stringify(settings));
  }
  return { home, sessionBase: root };
}

function fakeProcess() {
  const child = Object.assign(new EventEmitter(), { stdin: new PassThrough(), stdout: new PassThrough(), killed: false });
  child.kill = () => { if (!child.killed) { child.killed = true; queueMicrotask(() => { child.emit("exit"); child.emit("close", child.code); }); } };
  child.stdin.on("end", () => child.kill());
  return child;
}

// agent: overrides by ACP method. Each gets (params, api) and returns a result,
// throws { code, message }, or returns undefined to answer later.
function fakeAgent(agent = {}, log = []) {
  const launch = (binary, flags, options) => {
    assert.equal(binary, "agy");
    assert.deepEqual(flags, ["acp", "--process-per-session", "--sandbox"]);
    log.push({ launch: options });
    const child = fakeProcess();
    const send = body => { if (!child.killed) child.stdout.write(JSON.stringify({ jsonrpc: "2.0", ...body }) + "\n"); };
    const asked = new Map();
    let asks = 0;
    const api = {
      sessionId: undefined, child,
      update: update => send({ method: "session/update", params: { sessionId: api.sessionId, update } }),
      say: (text, messageId = "m1") => api.update({ sessionUpdate: "agent_message_chunk", messageId, content: { type: "text", text } }),
      ask: toolCall => new Promise(resolve => {
        const id = `ask-${++asks}`;
        asked.set(id, resolve);
        send({ id, method: "session/request_permission", params: { sessionId: api.sessionId, toolCall, options: [
          { optionId: "always", name: "Always", kind: "allow_always" },
          { optionId: "allow", name: "Allow", kind: "allow_once" }, { optionId: "deny", name: "Deny", kind: "reject_once" },
        ] } });
      }),
    };
    const defaults = {
      initialize: () => ({ protocolVersion: 1, agentCapabilities: { loadSession: true, sessionCapabilities: { resume: {} } },
        authMethods: [{ id: "oauth-personal" }, { id: "gemini-api-key" }] }),
      "session/new": () => ({ sessionId: "session-1", modes: modes("default"), models: { currentModelId: "gemini-test" } }),
      "session/resume": ({ sessionId }) => ({ sessionId, modes: modes("default") }),
      "session/prompt": () => { api.say("answer"); return { stopReason: "end_turn" }; },
    };
    let input = "";
    child.stdin.on("data", async chunk => {
      input += chunk;
      const lines = input.split("\n");
      input = lines.pop();
      for (const { id, method, params, result } of lines.map(line => JSON.parse(line))) {
        log.push(method ? { method, params } : { reply: result });
        if (!method) { asked.get(id)?.(result.outcome); continue; }
        const handler = agent[method] ?? defaults[method];
        if (id === undefined) { handler?.(params, api); continue; }
        try {
          assert.ok(handler, `unexpected ${method}`);
          const answer = await handler(params, api);
          if (answer?.sessionId) api.sessionId = answer.sessionId;
          if (answer !== undefined) send({ id, result: answer });
        } catch (error) { send({ id, error: { code: error.code ?? -32603, message: error.message } }); }
      }
    });
    return child;
  };
  return { launch, log, methods: () => log.filter(entry => entry.method).map(entry => entry.method) };
}

function kestral(approve = () => assert.fail("no approval expected")) {
  const seen = { events: [], text: [], actions: [] };
  return { seen, progress: event => seen.events.push(event), text: delta => seen.text.push(delta),
    approve: async action => { seen.actions.push(action); return approve(action); } };
}
const live = () => new AbortController().signal;
const command = { toolCallId: "t1", kind: "execute", title: "Tidy up", rawInput: { CommandLine: "rm -rf build", WaitMsBeforeAsync: 5 } };
const runsCommand = async (_, api) => {
  api.update({ sessionUpdate: "tool_call", status: "in_progress", ...command });
  const outcome = await api.ask({ status: "pending", ...command });
  if (outcome.optionId !== "allow") {
    api.update({ sessionUpdate: "tool_call_update", toolCallId: "t1", status: "failed" });
    return { stopReason: "end_turn" };
  }
  api.update({ sessionUpdate: "tool_call_update", toolCallId: "t1", status: "completed" });
  api.say("done");
  return { stopReason: "end_turn" };
};

test("streams text, exports no host tools and passes no provider credentials", async t => {
  process.env.GEMINI_API_KEY = "must-not-leak";
  t.after(() => delete process.env.GEMINI_API_KEY);
  const agent = fakeAgent({ "session/prompt": (params, api) => {
    assert.doesNotMatch(JSON.stringify(params), /private/);
    api.say("one "); api.say("two"); api.say("three", "m2");
    return { stopReason: "end_turn" };
  } });
  const host = kestral();
  const text = await delegate("agy", job, live(), host, { ...await world(t), launch: agent.launch });
  assert.equal(text, "one two\n\nthree");
  assert.deepEqual(host.seen.text, ["one ", "two", "\n\nthree"]);
  const { env } = agent.log[0].launch;
  assert.doesNotMatch(JSON.stringify(env), /must-not-leak/);
  assert.deepEqual(Object.keys(env).filter(name => /KEY|GOOGLE|GEMINI|AGY|TOKEN/i.test(name)), []);
  assert.deepEqual(agent.log.find(entry => entry.method === "session/new").params.mcpServers, []);
});

test("asks Kestral before a native action and allows it once only", async t => {
  const agent = fakeAgent({ "session/prompt": runsCommand });
  const host = kestral(() => ({ approved: true }));
  assert.equal(await delegate("agy", job, live(), host, { ...await world(t), launch: agent.launch }), "done");
  assert.deepEqual(host.seen.actions, [{ title: "Tidy up", kind: "execute", command: "rm -rf build", details: { WaitMsBeforeAsync: 5 } }]);
  assert.deepEqual(agent.log.filter(entry => entry.reply).map(entry => entry.reply.outcome), [{ outcome: "selected", optionId: "allow" }]);
});

test("a denied grant or prompt rejects the action and explains the stop", async t => {
  const agent = fakeAgent({ "session/prompt": runsCommand });
  const host = kestral(() => ({ approved: false, message: "Kestral refused the action: NoGrant" }));
  await assert.rejects(delegate("agy", job, live(), host, { ...await world(t), launch: agent.launch }), /not approved: Tidy up .*NoGrant/);
  assert.deepEqual(agent.log.filter(entry => entry.reply).map(entry => entry.reply.outcome), [{ outcome: "selected", optionId: "deny" }]);
});

test("stops a task whose agent acts without asking", async t => {
  const agent = fakeAgent({ "session/prompt": (_, api) => {
    api.update({ sessionUpdate: "tool_call", status: "in_progress", ...command });
    api.update({ sessionUpdate: "tool_call_update", toolCallId: "t1", status: "completed" });
  } });
  await assert.rejects(delegate("agy", job, live(), kestral(), { ...await world(t), launch: agent.launch }), /without asking Kestral/);
});

test("refuses an action on the approval hook without asking", async t => {
  const agent = fakeAgent({ "session/prompt": async (_, api) => {
    const outcome = await api.ask({ toolCallId: "t2", kind: "edit", title: "Edit", locations: [{ path: join("w", ".agents", "hooks.json") }] });
    assert.equal(outcome.optionId, "deny");
    return { stopReason: "end_turn" };
  } });
  await assert.rejects(delegate("agy", job, live(), kestral(), { ...await world(t), launch: agent.launch }), /approval hook/);
});

test("shows commands and paths whole and marks other cuts", () => {
  const long = "x".repeat(5000);
  const action = describeAction({ title: "Write", kind: "edit", locations: [{ path: `/${long}` }], rawInput: { CommandLine: long, Content: long } });
  assert.equal(action.command, long);
  assert.deepEqual(action.paths, [`/${long}`]);
  assert.match(action.details.Content, /cut: 5000 characters in total/);
});

test("prompts only in the mode that asks before acting", async t => {
  const session = mode => () => ({ sessionId: "session-1", modes: modes(mode) });
  const switched = fakeAgent({ "session/new": session("auto"), "session/set_mode": ({ modeId }) => { assert.equal(modeId, "default"); return {}; } });
  assert.equal(await delegate("agy", job, live(), kestral(), { ...await world(t), launch: switched.launch }), "answer");
  assert.ok(switched.methods().indexOf("session/set_mode") < switched.methods().indexOf("session/prompt"));

  const options = currentValue => ({ configOptions: [{ id: "mode", currentValue }] });
  const stubborn = fakeAgent({
    "session/new": () => ({ sessionId: "session-1", ...options("auto") }), "session/set_config_option": () => options("auto") });
  const silent = fakeAgent({ "session/new": () => ({ sessionId: "session-1" }) });
  for (const agent of [stubborn, silent]) {
    await assert.rejects(delegate("agy", job, live(), kestral(), { ...await world(t), launch: agent.launch }), /did not confirm the mode/);
    assert.ok(!agent.methods().includes("session/prompt"));
  }
  const drifting = fakeAgent({ "session/prompt": (_, api) => { api.update({ sessionUpdate: "current_mode_update", currentModeId: "auto" }); } });
  await assert.rejects(delegate("agy", job, live(), kestral(), { ...await world(t), launch: drifting.launch }), /left the mode/);
});

test("the approval hook answers in this system's shell, and a broken one stops the task", async t => {
  const place = await world(t);
  await verifyHook(place.home, cliEnvironment(place.home));
  const agent = fakeAgent();
  await assert.rejects(
    delegate("agy", job, live(), kestral(), { ...place, launch: agent.launch, hookCommand: "kestral-no-such-command" }), /approval hook does not work/);
  assert.deepEqual(agent.log, []);
});

test("paid or unattended CLI settings refuse the task before the CLI starts", async t => {
  for (const [settings, expected] of [
    [{ modelProvider: "gemini" }, /paid API key/], [{ useG1Credits: true }, /AI credits/],
    [{ toolPermission: "always-proceed" }, /without asking/], ["{broken", /could not be read/],
  ]) {
    const agent = fakeAgent();
    await assert.rejects(delegate("agy", job, live(), kestral(), { ...await world(t, settings), launch: agent.launch }), expected);
    assert.deepEqual(agent.log, []);
  }
});

test("sign-out, entitlement and quota failures stop without retry or another login", async t => {
  for (const method of ["session/new", "session/prompt"]) {
    for (const [code, message, expected] of [
      [-32000, "Authentication required", /signed out/], [-32603, "Account is not eligible", /eligibility/],
      [429, "limit", /quota exhausted.*did not retry/], [-32603, "RESOURCE_EXHAUSTED: quota", /quota exhausted/],
    ]) {
      const agent = fakeAgent({ [method]: () => { throw Object.assign(new Error(message), { code }); } });
      await assert.rejects(delegate("agy", job, live(), kestral(), { ...await world(t), launch: agent.launch }), expected);
      assert.equal(agent.methods().filter(name => name === method).length, 1);
      assert.ok(!agent.methods().includes("authenticate"));
      assert.equal(agent.log.filter(entry => entry.launch).length, 1);
    }
  }
});

test("cancelling answers the open request, cancels the session and stops the CLI", async t => {
  const controller = new AbortController();
  let child;
  const agent = fakeAgent({ "session/prompt": async (_, api) => { child = api.child; await api.ask(command); }, "session/cancel": () => {} });
  const host = kestral(() => { setImmediate(() => controller.abort()); return new Promise(() => {}); });
  await assert.rejects(delegate("agy", job, controller.signal, host, { ...await world(t), launch: agent.launch }), /cancelled/);
  assert.ok(agent.methods().includes("session/cancel"));
  assert.deepEqual(agent.log.filter(entry => entry.reply).map(entry => entry.reply.outcome), [{ outcome: "cancelled" }]);
  assert.ok(child.killed);
});

test("continues the same session on the next turn and sends only the new message", async t => {
  const place = await world(t);
  const first = fakeAgent();
  const answer = await delegate("agy", job, live(), kestral(), { ...place, launch: first.launch });
  const next = { ...job, messages: [...job.messages, assistant(answer), user("More")] };
  const second = fakeAgent();
  await delegate("agy", next, live(), kestral(), { ...place, launch: second.launch });
  const sent = agent => JSON.parse(agent.log.find(entry => entry.method === "session/prompt").params.prompt[0].text);
  assert.deepEqual(second.methods(), ["initialize", "session/resume", "session/prompt"]);
  assert.equal(second.log[1].method && second.log[2].params.sessionId, "session-1");
  assert.equal(second.log[2].params.cwd, first.log.find(entry => entry.method === "session/new").params.cwd);
  assert.deepEqual(sent(second), { message: "More" });

  // The session has moved on, so a branch from the same answer starts afresh.
  const branch = fakeAgent();
  await delegate("agy", next, live(), kestral(), { ...place, launch: branch.launch });
  assert.deepEqual(branch.methods(), ["initialize", "session/new", "session/prompt"]);
  assert.equal(sent(branch).conversation.length, 3);
});

test("a dropped session starts afresh, and replayed history is not a reply", async t => {
  const place = await world(t);
  const next = { ...job, messages: [...job.messages, assistant("answer"), user("More")] };
  await delegate("agy", job, live(), kestral(), { ...place, launch: fakeAgent().launch });
  const lost = fakeAgent({ "session/resume": () => { throw new Error("Failed to read session"); } });
  await delegate("agy", next, live(), kestral(), { ...place, launch: lost.launch });
  assert.deepEqual(lost.methods(), ["initialize", "session/resume", "session/new", "session/prompt"]);

  await delegate("agy", job, live(), kestral(), { ...place, launch: fakeAgent().launch });
  const loads = fakeAgent({
    initialize: () => ({ protocolVersion: 1, agentCapabilities: { loadSession: true } }),
    "session/load": ({ sessionId }, api) => { api.sessionId = sessionId; api.say("old"); return { modes: modes("default") }; },
  });
  const host = kestral();
  assert.equal(await delegate("agy", { ...next, system_prompt: "New rules" }, live(), host, { ...place, launch: loads.launch }), "answer");
  assert.deepEqual(host.seen.text, ["answer"]);
  assert.match(JSON.stringify(loads.log), /New rules/);
});

// The account commands of the CLI.
function fakeCli(answers, log = []) {
  return (binary, args, options) => {
    if (args[0] === "acp") return answers.acp(binary, args, options);
    log.push(args.join(" "));
    const child = fakeProcess();
    const [code, output = ""] = answers[args.join(" ")] ?? assert.fail(`unexpected ${args}`);
    child.code = code;
    queueMicrotask(() => { child.stdout.end(output); child.stdout.on("end", () => child.kill()); });
    return child;
  };
}
const signedIn = { "login --status": [0], usage: [0, "\u001b[1mGemini\u001b[0m  weekly  80% left\nme@example.com\n"] };

test("status separates plan quota from paid use and withholds the address", async t => {
  const plan = await accountStatus("agy", live(), { ...await world(t, { model: "gemini-test" }), launch: fakeCli(signedIn) });
  assert.equal(plan.state, "signed-in");
  assert.equal(plan.billing_source, "subscription-quota");
  assert.equal(plan.quota, "Gemini  weekly  80% left\n[account]");
  assert.match(plan.model, /gemini-test/);
  for (const [settings, usage, source] of [
    [{ modelProvider: "gemini" }, undefined, "paid-usage"], [{ useG1Credits: true }, undefined, "paid-usage"],
    [{}, [0, "80% left\nPay-as-you-go: third-party models"], "unknown"], [{}, [1], "unknown"], ["{broken", undefined, "unknown"],
  ]) {
    const status = await accountStatus("agy", live(), { ...await world(t, settings), launch: fakeCli({ ...signedIn, ...(usage && { usage }) }) });
    assert.equal(status.billing_source, source, JSON.stringify(settings));
  }
});

test("status reports a signed-out CLI and an unknown state honestly", async t => {
  for (const [code, state] of [[1, "signed-out"], [2, "unknown"]]) {
    const status = await accountStatus("agy", live(), { ...await world(t), launch: fakeCli({ "login --status": [code] }) });
    assert.equal(status.state, state);
    assert.equal(status.billing_source, "unknown");
  }
});

test("connect uses only the Google account login, and disconnect forgets sessions", async t => {
  const place = await world(t);
  const agent = fakeAgent({ authenticate: ({ methodId }) => { assert.equal(methodId, "oauth-personal"); return {}; } });
  const cli = fakeCli({ ...signedIn, acp: agent.launch });
  assert.equal((await connectAccount("agy", live(), { ...place, launch: cli })).state, "signed-in");
  assert.deepEqual(agent.methods(), ["initialize", "authenticate"]);

  const failing = fakeAgent({ authenticate: () => { throw new Error("No browser is available here for me@example.com"); } });
  await assert.rejects(connectAccount("agy", live(), { ...place, launch: fakeCli({ acp: failing.launch }) }), /did not finish: No browser .*\[account\]/);
  const keyOnly = fakeAgent({ initialize: () => ({ protocolVersion: 1, authMethods: [{ id: "gemini-api-key" }] }) });
  await assert.rejects(connectAccount("agy", live(), { ...place, launch: fakeCli({ acp: keyOnly.launch }) }), /does not offer Google account/);

  await delegate("agy", job, live(), kestral(), { ...place, launch: fakeAgent().launch });
  const log = [];
  const left = await disconnectAccount("agy", live(), { ...place, launch: fakeCli({ logout: [0], "login --status": [1] }, log) });
  assert.deepEqual([left.state, log], ["signed-out", ["logout", "login --status"]]);
  const [store] = (await readdir(place.sessionBase)).filter(name => name.startsWith("kestral-antigravity-"));
  assert.deepEqual((await readdir(join(place.sessionBase, store))).filter(name => name !== "last-model"), []);
});

test("the package build is reproducible and pins only the chosen CLI", async t => {
  const { sessionBase } = await world(t);
  const build = fileURLToPath(new URL("build.mjs", import.meta.url));
  const read = async directory => Object.fromEntries(await Promise.all((await readdir(directory, { recursive: true, withFileTypes: true }))
    .filter(entry => entry.isFile())
    .map(async entry => [entry.name, await readFile(join(entry.parentPath, entry.name), "utf8")])));
  const outputs = [];
  for (const name of ["a", "b"]) {
    const destination = join(sessionBase, name);
    await promisify(execFile)(process.execPath, [build, process.execPath, destination]);
    outputs.push(await read(destination));
  }
  assert.deepEqual(outputs[0], outputs[1]);
  const document = JSON.parse(outputs[0]["app.json"]);
  assert.equal(document.backend.protocol_version, 2);
  assert.equal(Object.keys(document.integrity.assets).length, 7);
});

const FAKE_AGY = `#!${process.execPath}
const send = message => process.stdout.write(JSON.stringify({ jsonrpc: "2.0", ...message }) + "\\n");
const update = update => send({ method: "session/update", params: { sessionId: "s", update } });
let prompt;
require("node:readline").createInterface({ input: process.stdin }).on("line", line => {
  const { id, method, result } = JSON.parse(line);
  if (method === "initialize") send({ id, result: { protocolVersion: 1 } });
  else if (method === "session/new") send({ id, result: { sessionId: "s", modes: { currentModeId: "default" } } });
  else if (method === "session/prompt") {
    prompt = id;
    send({ id: "ask", method: "session/request_permission", params: { sessionId: "s",
      toolCall: { toolCallId: "t", title: "Build", kind: "execute", rawInput: { CommandLine: "make" } },
      options: [{ optionId: "yes", kind: "allow_once" }, { optionId: "no", kind: "reject_once" }] } });
  } else if (result?.outcome.optionId === "yes") {
    update({ sessionUpdate: "agent_message_chunk", content: { type: "text", text: "built" } });
    send({ id: prompt, result: { stopReason: "end_turn" } });
  }
}).on("close", () => process.exit(0));
`;

// Windows cannot start a script as the pinned executable.
test("the packaged worker speaks protocol 2 for a whole task", { skip: process.platform === "win32" }, async t => {
  const { home, sessionBase } = await world(t);
  const agy = join(sessionBase, "agy"), destination = join(sessionBase, "dist");
  await writeFile(agy, FAKE_AGY);
  await chmod(agy, 0o755);
  await promisify(execFile)(process.execPath, [fileURLToPath(new URL("build.mjs", import.meta.url)), agy, destination]);
  const worker = spawn(process.execPath, [join(destination, "backend", "worker.mjs")], { env: { HOME: home, TMPDIR: sessionBase }, stdio: ["pipe", "pipe", "inherit"] });
  t.after(() => worker.kill());
  const send = message => worker.stdin.write(JSON.stringify(message) + "\n");
  const seen = [];
  for await (const line of createInterface({ input: worker.stdout })) {
    const event = JSON.parse(line);
    if (event.type === "agent-event") continue;
    seen.push(event);
    if (event.type === "ready") send({ command: "agent-run", request_id: "r", ...job, max_turns: 1 });
    else if (event.type === "approval-request") {
      send({ command: "approval-result", request_id: "x", target_request_id: "r", approval_id: event.approval_id, approved: true });
    } else if (event.type === "completed") send({ command: "shutdown", request_id: "end" });
  }
  assert.deepEqual(seen, [
    { type: "ready", protocol_version: 2 },
    { type: "approval-request", request_id: "r", approval_id: "action-1", action: { title: "Build", kind: "execute", command: "make" } },
    { type: "text-delta", request_id: "r", text: "built" },
    { type: "completed", request_id: "r", text: "built", finish_reason: "stop", turns: 1, transcript: [{ role: "assistant", content: "built" }] },
    { type: "acknowledged", request_id: "end", command: "shutdown" },
  ]);
});
