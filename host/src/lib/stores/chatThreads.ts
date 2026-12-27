import {
  cancelChatMessage,
  createChatThread,
  deleteChatThread,
  getChatRequestStatus,
  getChatThread,
  listChatThreads,
  renameChatThread,
  removeChatContribution,
  setChatThreadProfile,
  setChatModelProfile,
  setChatAgentEngine,
  sendChatMessage,
  attachChatArtifact,
  type ChatImage,
  type ChatImageRef,
  type ChatThread,
  type ChatThreadSummary,
} from "$lib/api";
import { forgetImages, uploadImages, type DraftImage } from "$lib/chat/chatImages";
import { HostUnreachableError } from "$lib/commandError";
import {
  ChatSendOutcomeError,
  deleteThreadAndChooseNext,
  unreceivedSend,
  upsertThreadSummary,
} from "$lib/chat/chatThreadsModel";
import type { ChatContribution, ChatProfileReceipt } from "$lib/api";
import { synchronizeArtifactReferences } from "$lib/stores/artifacts";
import { writable, get } from "svelte/store";
import { newChatEngine } from "./newChatEngine";
import { workspaceKey, workspaceSession } from "./workspace";
import { recoverText, rememberText } from "./tabDrafts";

const ACTIVE_THREAD_STORAGE_KEY = "kernel.active-chat-thread";
const PENDING_SEND_STORAGE_KEY = "kernel.pending-chat-sends";
const FOLLOW_INTERVAL_MS = 1_000;
const FOLLOW_RETRY_MS = 3_000;
// A request can still be on its way through a proxy, or from another tab, so
// one unknown answer does not prove that the host never received it.
const UNKNOWN_ANSWERS_AFTER_LOSS = 2;
const UNKNOWN_ANSWERS_AFTER_RELOAD = 3;

export const chatThreads = writable<ChatThreadSummary[]>([]);
export const activeChatThread = writable<ChatThread | null>(null);
export const activeChatThreadId = writable<string | null>(null);
/// Threads with an assistant run in flight, so the UI can mark them in the
/// thread list — not just the conversation currently on screen.
export const sendingChatThreadIds = writable<ReadonlySet<string>>(new Set());
export interface StreamingChatReply {
  text: string;
  reasoning: string;
}
export const streamingChatReplies = writable<ReadonlyMap<string, StreamingChatReply>>(new Map());
export interface ChatDraft {
  text: string;
  contributions: ChatContribution[];
  images: DraftImage[];
}
export const NO_DRAFT: Readonly<ChatDraft> = { text: "", contributions: [], images: [] };
export const chatDrafts = writable<ReadonlyMap<string, ChatDraft>>(new Map());
export interface ImageUpload {
  position: number;
  total: number;
}
/// The image a send is handing to the host right now, by thread.
export const imageUploads = writable<ReadonlyMap<string, ImageUpload>>(new Map());
const cancelledUploads = new Set<string>();
/// What became of a send that this page did not see through, by thread.
export const chatSendNotices = writable<ReadonlyMap<string, string>>(new Map());
/// Sends this page is waiting for. Calling an entry reads the host's view of
/// it instead of trusting a response that may never arrive.
const sendsInFlight = new Map<string, () => void>();
const reattaching = new Set<string>();
/// Requests the host no longer runs, so a refresh does not ask again.
const settledRequests = new Set<string>();
const threadMutationEpochs = new Map<string, number>();
const threadMutationsInFlight = new Map<string, number>();

export function resetChatThreads() {
  selectRequestSequence += 1;
  ensureChatThreadInFlight = null;
  createNewChatThreadInFlight = null;
  threadMutationEpochs.clear();
  threadMutationsInFlight.clear();
  chatThreads.set([]);
  activeChatThread.set(null);
  activeChatThreadId.set(null);
  sendingChatThreadIds.set(new Set());
  streamingChatReplies.set(new Map());
  chatDrafts.set(new Map());
  imageUploads.set(new Map());
  cancelledUploads.clear();
  forgetImages();
  chatSendNotices.set(new Map());
  sendsInFlight.clear();
  reattaching.clear();
  settledRequests.clear();
  chatSendStartedAt.clear();
}

