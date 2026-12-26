import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { randomUUID } from "node:crypto";
import test from "node:test";
import vm from "node:vm";

const APP = "com.ma-zierl.hindsight-memory";

// Minimal DOM adapter: only the host boundary and the elements are faked; the
// real packaged surface scripts run unchanged.
class Element {
  constructor(tag = "div") {
    this.tagName = tag;
    this.children = [];
    this.listeners = new Map();
    this.dataset = {};
    this.value = "";
    this.textContent = "";
    this.className = "";
    this.hidden = false;
    this.disabled = false;
    this.checked = false;
    this.files = [];
  }
  append(...children) { this.children.push(...children); }
  replaceChildren(...children) { this.children = children; }
  remove() {}
  focus() {}
  addEventListener(type, listener) {
    if (!this.listeners.has(type)) this.listeners.set(type, []);
    this.listeners.get(type).push(listener);
  }
  async fire(type, properties = {}) {
    const event = { preventDefault() {}, target: this, ...properties };
    if (!this.disabled) await Promise.all((this.listeners.get(type) ?? []).map((listener) => listener(event)));
  }
  text() {
    return [this.textContent, ...this.children.map((child) => (typeof child === "string" ? child : child.text()))].join(" ");
  }
}

async function launch(file, host) {
  const html = await readFile(new URL(file, import.meta.url), "utf8");
  const script = html.match(/<script>([\s\S]*?)<\/script>/)[1];
  const elements = new Map();
  for (const [, tag, attrs, id] of html.matchAll(/<([a-z][\w-]*)\b([^>]*\bid="([^"]+)"[^>]*)>/g)) {
    const element = new Element(tag);
    element.hidden = /\bhidden\b/.test(attrs);
    element.disabled = /\bdisabled\b/.test(attrs);
    elements.set(`#${id}`, element);
  }
  const radios = [new Element("input"), new Element("input")];
  radios[0].value = "local";
  radios[1].value = "external";
  const document = {
    querySelector(selector) {
      if (selector === "input[name=location]:checked") return radios.find((radio) => radio.checked) ?? null;
      assert.ok(elements.has(selector), `unknown element ${selector}`);
      return elements.get(selector);
    },
    querySelectorAll: (selector) => (selector === "input[name=location]" ? radios : []),
    createElement: (tag) => new Element(tag),
  };
  let init = null;
  const published = [];
  const appHost = {
    appId: APP,
    ...host,
    onInit(callback) { init = callback; },
    ready() {},
    publishExtensionState: (payload) => published.push(payload.surface_summary),
  };
  const context = vm.createContext({ document, window: { appHost }, crypto: { randomUUID }, console, JSON, Math, Number, String, Object, Array, Promise, Error, Date, Map, Set });
  vm.runInContext(script, context);
  return { elements, radios, published, init: () => init?.({ extensionContext: host.extensionContext ?? {} }), $: (selector) => elements.get(selector) };
}

function chatHost({ config, messages, syncResult, state = new Map(), calls = [], pageSize = 2, putState, status, principal = "chat" }) {
  const completed = (outcome) => ({ run_id: "run", result: { kind: "completed", result: outcome, artifacts: [] } });
  return {
    calls,
    state,
    extensionContext: { thread_id: "thread-1", resource_id: "chat-thread-1", revision: 3, principal },
    getConfig: async () => config,
    getState: async (key) => state.get(key) ?? { revision: 0, value: null },
    putState: putState ?? (async (key, expected, value) => {
      const current = state.get(key) ?? { revision: 0, value: null };
      assert.equal(expected, current.revision, "state writes use the current revision");
      const next = { revision: current.revision + 1, value };
      state.set(key, next);
      return next;
    }),
    invoke: async (capability, rawInput) => {
      const input = plain(rawInput);
      calls.push({ capability: capability.capability, input });
      if (capability.capability === "sync_thread") return completed(syncResult(input));
      if (capability.capability === "set_thread_policy") return completed({ thread_id: input.thread_id, excluded: input.excluded, namespace: "personal", context_revision: 9 });
      if (capability.capability === "chat.inject_user_context") return completed({ accepted_operations: 1 });
      if (capability.capability === "status" && status) return completed(status);
      throw new Error(`unexpected ${capability.capability}`);
    },
    invokeScoped: async (capability, rawInput, rawScope) => {
      const input = plain(rawInput);
      const scope = plain(rawScope);
      calls.push({ capability: capability.capability, input, scope });
      assert.deepEqual(scope, { kind: "resources", resource_ids: ["chat-thread-1"] }, "Chat calls request the exact thread resource");
      if (capability.capability === "chat.read_thread") {
        const start = input.cursor ?? 0;
        const end = start + Math.min(pageSize, input.limit);
        return completed({ thread: { title: "Packing" }, messages: messages.slice(start, end), next_cursor: end < messages.length ? end : null });
      }
      if (capability.capability === "chat.inject_user_context") return completed({ accepted_operations: 1 });
      throw new Error(`unexpected ${capability.capability}`);
    },
  };
}

