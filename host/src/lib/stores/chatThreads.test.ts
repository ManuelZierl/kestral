import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { get } from "svelte/store";
import { webcrypto } from "node:crypto";
import { bindWorkspaceStorage, endWorkspaceSession, workspaceKey } from "./workspace";

import type { Artifact, ChatImageRef, ChatStreamEvent, ChatThread, ChatThreadSummary, FilePart } from "$lib/api";
import type { DraftImage } from "$lib/chat/chatImages";

const backend = vi.hoisted(() => ({
  nextId: 1,
  threads: [] as ChatThread[],
  artifacts: [] as Artifact[],
}));

function cloneThread(thread: ChatThread): ChatThread {
  return JSON.parse(JSON.stringify(thread)) as ChatThread;
}

function summarize(thread: ChatThread): ChatThreadSummary {
  return {
    id: thread.id,
    title: thread.title,
    created_at: thread.created_at,
    updated_at: thread.updated_at,
    message_count: thread.messages.length,
  };
}

vi.mock("$lib/api", () => ({
  listChatThreads: vi.fn(async () =>
    backend.threads
      .map(summarize)
      .sort((left, right) => right.updated_at.localeCompare(left.updated_at)),
  ),
  listArtifacts: vi.fn(async () => backend.artifacts),
  getChatThread: vi.fn(async (threadId: string) => {
    const thread = backend.threads.find((candidate) => candidate.id === threadId);
    if (!thread) throw new Error(`unknown chat thread: ${threadId}`);
    return cloneThread(thread);
  }),
  createChatThread: vi.fn(async () => {
    const now = `2026-07-09T10:00:0${backend.nextId}Z`;
    const thread: ChatThread = {
      id: `thread-${backend.nextId++}`,
      resource_id: `chat-thread-${backend.nextId}`,
      revision: 0,
      title: "New chat",
      created_at: now,
      updated_at: now,
      messages: [],
      injected_contexts: [],
    };
    backend.threads.unshift(thread);
    return cloneThread(thread);
  }),
  renameChatThread: vi.fn(async (threadId: string, title: string) => {
    const thread = backend.threads.find((candidate) => candidate.id === threadId);
    if (!thread) throw new Error(`unknown chat thread: ${threadId}`);
    thread.title = title;
    thread.updated_at = `2026-07-09T11:00:0${backend.nextId}Z`;
    thread.revision += 1;
    return cloneThread(thread);
  }),
  deleteChatThread: vi.fn(async (threadId: string) => {
    backend.threads = backend.threads.filter((thread) => thread.id !== threadId);
  }),
  sendChatMessage: vi.fn(async (
    threadId: string,
    message: string,
    images: ChatImageRef[],
    requestId: string,
    onStream: (event: ChatStreamEvent) => void,
  ) => {
    onStream({ kind: "llm-stream-delta", content: "reply", reasoning: "" });
    const thread = backend.threads.find((candidate) => candidate.id === threadId);
    if (!thread) throw new Error(`unknown chat thread: ${threadId}`);
    thread.messages.push({
      id: `message-${thread.messages.length + 1}`,
      role: "user",
      text: message,
      run_id: null,
      artifact_ids: [],
      images: images.map((image) => ({ ...image, media_type: "image/png" as const })),
      status: "completed",
      created_at: "2026-07-09T09:00:00.000Z",
      completed_at: "2026-07-09T09:00:01.000Z",
      client_request_id: requestId,
    });
    thread.updated_at = `2026-07-09T12:00:0${backend.nextId}Z`;
    return { thread: cloneThread(thread) };
  }),
  putChatImagePart: vi.fn(async (_requestId: string, index: number, part: FilePart) => {
    const received = part.offsetBytes + atob(part.contentBase64).length;
    return {
      received_bytes: received,
      total_bytes: part.totalBytes,
      sha256: received === part.totalBytes ? `stored-${index}` : null,
    };
  }),
  getChatImage: vi.fn(),
  setChatThreadProfile: vi.fn(async (threadId: string) => {
    const thread = backend.threads.find((candidate) => candidate.id === threadId);
    if (!thread) throw new Error(`unknown chat thread: ${threadId}`);
    return cloneThread(thread);
  }),
  setChatModelProfile: vi.fn(async (threadId: string) => {
    const thread = backend.threads.find((candidate) => candidate.id === threadId);
    if (!thread) throw new Error(`unknown chat thread: ${threadId}`);
    return cloneThread(thread);
  }),
  setChatAgentEngine: vi.fn(async (threadId: string) => {
    const thread = backend.threads.find((candidate) => candidate.id === threadId);
    if (!thread) throw new Error(`unknown chat thread: ${threadId}`);
    return cloneThread(thread);
  }),
  attachChatArtifact: vi.fn(async (threadId: string) => {
    const thread = backend.threads.find((candidate) => candidate.id === threadId);
    if (!thread) throw new Error(`unknown chat thread: ${threadId}`);
    return { thread: cloneThread(thread), contribution: {} };
  }),
  removeChatContribution: vi.fn(async (threadId: string) => {
    const thread = backend.threads.find((candidate) => candidate.id === threadId);
    if (!thread) throw new Error(`unknown chat thread: ${threadId}`);
    return cloneThread(thread);
  }),
  cancelChatMessage: vi.fn(async () => undefined),
  getChatRequestStatus: vi.fn(async () => ({ state: "unknown" })),
}));