function beginThreadMutation(threadId: string): () => void {
  const session = workspaceSession();
  threadMutationEpochs.set(threadId, (threadMutationEpochs.get(threadId) ?? 0) + 1);
  threadMutationsInFlight.set(threadId, (threadMutationsInFlight.get(threadId) ?? 0) + 1);
  let finished = false;
  return () => {
    if (finished || session !== workspaceSession()) return;
    finished = true;
    threadMutationEpochs.set(threadId, (threadMutationEpochs.get(threadId) ?? 0) + 1);
    const remaining = (threadMutationsInFlight.get(threadId) ?? 1) - 1;
    if (remaining > 0) threadMutationsInFlight.set(threadId, remaining);
    else threadMutationsInFlight.delete(threadId);
  };
}

function applyThreadResult(threadId: string, thread: ChatThread, updateDraft: boolean): void {
  chatThreads.update((current) => upsertThreadSummary(current, thread));
  if (get(activeChatThreadId) === threadId) {
    activeChatThread.set(thread);
    persistActiveThreadId(threadId);
  }
  if (updateDraft) {
    setChatDraft(threadId, {
      text: get(chatDrafts).get(threadId)?.text ?? "",
      contributions: thread.contributions ?? [],
      images: get(chatDrafts).get(threadId)?.images ?? [],
    });
  }
}

function updateChatDraft(threadId: string, update: (draft: ChatDraft) => ChatDraft) {
  chatDrafts.update((current) => {
    const next = new Map(current);
    next.set(threadId, update(next.get(threadId) ?? NO_DRAFT));
    return next;
  });
}

export function setChatDraft(threadId: string, draft: ChatDraft) {
  rememberText(threadId, draft.text);
  chatDrafts.update((current) => {
    const next = new Map(current);
    next.set(threadId, draft);
    return next;
  });
}

export function setChatDraftText(threadId: string, text: string) {
  rememberText(threadId, text);
  updateChatDraft(threadId, (draft) => ({ ...draft, text }));
}

/** Images stay in this page's memory: they are too large for tab storage. */
export function updateChatDraftImages(threadId: string, update: (images: DraftImage[]) => DraftImage[]) {
  updateChatDraft(threadId, (draft) => ({ ...draft, images: update(draft.images) }));
}

export function clearChatDraft(threadId: string) {
  rememberText(threadId, "");
  chatDrafts.update((current) => {
    const next = new Map(current);
    next.delete(threadId);
    return next;
  });
}

function setImageUpload(threadId: string, upload: ImageUpload | null) {
  imageUploads.update((current) => {
    const next = new Map(current);
    if (upload) next.set(threadId, upload);
    else next.delete(threadId);
    return next;
  });
}

function updateStreamingReply(threadId: string, value: StreamingChatReply | null) {
  streamingChatReplies.update((current) => {
    const next = new Map(current);
    if (value) next.set(threadId, value);
    else next.delete(threadId);
    return next;
  });
}

function setSendNotice(threadId: string, notice: string | null) {
  chatSendNotices.update((current) => {
    const next = new Map(current);
    if (notice) next.set(threadId, notice);
    else next.delete(threadId);
    return next;
  });
}

/// When each running send began, for the elapsed time shown beside Cancel.
export const chatSendStartedAt = new Map<string, number>();

function markThreadSending(threadId: string, sending: boolean, startedAt = Date.now()) {
  if (sending) chatSendStartedAt.set(threadId, startedAt);
  else chatSendStartedAt.delete(threadId);
  sendingChatThreadIds.update((current) => {
    const next = new Set(current);
    if (sending) {
      next.add(threadId);
    } else {
      next.delete(threadId);
    }
    return next;
  });
}

function restoreActiveThreadId(): string | null {
  if (typeof localStorage === "undefined") return null;
  return localStorage.getItem(workspaceKey(ACTIVE_THREAD_STORAGE_KEY));
}

function persistActiveThreadId(threadId: string | null) {
  if (typeof localStorage === "undefined") return;
  if (threadId === null) {
    localStorage.removeItem(workspaceKey(ACTIVE_THREAD_STORAGE_KEY));
    return;
  }
  localStorage.setItem(workspaceKey(ACTIVE_THREAD_STORAGE_KEY), threadId);
}