// Values created inside the vm realm have foreign prototypes; compare data only.
const plain = (value) => (value === undefined ? undefined : JSON.parse(JSON.stringify(value)));
const message = (sequence, role, text, status = "completed") => ({ message_id: `m${sequence}`, sequence, role, status, text, created_at: "2026-01-10T11:00:00Z", completed_at: "2026-01-10T11:00:01Z" });
const flush = () => new Promise((resolve) => setImmediate(resolve));

test("the conversation card stays idle while automatic memory is off", async () => {
  const host = chatHost({ config: { auto_capture: false, auto_recall: false }, messages: [message(0, "user", "hi")], syncResult: () => assert.fail("no sync") });
  const ui = await launch("../dist/ui/conversation.html", host);
  await ui.init();
  await flush();
  assert.deepEqual(host.calls, [], "no Run is created while both switches are off");
  assert.match(ui.$("#summary").textContent, /Automatic memory is off/);
  assert.equal(ui.published.at(-1), "Off");
});

test("the card syncs completed messages, injects recall, and does not loop on its own context update", async () => {
  const messages = [message(0, "user", "Pack for Yosemite"), message(1, "assistant", "Layers"), message(2, "user", "And food?"), message(3, "assistant", "", "pending")];
  const syncResult = (input) => ({ thread_id: input.thread_id, namespace: "personal", excluded: false, capture: { status: "retained" }, recall: { status: "ok", revision: 4, result_count: 2, context: "Long-term memory: vegetarian" } });
  const state = new Map();
  const host = chatHost({ config: { auto_capture: true, auto_recall: true }, messages, syncResult, state });
  const ui = await launch("../dist/ui/conversation.html", host);
  await ui.init();
  await flush();
  const sync = host.calls.find((call) => call.capability === "sync_thread");
  assert.deepEqual(sync.input.messages.map((entry) => entry.message_id), ["m0", "m1", "m2"], "pending and empty messages are not captured");
  assert.equal(sync.input.capture, true);
  const inject = host.calls.find((call) => call.capability === "chat.inject_user_context");
  assert.deepEqual(inject.input.operations, [{ kind: "upsert", item_id: "hindsight-memory-recall", revision: 4, content: "Long-term memory: vegetarian" }]);
  assert.match(ui.$("#summary").textContent, /2 related memories/);
  assert.equal(ui.published.at(-1), "On");

  // Injection bumps the thread revision and remounts the card.
  const remountCalls = [];
  const remount = await launch("../dist/ui/conversation.html", chatHost({ config: { auto_capture: true, auto_recall: true }, messages, syncResult: () => assert.fail("must not sync again"), state, calls: remountCalls }));
  await remount.init();
  await flush();
  assert.deepEqual(remountCalls.map((call) => call.capability), ["chat.read_thread", "chat.read_thread"], "only the transcript is re-read");
});

