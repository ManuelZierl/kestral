import { CommandError } from "$lib/commandError";
import { unreceivedSend } from "$lib/chat/chatThreadsModel";
import { render, screen, fireEvent } from "@testing-library/svelte";
import { beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import * as microphone from "./recording";
import { get, type Writable } from "svelte/store";

import type { Identity, ThreadIdentity, ChatCompositionReceipt, ChatMessageView, ChatPromptPreview, ChatThread, ChatThreadSummary, HostConfig, InstalledApp } from "$lib/api";
import { newChatEngine } from "$lib/stores/newChatEngine";
import { bindWorkspaceStorage } from "$lib/stores/workspace";
import ChatSurface from "./ChatSurface.svelte";

function receipt(
  systemPromptDigest: string,
  systemPrompt: string,
  createdAt: string,
  layers: ChatCompositionReceipt["layers"] = [],
  injectedContext: ChatCompositionReceipt["injected_context"] = null,
): ChatCompositionReceipt {
  return {
    system_prompt_digest: systemPromptDigest,
    assistant_profile_ref: "chat/standard",
    assistant_profile_digest: "standard",
    enabled_skill_digests: [],
    context_block_digests: [],
    attachment_refs: [],
    available_capability_refs: [],
    provider_profile_ref: "provider/profile",
    model_profile: null,
    agent_engine_ref: null,
    agent_engine_version: null,
    agent_engine_features: [],
    assistant_capability_refs: [],
    created_at: createdAt,
    system_prompt: systemPrompt,
    layers,
    injected_context: injectedContext,
  };
}

function promptPreview(modelId: string, layerTitle: string): ChatPromptPreview {
  return {
    system_prompt: "system",
    digest: `digest-${modelId}`,
    layers: [{ id: layerTitle, kind: "runtime-context", title: layerTitle, source: null, content: "content", editable: false, included: true }],
    available_skills: [],
    runtime: {
      host_version: "1.0.0",
      mode: "chat",
      model_id: modelId,
      connector_kind: "openai",
      app_inventory: null,
      connection_details: null,
    },
  };
}

vi.mock("$lib/api", async (importOriginal) => {
  const actual = await importOriginal<typeof import("$lib/api")>();
  return { ...actual, availableCapabilitiesFor: vi.fn(async () => []), listChatProfiles: vi.fn(async () => []), listChatModelProfiles: vi.fn(async () => []), listChatAgentEngines: vi.fn(async () => []), listIdentities: vi.fn(async () => []), bindThreadIdentity: vi.fn(async () => {}), getThreadIdentity: vi.fn(async () => ({ identity_id: null, display_name: "Chat", model_access: "local-only" })), getChatPromptPreview: vi.fn(async () => ({
    system_prompt: "system",
    digest: "digest",
    layers: [],
    available_skills: [],
    runtime: { host_version: "1.0.0", mode: "chat", model_id: "model", connector_kind: "openai" },
  })), validateExtensionContext: vi.fn(async () => {}), getChatImage: vi.fn(), getChatHistoryWindow: vi.fn(async () => ({ first_sent_message_id: null, leaves_out_older: false, first_sent_is_shortened: false })) };
});

vi.mock("$lib/stores/hostState", async (importOriginal) => {
  const actual = await importOriginal<typeof import("$lib/stores/hostState")>();
  return { ...actual, refreshHost: vi.fn(async () => {}) };
});

vi.mock("$lib/stores/chatThreads", async () => {
  const { writable } = await import("svelte/store");
  const chatDrafts = writable(new Map());
  return {
    chatThreads: writable([]),
    activeChatThread: writable(null),
    activeChatThreadId: writable(null),
    chatDrafts,
    sendingChatThreadIds: writable(new Set()),
    streamingChatReplies: writable(new Map()),
    chatSendNotices: writable(new Map()),
    ensureChatThread: vi.fn(async () => {}),
    createNewChatThread: vi.fn(async () => {}),
    deleteExistingChatThread: vi.fn(async () => {}),
    cancelAndDeleteChatThread: vi.fn(async () => {}),
    followOpenReply: vi.fn(async () => {}),
    chatSendStartedAt: new Map(),
    renameExistingChatThread: vi.fn(async () => {}),
    selectChatThread: vi.fn(async () => {}),
    sendMessageToActiveThread: vi.fn(async () => {}),
    sendMessageAgain: vi.fn(async () => {}),
    cancelMessageForActiveThread: vi.fn(async () => {}),
    setChatDraft: vi.fn((threadId, draft) => chatDrafts.update((current) => new Map(current).set(threadId, draft))),
    setChatDraftText: vi.fn((threadId, text) => chatDrafts.update((current) => {
      const next = new Map(current);
      const draft = next.get(threadId) ?? { text: "", contributions: [], images: [] };
      next.set(threadId, { ...draft, text });
      return next;
    })),
    NO_DRAFT: { text: "", contributions: [], images: [] },
    imageUploads: writable(new Map()),
    updateChatDraftImages: vi.fn((threadId, update) => chatDrafts.update((current) => {
      const draft = current.get(threadId) ?? { text: "", contributions: [], images: [] };
      return new Map(current).set(threadId, { ...draft, images: update(draft.images) });
    })),
    clearChatDraft: vi.fn((threadId) => chatDrafts.update((current) => {
      const next = new Map(current);
      next.delete(threadId);
      return next;
    })),
    removeChatContributionFromThread: vi.fn(),
    selectAssistantProfile: vi.fn(async () => {}),
    selectModelProfile: vi.fn(async () => {}),
    selectChatAgentEngine: vi.fn(async () => {}),
  };
});

const chatStores = await import("$lib/stores/chatThreads");
const chatThreads = chatStores.chatThreads as Writable<ChatThreadSummary[]>;
const activeChatThread = chatStores.activeChatThread as Writable<ChatThread | null>;
const activeChatThreadId = chatStores.activeChatThreadId as Writable<string | null>;
const chatDrafts = chatStores.chatDrafts as Writable<ReadonlyMap<string, import("$lib/stores/chatThreads").ChatDraft>>;
const sendingChatThreadIds = chatStores.sendingChatThreadIds as Writable<ReadonlySet<string>>;
const chatSendNotices = chatStores.chatSendNotices as Writable<ReadonlyMap<string, string>>;
const ensureChatThread = vi.mocked(chatStores.ensureChatThread);
const sendMessageToActiveThread = vi.mocked(chatStores.sendMessageToActiveThread);
const renameExistingChatThread = vi.mocked(chatStores.renameExistingChatThread);
const deleteExistingChatThread = vi.mocked(chatStores.deleteExistingChatThread);
const cancelAndDeleteChatThread = vi.mocked(chatStores.cancelAndDeleteChatThread);
const createNewChatThread = vi.mocked(chatStores.createNewChatThread);
const selectChatAgentEngine = vi.mocked(chatStores.selectChatAgentEngine);
const selectModelProfile = vi.mocked(chatStores.selectModelProfile);

const { pendingChromeRequests } = await import("$lib/stores/chromeState");
const api = await import("$lib/api");
const availableCapabilitiesFor = vi.mocked(api.availableCapabilitiesFor);
const getChatPromptPreview = vi.mocked(api.getChatPromptPreview);
const getThreadIdentity = vi.mocked(api.getThreadIdentity);
const listIdentities = vi.mocked(api.listIdentities);
const validateExtensionContext = vi.mocked(api.validateExtensionContext);
const { apps } = await import("$lib/stores/apps");
const { grantsRevision } = await import("$lib/stores/grants");
const { hostConfig } = await import("$lib/stores/config");
const { hostInitialized } = await import("$lib/stores/hostState");
const { currentTab, records } = await import("$lib/stores/hostState");
const { appSettingsTarget, permissionTarget } = await import("$lib/stores/navigation");

function installedChat(): InstalledApp {
  return {
    content_hash: "hash",
    installed_at: "2026-07-15T00:00:00Z",
    manifest: {
      app_id: "chat",
      version: "1.0.0",
      display_name: "Chat",
      description: "test",
      capabilities: [],
      surfaces: [],
      agents: [],
      skills: [],
      assistant_profiles: [],
      automations: [],
      connectors: [],
      config_declarations: [],
      artifact_types: [],
      extension_points: [],
      extension_contributions: [],
      grant_requests: [],
      event_subscriptions: [],
    },
  };
}

function unconfiguredHostConfig(): HostConfig {
  return {
    version: 2,
    host: {
      default_llm_provider: "llm-provider",
      default_llm_profile: null,
      cloud_llm_egress_accepted_profiles: [],
      app_data_backup_retention: 1,
    },
    apps: {},
    connectors: {},
    mcp_servers: {},
    mcp_exports: {},
    mcp_export_transitions: {},
    mcp_gateway: {
      enabled: false,
      bind_address: "127.0.0.1:8137",
      allowed_origins: [],
      oauth_enabled: false,
    },
  };
}

function chatMessage(
  overrides: Partial<ChatMessageView> & Pick<ChatMessageView, "id" | "role">,
): ChatMessageView {
  return {
    text: "",
    run_id: null,
    artifact_ids: [],
    status: null,
    created_at: "2026-07-01T10:00:00.000Z",
    completed_at: "2026-07-01T10:00:01.000Z",
    ...overrides,
  };
}

function thread(overrides: Partial<ChatThread> = {}): ChatThread {
  return {
    id: "thread-1",
    resource_id: "chat-thread-1",
    revision: 0,
    title: "Trip planning",
    created_at: "2026-07-01T10:00:00Z",
    updated_at: "2026-07-01T10:05:00Z",
    messages: [],
    injected_contexts: [],
    ...overrides,
  };
}

function summary(source: ChatThread): ChatThreadSummary {
  return {
    id: source.id,
    title: source.title,
    created_at: source.created_at,
    updated_at: source.updated_at,
    message_count: source.messages.length,
  };
}

function seedActiveThread(active: ChatThread = thread()) {
  chatThreads.set([summary(active)]);
  activeChatThread.set(active);
  activeChatThreadId.set(active.id);
}

beforeAll(() => {
  // jsdom has no layout engine; the sticky-bottom logic calls scrollTo.
  Element.prototype.scrollTo = vi.fn();
});

beforeEach(() => {
  hostConfig.set(null);
  vi.clearAllMocks();
  availableCapabilitiesFor.mockResolvedValue([]);
  chatThreads.set([]);
  activeChatThread.set(null);
  activeChatThreadId.set(null);
  chatDrafts.set(new Map());
  sendingChatThreadIds.set(new Set());
  pendingChromeRequests.set(0);
  currentTab.set("chat");
  appSettingsTarget.set(null);
  apps.set([installedChat()]);
  hostInitialized.set(true);
});

describe("ChatSurface tool discovery", () => {
  function enableDictation() {
    seedActiveThread();
    availableCapabilitiesFor.mockResolvedValue([{
      provider_app_id: "speech", provider_display_name: "Speech", capability: "speech.transcribe",
      description: "Local transcription", input_schema: {},
      authorizations: [{ condition: "requires-approval", data_scope: {kind: "none"} }],
    }]);
    return vi.spyOn(microphone, "record").mockImplementationOnce(async (_, started) =>
      new Promise(resolve => started(() => resolve({ audio_base64: "YWJj", mime_type: "audio/webm" }), {} as MediaStream)));
  }

  it("folds the chat controls behind an Options button that announces its state", async () => {
    render(ChatSurface);
    const toggle = document.querySelector<HTMLButtonElement>(".options-toggle")!;
    const options = toggle.getAttribute("aria-controls")!.split(" ").map(id => document.getElementById(id)!);
    expect(options).toHaveLength(2);
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
    await fireEvent.click(toggle);
    expect(toggle.getAttribute("aria-expanded")).toBe("true");
    expect(options.every(part => part.classList.contains("open"))).toBe(true);
  });

  it("keeps the draft on network failure and discards a late transcript after cancelling a retry", async () => {
    const capture = enableDictation();
    let finish!: (text: string) => void;
    const pending = new Promise<string>(resolve => { finish = resolve; });
    const transcribe = vi.spyOn(api, "transcribeChatAudio")
      .mockRejectedValueOnce(new Error("Connection interrupted"))
      .mockReturnValueOnce(pending);
    const cancel = vi.spyOn(api, "cancelChatAudio").mockResolvedValueOnce(undefined);
    try {
      render(ChatSurface);
      const composer = screen.getByLabelText("chat message") as HTMLTextAreaElement;
      await fireEvent.input(composer, { target: { value: "private draft" } });
      await fireEvent.click(await screen.findByText("Dictate"));
      await fireEvent.click(await screen.findByText("Stop"));
      await fireEvent.click(await screen.findByText("Transcribe"));
      await screen.findByText(/Connection interrupted/);
      expect(composer.value).toBe("private draft");
      expect(transcribe).toHaveBeenCalledTimes(1);
      await fireEvent.click(screen.getByText("Transcribe"));
      expect(transcribe.mock.calls[1][1]).not.toBe(transcribe.mock.calls[0][1]);
      await fireEvent.click(screen.getByText("Cancel"));
      expect(cancel).toHaveBeenCalledWith(transcribe.mock.calls[1][1]);
      finish("late result");
      await pending;
      await screen.findByText("Dictate");
      expect(composer.value).toBe("private draft");
      expect(sendMessageToActiveThread).not.toHaveBeenCalled();
    } finally {
      capture.mockRestore();
      transcribe.mockRestore();
      cancel.mockRestore();
    }
  });

  it.each([
    ["start end", 5, "start middle end"],
    ["startend", 5, "start middle end"],
    ["start.", 5, "start middle."],
    ["", 0, "middle"],
  ])("separates a trimmed transcript from the words around it in %j", async (text, cursor, expected) => {
    const capture = enableDictation();
    const transcribe = vi.spyOn(api, "transcribeChatAudio").mockResolvedValueOnce("middle");
    render(ChatSurface);
    const composer = screen.getByLabelText("chat message") as HTMLTextAreaElement;
    await fireEvent.input(composer, { target: { value: text } });
    composer.setSelectionRange(cursor, cursor);
    await fireEvent.click(await screen.findByText("Dictate"));
    await fireEvent.click(await screen.findByText("Stop"));
    await fireEvent.click(await screen.findByText("Transcribe"));
    await vi.waitFor(() => expect(composer.value).toBe(expected));
    capture.mockRestore();
    transcribe.mockRestore();
  });

  it("dictates at the cursor only after confirmation and preserves the editable draft", async () => {
    const capture = enableDictation();
    const transcribe = vi.spyOn(api, "transcribeChatAudio").mockResolvedValueOnce(" middle");
    render(ChatSurface);
    const composer = screen.getByLabelText("chat message") as HTMLTextAreaElement;
    await fireEvent.input(composer, { target: { value: "start end" } });
    composer.setSelectionRange(5, 5);
    expect(capture).not.toHaveBeenCalled();
    await fireEvent.click(await screen.findByText("Dictate"));
    await fireEvent.click(await screen.findByText("Stop"));
    expect(transcribe).not.toHaveBeenCalled();
    await fireEvent.click(await screen.findByText("Transcribe"));
    await vi.waitFor(() => expect(composer.value).toBe("start middle end"));
    expect(sendMessageToActiveThread).not.toHaveBeenCalled();
    capture.mockRestore();
    transcribe.mockRestore();
  });
  it("waits for authoritative host initialization before loading Chat configuration", async () => {
    hostInitialized.set(false);
    render(ChatSurface);

    await vi.waitFor(() => {
      expect(api.listChatProfiles).not.toHaveBeenCalled();
      expect(availableCapabilitiesFor).not.toHaveBeenCalled();
    });

    hostInitialized.set(true);

    await vi.waitFor(() => expect(api.listChatProfiles).toHaveBeenCalledOnce());
    await vi.waitFor(() => expect(availableCapabilitiesFor).toHaveBeenCalledOnce());
  });

  it("waits until Chat is installed before loading capabilities", async () => {
    apps.set([]);
    render(ChatSurface);
    await vi.waitFor(() => expect(availableCapabilitiesFor).not.toHaveBeenCalled());

    apps.set([installedChat()]);

    await vi.waitFor(() => {
      expect(availableCapabilitiesFor).toHaveBeenCalledOnce();
      expect(availableCapabilitiesFor).toHaveBeenCalledWith("chat");
    });
  });

  it("keeps send disabled until Chat is installed", async () => {
    seedActiveThread();
    apps.set([]);
    render(ChatSurface);
    const composer = screen.getByLabelText("chat message");
    const send = screen.getByLabelText("send message") as HTMLButtonElement;

    await fireEvent.input(composer, { target: { value: "hello" } });
    expect(send.disabled).toBe(true);
    await fireEvent.keyDown(composer, { key: "Enter" });
    expect(sendMessageToActiveThread).not.toHaveBeenCalled();

    apps.set([installedChat()]);
    await vi.waitFor(() => expect(send.disabled).toBe(false));
  });

  it("retries transient kernel contention while loading Chat choices", async () => {
    vi.spyOn(api, "listChatProfiles")
      .mockRejectedValueOnce(new CommandError("kernel_busy", "kernel busy", true))
      .mockResolvedValue([]);
    vi.spyOn(api, "listChatAgentEngines").mockResolvedValue([]);

    render(ChatSurface);

    await vi.waitFor(() => expect(api.listChatProfiles).toHaveBeenCalledTimes(2));
    expect(screen.queryByText("Couldn't load all Chat choices. Try again.")).toBeNull();
  });

  it("loads Chat choices sequentially so split transport reads do not contend with each other", async () => {
    let resolveProfiles!: (value: import("$lib/api").ChatProfileView[]) => void;
    vi.spyOn(api, "listChatProfiles").mockReturnValueOnce(
      new Promise((resolve) => { resolveProfiles = resolve; }),
    );

    render(ChatSurface);

    await vi.waitFor(() => expect(api.listChatProfiles).toHaveBeenCalledOnce());
    expect(api.listChatModelProfiles).not.toHaveBeenCalled();
    expect(api.listChatAgentEngines).not.toHaveBeenCalled();

    resolveProfiles([]);

    await vi.waitFor(() => expect(api.listChatModelProfiles).toHaveBeenCalledOnce());
    await vi.waitFor(() => expect(api.listChatAgentEngines).toHaveBeenCalledOnce());
  });

  it("coalesces a newer Chat refresh while the current choice read is unresolved", async () => {
    let resolveProfiles!: (value: import("$lib/api").ChatProfileView[]) => void;
    vi.spyOn(api, "listChatProfiles")
      .mockReturnValueOnce(new Promise((resolve) => { resolveProfiles = resolve; }))
      .mockResolvedValueOnce([]);

    render(ChatSurface);
    await vi.waitFor(() => expect(api.listChatProfiles).toHaveBeenCalledOnce());

    apps.set([installedChat()]);
    resolveProfiles([]);

    await vi.waitFor(() => expect(api.listChatProfiles).toHaveBeenCalledTimes(2));
    expect(api.listChatModelProfiles).toHaveBeenCalledOnce();
    expect(api.listChatAgentEngines).toHaveBeenCalledOnce();
  });

  it("retries transient kernel contention while loading tools", async () => {
    availableCapabilitiesFor
      .mockRejectedValueOnce(new CommandError("kernel_busy", "kernel busy", true))
      .mockResolvedValueOnce([]);

    render(ChatSurface);

    await vi.waitFor(() => expect(availableCapabilitiesFor).toHaveBeenCalledTimes(2));
    await fireEvent.click(screen.getByRole("button", { name: /Tools/ }));
    expect(screen.queryByText("Couldn't load the tool list. Try again.")).toBeNull();
  });
});

describe("ChatSurface prompt context", () => {
  it("ignores an older prompt preview that resolves after the current thread", async () => {
    let resolveFirst!: (preview: ChatPromptPreview) => void;
    let resolveSecond!: (preview: ChatPromptPreview) => void;
    getChatPromptPreview
      .mockImplementationOnce(() => new Promise((resolve) => { resolveFirst = resolve; }))
      .mockImplementationOnce(() => new Promise((resolve) => { resolveSecond = resolve; }));
    seedActiveThread();
    render(ChatSurface);

    await fireEvent.click(screen.getByRole("button", { name: "Model context" }));
    await vi.waitFor(() => expect(getChatPromptPreview).toHaveBeenCalledTimes(1));
    activeChatThread.set(thread({ id: "thread-2", resource_id: "chat-thread-2" }));
    await vi.waitFor(() => expect(getChatPromptPreview).toHaveBeenCalledTimes(2));

    resolveSecond(promptPreview("current-model", "Current layer"));
    expect(await screen.findByText("Current layer")).toBeTruthy();
    resolveFirst(promptPreview("stale-model", "Stale layer"));
    await vi.waitFor(() => expect(screen.queryByText("Stale layer")).toBeNull());
    expect(screen.getByText((content) => content.includes("current-model"))).toBeTruthy();
  });

  it("requests the preview once per real change, also when the panel is reopened", async () => {
    getChatPromptPreview.mockResolvedValue(promptPreview("model", "Layer"));
    seedActiveThread();
    render(ChatSurface);
    const toggle = screen.getByRole("button", { name: "Model context" });
    const settle = () => new Promise((resolve) => setTimeout(resolve, 20));

    await fireEvent.click(toggle);
    await settle();
    await fireEvent.click(toggle);
    await fireEvent.click(toggle);
    await settle();
    expect(getChatPromptPreview).toHaveBeenCalledTimes(2);

    // Polling publishes equal objects again; that is not a change.
    activeChatThread.update((current) => current && { ...current });
    hostConfig.update((current) => current && { ...current });
    await settle();
    expect(getChatPromptPreview).toHaveBeenCalledTimes(2);
  });

  it("keeps one panel open at a time and closes it with Escape", async () => {
    seedActiveThread();
    render(ChatSurface);
    const tools = screen.getByRole("button", { name: "Tools" });
    const context = screen.getByRole("button", { name: "Model context" });

    await fireEvent.click(tools);
    await fireEvent.click(context);
    expect(tools.getAttribute("aria-expanded")).toBe("false");
    expect(context.getAttribute("aria-expanded")).toBe("true");

    await fireEvent.keyDown(window, { key: "Escape" });
    expect(context.getAttribute("aria-expanded")).toBe("false");
  });

  it("names tools in words and keeps the identifier under Details", async () => {
    availableCapabilitiesFor.mockResolvedValue([{
      provider_app_id: "com.example.tasks",
      provider_display_name: "Tasks",
      capability: "tasks.create_item",
      description: "Creates a task. Fails without a title.",
      input_schema: {},
      output_schema: null,
      authorizations: [],
    } as unknown as import("$lib/api").CapabilityUseView]);
    seedActiveThread();
    render(ChatSurface);
    await fireEvent.click(screen.getByRole("button", { name: "Tools" }));

    expect(await screen.findByText("Tasks create item")).toBeTruthy();
    expect(screen.queryByText("tasks.create_item")).toBeNull();
    expect(screen.getByText("com.example.tasks/tasks.create_item").closest("details")).toBeTruthy();
  });

  it("removes stale prompt details when the latest refresh fails", async () => {
    getChatPromptPreview
      .mockResolvedValueOnce(promptPreview("first-model", "Old layer"))
      .mockRejectedValueOnce(new Error("preview unavailable"));
    seedActiveThread();
    render(ChatSurface);

    await fireEvent.click(screen.getByRole("button", { name: "Model context" }));
    expect(await screen.findByText("Old layer")).toBeTruthy();
    activeChatThread.set(thread({ id: "thread-2", resource_id: "chat-thread-2" }));

    expect((await screen.findByRole("alert")).textContent).toContain("preview unavailable");
    expect(screen.queryByText("Old layer")).toBeNull();
  });

  it("shows inspector context separately from tools and keeps the first prompt receipt", async () => {
    const active = thread({
      messages: [
        chatMessage({ id: "user-1", role: "user", text: "Hello", run_id: null, artifact_ids: [], status: null, client_request_id: "req-1" }),
        chatMessage({ id: "assistant-1", role: "assistant", text: "Hi", run_id: "run-1", artifact_ids: [], status: "completed" }),
      ],
      prompt_receipts: {
        "req-1": receipt(
          "digest-1",
          "exact prompt",
          "2026-07-26T10:00:00Z",
          [{ id: "protocol", kind: "protocol", title: "Host protocol", source: null, content: "exact prompt" }],
        ),
      },
    });
    seedActiveThread(active);
    render(ChatSurface);

    await fireEvent.click(screen.getByRole("button", { name: "Model context" }));
    expect(await screen.findByText("Current authoritative prompt layers")).toBeTruthy();
    expect(screen.getByRole("region", { name: "Model context" })).toBeTruthy();
    expect(screen.getByText(/Stored app context is revalidated against its original Run and grant/)).toBeTruthy();
    // The prompt text appears once in the receipt, not again per layer.
    expect(screen.getAllByText("exact prompt")).toHaveLength(1);
    expect(screen.getByText((content) => content.includes("digest-1"))).toBeTruthy();
    expect(screen.getByText("System prompt used")).toBeTruthy();
  });

  it("shows the host-recorded exact app context for its request", async () => {
    const appContext = "[Authorized app context]\nPlease review the marked claim.";
    const active = thread({
      messages: [
        chatMessage({ id: "user-1", role: "user", text: "Continue", client_request_id: "req-1" }),
        chatMessage({ id: "assistant-1", role: "assistant", text: "Reviewed", status: "completed" }),
      ],
      prompt_receipts: {
        "req-1": receipt("digest-1", "same prompt", "2026-08-02T10:00:00Z", [], {
          message_digest: "context-digest",
          entries: [{
            source_app_id: "org.example.reading",
            source_app_name: "Reading Insights",
            source_app_version: "1.0.0",
            item_id: "assistant-0",
            revision: 3,
            source_run_id: "run-context",
            grant_id: "grant-context",
            content_digest: "content-digest",
          }],
          exact_message: appContext,
        }),
      },
    });
    seedActiveThread(active);
    render(ChatSurface);

    await fireEvent.click(screen.getByText(/System prompt used.*exact app text recorded/));
    expect(screen.getByText("Grant-authorized app context")).toBeTruthy();
    expect(screen.getByText(/Reading Insights 1\.0\.0 · org\.example\.reading/)).toBeTruthy();
    expect(screen.getByText((_content, element) =>
      element?.tagName === "PRE" && element.textContent === appContext
    )).toBeTruthy();
  });

  it("labels metadata-only app-context receipts without exposing exact text", async () => {
    const active = thread({
      messages: [
        chatMessage({ id: "user-1", role: "user", text: "Continue", client_request_id: "req-1" }),
        chatMessage({ id: "assistant-1", role: "assistant", text: "Continued", status: "completed" }),
      ],
      prompt_receipts: {
        "req-1": receipt("digest-1", "same prompt", "2026-08-02T10:00:00Z", [], {
          message_digest: "context-digest",
          entries: [{
            source_app_id: "org.example.reading",
            source_app_name: "Reading Insights",
            source_app_version: "1.0.0",
            item_id: "assistant-0",
            revision: 3,
            source_run_id: "run-context",
            grant_id: "grant-context",
            content_digest: "content-digest",
          }],
          exact_message: null,
        }),
      },
    });
    seedActiveThread(active);
    render(ChatSurface);

    await fireEvent.click(screen.getByText(/System prompt used.*app metadata only/));
    expect(screen.getByText("Exact text was not recorded for this request.")).toBeTruthy();
    expect(screen.getByText(/Content digest content-digest/)).toBeTruthy();
  });

  it("shows prompt changes without repeating an unchanged receipt", () => {
    const active = thread({
      messages: [
        chatMessage({ id: "user-1", role: "user", text: "One", run_id: null, artifact_ids: [], status: null, client_request_id: "req-1" }),
        chatMessage({ id: "assistant-1", role: "assistant", text: "First", run_id: "run-1", artifact_ids: [], status: "completed" }),
        chatMessage({ id: "user-2", role: "user", text: "Two", run_id: null, artifact_ids: [], status: null, client_request_id: "req-2" }),
        chatMessage({ id: "assistant-2", role: "assistant", text: "Second", run_id: "run-2", artifact_ids: [], status: "completed" }),
        chatMessage({ id: "user-3", role: "user", text: "Three", run_id: null, artifact_ids: [], status: null, client_request_id: "req-3" }),
        chatMessage({ id: "assistant-3", role: "assistant", text: "Third", run_id: "run-3", artifact_ids: [], status: "completed" }),
      ],
      prompt_receipts: {
        "req-1": receipt("digest-a", "Prompt A", "2026-07-26T10:00:00Z"),
        "req-2": receipt("digest-a", "Prompt A", "2026-07-26T10:01:00Z"),
        "req-3": receipt("digest-b", "Prompt B", "2026-07-26T10:02:00Z"),
      },
    });
    seedActiveThread(active);
    render(ChatSurface);

    expect(screen.getAllByText("System prompt used")).toHaveLength(1);
    expect(screen.getAllByText("System prompt changed")).toHaveLength(1);
    expect(screen.queryByText("System prompt sent")).toBeNull();
    expect(screen.getAllByText("Prompt A")).toHaveLength(1);
    expect(screen.getAllByText("Prompt B")).toHaveLength(1);
  });
});

describe("ChatSurface assistant profile selector", () => {
  it("shows the live app title and description only when multiple usable profiles exist", async () => {
    availableCapabilitiesFor.mockResolvedValue([]);
    vi.spyOn(api, "listChatProfiles").mockResolvedValue([
      {
        app_id: "com.example.writer",
        profile_name: "assistant",
        version: "2.0.0",
        digest: "d".repeat(64),
        reviewed_skill_digests: [],
        capability_refs: ["notes/create"],
        engine_contract: "agent.run",
        status: "available",
        app_display_name: "Writer Kit",
        title: "Writer Assistant",
        description: "Draft responses",
        suggested_capability_refs: ["notes/create"],
        suggested_agent_engine_contract: "agent.run",
        availability: "available",
        availability_reason: null,
      },
      {
        app_id: "com.example.writer",
        profile_name: "strict",
        version: "2.0.0",
        digest: "e".repeat(64),
        reviewed_skill_digests: [],
        capability_refs: [],
        engine_contract: null,
        status: "available",
        app_display_name: "Writer Kit",
        title: "Strict",
        description: "Narrower draft style",
        suggested_capability_refs: [],
        suggested_agent_engine_contract: null,
        availability: "available",
        availability_reason: null,
      },
    ] as import("$lib/api").ChatProfileView[]);
    seedActiveThread();
    render(ChatSurface);

    expect(await screen.findByRole("combobox", { name: "Assistant profile" })).toBeTruthy();
    expect(
      screen.getByRole("option", { name: /Writer Kit\s*\/\s*Writer Assistant/ }),
    ).toBeTruthy();
    expect(screen.getByText("Draft responses")).toBeTruthy();
  });
});

describe("ChatSurface agent engine selector", () => {
  beforeEach(() => {
    bindWorkspaceStorage("test-host", "profile");
    localStorage.clear();
  });

  it("says before sending that an unavailable engine falls back to Plain LLM", async () => {
    vi.spyOn(api, "listChatAgentEngines").mockResolvedValueOnce([]);
    seedActiveThread(thread({ chat_agent_engine_ref: "com.example.agent" }));
    render(ChatSurface);

    expect(await screen.findByText("Using Plain LLM.")).toBeTruthy();
    const selector = screen.getByRole("combobox", { name: "Agent engine" }) as HTMLSelectElement;
    expect(selector.value).toBe("plain-llm");
    expect(screen.getByRole("button", { name: "Open Apps" })).toBeTruthy();
  });

  it("shows Plain LLM alongside one granted engine", async () => {
    vi.spyOn(api, "listChatAgentEngines").mockResolvedValueOnce([{
      app_id: "com.example.agent",
      display_name: "Example Agent",
      version: "1.0.0",
      contract: "agent.run",
      features: [],
      available: true,
      availability_reason: null,
    }]);
    seedActiveThread();
    render(ChatSurface);

    const selector = await screen.findByRole("combobox", { name: "Agent engine" });
    expect(screen.getByRole("option", { name: "Plain LLM" })).toBeTruthy();
    expect(screen.getByRole("option", { name: "Example Agent / 1.0.0" })).toBeTruthy();

    await fireEvent.change(selector, { target: { value: "com.example.agent" } });
    expect(selectChatAgentEngine).toHaveBeenCalledWith("thread-1", "com.example.agent");
  });

  it("keeps an engine for new chats only when asked, and names it on its replies", async () => {
    vi.spyOn(api, "listChatAgentEngines").mockResolvedValueOnce([{
      app_id: "com.example.agent",
      display_name: "Example Agent",
      version: "1.0.0",
      contract: "agent.run",
      features: [],
      available: true,
      availability_reason: null,
    }]);
    seedActiveThread();
    render(ChatSurface);
    await screen.findByRole("combobox", { name: "Agent engine" });
    expect(screen.queryByRole("checkbox", { name: "Use for new chats" })).toBeNull();

    activeChatThread.update((thread) => ({
      ...thread!,
      chat_agent_engine_ref: "com.example.agent",
      messages: [
        { ...thread!.messages[0], id: "u", role: "user", text: "hi", artifact_ids: [], run_id: null, status: "completed", client_request_id: "request-1" },
        { ...thread!.messages[0], id: "a", role: "assistant", text: "hello", artifact_ids: [], run_id: null, status: "completed", client_request_id: undefined },
      ],
      prompt_receipts: { "request-1": { agent_engine_ref: "com.example.agent/agent.run", layers: [] } as never },
    }));

    const remember = await screen.findByRole("checkbox", { name: "Use for new chats" });
    expect(newChatEngine()).toBeNull();
    await fireEvent.click(remember);
    expect(newChatEngine()).toBe("com.example.agent");
    expect(screen.getByText("com.example.agent")).toBeTruthy();
    expect(screen.queryByText("Assistant")).toBeNull();
    await fireEvent.click(remember);
    expect(newChatEngine()).toBeNull();
  });

  it("reports an engine selection failure without hiding the current conversation", async () => {
    vi.spyOn(api, "listChatAgentEngines").mockResolvedValueOnce([{
      app_id: "com.example.agent",
      display_name: "Example Agent",
      version: "1.0.0",
      contract: "agent.run",
      features: [],
      available: true,
      availability_reason: null,
    }]);
    selectChatAgentEngine.mockRejectedValueOnce(new CommandError("kernel_busy", "kernel busy", true));
    seedActiveThread();
    render(ChatSurface);

    const selector = await screen.findByRole("combobox", { name: "Agent engine" });
    await fireEvent.change(selector, { target: { value: "com.example.agent" } });

    expect(await screen.findByText(/Couldn't change the agent engine/)).toBeTruthy();
    expect(screen.getAllByText("Trip planning")).toHaveLength(2);
  });
});

describe("ChatSurface model profile selector", () => {
  it("shows effective authority and selects a reusable model profile", async () => {
    const modelProfile: import("$lib/api").ChatModelProfileView = {
      source_app_id: "com.example.model-setup",
      source_app_name: "Model Setup",
      source_app_version: "0.1.0",
      profile_id: "focused-work",
      profile_digest: "a".repeat(64),
      title: "Focused work",
      description: "Use only note reads.",
      connector_id: "llm-provider/local",
      model: "model-a",
      reasoning: "high",
      temperature: 0.2,
      max_output_tokens: 4096,
      tool_refs: ["notes/read", "notes/write"],
      effective_tool_refs: ["notes/read"],
      unavailable_tool_refs: ["notes/write"],
      available: true,
      availability_reason: null,
    };
    vi.mocked(api.listChatModelProfiles).mockResolvedValue([modelProfile]);
    seedActiveThread(thread({ model_profile_ref: null, model_profile_receipt: null }));
    render(ChatSurface);

    const selector = await screen.findByRole("combobox", { name: "Model profile" });
    expect(screen.getByRole("option", { name: "Chat default" })).toBeTruthy();
    expect(screen.getByRole("option", { name: /Focused work.*model-a/ })).toBeTruthy();
    await fireEvent.change(selector, { target: { value: "com.example.model-setup/focused-work" } });
    expect(selectModelProfile).toHaveBeenCalledWith(
      "thread-1",
      "com.example.model-setup/focused-work",
    );
  });

  it("explains when configured tools are outside Chat's grants", async () => {
    const receipt = {
      source_app_id: "com.example.model-setup",
      source_app_version: "0.1.0",
      profile_id: "focused-work",
      profile_digest: "a".repeat(64),
      title: "Focused work",
      connector_id: "llm-provider/local",
      model: "model-a",
      reasoning: null,
      temperature: null,
      max_output_tokens: null,
      tool_refs: ["notes/read", "notes/write"],
    } satisfies import("$lib/api").ChatModelProfileReceipt;
    vi.mocked(api.listChatModelProfiles).mockResolvedValue([{
      ...receipt,
      source_app_name: "Model Setup",
      description: "Use only note reads.",
      effective_tool_refs: ["notes/read"],
      unavailable_tool_refs: ["notes/write"],
      available: true,
      availability_reason: null,
    }]);
    seedActiveThread(thread({
      model_profile_ref: "focused-work",
      model_profile_receipt: receipt,
    }));
    render(ChatSurface);

    await screen.findByRole("option", { name: /Model Setup.*Focused work.*model-a/ });
    const selector = await screen.findByRole("combobox", { name: "Model profile" }) as HTMLSelectElement;
    expect(selector.value).toBe("com.example.model-setup/focused-work");
    expect(await screen.findByText(/Not granted to Chat and excluded: notes\/write/)).toBeTruthy();
    expect(screen.getByText(/1 of 2 profile tools available/)).toBeTruthy();
  });
});

describe("ChatSurface composer", () => {
  it("supplies the active resource to the thread-actions contract", async () => {
    seedActiveThread();

    render(ChatSurface);

    await vi.waitFor(() => {
      expect(validateExtensionContext).toHaveBeenCalledWith("chat", "thread-actions", {
        thread_id: "thread-1",
        resource_id: "chat-thread-1",
        revision: 0,
      });
    });

    activeChatThread.set(thread({ revision: 1 }));
    await vi.waitFor(() => {
      expect(validateExtensionContext).toHaveBeenCalledWith("chat", "thread-actions", {
        thread_id: "thread-1",
        resource_id: "chat-thread-1",
        revision: 1,
      });
    });
  });

  it("names a thread's identity only in the thread-principal-actions contract", async () => {
    const identity = "identity.6f1d2c3b-4a5e-4f60-8a7b-9c0d1e2f3a4b";
    const context = { thread_id: "thread-1", resource_id: "chat-thread-1", revision: 0 };
    seedActiveThread();
    render(ChatSurface);
    await vi.waitFor(() => {
      expect(validateExtensionContext).toHaveBeenCalledWith("chat", "thread-principal-actions", { ...context, principal: "chat" });
    });

    // Binding an identity before the first message keeps the revision.
    vi.mocked(validateExtensionContext).mockClear();
    const slots = document.querySelector(".composer-context");
    expect(slots).not.toBeNull();
    activeChatThread.set(thread({ identity_id: identity }));
    await vi.waitFor(() => {
      expect(validateExtensionContext).toHaveBeenCalledWith("chat", "thread-principal-actions", { ...context, principal: identity });
    });
    expect(document.querySelector(".composer-context"), "frames read their context once, so they remount").not.toBe(slots);
    for (const [, point, value] of vi.mocked(validateExtensionContext).mock.calls) {
      if (point !== "thread-principal-actions") expect(JSON.stringify(value)).not.toContain(identity);
    }
  });

  it("supplies the declared composer-context contract", async () => {
    seedActiveThread();

    render(ChatSurface);

    await vi.waitFor(() => {
      expect(validateExtensionContext).toHaveBeenCalledWith("chat", "composer-context", {
        thread_id: "thread-1",
        selection: "",
        request_id: "thread-1:0",
      });
    });
  });

  it("sends on Enter, keeps Shift+Enter and IME composition as newline", async () => {
    seedActiveThread();
    render(ChatSurface);
    const composer = screen.getByLabelText("chat message");

    await fireEvent.input(composer, { target: { value: "hello" } });
    await fireEvent.keyDown(composer, { key: "Enter", shiftKey: true });
    expect(sendMessageToActiveThread).not.toHaveBeenCalled();

    await fireEvent.keyDown(composer, { key: "Enter", isComposing: true });
    expect(sendMessageToActiveThread).not.toHaveBeenCalled();

    await fireEvent.keyDown(composer, { key: "Enter" });
    await vi.waitFor(() => {
      expect(sendMessageToActiveThread).toHaveBeenCalledWith("hello", []);
    });
    expect((composer as HTMLTextAreaElement).value).toBe("");
  });

  it("restores the draft and shows a compact error when sending fails", async () => {
    seedActiveThread();
    sendMessageToActiveThread.mockRejectedValueOnce(new CommandError("kernel_busy", "kernel busy", true));
    render(ChatSurface);
    const composer = screen.getByLabelText("chat message");

    await fireEvent.input(composer, { target: { value: "important message" } });
    await fireEvent.keyDown(composer, { key: "Enter" });

    expect(await screen.findByText(/Couldn't send your message/)).toBeTruthy();
    expect((composer as HTMLTextAreaElement).value).toBe("important message");
  });

  it("leads from a refused send to the permissions of the chat's identity", async () => {
    getThreadIdentity.mockResolvedValue({ identity_id: "identity-1", display_name: "Researcher", model_access: "local-only" });
    seedActiveThread(thread({ identity_id: "identity-1" }));
    sendMessageToActiveThread.mockRejectedValueOnce(new CommandError("command_failed", "no permission covers this run", false));
    render(ChatSurface);
    const composer = screen.getByLabelText("chat message");
    await fireEvent.input(composer, { target: { value: "hello" } });
    await fireEvent.keyDown(composer, { key: "Enter" });

    expect(await screen.findByText(/No permission covers this run\./)).toBeTruthy();
    await fireEvent.click(screen.getByRole("button", { name: "Open Permissions" }));
    expect(get(permissionTarget)).toMatchObject({ kind: "app", appId: "identity-1" });
  });

  it("announces a finished reply once, not while it is written", async () => {
    const question = chatMessage({ id: "m1", role: "user", text: "hi" });
    seedActiveThread(thread({ messages: [question] }));
    sendingChatThreadIds.set(new Set(["thread-1"]));
    render(ChatSurface);
    const announced = () => screen.queryByText(/^Reply finished\./);
    expect(announced()).toBeNull();

    activeChatThread.set(thread({ messages: [question, chatMessage({ id: "m2", role: "assistant", text: "Hello there" })] }));
    sendingChatThreadIds.set(new Set());
    await vi.waitFor(() => expect(announced()?.textContent).toBe("Reply finished. Hello there"));
    expect(announced()?.getAttribute("role")).toBe("status");
  });

  it("keeps text typed before the first conversation opened", async () => {
    render(ChatSurface);
    const composer = screen.getByLabelText("chat message") as HTMLTextAreaElement;
    await fireEvent.input(composer, { target: { value: "typed early" } });

    chatDrafts.set(new Map([["thread-1", { text: "recovered draft", contributions: [], images: [] }]]));
    seedActiveThread();

    await vi.waitFor(() => expect(get(chatDrafts).get("thread-1")?.text).toBe("recovered draft\n\ntyped early"));
    expect(composer.value).toBe("recovered draft\n\ntyped early");
  });

  it("gives text typed while a new chat opens to that chat, not the old one", async () => {
    seedActiveThread();
    let opened!: () => void;
    createNewChatThread.mockReturnValueOnce(new Promise((resolve) => { opened = resolve as () => void; }));
    render(ChatSurface);
    const composer = screen.getByLabelText("chat message") as HTMLTextAreaElement;

    await fireEvent.click(screen.getByRole("button", { name: "New chat" }));
    await fireEvent.input(composer, { target: { value: "for the new chat" } });
    await fireEvent.keyDown(composer, { key: "Enter" });
    expect(sendMessageToActiveThread).not.toHaveBeenCalled();

    seedActiveThread({ ...thread(), id: "thread-2" });
    opened();
    await vi.waitFor(() => expect(get(chatDrafts).get("thread-2")?.text).toBe("for the new chat"));
    expect(get(chatDrafts).get("thread-1")?.text ?? "").toBe("");
    expect(composer.value).toBe("for the new chat");
  });

  it("explains an undelivered message once and returns its text", async () => {
    seedActiveThread();
    const outcome = unreceivedSend(true);
    chatSendNotices.set(new Map([["thread-1", outcome.message]]));
    sendMessageToActiveThread.mockRejectedValueOnce(outcome);
    render(ChatSurface);
    const composer = screen.getByLabelText("chat message") as HTMLTextAreaElement;

    await fireEvent.input(composer, { target: { value: "lost on the way" } });
    await fireEvent.keyDown(composer, { key: "Enter" });

    await vi.waitFor(() => expect(composer.value).toBe("lost on the way"));
    expect(screen.getAllByText(/did not receive your last message/)).toHaveLength(1);
    expect(screen.queryByText(/Couldn't send your message/)).toBeNull();
    chatSendNotices.set(new Map());
  });

  it("restores failed context without discarding text typed during the send", async () => {
    seedActiveThread();
    let rejectSend!: (error: Error) => void;
    sendMessageToActiveThread.mockReturnValueOnce(new Promise((_, reject) => { rejectSend = reject; }));
    render(ChatSurface);
    const composer = screen.getByLabelText("chat message");

    await fireEvent.input(composer, { target: { value: "first request" } });
    await fireEvent.keyDown(composer, { key: "Enter" });
    await fireEvent.input(composer, { target: { value: "next thought" } });
    rejectSend(new Error("transport lost"));

    await vi.waitFor(() => {
      expect((composer as HTMLTextAreaElement).value).toBe("first request\n\nnext thought");
    });
  });

  it("disables send without an active thread", () => {
    render(ChatSurface);
    const send = screen.getByLabelText("send message") as HTMLButtonElement;
    expect(send.disabled).toBe(true);
  });

  it("keeps attached draft context out of the textarea", async () => {
    seedActiveThread();
    chatDrafts.set(new Map([["thread-1", {
      text: "Add my question here",
      contributions: [{
        source_app_id: "notes",
        source_app_version: "1.0.0",
        source_contract: 1,
        item_id: "context-1",
        revision: 1,
        digest: "digest",
        completeness: "complete",
        lifecycle: "accepted",
        kind: "text-snapshot",
        title: "Planning",
        body: { text: "Book the train" },
        created_at: "2026-07-26T10:00:00Z",
        updated_at: "2026-07-26T10:00:00Z",
      }],
      images: [],
    }]]));
    render(ChatSurface);

    expect((screen.getByLabelText("chat message") as HTMLTextAreaElement).value).toBe("Add my question here");
    expect((screen.getByLabelText("chat message") as HTMLTextAreaElement).value).not.toContain("Book the train");
  });

  it("offers use selected snapshot only for retained text snapshots", async () => {
    seedActiveThread();
    chatDrafts.set(new Map([["thread-1", {
      text: "",
      contributions: [{
        source_app_id: "notes",
        source_app_version: "1.0.0",
        source_contract: 1,
        item_id: "context-1",
        revision: 1,
        digest: "digest",
        completeness: "complete",
        lifecycle: "accepted",
        kind: "text-snapshot",
        title: "Planning",
        body: { text: "Remember the train" },
        created_at: "2026-07-26T10:00:00Z",
        updated_at: "2026-07-26T10:00:00Z",
      }],
      images: [],
    }]]));
    render(ChatSurface);

    expect(screen.getByRole("button", { name: "Use selected snapshot" })).toBeTruthy();
  });
});

describe("ChatSurface approval state", () => {
  it("shows a waiting-for-approval banner while trusted chrome has a prompt open", async () => {
    seedActiveThread();
    render(ChatSurface);
    expect(screen.queryByText("Waiting for approval")).toBeNull();

    pendingChromeRequests.set(1);
    await vi.waitFor(() => {
      expect(screen.getAllByText("Waiting for approval").length).toBeGreaterThan(0);
    });
    expect(screen.getByText("Respond to the approval prompt to continue.")).toBeTruthy();
  });
});

describe("ChatSurface thread management", () => {
  it("leaves initial thread creation to host startup", async () => {
    render(ChatSurface);

    await vi.waitFor(() => expect(ensureChatThread).not.toHaveBeenCalled());
    expect(screen.queryByText("Couldn't open that chat. Try again.")).toBeNull();
  });

  it("renames a thread and closes the editor on success", async () => {
    seedActiveThread();
    render(ChatSurface);

    await fireEvent.click(screen.getByLabelText("rename chat"));
    const input = screen.getByLabelText("rename chat") as HTMLInputElement;
    await fireEvent.input(input, { target: { value: "Summer trip" } });
    await fireEvent.keyDown(input, { key: "Enter" });

    await vi.waitFor(() => {
      expect(renameExistingChatThread).toHaveBeenCalledWith("thread-1", "Summer trip");
    });
    expect(screen.queryByRole("textbox", { name: "rename chat" })).toBeNull();
  });

  it("keeps the rename editor open with an error when renaming fails", async () => {
    seedActiveThread();
    renameExistingChatThread.mockRejectedValueOnce(new CommandError("kernel_busy", "kernel busy", true));
    render(ChatSurface);

    await fireEvent.click(screen.getByLabelText("rename chat"));
    const input = screen.getByLabelText("rename chat") as HTMLInputElement;
    await fireEvent.input(input, { target: { value: "Summer trip" } });
    await fireEvent.keyDown(input, { key: "Enter" });

    expect(await screen.findByText(/Couldn't rename the chat/)).toBeTruthy();
    expect(screen.getByLabelText("rename chat")).toBeTruthy();
    expect(input.value).toBe("Summer trip");
  });

  it("cancels a rename with Escape without saving", async () => {
    seedActiveThread();
    render(ChatSurface);

    await fireEvent.click(screen.getByLabelText("rename chat"));
    const input = screen.getByLabelText("rename chat") as HTMLInputElement;
    await fireEvent.keyDown(input, { key: "Escape" });

    expect(renameExistingChatThread).not.toHaveBeenCalled();
    expect(screen.queryByRole("textbox", { name: "rename chat" })).toBeNull();
  });

  it("deletes only after confirmation and keeps the confirm open on failure", async () => {
    seedActiveThread();
    deleteExistingChatThread.mockRejectedValueOnce(new CommandError("kernel_busy", "kernel busy", true));
    render(ChatSurface);

    await fireEvent.click(screen.getByLabelText("delete chat"));
    expect(screen.getByText("Delete this chat permanently? This cannot be undone.")).toBeTruthy();
    expect(deleteExistingChatThread).not.toHaveBeenCalled();

    await fireEvent.click(screen.getByRole("button", { name: "Delete" }));
    expect(await screen.findByText(/Couldn't delete the chat/)).toBeTruthy();
    expect(screen.getByText("Delete this chat permanently? This cannot be undone.")).toBeTruthy();

    await fireEvent.click(screen.getByRole("button", { name: "Delete" }));
    await vi.waitFor(() => {
      expect(deleteExistingChatThread).toHaveBeenCalledTimes(2);
    });
  });

  it("surfaces a compact error when creating a chat fails permanently", async () => {
    seedActiveThread();
    createNewChatThread.mockRejectedValueOnce(new Error("chat storage unavailable"));
    render(ChatSurface);

    await fireEvent.click(screen.getByRole("button", { name: "New chat" }));
    expect(await screen.findByText(/Couldn't create a new chat/)).toBeTruthy();

    await fireEvent.click(screen.getByRole("button", { name: "Dismiss" }));
    expect(screen.queryByText(/Couldn't create a new chat/)).toBeNull();
  });

  it("marks only other threads in the list as working, the open one has its own indicator", async () => {
    const active = thread();
    seedActiveThread(active);
    sendingChatThreadIds.set(new Set([active.id]));
    render(ChatSurface);

    expect(await screen.findByText("Waiting for the reply")).toBeTruthy();
    expect(screen.queryByTitle("Working on a reply")).toBeNull();
    expect(screen.queryByText("Working")).toBeNull();
    expect(screen.queryByText("Thinking")).toBeNull();
  });

  it("explains that a running chat is stopped before it is deleted", async () => {
    const active = thread();
    seedActiveThread(active);
    sendingChatThreadIds.set(new Set([active.id]));
    render(ChatSurface);

    await fireEvent.click(screen.getByLabelText("delete chat"));
    expect(screen.getByText(/still replying/)).toBeTruthy();
    await fireEvent.click(screen.getByRole("button", { name: "Cancel and delete" }));

    expect(cancelAndDeleteChatThread).toHaveBeenCalledWith(active.id);
    expect(deleteExistingChatThread).not.toHaveBeenCalled();
  });

  it("offers to stop a reply that another page started", async () => {
    const active = thread();
    seedActiveThread(active);
    vi.mocked(chatStores.followOpenReply).mockImplementationOnce(async (threadId) => {
      sendingChatThreadIds.set(new Set([threadId]));
    });
    render(ChatSurface);

    await fireEvent.click(screen.getByLabelText("delete chat"));
    expect(await screen.findByRole("button", { name: "Cancel and delete" })).toBeTruthy();
  });
});

describe("ChatSurface empty state", () => {
  it("links directly to model-provider settings when no default is configured", async () => {
    hostConfig.set(unconfiguredHostConfig());
    seedActiveThread();
    render(ChatSurface);

    await fireEvent.click(screen.getByRole("button", { name: "Configure model provider" }));

    expect(get(currentTab)).toBe("settings");
    expect(get(appSettingsTarget)).toMatchObject({
      appId: "llm-provider",
      displayName: "LLM Provider",
    });
  });

  it("shows generic suggestions independent of installed app tools", () => {
    availableCapabilitiesFor.mockResolvedValue([{
      provider_app_id: "com.example.tasks",
      provider_display_name: "Tasks",
      capability: "task.create",
      description: "Create a task",
      input_schema: {},
      authorizations: [{ data_scope: { kind: "none" }, condition: "notify" }],
    }]);
    seedActiveThread();
    const { container } = render(ChatSurface);

    expect(screen.getByText("Ask anything")).toBeTruthy();
    expect(container.querySelector('.greeting-avatar svg[aria-label="Kestral"]')).toBeTruthy();
    expect(screen.getByText("Draft a message")).toBeTruthy();
    expect(screen.queryByText("Create a note")).toBeNull();
  });

  it("never replaces typed text with a starter idea", async () => {
    seedActiveThread();
    render(ChatSurface);
    const composer = screen.getByLabelText("chat message") as HTMLTextAreaElement;
    await fireEvent.input(composer, { target: { value: "my own words" } });
    await fireEvent.click(screen.getByText("Draft a message"));

    expect(composer.value).toBe("my own words");
    expect(document.activeElement).toBe(composer);
  });

  it("enables Send for text typed before the first chat existed", async () => {
    render(ChatSurface);
    await fireEvent.input(screen.getByLabelText("chat message"), { target: { value: "early" } });
    seedActiveThread();

    await vi.waitFor(() =>
      expect((screen.getByLabelText("send message") as HTMLButtonElement).disabled).toBe(false));
    expect((screen.getByLabelText("chat message") as HTMLTextAreaElement).value).toBe("early");
  });

  it("offers Retry and Edit after a failed reply", async () => {
    seedActiveThread(thread({
      messages: [
        chatMessage({ id: "m1", role: "user", text: "Plan the trip" }),
        chatMessage({ id: "m2", role: "assistant", text: "No reply.", status: "failed" }),
      ],
    }));
    render(ChatSurface);

    expect(screen.getByRole("button", { name: "Retry" })).toBeTruthy();
    await fireEvent.click(screen.getByRole("button", { name: "Edit" }));
    expect((screen.getByLabelText("chat message") as HTMLTextAreaElement).value).toBe("Plan the trip");
  });

  it("offers Continue on a reply cut off at a length limit", () => {
    seedActiveThread(thread({
      messages: [
        chatMessage({ id: "m1", role: "user", text: "Tell me everything" }),
        chatMessage({ id: "m2", role: "assistant", text: "Part", status: "completed" }),
        chatMessage({ id: "m3", role: "system", text: "This reply was cut off because the model reached its limit.", status: "completed" }),
      ],
    }));
    render(ChatSurface);

    expect(screen.getByRole("button", { name: "Continue" })).toBeTruthy();
  });

  it("renders conversation messages once they exist", () => {
    seedActiveThread(
      thread({
        messages: [
          chatMessage({ id: "m1", role: "user", text: "What's on my list?" }),
        ],
      }),
    );
    render(ChatSurface);

    expect(screen.queryByText("Ask anything")).toBeNull();
    expect(screen.getByText("What's on my list?")).toBeTruthy();
  });

  it("offers to send an interrupted turn again and never does so by itself", async () => {
    seedActiveThread(
      thread({
        messages: [
          chatMessage({ id: "m1", role: "user", text: "Book the room", status: "interrupted" }),
        ],
      }),
    );
    render(ChatSurface);

    expect(screen.getByText(/was not sent again/)).toBeTruthy();
    expect(chatStores.sendMessageAgain).not.toHaveBeenCalled();
    await fireEvent.click(screen.getByRole("button", { name: "Send again" }));

    expect(chatStores.sendMessageAgain).toHaveBeenCalledWith("Book the room", []);
  });
});

describe("ChatSurface after a reply stopped", () => {
  const message = (id: string, text: string) => ({
    id,
    role: "assistant" as const,
    text,
    status: "cancelled" as const,
    run_id: "run-1",
    artifact_ids: [],
    created_at: "2026-07-01T10:00:00Z",
    completed_at: null,
  });
  const stopped = () =>
    thread({
      messages: [
        message("partial", "tok0 tok1"),
        message("note", "The reply above is incomplete. Request cancelled."),
      ],
    });

  it("shows the kept text and its explanation as one reply", () => {
    seedActiveThread(stopped());
    const { container } = render(ChatSurface);

    expect(container.querySelectorAll("article.entry")).toHaveLength(1);
    expect(screen.getAllByText("Cancelled")).toHaveLength(1);
    expect(screen.getByText("The reply above is incomplete. Request cancelled.")).toBeTruthy();
  });

  it("keeps a reader who was at the end there when the ledger adds reply actions", async () => {
    seedActiveThread(stopped());
    const scrollTo = vi.mocked(Element.prototype.scrollTo);
    render(ChatSurface);
    await vi.waitFor(() => expect(scrollTo).toHaveBeenCalled());

    scrollTo.mockClear();
    records.set([]);
    await vi.waitFor(() => expect(scrollTo).toHaveBeenCalled());
  });

  it("does not move a reader who scrolled up when the ledger changes", async () => {
    seedActiveThread(stopped());
    const scrollTo = vi.mocked(Element.prototype.scrollTo);
    const { container } = render(ChatSurface);
    await vi.waitFor(() => expect(scrollTo).toHaveBeenCalled());
    const log = container.querySelector(".log") as HTMLElement;
    Object.defineProperty(log, "scrollHeight", { configurable: true, value: 2000 });
    Object.defineProperty(log, "clientHeight", { configurable: true, value: 500 });
    await fireEvent.scroll(log);

    scrollTo.mockClear();
    records.set([]);
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(scrollTo).not.toHaveBeenCalled();
  });
});

describe("ChatSurface identity", () => {
  const finance: Identity = {
    id: "identity-finance",
    display_name: "Finance",
    agent_app_id: "engine",
    profile_id: "llm-provider/finance",
    instructions: "",
    skills: [],
    zone: "local",
    model_access: "local-only",
  };
  const asChat = (model_access: ThreadIdentity["model_access"]): ThreadIdentity =>
    ({ identity_id: null, display_name: "Chat", model_access });
  const asFinance = (model_access: ThreadIdentity["model_access"]): ThreadIdentity =>
    ({ identity_id: finance.id, display_name: "Finance", model_access });
  const badge = () => screen.getByLabelText("Active identity").textContent?.replace(/\s+/g, " ").trim();

  beforeEach(() => {
    listIdentities.mockResolvedValue([finance]);
    getThreadIdentity.mockResolvedValue(asChat("local-only"));
  });

  it("names Chat and its own zone on an unbound thread", async () => {
    getThreadIdentity.mockResolvedValue(asChat("cloud-enabled"));
    seedActiveThread();
    render(ChatSurface);
    await vi.waitFor(() => expect(badge()).toBe("Chat Cloud-enabled"));
    expect(screen.getByRole("option", { name: "Finance · Local-only" })).toBeTruthy();
  });

  it("updates the zone when grants change", async () => {
    getThreadIdentity.mockResolvedValue(asFinance("local-only"));
    seedActiveThread(thread({ identity_id: finance.id }));
    render(ChatSurface);
    await vi.waitFor(() => expect(badge()).toBe("Finance Local-only"));
    getThreadIdentity.mockResolvedValue(asFinance("none"));
    grantsRevision.update((revision) => revision + 1);
    await vi.waitFor(() => expect(badge()).toBe("Finance No model access"));
  });

  it("never shows one thread's answer on another", async () => {
    seedActiveThread(thread({ identity_id: finance.id }));
    let late!: (value: ThreadIdentity) => void;
    getThreadIdentity.mockReturnValue(new Promise((resolve) => (late = resolve)));
    render(ChatSurface);
    await vi.waitFor(() => expect(getThreadIdentity).toHaveBeenCalledWith("thread-1"));
    getThreadIdentity.mockReturnValue(new Promise(() => {}));
    seedActiveThread(thread({ id: "thread-2" }));
    late(asFinance("local-only"));
    await vi.waitFor(() => expect(getThreadIdentity).toHaveBeenCalledWith("thread-2"));
    expect(screen.queryByLabelText("Active identity")).toBeNull();
  });

  it("removes the zone when the host cannot confirm it", async () => {
    vi.spyOn(console, "error").mockImplementation(() => {});
    seedActiveThread();
    render(ChatSurface);
    await vi.waitFor(() => expect(badge()).toBe("Chat Local-only"));
    getThreadIdentity.mockRejectedValue(new Error("unreachable"));
    grantsRevision.update((revision) => revision + 1);
    await vi.waitFor(() => expect(screen.queryByLabelText("Active identity")).toBeNull());
  });

  it("hides Chat's model and engine choices, which a bound thread ignores", async () => {
    vi.mocked(api.listChatAgentEngines).mockResolvedValueOnce([{
      app_id: "engine", display_name: "Engine", version: "1", contract: "agent.run",
      features: [], available: true, availability_reason: null,
    }]);
    getThreadIdentity.mockResolvedValue(asFinance("local-only"));
    seedActiveThread(thread({ identity_id: finance.id }));
    render(ChatSurface);
    await screen.findByText(/always uses engine with llm-provider\/finance/);
    expect(screen.queryByLabelText("Agent engine")).toBeNull();
  });

  it("stops a chat whose identity was deleted", async () => {
    getThreadIdentity.mockResolvedValue({ identity_id: "identity-gone", display_name: null, model_access: "none" });
    const gone = thread({ identity_id: "identity-gone", messages: [chatMessage({ id: "m1", role: "user", text: "hi" })] });
    chatDrafts.set(new Map([[gone.id, { text: "next", contributions: [], images: [] }]]));
    seedActiveThread(gone);
    render(ChatSurface);
    await screen.findByText(/identity was deleted. You can still read the chat/);
    expect(badge()).toBe("Deleted identity No model access");
    expect(screen.queryByRole("button", { name: "Tools" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Model context" })).toBeNull();
    expect((screen.getByLabelText("send message") as HTMLButtonElement).disabled).toBe(true);
  });
});

describe("ChatSurface history limit", () => {
  const getWindow = vi.mocked(api.getChatHistoryWindow);
  const notice = "The model no longer sees the messages above this line.";
  const messages = [
    chatMessage({ id: "m1", role: "user", text: "First question" }),
    chatMessage({ id: "m2", role: "tool-status", text: "Used notes / search.", run_id: "run-1", status: "completed" }),
    chatMessage({ id: "m3", role: "user", text: "Second question" }),
  ];

  it("marks where the part sent to the model begins", async () => {
    // The first sent record is hidden, so the line moves to the next message.
    getWindow.mockResolvedValue({ first_sent_message_id: "m2", leaves_out_older: true, first_sent_is_shortened: false });
    seedActiveThread(thread({ messages }));
    render(ChatSurface);

    const line = await screen.findByText(notice, { exact: false });
    expect(screen.getByText("First question").compareDocumentPosition(line)
      & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(line.compareDocumentPosition(screen.getByText("Second question"))
      & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(line.textContent).not.toContain("too long");

    line.scrollIntoView = vi.fn();
    await fireEvent.click(screen.getByRole("button", { name: "Show from where" }));
    expect(line.scrollIntoView).toHaveBeenCalled();
    expect(document.activeElement).toBe(line);
  });

  it("says when a message is sent only in part", async () => {
    getWindow.mockResolvedValue({ first_sent_message_id: "m3", leaves_out_older: true, first_sent_is_shortened: true });
    seedActiveThread(thread({ messages }));
    render(ChatSurface);
    expect((await screen.findByText(notice, { exact: false })).textContent).toContain("sees only its beginning");
  });

  it("stays quiet while the whole chat is sent, and asks again after a reply", async () => {
    getWindow.mockResolvedValue({ first_sent_message_id: "m1", leaves_out_older: false, first_sent_is_shortened: false });
    seedActiveThread(thread({ messages }));
    render(ChatSurface);
    await vi.waitFor(() => expect(getWindow).toHaveBeenCalledTimes(1));
    expect(screen.queryByText(notice, { exact: false })).toBeNull();

    getWindow.mockResolvedValue({ first_sent_message_id: "m3", leaves_out_older: true, first_sent_is_shortened: false });
    activeChatThread.set(thread({ revision: 1, messages: [...messages, chatMessage({ id: "m4", role: "assistant", text: "Answer" })] }));
    expect(await screen.findByText(notice, { exact: false })).toBeTruthy();
  });

  it("never shows one chat's line in another", async () => {
    getWindow.mockResolvedValue({ first_sent_message_id: "m3", leaves_out_older: true, first_sent_is_shortened: false });
    seedActiveThread(thread({ messages }));
    render(ChatSurface);
    await screen.findByText(notice, { exact: false });
    activeChatThread.set(thread({ id: "thread-2", resource_id: "chat-thread-2" }));
    await vi.waitFor(() => expect(screen.queryByText(notice, { exact: false })).toBeNull());
    expect(screen.queryByRole("button", { name: "Show from where" })).toBeNull();
  });
});

describe("ChatSurface images", () => {
  const picture = { sha256: "a".repeat(64), name: "plan.png", media_type: "image/png" as const, content: "iVBORw0KGgo=" };
  const draft = (images = [picture]) => chatDrafts.set(new Map([["thread-1", { text: "What is this?", contributions: [], images }]]));
  const sendButton = () => screen.getByLabelText("send message") as HTMLButtonElement;

  it("shows an attached image, sends it with the question and lets the owner remove it", async () => {
    seedActiveThread();
    draft();
    render(ChatSurface);
    expect((await screen.findByAltText("plan.png")).getAttribute("src")).toBe("data:image/png;base64,iVBORw0KGgo=");

    await fireEvent.click(sendButton());
    expect(sendMessageToActiveThread).toHaveBeenCalledWith("What is this?", [picture]);

    draft();
    await fireEvent.click(await screen.findByRole("button", { name: "Remove plan.png" }));
    expect(screen.queryByAltText("plan.png")).toBeNull();
  });

  it("gives the images back with the text when a send fails", async () => {
    seedActiveThread();
    draft();
    sendMessageToActiveThread.mockRejectedValueOnce(new Error("offline"));
    render(ChatSurface);
    await fireEvent.click(sendButton());
    expect(await screen.findByAltText("plan.png")).toBeTruthy();
    expect((screen.getByLabelText("chat message") as HTMLTextAreaElement).value).toBe("What is this?");
  });

  it("does not send images to an agent and offers the model itself", async () => {
    seedActiveThread(thread({ chat_agent_engine_ref: "com.example.agent" }));
    vi.mocked(api.listChatAgentEngines).mockResolvedValueOnce([
      { app_id: "com.example.agent", display_name: "Agent", version: "1.0.0", available: true, unavailable_reason: null },
    ] as unknown as Awaited<ReturnType<typeof api.listChatAgentEngines>>);
    draft();
    render(ChatSurface);
    await screen.findByText("Agent can't read images yet.", { exact: false });
    expect(sendButton().disabled).toBe(true);
    await fireEvent.click(screen.getByRole("button", { name: "Use Plain LLM" }));
    expect(selectChatAgentEngine).toHaveBeenCalledWith("thread-1", null);
  });

  it("keeps text that was copied together with its picture as text", async () => {
    seedActiveThread();
    render(ChatSurface);
    const paste = (types: string[]) => {
      const event = new Event("paste", { bubbles: true, cancelable: true });
      Object.assign(event, { clipboardData: { types, files: [new File(["x"], "broken.png", { type: "image/png" })] } });
      screen.getByLabelText("chat message").dispatchEvent(event);
      return event.defaultPrevented;
    };
    expect(paste(["text/plain", "Files"])).toBe(false);
    expect(paste(["Files"])).toBe(true);
    // jsdom cannot decode images, which is also what a damaged file does.
    expect(await screen.findByText("broken.png can't be opened as an image.")).toBeTruthy();
  });

  it("shows the images of a sent message and sends them again", async () => {
    const { content: _, ...sent } = picture;
    vi.mocked(api.getChatImage).mockResolvedValue({ media_type: "image/png", content_base64: "iVBORw0KGgo=" });
    seedActiveThread(thread({ messages: [
      chatMessage({ id: "m1", role: "user", text: "What is this?", status: "interrupted", images: [sent] }),
    ] }));
    render(ChatSurface);
    expect((await screen.findByAltText("plan.png")).getAttribute("src")).toContain("data:image/png");
    await fireEvent.click(screen.getByRole("button", { name: "Send again" }));
    expect(chatStores.sendMessageAgain).toHaveBeenCalledWith("What is this?", [sent]);
  });
});