export async function refreshChatThreads() {
  const session = workspaceSession();
  const openId = get(activeChatThreadId);
  const summaries = await listChatThreads();
  if (session !== workspaceSession()) return;
  // This list may predate a conversation opened in the meantime and would move
  // the view away from it.
  if (get(activeChatThreadId) !== openId) return refreshChatThreads();
  const pending = readPendingSends();
  for (const id of Object.keys(pending)) {
    if (!summaries.some((thread) => thread.id === id) && !threadMutationsInFlight.has(id)) {
      persistPendingSend(id, null);
    }
  }
  for (const [id, { requestId }] of Object.entries(readPendingSends())) {
    void reattachSend(id, requestId);
  }
  chatThreads.set(summaries);
  const currentId = get(activeChatThreadId) ?? restoreActiveThreadId();
  const nextId = summaries.some((thread) => thread.id === currentId)
    ? currentId
    : (summaries[0]?.id ?? null);
  if (nextId) {
    await selectChatThread(nextId);
  } else {
    activeChatThread.set(null);
    activeChatThreadId.set(null);
    persistActiveThreadId(null);
  }
}

// Selections race: the 1.5s poll re-selects the current thread while user
// clicks pick another. Only the newest request may apply its response, or a
// slow stale fetch silently jumps the UI back to the old thread.
let selectRequestSequence = 0;

export async function selectChatThread(threadId: string) {
  const requestId = ++selectRequestSequence;
  const mutationEpoch = threadMutationEpochs.get(threadId) ?? 0;
  const thread = await getChatThread(threadId);
  if (requestId !== selectRequestSequence) return;
  try {
    await synchronizeArtifactReferences(thread.messages.flatMap((message) => message.artifact_ids));
  } catch {
    // Keep the thread usable while the normal host poll retries. The artifact
    // store remains not-loaded, so the UI does not mislabel unresolved ids as
    // removed or inconsistent.
  }
  // While a change is in flight, a re-read of the open thread would undo what
  // the view already shows. Opening that thread from elsewhere must still work.
  if (
    requestId !== selectRequestSequence ||
    mutationEpoch !== (threadMutationEpochs.get(threadId) ?? 0) ||
    (threadMutationsInFlight.has(threadId) && get(activeChatThreadId) === threadId)
  ) {
    return;
  }
  const retry = pendingSend(threadId);
  if (retry && thread.messages.some((message) =>
    message.client_request_id === retry.requestId && message.status !== "pending"
  )) persistPendingSend(threadId, null);
  activeChatThread.set(thread);
  activeChatThreadId.set(threadId);
  persistActiveThreadId(threadId);
  chatThreads.update((current) => upsertThreadSummary(current, thread));
  setChatDraft(threadId, {
    text: get(chatDrafts).get(threadId)?.text ?? recoverText(threadId) ?? "",
    contributions: thread.contributions ?? get(chatDrafts).get(threadId)?.contributions ?? [],
    images: get(chatDrafts).get(threadId)?.images ?? [],
  });
  // The thread itself shows a send that is still open, including one made from
  // another device. Before the host has recorded it, only this browser knows.
  const open = openMessage(thread.messages);
  const openRequest = open?.client_request_id ?? pendingSend(threadId)?.requestId;
  if (openRequest) void reattachSend(threadId, openRequest, open?.created_at);
}

/** Follow a reply that started elsewhere, so this page knows the chat is busy. */
export async function followOpenReply(threadId: string): Promise<void> {
  if (get(sendingChatThreadIds).has(threadId)) return;
  try {
    const { messages } = await getChatThread(threadId);
    const open = openMessage(messages);
    if (open?.client_request_id) await reattachSend(threadId, open.client_request_id, open.created_at);
  } catch (error) {
    // Deleting still works or explains itself; only the early hint is missing.
    console.error("Could not check for a running reply", error);
  }
}

function openMessage(messages: ChatThread["messages"]) {
  return messages.findLast((message) => message.status === "pending" && message.client_request_id);
}

let ensureChatThreadInFlight: Promise<void> | null = null;
let createNewChatThreadInFlight: Promise<ChatThread> | null = null;

async function ensureChatThreadOnce() {
  const session = workspaceSession();
  const currentThreadId = get(activeChatThreadId) ?? restoreActiveThreadId();
  const currentThread = get(activeChatThread);
  const openId = get(activeChatThreadId);
  const summaries = await listChatThreads();
  if (session !== workspaceSession() || get(activeChatThreadId) !== openId) return;
  chatThreads.set(summaries);

  const nextId = summaries.some((thread) => thread.id === currentThreadId)
    ? currentThreadId
    : (summaries[0]?.id ?? null);

  if (currentThread && nextId === currentThread.id) {
    persistActiveThreadId(nextId);
    return;
  }

  if (nextId) {
    await selectChatThread(nextId);
    return;
  }

  await createNewChatThread();
}