test("a failed capture still needs attention after the card is remounted", async () => {
  const config = { auto_capture: true, auto_recall: true };
  const messages = [message(0, "user", "Pack for Yosemite"), message(1, "assistant", "Layers")];
  const state = new Map();
  const syncResult = () => ({ thread_id: "thread-1", namespace: "personal", excluded: false, capture: { status: "failed", error: "server full" }, recall: { status: "ok", revision: 4, result_count: 1, context: "ctx" } });
  const first = await launch("../dist/ui/conversation.html", chatHost({ config, messages, syncResult, state }));
  await first.init();
  await flush();
  const remount = await launch("../dist/ui/conversation.html", chatHost({ config, messages, syncResult: () => assert.fail("must not sync again"), state }));
  await remount.init();
  await flush();
  assert.equal(remount.published.at(-1), "Needs attention");
  assert.match(remount.$("#summary").textContent, /not stored \(server full\)/);
});

test("the namespace picker offers only available namespaces of the conversation's own principal", async () => {
  const identity = "identity.6f1d2c3b-4a5e-4f60-8a7b-9c0d1e2f3a4b";
  const namespaces = [
    { namespace: "personal", title: "Personal", chat_access: true, principal: "chat" },
    { namespace: "finance", title: "Finance", chat_access: true, principal: identity },
    { namespace: "archive", title: "Archive", chat_access: false, principal: "chat" },
  ];
  const open = async (principal) => {
    const host = chatHost({ config: { auto_capture: false, auto_recall: false }, messages: [], syncResult: () => assert.fail("no sync"), status: { namespaces }, principal });
    const ui = await launch("../dist/ui/conversation.html", host);
    await ui.init();
    await flush();
    await ui.$("#namespace").fire("click");
    return { host, ui, options: ui.$("#namespace-select").children.map((option) => option.value) };
  };
  assert.deepEqual((await open("chat")).options, ["", "personal"]);
  const { host, ui, options } = await open(identity);
  assert.deepEqual(options, ["", "finance"], "an identity never sees Chat's namespaces");
  const select = ui.$("#namespace-select");
  select.value = "";
  await select.fire("change");
  assert.ok(!host.calls.some((call) => call.capability === "set_thread_policy"), "the placeholder changes nothing");
  select.value = "finance";
  await select.fire("change");
  assert.deepEqual(host.calls.at(-1), { capability: "set_thread_policy", input: { thread_id: "thread-1", principal: identity, namespace: "finance" } });
  const none = await open("identity.0a1b2c3d-4e5f-4a6b-8c7d-8e9f0a1b2c3d");
  assert.deepEqual(none.options, []);
  assert.match(none.ui.$("#summary").textContent, /no available memory namespace/);
});