import {
  cancelChatMessage,
  putChatImagePart,
  createChatThread,
  getChatRequestStatus,
  deleteChatThread,
  getChatThread,
  listArtifacts,
  listChatThreads,
  sendChatMessage,
  setChatThreadProfile,
} from "$lib/api";
import { artifacts, artifactsLoaded } from "$lib/stores/artifacts";
import {
  activeChatThread,
  activeChatThreadId,
  chatThreads,
  cancelAndDeleteChatThread,
  createNewChatThread,
  deleteExistingChatThread,
  followOpenReply,
  ensureChatThread,
  renameExistingChatThread,
  parsePendingSends,
  resetChatThreads,
  selectAssistantProfile,
  selectChatThread,
  sendMessageAgain,
  sendMessageToActiveThread,
  chatDrafts,
  setChatDraftText,
  chatSendNotices,
  reconcileSends,
  refreshChatThreads,
  sendingChatThreadIds,
  imageUploads,
  cancelMessageForActiveThread,
  streamingChatReplies,
} from "$lib/stores/chatThreads";
import { HostUnreachableError } from "$lib/commandError";
import { bindDraftSession, configureTabDrafts } from "./tabDrafts";
import { setNewChatEngine } from "./newChatEngine";

describe("chatThreads store", () => {
  beforeEach(() => {
    vi.stubGlobal("crypto", webcrypto);
    bindWorkspaceStorage("https://a.example", "profile-1");
    backend.nextId = 1;
    backend.threads = [];
    backend.artifacts = [];
    artifacts.set([]);
    artifactsLoaded.set(false);
    chatThreads.set([]);
    activeChatThread.set(null);
    activeChatThreadId.set(null);
    chatDrafts.set(new Map());
    vi.mocked(createChatThread).mockClear();

    const storage = new Map<string, string>();
    Object.defineProperty(globalThis, "localStorage", {
      configurable: true,
      value: {
        getItem: (key: string) => storage.get(key) ?? null,
        setItem: (key: string, value: string) => storage.set(key, value),
        removeItem: (key: string) => storage.delete(key),
      },
    });
  });

  it("rejects corrupt or unknown pending-send recovery formats", () => {
    expect(() => parsePendingSends("{}")).toThrow("unsupported storage format");
    expect(() => parsePendingSends(JSON.stringify({ version: 3, sends: {} }))).toThrow(
      "unsupported storage format",
    );
    expect(() => parsePendingSends(JSON.stringify({
      version: 2,
      sends: { "thread-1": { requestId: "", message: "hello" } },
    }))).toThrow("incomplete");
  });

  it("supports create, switch, rename, and delete thread flows", async () => {
    await createNewChatThread();
    await sendMessageToActiveThread("First chat");
    await createNewChatThread();

    const summaries = get(chatThreads);
    expect(summaries).toHaveLength(2);

    await selectChatThread(summaries[1].id);
    expect(get(activeChatThreadId)).toBe(summaries[1].id);

    await renameExistingChatThread(summaries[1].id, "Renamed thread");
    expect(get(activeChatThread)?.title).toBe("Renamed thread");
    expect(get(activeChatThread)?.revision).toBe(1);
    expect(get(chatThreads).some((thread) => thread.title === "Renamed thread")).toBe(true);

    await deleteExistingChatThread(summaries[1].id);
    expect(get(chatThreads)).toHaveLength(1);
    expect(get(activeChatThreadId)).toBe(get(chatThreads)[0]?.id ?? null);
  });

  it("reuses the current untouched new chat", async () => {
    await createNewChatThread();
    await createNewChatThread();

    expect(createChatThread).toHaveBeenCalledOnce();
    expect(backend.threads).toHaveLength(1);
    expect(get(chatThreads)).toHaveLength(1);
  });

  it("starts new chats with Plain LLM unless the person chose an engine for them", async () => {
    await createNewChatThread();
    expect(createChatThread).toHaveBeenLastCalledWith(null);

    setNewChatEngine("com.example.agent");
    // The untouched Plain LLM draft is not the chat that was asked for.
    await createNewChatThread();
    expect(createChatThread).toHaveBeenLastCalledWith("com.example.agent");
    setNewChatEngine(null);
  });

  it("selects an inactive untouched draft instead of creating another", async () => {
    await createNewChatThread();
    await sendMessageToActiveThread("Older conversation");
    const olderThreadId = get(activeChatThreadId)!;
    await createNewChatThread();
    const draftThreadId = get(activeChatThreadId)!;
    await selectChatThread(olderThreadId);

    await createNewChatThread();

    expect(get(activeChatThreadId)).toBe(draftThreadId);
    expect(createChatThread).toHaveBeenCalledTimes(2);
    expect(backend.threads).toHaveLength(2);
    expect(get(chatThreads)).toHaveLength(2);
  });

  it("shares concurrent new-chat scans instead of creating duplicate drafts", async () => {
    let releaseList!: () => void;
    const listGate = new Promise<void>((resolve) => { releaseList = resolve; });
    const realList = vi.mocked(listChatThreads).getMockImplementation()!;
    vi.mocked(listChatThreads).mockImplementationOnce(async () => {
      await listGate;
      return realList();
    });

    const first = createNewChatThread();
    const second = createNewChatThread();
    releaseList();
    await Promise.all([first, second]);

    expect(createChatThread).toHaveBeenCalledOnce();
    expect(backend.threads).toHaveLength(1);
  });

  it("keeps a configured empty chat distinct from the next new chat", async () => {
    await createNewChatThread();
    await sendMessageToActiveThread("Older conversation");
    const olderThreadId = get(activeChatThreadId)!;
    await createNewChatThread();
    const configuredDraftId = get(activeChatThreadId)!;
    await renameExistingChatThread(configuredDraftId, "Configured draft");
    await selectChatThread(olderThreadId);

    await createNewChatThread();

    expect(createChatThread).toHaveBeenCalledTimes(3);
    expect(get(chatThreads)).toHaveLength(3);
    expect(get(activeChatThreadId)).not.toBe(configuredDraftId);
  });

  it("reloads a persisted thread before creating a new one", async () => {
    backend.threads = [
      {
        id: "thread-persisted",
        resource_id: "chat-thread-persisted",
        revision: 1,
        title: "Saved thread",
        created_at: "2026-07-09T09:00:00Z",
        updated_at: "2026-07-09T09:05:00Z",
        injected_contexts: [],
        messages: [
          {
            id: "message-1",
            role: "assistant",
            text: "Welcome back",
            run_id: null,
            artifact_ids: [],
            status: "completed",
            created_at: "2026-07-09T09:00:00.000Z",
            completed_at: "2026-07-09T09:00:01.000Z",
          },
        ],
      },
    ];
    globalThis.localStorage.setItem(workspaceKey("kernel.active-chat-thread"), "thread-persisted");

    await ensureChatThread();

    expect(get(activeChatThreadId)).toBe("thread-persisted");
    expect(get(activeChatThread)?.messages[0]?.text).toBe("Welcome back");
    expect(get(chatThreads)).toHaveLength(1);
    expect(backend.threads).toHaveLength(1);
  });

  it("shares concurrent ensure work instead of creating duplicate threads", async () => {
    await Promise.all([ensureChatThread(), ensureChatThread(), ensureChatThread()]);

    expect(createChatThread).toHaveBeenCalledOnce();
    expect(backend.threads).toHaveLength(1);
    expect(get(activeChatThreadId)).toBe("thread-1");
  });

  it("does not switch back to the sending thread when the user moved on mid-send", async () => {
    await createNewChatThread();
    await sendMessageToActiveThread("seed first chat");
    const firstId = get(activeChatThreadId)!;
    await createNewChatThread();
    const secondId = get(activeChatThreadId)!;
    await selectChatThread(firstId);

    let releaseSend!: () => void;
    const gate = new Promise<void>((resolve) => {
      releaseSend = resolve;
    });
    const realSend = vi.mocked(sendChatMessage).getMockImplementation()!;
    vi.mocked(sendChatMessage).mockImplementationOnce(async (threadId, message, images, requestId, onStream) => {
      await gate;
      return realSend(threadId, message, images, requestId, onStream);
    });

    const pendingSend = sendMessageToActiveThread("hello");
    await selectChatThread(secondId);
    releaseSend();
    await pendingSend;

    expect(get(activeChatThreadId)).toBe(secondId);
    expect(get(activeChatThread)?.id).toBe(secondId);
    // The sent message still landed in the summary list.
    expect(get(chatThreads).find((thread) => thread.id === firstId)?.message_count).toBe(2);
  });

  it("preserves text entered while a successful send is in flight", async () => {
    await createNewChatThread();
    const threadId = get(activeChatThreadId)!;
    let releaseSend!: () => void;
    const gate = new Promise<void>((resolve) => {
      releaseSend = resolve;
    });
    const realSend = vi.mocked(sendChatMessage).getMockImplementation()!;
    vi.mocked(sendChatMessage).mockImplementationOnce(async (...args) => {
      await gate;
      return realSend(...args);
    });

    const send = sendMessageToActiveThread("first request");
    setChatDraftText(threadId, "next thought");
    releaseSend();
    await send;

    expect(get(chatDrafts).get(threadId)?.text).toBe("next thought");
  });

  it("synchronizes new tool artifacts before exposing the completed reply", async () => {
    await createNewChatThread();
    let finishArtifacts!: (value: Artifact[]) => void;
    vi.mocked(listArtifacts).mockReturnValueOnce(
      new Promise((resolve) => { finishArtifacts = resolve; }),
    );
    const thread = cloneThread(backend.threads[0]);
    thread.messages.push({
      id: "assistant-1",
      role: "assistant",
      text: "Created the note.",
      run_id: "run-1",
      artifact_ids: ["artifact-new"],
      status: "completed",
      created_at: "2026-07-09T09:00:00.000Z",
      completed_at: "2026-07-09T09:00:01.000Z",
    });
    vi.mocked(sendChatMessage).mockResolvedValueOnce({ thread });

    const send = sendMessageToActiveThread("create a note");
    await vi.waitFor(() => expect(listArtifacts).toHaveBeenCalledOnce());
    expect(get(artifactsLoaded)).toBe(false);
    expect(get(activeChatThread)?.messages.some((message) => message.id === "assistant-1")).toBe(false);

    finishArtifacts([{
      artifact_id: "artifact-new",
      artifact_type: "note",
      title: "New note",
      content: {},
      provenance: {
        run_id: "run-1",
        capability: { provider: "notes", capability: "create" },
        grant_id: "grant-1",
        produced_by: "notes",
        recorded_at: "2026-07-25T00:00:00Z",
      },
    }]);
    await send;

    expect(get(artifacts).map((artifact) => artifact.artifact_id)).toEqual(["artifact-new"]);
    expect(get(activeChatThread)?.messages.some((message) => message.id === "assistant-1")).toBe(true);
  });

  it("reuses the request id when retrying a failed send of the same text", async () => {
    await createNewChatThread();

    vi.mocked(sendChatMessage).mockRejectedValueOnce(new Error("transport lost"));
    await expect(sendMessageToActiveThread("hello")).rejects.toThrow("transport lost");
    const failedRequestId = vi.mocked(sendChatMessage).mock.calls.at(-1)![3];

    // Retrying the identical text must reuse the key so the host can
    // recognize already-executed work.
    await sendMessageToActiveThread("hello");
    expect(vi.mocked(sendChatMessage).mock.calls.at(-1)![3]).toBe(failedRequestId);

    // A different message is new work and gets a fresh key.
    await sendMessageToActiveThread("something else");
    expect(vi.mocked(sendChatMessage).mock.calls.at(-1)![3]).not.toBe(failedRequestId);
  });

  describe("images", () => {
    const image = (name: string, content: string | null): DraftImage =>
      ({ sha256: `local-${name}`, name, media_type: "image/png", content });
    const parts = () => vi.mocked(putChatImagePart).mock.calls;

    it("hands new images over in parts and names only stored ones in the message", async () => {
      await createNewChatThread();
      vi.mocked(putChatImagePart).mockClear();
      const large = btoa("x".repeat(400 * 1024));
      await sendMessageToActiveThread("Compare", [image("large", large), image("kept", null)]);

      const [, , images, requestId] = vi.mocked(sendChatMessage).mock.calls.at(-1)!;
      expect(images).toEqual([
        { sha256: "stored-0", name: "large" },
        { sha256: "local-kept", name: "kept" },
      ]);
      expect(parts().map(([id, index, part]) => [id, index, part.offsetBytes, part.totalBytes])).toEqual([
        [requestId, 0, 0, 400 * 1024],
        [requestId, 0, 384 * 1024, 400 * 1024],
      ]);
      expect(parts().map(([, , part]) => part.contentBase64).join("")).toBe(large);
      expect(get(imageUploads).size).toBe(0);
    });

    it("tells the host nothing when the owner cancels during the upload", async () => {
      const { id } = await createNewChatThread();
      vi.mocked(sendChatMessage).mockClear();
      vi.mocked(cancelChatMessage).mockClear();
      let finishPart!: () => void;
      const upload = vi.mocked(putChatImagePart).getMockImplementation()!;
      vi.mocked(putChatImagePart).mockImplementationOnce(async (...part) => {
        await new Promise<void>((resolve) => (finishPart = resolve));
        return upload(...part);
      });
      const sending = sendMessageToActiveThread("Look", [image("one", "eA=="), image("two", "eQ==")]);
      await vi.waitFor(() => expect(get(imageUploads).get(id)).toEqual({ position: 1, total: 2 }));
      await cancelMessageForActiveThread();
      finishPart();
      await expect(sending).rejects.toThrow("back in the message box");
      expect(sendChatMessage).not.toHaveBeenCalled();
      expect(cancelChatMessage).not.toHaveBeenCalled();
      expect(get(activeChatThread)?.messages).toEqual([]);

      // The next message is not affected.
      await sendMessageToActiveThread("Look", [image("one", "eA==")]);
      expect(sendChatMessage).toHaveBeenCalledTimes(1);
    });

    it("treats the same text with another image as another message", async () => {
      await createNewChatThread();
      vi.mocked(sendChatMessage).mockRejectedValueOnce(new Error("transport lost"));
      await expect(sendMessageToActiveThread("Look", [image("one", "eA==")])).rejects.toThrow("transport lost");
      const failed = vi.mocked(sendChatMessage).mock.calls.at(-1)![3];
      await sendMessageToActiveThread("Look", [image("one", "eQ==")]);
      expect(vi.mocked(sendChatMessage).mock.calls.at(-1)![3]).not.toBe(failed);
    });
  });

  it("uses a new request id when the owner explicitly sends an interrupted message again", async () => {
    await createNewChatThread();
    vi.mocked(sendChatMessage).mockRejectedValueOnce(new Error("transport lost"));
    await expect(sendMessageToActiveThread("hello")).rejects.toThrow("transport lost");
    const lostRequestId = vi.mocked(sendChatMessage).mock.calls.at(-1)![3];

    await sendMessageAgain("hello");

    expect(vi.mocked(sendChatMessage).mock.calls.at(-1)![3]).not.toBe(lostRequestId);
  });

  it("restores a retry request id from local storage after module state is lost", async () => {
    await createNewChatThread();
    const threadId = get(activeChatThreadId)!;
    globalThis.localStorage.setItem(
      workspaceKey("kernel.pending-chat-sends"),
      JSON.stringify({
        version: 2,
        sends: { [threadId]: { requestId: "durable-request", digest: "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824" } },
      }),
    );

    await sendMessageToActiveThread("hello");

    expect(vi.mocked(sendChatMessage).mock.calls.at(-1)![3]).toBe("durable-request");
    expect(globalThis.localStorage.getItem(workspaceKey("kernel.pending-chat-sends"))).toBe(
      JSON.stringify({ version: 2, sends: {} }),
    );
  });

  it("isolates pending requests by host and profile and clears deleted retries", async () => {
    const thread = await createNewChatThread();
    vi.mocked(sendChatMessage).mockRejectedValueOnce(new Error("offline"));
    await expect(sendMessageToActiveThread("private text")).rejects.toThrow("offline");
    const key = workspaceKey("kernel.pending-chat-sends");
    const stored = localStorage.getItem(key)!;
    expect(stored).not.toContain("private text");
    const request = parsePendingSends(stored)[thread.id].requestId;
    for (const [host, profile] of [["https://b.example", "profile-1"], ["https://a.example", "profile-2"]]) {
      endWorkspaceSession();
      resetChatThreads();
      bindWorkspaceStorage(host, profile);
      await selectChatThread(thread.id);
      await sendMessageToActiveThread("private text");
      expect(vi.mocked(sendChatMessage).mock.calls.at(-1)![3]).not.toBe(request);
      expect(localStorage.getItem(key)).toBe(stored);
    }
    endWorkspaceSession();
    resetChatThreads();
    bindWorkspaceStorage("https://a.example", "profile-1");
    await deleteExistingChatThread(thread.id);
    expect(parsePendingSends(localStorage.getItem(key)!)).toEqual({});
  });

  it("sends only the visible message through the private Chat command", async () => {
    await createNewChatThread();

    await sendMessageToActiveThread("continue");

    expect(vi.mocked(sendChatMessage).mock.calls.at(-1)?.[1]).toBe("continue");
    expect(vi.mocked(sendChatMessage).mock.calls.at(-1)).toHaveLength(5);
  });

  it("does not leave a new chat for a list that was read before it existed", async () => {
    await createNewChatThread();
    await sendMessageToActiveThread("older chat");
    const staleList = backend.threads.map(summarize);
    let answer!: (threads: ChatThreadSummary[]) => void;
    vi.mocked(listChatThreads).mockReturnValueOnce(new Promise((resolve) => { answer = resolve; }));

    const refresh = refreshChatThreads();
    const created = await createNewChatThread();
    answer(staleList);
    await refresh;

    expect(get(activeChatThreadId)).toBe(created.id);
    expect(get(chatThreads).map((thread) => thread.id)).toContain(created.id);
  });

  it("drops an out-of-order selection response instead of jumping threads", async () => {
    await createNewChatThread();
    await sendMessageToActiveThread("seed first chat");
    const firstId = get(activeChatThreadId)!;
    await createNewChatThread();
    const secondId = get(activeChatThreadId)!;

    let releaseFirst!: () => void;
    const gate = new Promise<void>((resolve) => {
      releaseFirst = resolve;
    });
    const realGet = vi.mocked(getChatThread).getMockImplementation()!;
    vi.mocked(getChatThread).mockImplementationOnce(async (threadId) => {
      await gate;
      return realGet(threadId);
    });

    const staleSelect = selectChatThread(firstId);
    await selectChatThread(secondId);
    releaseFirst();
    await staleSelect;

    expect(get(activeChatThreadId)).toBe(secondId);
    expect(get(activeChatThread)?.id).toBe(secondId);
  });

  it("does not let an older hydration overwrite a completed send", async () => {
    await createNewChatThread();
    const threadId = get(activeChatThreadId)!;
    const staleThread = cloneThread(get(activeChatThread)!);
    let releaseHydration!: () => void;
    const gate = new Promise<void>((resolve) => { releaseHydration = resolve; });
    vi.mocked(getChatThread).mockImplementationOnce(async () => {
      await gate;
      return staleThread;
    });

    const hydration = selectChatThread(threadId);
    await sendMessageToActiveThread("new message");
    releaseHydration();
    await hydration;

    expect(get(activeChatThread)?.messages).toHaveLength(1);
    expect(get(activeChatThread)?.messages[0]?.text).toBe("new message");
  });

  it("does not show a profile response for a thread the user left", async () => {
    await createNewChatThread();
    await sendMessageToActiveThread("seed first chat");
    const firstId = get(activeChatThreadId)!;
    await createNewChatThread();
    const secondId = get(activeChatThreadId)!;
    await selectChatThread(firstId);
    const firstThread = cloneThread(get(activeChatThread)!);
    let releaseProfile!: () => void;
    const gate = new Promise<void>((resolve) => { releaseProfile = resolve; });
    vi.mocked(setChatThreadProfile).mockImplementationOnce(async () => {
      await gate;
      return firstThread;
    });

    const profileChange = selectAssistantProfile(firstId, "assistant-app", "default");
    await selectChatThread(secondId);
    releaseProfile();
    await profileChange;

    expect(get(activeChatThreadId)).toBe(secondId);
    expect(get(activeChatThread)?.id).toBe(secondId);
  });

  it("keeps draft text isolated per thread", async () => {
    await createNewChatThread();
    const firstId = get(activeChatThreadId)!;
    setChatDraftText(firstId, "Please review this");

    await createNewChatThread();
    const secondId = get(activeChatThreadId)!;
    expect(get(chatDrafts).get(secondId)?.contributions).toEqual([]);
    await selectChatThread(firstId);

    const draft = get(chatDrafts).get(firstId)!;
    await sendMessageToActiveThread(draft.text);

    expect(vi.mocked(sendChatMessage).mock.calls.at(-1)?.[1]).toBe("Please review this");
  });

  describe("sends whose response was lost", () => {
    const requestId = () => vi.mocked(sendChatMessage).mock.calls.at(-1)![3];
    const record = (threadId: string, text: string, id: string, status: "pending" | "completed" | "interrupted") => {
      const thread = backend.threads.find((candidate) => candidate.id === threadId)!;
      thread.messages = [{
        id: "message-1", role: "user", text, run_id: null, artifact_ids: [], status,
        created_at: "2026-07-09T09:00:00.000Z", completed_at: null, client_request_id: id,
      }];
    };

    // Hashing the text for the request id runs outside the fake clock.
    const sendStarted = async () => {
      while (vi.mocked(sendChatMessage).mock.calls.length === 0) {
        await new Promise((resolve) => setImmediate(resolve));
      }
    };

    beforeEach(async () => {
      resetChatThreads();
      vi.mocked(sendChatMessage).mockClear();
      vi.mocked(getChatRequestStatus).mockReset().mockResolvedValue({ state: "unknown" });
      await createNewChatThread();
      vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    });
    afterEach(() => {
      vi.useRealTimers();
      bindDraftSession(null);
    });

    it("follows the running request to its reply without sending again", async () => {
      const threadId = get(activeChatThreadId)!;
      vi.mocked(sendChatMessage).mockRejectedValueOnce(new HostUnreachableError("cut"));
      vi.mocked(getChatRequestStatus)
        .mockRejectedValueOnce(new HostUnreachableError("still offline"))
        .mockResolvedValueOnce({ state: "running", text: "Half a", reasoning: "" })
        .mockImplementationOnce(async (thread, id) => {
          record(thread, "hello", id, "completed");
          return { state: "completed" };
        });

      const sent = sendMessageToActiveThread("hello");
      await sendStarted();
      await vi.advanceTimersByTimeAsync(3_000);
      expect(get(streamingChatReplies).get(threadId)?.text).toBe("Half a");
      await vi.advanceTimersByTimeAsync(1_000);
      await sent;

      expect(sendChatMessage).toHaveBeenCalledOnce();
      expect(getChatRequestStatus).toHaveBeenLastCalledWith(threadId, requestId());
      expect(get(activeChatThread)?.messages[0].status).toBe("completed");
      expect(get(sendingChatThreadIds).size).toBe(0);
      expect(get(chatSendNotices).size).toBe(0);
    });

    it("checks a send on resume even when its connection never reports an error", async () => {
      vi.mocked(sendChatMessage).mockReturnValueOnce(new Promise(() => {}));
      const sent = sendMessageToActiveThread("hello");
      await sendStarted();
      await vi.advanceTimersByTimeAsync(5_000);
      expect(getChatRequestStatus).not.toHaveBeenCalled();
      vi.mocked(getChatRequestStatus).mockImplementationOnce(async (thread, id) => {
        record(thread, "hello", id, "completed");
        return { state: "completed" };
      });

      reconcileSends();
      await sent;

      expect(sendChatMessage).toHaveBeenCalledOnce();
      expect(get(activeChatThread)?.messages).toHaveLength(1);
    });

    it("hands back a message the host never received and keeps its request id", async () => {
      vi.mocked(sendChatMessage).mockRejectedValueOnce(new HostUnreachableError("cut"));
      const sent = expect(sendMessageToActiveThread("hello")).rejects.toMatchObject({ outcome: "unreceived" });
      await sendStarted();
      await vi.advanceTimersByTimeAsync(1_000);
      await sent;
      expect(get(activeChatThread)?.messages).toEqual([]);
      expect(get(chatSendNotices).get(get(activeChatThreadId)!)).toContain("back in the composer");

      const first = requestId();
      await sendMessageToActiveThread("hello");
      expect(requestId()).toBe(first);
      expect(get(chatSendNotices).size).toBe(0);
    });

    it("never repeats a send that the host started but did not finish", async () => {
      vi.mocked(sendChatMessage).mockRejectedValueOnce(new HostUnreachableError("cut"));
      vi.mocked(getChatRequestStatus).mockImplementationOnce(async (thread, id) => {
        record(thread, "hello", id, "interrupted");
        return { state: "interrupted" };
      });
      await sendMessageToActiveThread("hello");
      expect(sendChatMessage).toHaveBeenCalledOnce();
      // The thread offers the resend, which is a new request.
      expect(get(activeChatThread)?.messages[0].status).toBe("interrupted");
      expect(get(chatSendNotices).size).toBe(0);
    });

    it("reattaches to a running send after the page was reloaded", async () => {
      const threadId = get(activeChatThreadId)!;
      record(threadId, "hello", "from-before", "pending");
      vi.mocked(getChatRequestStatus)
        .mockResolvedValueOnce({ state: "running", text: "Half a", reasoning: "" })
        .mockImplementationOnce(async (thread, id) => {
          record(thread, "hello", id, "completed");
          return { state: "completed" };
        });

      await selectChatThread(threadId);
      await vi.advanceTimersByTimeAsync(0);
      expect(get(sendingChatThreadIds).has(threadId)).toBe(true);
      expect(get(streamingChatReplies).get(threadId)?.text).toBe("Half a");
      await vi.advanceTimersByTimeAsync(1_000);

      expect(get(sendingChatThreadIds).size).toBe(0);
      expect(get(activeChatThread)?.messages[0].status).toBe("completed");
      expect(sendChatMessage).not.toHaveBeenCalled();
    });

    it("returns undelivered text after a reload when the tab keeps text", async () => {
      const threadId = get(activeChatThreadId)!;
      bindDraftSession("session-1");
      configureTabDrafts(true, new Map());
      vi.mocked(sendChatMessage).mockReturnValueOnce(new Promise(() => {}));
      void sendMessageToActiveThread("do not lose me");
      await sendStarted();

      // The browser discarded the page: only its storage is left.
      resetChatThreads();
      bindDraftSession("session-1");
      await refreshChatThreads();
      await vi.advanceTimersByTimeAsync(3_000);

      expect(get(chatDrafts).get(threadId)?.text).toBe("do not lose me");
      expect(get(chatSendNotices).get(threadId)).toContain("back in the composer");
      expect(sendChatMessage).toHaveBeenCalledOnce();
    });
  });
});