export function ensureChatThread(): Promise<void> {
  if (ensureChatThreadInFlight) return ensureChatThreadInFlight;
  const request = ensureChatThreadOnce().finally(() => {
    if (ensureChatThreadInFlight === request) ensureChatThreadInFlight = null;
  });
  ensureChatThreadInFlight = request;
  return request;
}

function isUntouchedChatDraft(thread: ChatThread): boolean {
  const draft = get(chatDrafts).get(thread.id);
  return thread.revision === 0
    && (thread.chat_agent_engine_ref ?? null) === newChatEngine()
    && thread.messages.length === 0
    && !draft?.text
    && (draft?.contributions.length ?? 0) === 0
    && (draft?.images.length ?? 0) === 0;
}

async function createNewChatThreadOnce(): Promise<ChatThread> {
  const session = workspaceSession();
  const requireCurrentSession = () => {
    if (session !== workspaceSession()) throw new Error("Workspace changed while opening Chat");
  };
  const current = get(activeChatThread);
  if (current && isUntouchedChatDraft(current)) return current;

  const summaries = await listChatThreads();
  requireCurrentSession();
  for (const summary of summaries) {
    if (summary.message_count !== 0 || summary.id === current?.id) continue;
    const candidate = await getChatThread(summary.id);
    requireCurrentSession();
    if (!isUntouchedChatDraft(candidate)) continue;
    await selectChatThread(candidate.id);
    requireCurrentSession();
    const selected = get(activeChatThread);
    if (selected && isUntouchedChatDraft(selected)) return selected;
  }

  const thread = await createChatThread(newChatEngine());
  requireCurrentSession();
  selectRequestSequence += 1;
  activeChatThread.set(thread);
  activeChatThreadId.set(thread.id);
  persistActiveThreadId(thread.id);
  chatThreads.update((currentThreads) => upsertThreadSummary(currentThreads, thread));
  setChatDraft(thread.id, { ...NO_DRAFT, contributions: thread.contributions ?? [] });
  return thread;
}

export function createNewChatThread(): Promise<ChatThread> {
  if (createNewChatThreadInFlight) return createNewChatThreadInFlight;

  const creation = createNewChatThreadOnce();
  const trackedCreation = creation.finally(() => {
    if (createNewChatThreadInFlight === trackedCreation) createNewChatThreadInFlight = null;
  });
  createNewChatThreadInFlight = trackedCreation;
  return trackedCreation;
}

async function mutateThread(threadId: string, updateDraft: boolean, mutate: () => Promise<ChatThread>) {
  const session = workspaceSession();
  const finishMutation = beginThreadMutation(threadId);
  try {
    const thread = await mutate();
    if (session !== workspaceSession()) throw new Error("Workspace changed while updating Chat");
    applyThreadResult(threadId, thread, updateDraft);
    return thread;
  } finally {
    finishMutation();
  }
}

export function renameExistingChatThread(threadId: string, title: string) {
  return mutateThread(threadId, false, () => renameChatThread(threadId, title));
}

/// Stop the running reply, wait for it to end, then delete the conversation.
export async function cancelAndDeleteChatThread(threadId: string) {
  const session = workspaceSession();
  await cancelChatMessage(threadId);
  await new Promise<void>((resolve) => {
    let unsubscribe: (() => void) | null = null;
    let done = false;
    unsubscribe = sendingChatThreadIds.subscribe((sending) => {
      if (done || sending.has(threadId)) return;
      done = true;
      unsubscribe?.();
      resolve();
    });
    if (done) unsubscribe();
  });
  if (session !== workspaceSession()) return;
  await deleteExistingChatThread(threadId);
}

export async function deleteExistingChatThread(threadId: string) {
  const session = workspaceSession();
  await deleteChatThread(threadId);
  if (session !== workspaceSession()) return;
  persistPendingSend(threadId, null);
  rememberText(submittedTextKey(threadId), "");
  setSendNotice(threadId, null);
  clearChatDraft(threadId);
  const nextState = deleteThreadAndChooseNext(
    {
      activeThreadId: get(activeChatThreadId),
      threadSummaries: get(chatThreads),
    },
    threadId,
  );
  chatThreads.set(nextState.threadSummaries);
  if (nextState.activeThreadId) {
    await selectChatThread(nextState.activeThreadId);
    return;
  }
  activeChatThread.set(null);
  activeChatThreadId.set(null);
  persistActiveThreadId(null);
}