test("an identity's conversation is skipped without its own namespace and says what an earlier version stored", async () => {
  const identity = "identity.6f1d2c3b-4a5e-4f60-8a7b-9c0d1e2f3a4b";
  const messages = [message(0, "user", "Project Larch"), message(1, "assistant", "Noted")];
  const config = { auto_capture: true, auto_recall: true };
  const state = new Map();
  // An earlier version synced this conversation as Chat's and injected context.
  const first = await launch("../dist/ui/conversation.html", chatHost({ config, messages, state, syncResult: () => ({ thread_id: "thread-1", namespace: "personal", excluded: false, capture: { status: "retained" }, recall: { status: "ok", revision: 4, result_count: 1, context: "ctx" } }) }));
  await first.init();
  await flush();

  const run = async (syncResult) => {
    const host = chatHost({ config, messages, state, principal: identity, syncResult });
    const ui = await launch("../dist/ui/conversation.html", host);
    await ui.init();
    await flush();
    return { ui, host, inject: host.calls.find((call) => call.capability === "chat.inject_user_context") };
  };
  const skip = (input) => {
    assert.equal(input.principal, identity);
    return { thread_id: "thread-1", namespace: null, excluded: false, available_namespaces: 0, foreign_captures: [{ namespace: "personal", namespace_title: "Personal", document_id: "kestral-chat:thread-1" }], capture: { status: "no-namespace" }, recall: { status: "no-namespace", retract_revision: 5 } };
  };
  const skipped = await run(skip);
  assert.deepEqual(skipped.inject.input.operations, [{ kind: "remove", item_id: "hindsight-memory-recall", revision: 5 }], "Chat's memories leave the identity's conversation");
  assert.match(skipped.ui.$("#summary").textContent, /skipped: this conversation's identity has no memory namespace.*earlier copy.*Personal/);
  assert.equal((await run(skip)).inject, undefined, "the remount after a withdrawal does not loop");

  // A namespace created later is used without waiting for another message.
  const used = await run(() => ({ thread_id: "thread-1", namespace: "work", excluded: false, foreign_captures: [], capture: { status: "retained" }, recall: { status: "ok", revision: 6, result_count: 0, context: null } }));
  assert.match(used.ui.$("#summary").textContent, /Memory \(work\): conversation stored/);
});

test("turning memory off removes injected context and stops reading the conversation", async () => {
  const messages = [message(0, "user", "Secret plans")];
  const state = new Map();
  const syncResult = () => ({ thread_id: "thread-1", namespace: "personal", excluded: false, capture: { status: "retained" }, recall: { status: "ok", revision: 2, result_count: 1, context: "ctx" } });
  const host = chatHost({ config: { auto_capture: true, auto_recall: true }, messages, syncResult, state });
  const ui = await launch("../dist/ui/conversation.html", host);
  await ui.init();
  await flush();
  host.calls.length = 0;
  await ui.$("#toggle").fire("click");
  assert.deepEqual(host.calls.map((call) => call.capability), ["set_thread_policy", "chat.inject_user_context"]);
  assert.deepEqual(host.calls[1].input.operations, [{ kind: "remove", item_id: "hindsight-memory-recall", revision: 9 }]);

  const later = [];
  const remount = await launch("../dist/ui/conversation.html", chatHost({ config: { auto_capture: true, auto_recall: true }, messages, syncResult: () => assert.fail("excluded"), state, calls: later }));
  await remount.init();
  await flush();
  assert.deepEqual(later, [], "an excluded conversation is not even read");
  assert.match(remount.$("#summary").textContent, /off for this conversation/);
});

test("turning automatic recall off withdraws context that an earlier sync injected", async () => {
  const messages = [message(0, "user", "Pack for Yosemite"), message(1, "assistant", "Layers")];
  const state = new Map();
  const first = chatHost({ config: { auto_capture: true, auto_recall: true }, messages, state, syncResult: () => ({ thread_id: "thread-1", namespace: "personal", excluded: false, capture: { status: "retained" }, recall: { status: "ok", revision: 4, result_count: 1, context: "ctx" } }) });
  const ui = await launch("../dist/ui/conversation.html", first);
  await ui.init();
  await flush();

  for (const config of [{ auto_capture: true, auto_recall: false }, { auto_capture: false, auto_recall: false }]) {
    const calls = [];
    const host = chatHost({ config, messages: [...messages, message(calls.length + 2, "user", "more")], state, calls, syncResult: (input) => {
      assert.equal(input.retract_context, true, "the card asks for a withdrawal revision while context is injected");
      return { thread_id: "thread-1", namespace: "personal", excluded: false, capture: { status: config.auto_capture ? "updated" : "off" }, recall: { status: "off", retract_revision: 7 } };
    } });
    const remount = await launch("../dist/ui/conversation.html", host);
    await remount.init();
    await flush();
    const inject = calls.find((call) => call.capability === "chat.inject_user_context");
    if (config.auto_capture) {
      assert.deepEqual(inject.input.operations, [{ kind: "remove", item_id: "hindsight-memory-recall", revision: 7 }]);
    } else {
      assert.equal(inject, undefined, "context withdrawn earlier is not withdrawn again");
      assert.deepEqual(calls, [], "nothing runs once nothing is injected and both switches are off");
    }
  }
});

test("a failed state save never injects, so the card cannot remount into a sync loop", async () => {
  const messages = [message(0, "user", "Pack for Yosemite"), message(1, "assistant", "Layers")];
  const host = chatHost({
    config: { auto_capture: true, auto_recall: true },
    messages,
    syncResult: () => ({ thread_id: "thread-1", namespace: "personal", excluded: false, capture: { status: "retained" }, recall: { status: "ok", revision: 4, result_count: 1, context: "ctx" } }),
    putState: async () => { throw new Error("surface state exceeds its 2000-entry limit"); },
  });
  const ui = await launch("../dist/ui/conversation.html", host);
  await ui.init();
  await flush();
  assert.ok(!host.calls.some((call) => call.capability === "chat.inject_user_context"));
  assert.match(ui.$("#summary").textContent, /2000-entry limit/);
});

test("a long conversation is read to its end and the newest 500 messages are synced", async () => {
  const messages = Array.from({ length: 730 }, (_, index) => message(index, index % 2 ? "assistant" : "user", `turn ${index}`));
  const host = chatHost({ config: { auto_capture: true, auto_recall: false }, messages, pageSize: 100, syncResult: (input) => ({ thread_id: input.thread_id, namespace: "personal", excluded: false, capture: { status: "retained" }, recall: { status: "off" } }) });
  const ui = await launch("../dist/ui/conversation.html", host);
  await ui.init();
  await flush();
  const sync = host.calls.find((call) => call.capability === "sync_thread");
  assert.equal(sync.input.messages.length, 500);
  assert.equal(sync.input.messages[0].message_id, "m230");
  assert.equal(sync.input.messages.at(-1).message_id, "m729");
});

test("the dashboard previews an export and imports it in bounded batches only after consent", async () => {
  const chatgpt = await readFile(new URL("./fixtures/chatgpt-conversations.json", import.meta.url), "utf8");
  const conversations = JSON.parse(chatgpt);
  const many = Array.from({ length: 30 }, (_, index) => ({ ...conversations[0], id: `conv-${index}`, conversation_id: `conv-${index}` }));
  const calls = [];
  const host = {
    getConfig: async () => ({ auto_capture: false, auto_recall: false }),
    updateConfig: async (value) => value,
    getState: async () => ({ revision: 0, value: null }),
    putState: async (key, revision, value) => ({ revision: revision + 1, value }),
    invoke: async (capability, rawInput) => {
      const input = plain(rawInput);
      calls.push({ capability: capability.capability, input });
      if (capability.capability === "status") {
        return { run_id: "r", result: { kind: "completed", artifacts: [], result: { settings: { server_url: "http://127.0.0.1:8888", processing: { acknowledged: true, location: "local", description: "local", acknowledged_at: "2026-01-01T00:00:00Z" }, recall_max_results: 8, default_namespace: "personal" }, namespaces: [{ namespace: "personal", title: "Personal", bank_id: "kestral-personal", principal: "chat", resource_id: "memory-ns:personal", chat_access: true, retention_days: null, bank_config: {}, sources: 0, failed_sources: 0, retention_due: 0 }], jobs: [], server: { reachable: true, server_url: "http://127.0.0.1:8888", api_version: "1.3.2" } } } };
      }
      if (capability.capability === "import_items") {
        return { run_id: "r", result: { kind: "completed", artifacts: [], result: { results: input.items.map((item) => ({ source_id: item.source_id, status: "retained" })), job: {}, server_unavailable: null } } };
      }
      throw new Error(`unexpected ${capability.capability}`);
    },
  };
  const ui = await launch("../dist/ui/dashboard.html", host);
  await ui.$("#refresh").fire("click");
  assert.match(ui.$("#namespaces").text(), /belongs to Chat[\s\S]*Resource memory-ns:personal/, "the owner sees which principal and grant resource a namespace uses");
  ui.$("#import-namespace").value = "personal";
  ui.$("#import-format").value = "auto";
  ui.$("#import-file").files = [{ name: "conversations.json", size: 1, lastModified: 1, text: async () => JSON.stringify(many) }];
  await ui.$("#preview").fire("click");
  assert.match(ui.$("#import-preview").text(), /30 conversations/);
  assert.equal(ui.$("#start-import").disabled, false);

  await ui.$("#start-import").fire("click");
  assert.ok(!calls.some((call) => call.capability === "import_items"), "nothing is sent before the consent box is ticked");
  assert.match(ui.$("#import-status").textContent, /Confirm/, "the message sits beside the import button");

  ui.$("#import-consent").checked = true;
  await ui.$("#start-import").fire("click");
  const batches = calls.filter((call) => call.capability === "import_items");
  assert.deepEqual(batches.map((call) => call.input.items.length), [25, 5]);
  assert.ok(batches.every((call) => call.input.import_id === batches[0].input.import_id && call.input.total_items === 30));
  assert.match(ui.$("#import-report").text(), /30 of 30 processed: 30 stored/);

  // Editing the server address clears the confirmation, so a save cannot
  // carry consent for one server over to another.
  assert.equal(ui.$("#acknowledged").checked, true);
  ui.$("#server-url").value = "http://192.0.2.10:8888";
  await ui.$("#server-url").fire("input");
  assert.equal(ui.$("#acknowledged").checked, false);
  ui.$("#server-url").value = "http://127.0.0.1:8888/";
  await ui.$("#server-url").fire("input");
  assert.equal(ui.$("#acknowledged").checked, true, "returning to the confirmed address restores its saved decision");
});

test("correcting and forgetting a memory state the text that is stored now", async () => {
  const calls = [];
  const memory = { id: "mem-1", text: "Has a dog named Pixel", derivation: "extracted-fact", state: "valid", document_id: null, provenance: { origin: "imported-memory", basis: "stated-by-user", source: "chatgpt", title: null, source_time: null } };
  const ui = await launch("../dist/ui/dashboard.html", {
    invoke: async ({ capability }, rawInput) => {
      const input = plain(rawInput);
      calls.push([capability, input]);
      const result = capability === "list_memories" ? { memories: [memory], total: 1 } : { updated: capability === "correct_memory" ? { text: "Has a cat named Pixel." } : {} };
      return { run_id: "r", result: { kind: "completed", artifacts: [], result } };
    },
  });
  ui.$("#mem-namespace").value = "personal";
  await ui.$("#mem-list").fire("click");
  const all = (node) => [node, ...node.children.filter((child) => typeof child !== "string").flatMap(all)];
  const nodes = all(ui.$("#memories"));
  const button = (label) => nodes.find((node) => node.textContent === label);

  nodes.find((node) => node.maxLength === 4000).value = " Has a cat named Pixel ";
  await button("Save correction").fire("click");
  await button("Forget").fire("click");
  assert.deepEqual(calls.slice(1), [
    ["correct_memory", { namespace: "personal", memory_id: "mem-1", current_text: "Has a dog named Pixel", text: "Has a cat named Pixel" }],
    ["forget_memory", { namespace: "personal", memory_id: "mem-1", text: "Has a cat named Pixel." }],
  ]);
});

test("the dashboard never keeps an earlier file ready to send", async () => {
  const sent = [];
  const host = {
    invoke: async (capability, input) => {
      sent.push(capability.capability);
      throw new Error("nothing should run");
    },
  };
  const ui = await launch("../dist/ui/dashboard.html", host);
  const file = (name, text) => ({ name, size: text.length, lastModified: 1, text: async () => text });
  ui.$("#import-format").value = "memory-text";
  ui.$("#import-source").value = "manual";
  const choose = async (next) => {
    ui.$("#import-file").files = [next];
    await ui.$("#import-file").fire("change");
  };
  const previewAndConsent = async () => {
    await choose(file("first.txt", "I like tea"));
    await ui.$("#preview").fire("click");
    assert.equal(ui.$("#start-import").disabled, false);
    ui.$("#import-consent").checked = true;
  };
  const assertCleared = () => {
    assert.equal(ui.$("#start-import").disabled, true);
    assert.equal(ui.$("#import-consent").checked, false);
    assert.doesNotMatch(ui.$("#import-preview").text(), /first\.txt/);
  };

  await previewAndConsent();
  await choose(file("second.json", "not json"));
  assertCleared();

  await previewAndConsent();
  ui.$("#import-file").files = [file("second.json", "not json")];
  ui.$("#import-format").value = "auto";
  await ui.$("#preview").fire("click");
  assert.match(ui.$("#preview-status").textContent, /not valid JSON/);
  assertCleared();
  assert.deepEqual(sent, []);
});