describe("a chat that is still replying", () => {
  beforeEach(() => {
    vi.stubGlobal("crypto", webcrypto);
    resetChatThreads();
    backend.threads = [];
    activeChatThread.set(null);
    activeChatThreadId.set(null);
  });

  it("can be left and opened again, and is stopped before it is deleted", async () => {
    await createNewChatThread();
    const running = get(activeChatThreadId)!;
    let finish!: () => void;
    const gate = new Promise<void>((resolve) => (finish = resolve));
    vi.mocked(sendChatMessage).mockImplementationOnce(async () => {
      await gate;
      throw new Error("cancelled");
    });
    const send = sendMessageToActiveThread("slow question").catch(() => {});
    await vi.waitFor(() => expect(sendChatMessage).toHaveBeenCalled());
    backend.threads.unshift({ ...backend.threads[0], id: "other", messages: [] });
    await selectChatThread("other");

    await selectChatThread(running);
    expect(get(activeChatThreadId)).toBe(running);

    vi.mocked(cancelChatMessage).mockImplementationOnce(async () => finish());
    await cancelAndDeleteChatThread(running);
    await send;
    expect(cancelChatMessage).toHaveBeenCalledWith(running);
    expect(deleteChatThread).toHaveBeenCalledWith(running);
    expect(get(activeChatThreadId)).toBe("other");
  });

  it("shows a reply another page started, without opening that chat", async () => {
    await createNewChatThread();
    const running = get(activeChatThreadId)!;
    backend.threads.unshift({ ...backend.threads[0], id: "other", messages: [] });
    await selectChatThread("other");
    backend.threads.find((candidate) => candidate.id === running)!.messages = [{
      id: "message-1", role: "user", text: "slow", run_id: null, artifact_ids: [], status: "pending",
      created_at: "2026-07-09T09:00:00.000Z", completed_at: null, client_request_id: "elsewhere",
    }];
    vi.mocked(sendChatMessage).mockClear();
    vi.mocked(getChatRequestStatus).mockReset()
      .mockResolvedValueOnce({ state: "running", text: "", reasoning: "" })
      .mockResolvedValue({ state: "completed" });

    const follow = followOpenReply(running);
    await vi.waitFor(() => expect(get(sendingChatThreadIds).has(running)).toBe(true));
    expect(get(activeChatThreadId)).toBe("other");
    await follow;
    expect(get(sendingChatThreadIds).has(running)).toBe(false);
    expect(sendChatMessage).not.toHaveBeenCalled();
  });
});