/// Idempotency keys for sends whose response was lost. Keyed by thread; a
/// resend of the same text reuses the key, so the host can recognize a
/// retry of already-executed work instead of running it twice.
type PendingSend = { requestId: string; digest: string };

interface StoredPendingSends {
  version: 2;
  sends: Record<string, PendingSend>;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

export function parsePendingSends(value: string): Record<string, PendingSend> {
  const parsed: unknown = JSON.parse(value);
  if (!isRecord(parsed) || Object.keys(parsed).sort().join(",") !== "sends,version" || parsed.version !== 2 || !isRecord(parsed.sends)) {
    throw new Error("Pending Chat sends use an unsupported storage format.");
  }
  const sends: Record<string, PendingSend> = {};
  for (const [threadId, pending] of Object.entries(parsed.sends)) {
    if (
      !threadId
      || !isRecord(pending)
      || Object.keys(pending).sort().join(",") !== "digest,requestId"
      || typeof pending.requestId !== "string"
      || !pending.requestId
      || typeof pending.digest !== "string"
      || !/^[0-9a-f]{64}$/.test(pending.digest)
    ) {
      throw new Error("Pending Chat send recovery data is incomplete.");
    }
    sends[threadId] = { requestId: pending.requestId, digest: pending.digest };
  }
  return sends;
}

function readPendingSends(): Record<string, PendingSend> {
  if (typeof localStorage === "undefined") return {};
  const stored = localStorage.getItem(workspaceKey(PENDING_SEND_STORAGE_KEY));
  return stored ? parsePendingSends(stored) : {};
}

function pendingSend(threadId: string): PendingSend | undefined {
  return readPendingSends()[threadId];
}

function persistPendingSend(threadId: string, value: PendingSend | null) {
  if (typeof localStorage === "undefined") return;
  const sends = readPendingSends();
  if (value) sends[threadId] = value;
  else delete sends[threadId];
  const stored: StoredPendingSends = { version: 2, sends };
  localStorage.setItem(workspaceKey(PENDING_SEND_STORAGE_KEY), JSON.stringify(stored));
}

async function messageDigest(message: string): Promise<string> {
  const bytes = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(message));
  return Array.from(new Uint8Array(bytes), (byte) => byte.toString(16).padStart(2, "0")).join("");
}

/// Opt-in tab recovery keeps submitted text until the host has it. Without
/// this, a page discarded mid-send would lose text that was never delivered.
function submittedTextKey(threadId: string) {
  return `submitted:${threadId}`;
}

const pause = (milliseconds: number) => new Promise((resolve) => setTimeout(resolve, milliseconds));

/// Follow an existing send by reading host state until it has an outcome.
/// Returns the finished thread, or null once `active` no longer holds. It
/// cannot start or repeat a send.
async function followSend(
  threadId: string,
  requestId: string,
  options: {
    active: () => boolean;
    onRunning: (reply: StreamingChatReply) => void;
    unreceived: (seen: number) => boolean;
  },
): Promise<ChatThread | null> {
  let unknown = 0;
  while (options.active()) {
    let delay = FOLLOW_INTERVAL_MS;
    try {
      const status = await getChatRequestStatus(threadId, requestId);
      if (!options.active()) break;
      // An interrupted message is recorded too, and its thread offers a resend.
      if (status.state === "completed" || status.state === "interrupted") return await getChatThread(threadId);
      if (status.state === "running") {
        unknown = 0;
        options.onRunning({ text: status.text, reasoning: status.reasoning });
      } else if (options.unreceived((unknown += 1))) {
        throw unreceivedSend(true);
      }
    } catch (error) {
      if (!(error instanceof HostUnreachableError)) throw error;
      delay = FOLLOW_RETRY_MS;
    }
    await pause(delay);
  }
  return null;
}

/// Send once. If the response is lost, or may have been, ask the host for the
/// outcome of this request instead of failing or sending again.
async function sendAndFollow(
  threadId: string,
  message: string,
  images: ChatImageRef[],
  requestId: string,
  onReply: (update: (reply: StreamingChatReply) => StreamingChatReply) => void,
): Promise<ChatThread | null> {
  const session = workspaceSession();
  let finished = false;
  let responseLost = false;
  let following: Promise<ChatThread | null> | null = null;
  const follow = () => following ??= followSend(threadId, requestId, {
    active: () => !finished && session === workspaceSession(),
    // Snapshots replace the live feed, which may have dropped a part.
    onRunning: (reply) => onReply(() => reply),
    unreceived: (seen) => responseLost && seen >= UNKNOWN_ANSWERS_AFTER_LOSS,
  });
  try {
    return await new Promise<ChatThread | null>((resolve, reject) => {
      sendsInFlight.set(threadId, () => follow().then(resolve, reject));
      sendChatMessage(threadId, message, images, requestId, (event) => {
        if (finished || following) return;
        onReply((reply) => event.kind === "llm-stream-start"
          ? { text: "", reasoning: "" }
          : { text: reply.text + event.content, reasoning: reply.reasoning + event.reasoning });
      }).then((result) => resolve(result.thread), (error) => {
        if (!(error instanceof HostUnreachableError)) return reject(error);
        responseLost = true;
        follow().then(resolve, reject);
      });
    });
  } finally {
    finished = true;
    sendsInFlight.delete(threadId);
  }
}

/// The page was suspended, the network changed or events were dropped, so a
/// response or a part of a reply may be missing without any error.
export function reconcileSends() {
  for (const reconcile of [...sendsInFlight.values()]) reconcile();
}

/// Pick up a send that this page did not start or no longer remembers, for
/// example after the browser discarded and reloaded the tab.
async function reattachSend(threadId: string, requestId: string, startedAt?: string): Promise<void> {
  if (settledRequests.has(requestId) || reattaching.has(requestId) || get(sendingChatThreadIds).has(threadId)) return;
  const session = workspaceSession();
  let shown = false;
  reattaching.add(requestId);
  try {
    const thread = await followSend(threadId, requestId, {
      active: () => session === workspaceSession() && (shown || !get(sendingChatThreadIds).has(threadId)),
      onRunning: (reply) => {
        if (!shown) markThreadSending(threadId, true, startedAt ? Date.parse(startedAt) : Date.now());
        shown = true;
        updateStreamingReply(threadId, reply);
      },
      unreceived: (seen) => seen >= UNKNOWN_ANSWERS_AFTER_RELOAD,
    });
    if (!thread || session !== workspaceSession()) return;
    settledRequests.add(requestId);
    if (pendingSend(threadId)?.requestId === requestId) persistPendingSend(threadId, null);
    rememberText(submittedTextKey(threadId), "");
    if (!threadMutationsInFlight.has(threadId)) applyThreadResult(threadId, thread, true);
  } catch (error) {
    if (session !== workspaceSession()) return;
    if (!(error instanceof ChatSendOutcomeError)) {
      console.error("Could not follow an open Chat message", error);
      return;
    }
    settledRequests.add(requestId);
    const text = recoverText(submittedTextKey(threadId));
    rememberText(submittedTextKey(threadId), "");
    if (text) {
      const draft = get(chatDrafts).get(threadId)?.text ?? recoverText(threadId);
      setChatDraftText(threadId, [text, draft].filter(Boolean).join("\n\n"));
    }
    setSendNotice(threadId, unreceivedSend(!!text).message);
  } finally {
    reattaching.delete(requestId);
    if (shown && session === workspaceSession()) {
      updateStreamingReply(threadId, null);
      markThreadSending(threadId, false);
    }
  }
}

/// An explicit resend is a new request, never a retry of the interrupted one.
export async function sendMessageAgain(message: string, images: ChatImage[] = []) {
  const threadId = get(activeChatThreadId);
  if (threadId) persistPendingSend(threadId, null);
  await sendMessageToActiveThread(message, images.map((image) => ({ ...image, content: null })));
}

export async function sendMessageToActiveThread(
  message: string,
  images: DraftImage[] = [],
) {
  const threadId = get(activeChatThreadId);
  if (!threadId) {
    throw new Error("No active chat thread");
  }
  rememberText(submittedTextKey(threadId), message);
  setSendNotice(threadId, null);
  const composedMessage = message;
  const session = workspaceSession();
  const digest = await messageDigest([message, ...images.map((image) => image.content ?? image.sha256)].join("\n"));
  if (session !== workspaceSession()) throw new Error("Workspace changed before sending");
  const retry = pendingSend(threadId);
  const requestId = retry?.digest === digest ? retry.requestId : crypto.randomUUID();
  settledRequests.delete(requestId);
  const finishMutation = beginThreadMutation(threadId);
  const optimisticMessageId = `pending-user-${requestId}`;
  try {
    persistPendingSend(threadId, { requestId, digest });
    markThreadSending(threadId, true);
    updateStreamingReply(threadId, { text: "", reasoning: "" });
    // Show the user's message immediately rather than waiting for the whole
    // assistant turn to finish. The authoritative thread from the backend
    // replaces this optimistic copy on success; it is rolled back on failure.
    if (get(activeChatThreadId) === threadId) {
      activeChatThread.update((thread) =>
        thread && thread.id === threadId
          ? {
              ...thread,
              messages: [
                ...thread.messages,
                {
                  id: optimisticMessageId,
                  role: "user",
                  text: composedMessage,
                  reasoning: null,
                  run_id: null,
                  artifact_ids: [],
                  images,
                  status: "pending",
                  client_request_id: requestId,
                  created_at: new Date().toISOString(),
                  completed_at: null,
                },
              ],
            }
          : thread,
      );
    }
    const checkUpload = () => {
      if (session !== workspaceSession()) throw new Error("Workspace changed before sending");
      if (cancelledUploads.delete(threadId)) {
        throw new ChatSendOutcomeError("cancelled", "You cancelled this message before it was sent. It is back in the message box.");
      }
    };
    const sentImages = await uploadImages(requestId, images, (position) => {
      checkUpload();
      setImageUpload(threadId, { position, total: images.length });
    });
    checkUpload();
    setImageUpload(threadId, null);
    const thread = await sendAndFollow(threadId, composedMessage, sentImages, requestId, (update) => {
      if (session !== workspaceSession()) return;
      updateStreamingReply(threadId, update(get(streamingChatReplies).get(threadId) ?? { text: "", reasoning: "" }));
    });
    if (!thread || session !== workspaceSession()) return;
    try {
      await synchronizeArtifactReferences(
        thread.messages.flatMap((message) => message.artifact_ids),
      );
    } catch {
      // The completed message is durable. Show it and let host polling retry
      // artifact synchronization without turning a transport failure into a
      // failed send or an unsafe resend.
    }
    if (session !== workspaceSession()) return;
    persistPendingSend(threadId, null);
    applyThreadResult(threadId, thread, true);
  } catch (error) {
    if (session === workspaceSession()) {
      settledRequests.add(requestId);
      if (error instanceof ChatSendOutcomeError) setSendNotice(threadId, error.message);
    }
    // Roll back the optimistic user message so a failed send leaves no ghost
    // message behind (the caller restores the draft text for a retry).
    if (session === workspaceSession() && get(activeChatThreadId) === threadId) {
      activeChatThread.update((thread) =>
        thread && thread.id === threadId
          ? {
              ...thread,
              messages: thread.messages.filter((message) => message.id !== optimisticMessageId),
            }
          : thread,
      );
    }
    throw error;
  } finally {
    if (session === workspaceSession()) {
      // Delivered, or handed back to the caller as a draft.
      rememberText(submittedTextKey(threadId), "");
      setImageUpload(threadId, null);
      updateStreamingReply(threadId, null);
      markThreadSending(threadId, false);
    }
    finishMutation();
  }
}

export async function selectAssistantProfile(threadId: string, appId: string, profileName: string) {
  await mutateThread(threadId, true, () => setChatThreadProfile(threadId, appId, profileName));
}

export async function selectModelProfile(threadId: string, profileRef: string | null) {
  await mutateThread(threadId, false, () => setChatModelProfile(threadId, profileRef));
}

export async function selectChatAgentEngine(threadId: string, appId: string | null) {
  await mutateThread(threadId, false, () => setChatAgentEngine(threadId, appId));
}

export async function attachChatArtifactToThread(threadId: string, artifactId: string, title: string) {
  await mutateThread(threadId, true, async () => (await attachChatArtifact(threadId, artifactId, title)).thread);
}

export async function removeChatContributionFromThread(
  threadId: string,
  sourceAppId: string,
  kind: ChatContribution["kind"],
  itemId: string,
) {
  await mutateThread(threadId, true, () => removeChatContribution(threadId, sourceAppId, kind, itemId));
}

export async function cancelMessageForActiveThread() {
  const threadId = get(activeChatThreadId);
  if (!threadId) throw new Error("No active chat thread");
  // The host learns of the message only after its images.
  if (get(imageUploads).has(threadId)) cancelledUploads.add(threadId);
  else await cancelChatMessage(threadId);
}
