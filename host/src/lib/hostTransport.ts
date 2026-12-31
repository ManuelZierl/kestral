import { Channel, invoke as tauriInvoke } from "@tauri-apps/api/core";
import {
  CommandError,
  HostUnreachableError,
  PairingCodeUsedError,
  decodeCommandError,
  hasErrorCode,
  isKernelBusy,
} from "./commandError";
import { listen as tauriListen } from "@tauri-apps/api/event";
import type { HostCall, HostEventName, HostProgressArgs } from "./hostCall";
import type { HostStateScope } from "./hostContract";
import { openUrl as tauriOpenUrl } from "@tauri-apps/plugin-opener";
import { createPasskey, getPasskey } from "$lib/remotePasskeys";
import { writable } from "svelte/store";
import { bindDraftSession, endDraftSession, interruptDraftSession } from "./stores/tabDrafts";
import { approvalBatch, eventBatch, type RemoteApprovalBatch, type RemoteEventBatch } from "./remoteBatches";

type Unlisten = () => void;
type EventHandler<T> = (payload: T) => void;

interface RemoteEventGap {
  requested_sequence: number;
  oldest_sequence: number;
  next_sequence: number;
}

const REMOTE_URL_KEY = "host.remote.url";
const configuredUrl = (import.meta.env.VITE_HOST_API_URL as string | undefined)?.trim();
const listeners = new Map<string, Set<EventHandler<unknown>>>();
const REMOTE_EVENT_GAP = "host-remote:event-gap";
const MAX_DELIVERED_APPROVAL_IDS = 1_024;
const APPROVAL_REFRESH_RETRY_INITIAL_MS = 250;
const APPROVAL_REFRESH_RETRY_MAX_MS = 4_000;
const STREAM_RESTART_INITIAL_MS = 1_000;
const STREAM_RESTART_MAX_MS = 30_000;
const EVENT_REQUEST_TIMEOUT_MS = 15_000;
const REFUSED_RETRY_MS = 200;
const REFUSED_RETRIES = 50;
let eventCursor = 0;
let eventInstanceId: string | null = null;
let eventSource: EventSource | null = null;
let eventGeneration = 0;
let eventRequest: { generation: number; promise: Promise<void> } | null = null;
const deliveredApprovalIds = new Set<number>();
const deliveredApprovalOrder: number[] = [];
let approvalRefreshPending = false;
let approvalRefreshRetry: ReturnType<typeof setTimeout> | null = null;
let approvalRefreshRetryDelay = APPROVAL_REFRESH_RETRY_INITIAL_MS;
let streamRestart: ReturnType<typeof setTimeout> | null = null;
let streamRestartDelay = STREAM_RESTART_INITIAL_MS;
let remoteAuthenticated = false;
export const remoteConnectionAuthenticated = writable(false);
/** The host stopped answering. Cleared by the next answer. */
export const hostUnreachable = writable(false);
/** A signed-in session ended without the owner signing out. */
export const remoteSessionEnded = writable(false);
const HOST_UNREACHABLE = "Can't reach your Kestral host.";
/** For the connection, which is retried. A command that failed is not. */
export const HOST_UNREACHABLE_MESSAGE = `${HOST_UNREACHABLE} Retrying…`;
const RECONNECT_MS = 2_000;
const BUSY_RETRY_MS = [100, 200, 400, 800, 1_600, 3_200];
let reconnectTimer: ReturnType<typeof setTimeout> | null = null;

function markReachable(): void {
  if (reconnectTimer !== null) clearTimeout(reconnectTimer);
  reconnectTimer = null;
  hostUnreachable.set(false);
}

function markUnreachable(): void {
  hostUnreachable.set(true);
  if (reconnectTimer === null) reconnectTimer = setTimeout(() => void reconnect(), RECONNECT_MS);
}

/** Ask until the host answers again, then catch up on what was missed. */
async function reconnect(): Promise<void> {
  reconnectTimer = null;
  const generation = eventGeneration;
  const baseUrl = remoteUrl();
  if (!baseUrl || !remoteAuthenticated) return markReachable();
  try {
    const status = await responseValue<{ authenticated: boolean }>(
      await authFetch(baseUrl, "/api/auth/status"),
    );
    if (generation !== eventGeneration) return;
    markReachable();
    if (!status.authenticated) return void endSession();
    stopEventStream();
    startEventStream();
    reportEventGap({ requested_sequence: eventCursor, oldest_sequence: 0, next_sequence: 0 });
  } catch {
    if (generation === eventGeneration) markUnreachable();
  }
}

function endSession(): void {
  if (remoteAuthenticated) remoteSessionEnded.set(true);
  invalidateConnection();
}

function setRemoteAuthenticated(authenticated: boolean): void {
  remoteAuthenticated = authenticated;
  remoteConnectionAuthenticated.set(authenticated);
}

function isTauriRuntime(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

function remoteUrl(): string | null {
  if (typeof sessionStorage === "undefined") return configuredUrl || null;
  return sessionStorage.getItem(REMOTE_URL_KEY) || configuredUrl || null;
}

export function isRemoteTransport(): boolean {
  return remoteUrl() !== null;
}

export function resolveHostResourceUrl(path: string): string {
  if (!path.startsWith("/")) return path;
  const baseUrl = remoteUrl();
  if (!baseUrl) throw new Error("Relative host resource URL requires a remote host connection");
  return `${normalizedUrl(baseUrl)}${path}`;
}

function normalizedUrl(value: string): string {
  return value.trim().replace(/\/+$/, "");
}

async function remoteFetch(path: string, init?: RequestInit): Promise<Response> {
  const generation = eventGeneration;
  const baseUrl = remoteUrl();
  if (!baseUrl) throw new Error("Remote host connection is not configured");
  let response: Response;
  try {
    response = await authFetch(baseUrl, path, init);
  } catch (error) {
    requireCurrentConnection(generation);
    markUnreachable();
    throw new HostUnreachableError(HOST_UNREACHABLE, { cause: error });
  }
  requireCurrentConnection(generation);
  if (response.status === 401) endSession();
  return response;
}

/** `responseValue` for a signed-in session, which also tracks reachability. */
async function answer<T>(response: Response): Promise<T> {
  try {
    const value = await responseValue<T>(response);
    markReachable();
    return value;
  } catch (error) {
    if (!(error instanceof HostUnreachableError)) throw error;
    markUnreachable();
    throw new HostUnreachableError(HOST_UNREACHABLE, { cause: error });
  }
}

async function authFetch(baseUrl: string, path: string, init?: RequestInit): Promise<Response> {
  return fetch(`${baseUrl}${path}`, {
    ...init,
    credentials: "include",
    headers: {
      ...(init?.body ? { "Content-Type": "application/json" } : {}),
      ...init?.headers,
    },
  }).catch((error: unknown) => {
    // The owner stopped it, so nothing is wrong with the host.
    if (isCancelled(error)) throw error;
    const message = error instanceof Error ? error.message : String(error);
    throw new CommandError("host_unreachable", message, false);
  });
}

function isCancelled(error: unknown): boolean {
  return (error as { name?: unknown } | null)?.name === "AbortError";
}

async function responseValue<T>(response: Response): Promise<T> {
  let body: T | { error?: string };
  try {
    body = (await response.json()) as T | { error?: string };
  } catch (error) {
    if (isCancelled(error)) throw error;
    // An unproxied static file server often returns HTML for /api/ requests.
    // A JSON parsing error would hide the real connection problem.
    if ([502, 503, 504].includes(response.status)) {
      throw new HostUnreachableError(
        `The Kestral backend did not answer (HTTP ${response.status}). Check that it is running, then try again.`,
      );
    }
    throw new HostUnreachableError(
      `Host URL did not return a Kestral API JSON response (HTTP ${response.status}). ` +
      "If the browser client is served separately, enter the backend address; " +
      "otherwise configure an /api/ reverse proxy.",
    );
  }
  if (!response.ok) {
    const failure = decodeCommandError(body);
    if (failure instanceof CommandError) throw failure;
    const message = typeof body === "object" && body !== null && "error" in body
      ? String(body.error)
      : `Remote host request failed (${response.status})`;
    throw new Error(message);
  }
  return body as T;
}

/**
 * A busy host has done nothing yet, so asking again is safe. It usually frees
 * up within moments, and the owner has nothing to do about it meanwhile.
 */
export function invokeHost<T>(...[command, args]: HostCall<T>): Promise<T> {
  return invokeCommand<T>(command, args);
}

async function invokeCommand<T>(command: string, args: Record<string, unknown> = {}): Promise<T> {
  for (const delay of BUSY_RETRY_MS) {
    try {
      return await invokeHostOnce<T>(command, args);
    } catch (error) {
      if (!isKernelBusy(error)) throw error;
    }
    await new Promise((resolve) => setTimeout(resolve, delay));
  }
  return invokeHostOnce<T>(command, args);
}

async function invokeHostOnce<T>(command: string, args: Record<string, unknown>): Promise<T> {
  if (!isRemoteTransport()) {
    try {
      return await tauriInvoke<T>(command, args);
    } catch (error) {
      throw decodeCommandError(error);
    }
  }
  const generation = eventGeneration;
  const send = () => remoteFetch(`/api/invoke/${encodeURIComponent(command)}`, {
    method: "POST",
    body: JSON.stringify(args),
  });
  let response = await send();
  // An HTTP/2 proxy lets the browser exceed the backend's command limit. The
  // backend refuses with 429 before it dispatches anything, so repeating the
  // request cannot run a command twice.
  for (let retry = 0; response.status === 429 && retry < REFUSED_RETRIES; retry += 1) {
    await response.arrayBuffer(); // An unread response keeps its connection occupied.
    await new Promise((resolve) => setTimeout(resolve, REFUSED_RETRY_MS));
    requireCurrentConnection(generation);
    response = await send();
  }
  const value = await answer<T>(response);
  requireCurrentConnection(generation);
  return value;
}

// Full approval prompts come only from the authoritative approvals endpoint.
// Deliver each request id exactly once so reconnect and overlapping refreshes
// never show a duplicate dialog.
function deliverApproval(request: { request_id?: unknown } | null): void {
  const requestId = request?.request_id;
  if (typeof requestId !== "number" || deliveredApprovalIds.has(requestId)) return;
  deliveredApprovalIds.add(requestId);
  deliveredApprovalOrder.push(requestId);
  if (deliveredApprovalOrder.length > MAX_DELIVERED_APPROVAL_IDS) {
    const expired = deliveredApprovalOrder.shift();
    if (expired !== undefined) deliveredApprovalIds.delete(expired);
  }
  for (const listener of listeners.get("trusted-chrome:request") ?? []) listener(request);
}

function adoptRemoteInstance(instanceId: string): boolean {
  if (eventInstanceId === null) {
    eventInstanceId = instanceId;
    return false;
  }
  if (eventInstanceId === instanceId) return false;
  eventInstanceId = instanceId;
  eventCursor = 0;
  deliveredApprovalIds.clear();
  deliveredApprovalOrder.length = 0;
  return true;
}

function resetRemoteReplayState(): void {
  eventGeneration += 1;
  eventCursor = 0;
  eventInstanceId = null;
  deliveredApprovalIds.clear();
  deliveredApprovalOrder.length = 0;
  approvalRefreshPending = false;
  approvalRefreshRetryDelay = APPROVAL_REFRESH_RETRY_INITIAL_MS;
  if (approvalRefreshRetry !== null) clearTimeout(approvalRefreshRetry);
  approvalRefreshRetry = null;
}

function reportEventGap(detail: RemoteEventGap): void {
  console.warn("Remote host events were dropped; refresh authoritative state", detail);
  for (const listener of listeners.get(REMOTE_EVENT_GAP) ?? []) listener(detail);
}

function recoverAfterCurrentRequest(): void {
  const current = eventRequest?.promise;
  if (current) {
    void current.then(() => pollEvents());
  } else {
    void pollEvents();
  }
}

function requestApprovalRefresh(): void {
  approvalRefreshPending = true;
  recoverAfterCurrentRequest();
}

function completeApprovalRefresh(): void {
  approvalRefreshPending = false;
  approvalRefreshRetryDelay = APPROVAL_REFRESH_RETRY_INITIAL_MS;
  if (approvalRefreshRetry !== null) clearTimeout(approvalRefreshRetry);
  approvalRefreshRetry = null;
}

function scheduleApprovalRefreshRetry(): void {
  if (!approvalRefreshPending || approvalRefreshRetry !== null || !isRemoteConnectionReady()) {
    return;
  }
  const generation = eventGeneration;
  approvalRefreshRetry = setTimeout(() => {
    approvalRefreshRetry = null;
    if (generation !== eventGeneration || !approvalRefreshPending) return;
    recoverAfterCurrentRequest();
  }, approvalRefreshRetryDelay);
  approvalRefreshRetryDelay = Math.min(
    approvalRefreshRetryDelay * 2,
    APPROVAL_REFRESH_RETRY_MAX_MS,
  );
}

function processRemoteEvents(
  batch: RemoteEventBatch,
  pending: RemoteApprovalBatch | null,
  generation: number,
): void {
  if (generation !== eventGeneration) return;
  const requestedSequence = eventCursor;
  const serverRestarted = adoptRemoteInstance(batch.instance_id);
  if (pending && pending.instance_id !== batch.instance_id) {
    reportEventGap({
      requested_sequence: requestedSequence,
      oldest_sequence: batch.oldest_sequence,
      next_sequence: batch.next_sequence,
    });
    return;
  }
  if (serverRestarted && requestedSequence !== 0) {
    reportEventGap({
      requested_sequence: requestedSequence,
      oldest_sequence: batch.oldest_sequence,
      next_sequence: batch.next_sequence,
    });
    recoverAfterCurrentRequest();
    return;
  }
  for (const request of pending?.requests ?? []) deliverApproval(request);
  let expectedSequence = eventCursor;
  let gap = serverRestarted || batch.oldest_sequence > expectedSequence;
  let approvalRefreshNeeded = false;
  for (const event of batch.events) {
    if (event.sequence < eventCursor) continue;
    if (event.sequence > expectedSequence) gap = true;
    expectedSequence = event.sequence + 1;
    if (event.event === "trusted-chrome:request") {
      // Remote request events intentionally contain only a wake-up id. Fetch
      // the current pending set before displaying anything: replayed signals
      // may refer to prompts that were already resolved or expired.
      approvalRefreshNeeded = true;
      continue;
    }
    for (const listener of listeners.get(event.event) ?? []) listener(event.payload);
  }
  if (expectedSequence < batch.next_sequence) gap = true;
  eventCursor = Math.max(eventCursor, batch.next_sequence);
  if (gap) {
    reportEventGap({
      requested_sequence: requestedSequence,
      oldest_sequence: batch.oldest_sequence,
      next_sequence: batch.next_sequence,
    });
  }
  if (approvalRefreshNeeded) requestApprovalRefresh();
}

// A socket that died while the page was suspended may never report an error.
// Later polls join the current one, so it has to end by itself.
function eventRequestInit(): RequestInit {
  return { signal: AbortSignal.timeout(EVENT_REQUEST_TIMEOUT_MS) };
}

async function requestRemoteEvents(generation: number): Promise<void> {
  let pending: RemoteApprovalBatch | null = null;
  // Recovery is incomplete until both authoritative snapshots have been read
  // from the same backend instance and the pending prompts can be delivered.
  approvalRefreshPending = true;
  try {
    try {
      const pendingResponse = await remoteFetch("/api/approvals", eventRequestInit());
      pending = approvalBatch(await answer(pendingResponse));
      if (generation !== eventGeneration) return;
      adoptRemoteInstance(pending.instance_id);
    } catch (error) {
      if (generation !== eventGeneration) return;
      console.error("Remote host approval recovery failed", error);
    }
    const requestedSequence = eventCursor;
    const response = await remoteFetch(`/api/events?after=${requestedSequence}`, eventRequestInit());
    const batch = eventBatch(await answer(response));
    if (generation !== eventGeneration) return;
    if (pending && pending.instance_id === batch.instance_id) {
      // Clear before processing: a newer wake-up in this batch must be able to
      // request another refresh without having that request cleared afterward.
      completeApprovalRefresh();
    }
    processRemoteEvents(batch, pending, generation);
  } catch (error) {
    if (generation !== eventGeneration) return;
    console.error("Remote host event polling failed", error);
  } finally {
    if (generation === eventGeneration) scheduleApprovalRefreshRetry();
  }
}

function pollEvents(): Promise<void> {
  if (listeners.size === 0 || !isRemoteConnectionReady()) return Promise.resolve();
  const generation = eventGeneration;
  if (eventRequest?.generation === generation) return eventRequest.promise;
  const request = requestRemoteEvents(generation).finally(() => {
    if (eventRequest?.promise === request) eventRequest = null;
  });
  eventRequest = { generation, promise: request };
  return request;
}

async function flushRemoteEvents(): Promise<void> {
  // Join an in-flight poll, then perform one poll started after the command's
  // final event. This prevents a quick command from finishing and removing its
  // listener before the bounded replay feed has been drained.
  if (eventRequest?.generation === eventGeneration) await eventRequest.promise;
  await pollEvents();
}

function startEventStream(): void {
  if (eventSource !== null || !isRemoteConnectionReady()) return;
  const baseUrl = remoteUrl();
  if (!baseUrl) return;
  if (typeof EventSource === "undefined") {
    throw new Error("Remote host events require EventSource support");
  }
  const generation = eventGeneration;
  const source = new EventSource(
    `${baseUrl}/api/events/stream?after=${eventCursor}`,
    { withCredentials: true },
  );
  eventSource = source;
  source.addEventListener("open", () => {
    if (generation !== eventGeneration || source !== eventSource) return;
    streamRestartDelay = STREAM_RESTART_INITIAL_MS;
    void pollEvents();
  });
  source.addEventListener("error", () => {
    if (generation !== eventGeneration || source !== eventSource) return;
    // Browsers resume a dropped stream themselves but give up for good on an
    // HTTP error, for example while a proxy has no backend. 2 is CLOSED.
    if (source.readyState === 2) {
      stopEventStream();
      streamRestart = setTimeout(startEventStream, streamRestartDelay);
      streamRestartDelay = Math.min(streamRestartDelay * 2, STREAM_RESTART_MAX_MS);
    }
    // Says whether the host is gone or the session has ended.
    void pollEvents();
  });
  source.addEventListener("remote-events", (event) => {
    if (generation !== eventGeneration || source !== eventSource) return;
    try {
      processRemoteEvents(eventBatch(JSON.parse((event as MessageEvent<string>).data)), null, generation);
    } catch (error) {
      console.error("Remote host event stream returned invalid data", error);
      void pollEvents();
    }
  });
  source.addEventListener("transport-error", (event) => {
    if (generation !== eventGeneration || source !== eventSource) return;
    console.error("Remote host event stream failed", (event as MessageEvent<string>).data);
  });
}

function stopEventStream(): void {
  if (streamRestart !== null) clearTimeout(streamRestart);
  streamRestart = null;
  eventSource?.close();
  eventSource = null;
}

/// Replace a stream that may have died unnoticed while the page was suspended
/// or the network changed. Replay continues from the last processed event.
export function reconnectRemoteEvents(): void {
  if (listeners.size === 0 || !isRemoteConnectionReady()) return;
  stopEventStream();
  streamRestartDelay = STREAM_RESTART_INITIAL_MS;
  eventRequest = null;
  startEventStream();
}

function stopEventStreamIfIdle(): void {
  if (listeners.size !== 0) return;
  stopEventStream();
}

export function listenHostEvent<T>(event: HostEventName<T>, handler: EventHandler<T>): Promise<Unlisten> {
  return listenEvent(event, handler);
}

async function listenEvent<T>(event: string, handler: EventHandler<T>): Promise<Unlisten> {
  if (!isRemoteTransport()) {
    return tauriListen<T>(event, ({ payload }) => handler(payload));
  }
  const handlers = listeners.get(event) ?? new Set<EventHandler<unknown>>();
  handlers.add(handler as EventHandler<unknown>);
  listeners.set(event, handlers);
  startEventStream();
  return () => {
    handlers.delete(handler as EventHandler<unknown>);
    if (handlers.size === 0) listeners.delete(event);
    stopEventStreamIfIdle();
  };
}

export function listenHostStateScope(scope: HostStateScope, handler: () => void): Promise<Unlisten> {
  if (!isRemoteTransport()) return Promise.resolve(() => {});
  return listenEvent<{ scopes?: unknown }>("host-state:changed", (payload) => {
    if (Array.isArray(payload?.scopes) && payload.scopes.includes(scope)) handler();
  });
}

export async function invokeChatWithProgress<T, TEvent>(
  requestId: string,
  args: HostProgressArgs<"send_chat_message", T, TEvent> & object,
  onStream: (event: TEvent) => void,
): Promise<T> {
  if (!isRemoteTransport()) {
    const onEvent = new Channel<TEvent>();
    onEvent.onmessage = onStream;
    return tauriInvoke<T>("send_chat_message", { ...args, requestId, onEvent });
  }
  const eventName = `chat-stream:${requestId}`;
  const generation = eventGeneration;
  const unlisten = await listenEvent<TEvent>(eventName, (event) => {
    if (generation === eventGeneration) onStream(event);
  });
  try {
    requireCurrentConnection(generation);
    return await invokeCommand<T>("send_chat_message", { ...args, requestId });
  } finally {
    try {
      if (generation === eventGeneration) await flushRemoteEvents();
    } finally {
      unlisten();
    }
  }
}

export async function invokeHostWithProgress<T, TEvent>(
  command: "submit_action_with_progress",
  args: HostProgressArgs<"submit_action_with_progress", T, TEvent> & object,
  onProgress: ((event: TEvent) => void) | undefined,
): Promise<T> {
  if (!onProgress) return invokeCommand<T>(command, { ...args });
  if (isRemoteTransport()) {
    const requestId = crypto.randomUUID();
    const generation = eventGeneration;
    const unlisten = await listenEvent<TEvent>(`host-progress:${command}:${requestId}`, (event) => {
      if (generation === eventGeneration) onProgress(event);
    });
    try {
      requireCurrentConnection(generation);
      return await invokeCommand<T>(command, { ...args, requestId });
    } finally {
      try {
        if (generation === eventGeneration) await flushRemoteEvents();
      } finally {
        unlisten();
      }
    }
  }
  const onEvent = new Channel<TEvent>();
  onEvent.onmessage = onProgress;
  return tauriInvoke<T>(command, { ...args, onEvent });
}

/** The desktop shell answers its own webview's microphone request, once per
 * press of Dictate or Start. A browser asks its user instead. */
export async function armMicrophoneCapture(): Promise<void> {
  if (isTauriRuntime()) await tauriInvoke("arm_microphone_capture");
}

export function needsRemoteConnection(): boolean {
  return !isTauriRuntime();
}

export function isRemoteConnectionReady(): boolean {
  return remoteUrl() !== null && remoteAuthenticated;
}

export function remoteUrlDefault(): string {
  const configured = remoteUrl();
  if (configured) return configured;
  if (typeof location !== "undefined" && /^https?:$/.test(location.protocol)) {
    return location.origin;
  }
  return "http://127.0.0.1:4310";
}

export async function openExternalUrl(url: string): Promise<void> {
  let parsed: URL;
  try {
    parsed = new URL(url);
  } catch {
    throw new Error("Sign-in URL is invalid");
  }
  if (parsed.protocol !== "https:" && parsed.protocol !== "http:") {
    throw new Error("Sign-in URL must use HTTP or HTTPS");
  }
  if (!isRemoteTransport()) {
    await tauriOpenUrl(parsed.href);
    return;
  }
  // With "noopener" the browser returns null for a window that did open. So
  // open an empty one, cut its way back, and only then leave this origin.
  const opened = window.open("about:blank", "_blank");
  if (!opened) throw new Error("The browser blocked the sign-in window");
  opened.opener = null;
  opened.location.replace(parsed.href);
}

function requireCurrentConnection(generation: number): void {
  if (generation !== eventGeneration) throw new Error("Remote connection superseded");
}

function invalidateConnection(): number {
  interruptDraftSession();
  markReachable();
  stopEventStream();
  resetRemoteReplayState();
  const generation = eventGeneration;
  setRemoteAuthenticated(false);
  return generation;
}

export function clearRemoteConnection(): void {
  sessionStorage.removeItem(REMOTE_URL_KEY);
  invalidateConnection();
}

export async function restoreRemoteConnection(): Promise<boolean> {
  if (isTauriRuntime()) return true;
  // The address lives in tab storage, which a relaunched home-screen app or a
  // new tab does not have, while the owner's session cookie is still valid.
  const baseUrl = normalizedUrl(remoteUrlDefault());
  // Tab storage names the host only after this tab was signed in to it.
  const wasSignedIn = sessionStorage.getItem(REMOTE_URL_KEY) !== null;
  return askForSession(baseUrl, wasSignedIn, invalidateConnection());
}

async function askForSession(baseUrl: string, wasSignedIn: boolean, generation: number): Promise<boolean> {
  try {
    const status = await responseValue<{ authenticated: boolean; draft_scope?: string }>(
      await authFetch(baseUrl, "/api/auth/status"),
    );
    if (generation !== eventGeneration) return false;
    markReachable();
    bindDraftSession(status.authenticated ? status.draft_scope : null);
    if (status.authenticated) sessionStorage.setItem(REMOTE_URL_KEY, baseUrl);
    setRemoteAuthenticated(status.authenticated);
    remoteSessionEnded.set(wasSignedIn && !status.authenticated);
    if (remoteAuthenticated && listeners.size > 0) startEventStream();
    return status.authenticated;
  } catch (error) {
    if (generation !== eventGeneration) return false;
    setRemoteAuthenticated(false);
    // The session may well be alive: pick it up once the host answers again.
    if (wasSignedIn && (error instanceof HostUnreachableError || hasErrorCode(error, "host_unreachable"))) {
      hostUnreachable.set(true);
      reconnectTimer = setTimeout(() => void askForSession(baseUrl, wasSignedIn, generation), RECONNECT_MS);
    }
    return false;
  }
}

/** The pairing or sign-in under way. */
let attempt: AbortController | null = null;

/** Stop a pairing or sign-in under way, whichever step it waits for. */
export function cancelRemoteConnection(): void {
  attempt?.abort();
}

export async function pairRemoteConnection(url: string, pairingCode: string): Promise<void> {
  if (!pairingCode.trim()) throw new Error("Enter the pairing code shown by the host");
  await connectWithPasskey(url, "register", { pairing_code: pairingCode.trim() }, createPasskey);
}

export async function signInRemoteConnection(url: string): Promise<void> {
  await connectWithPasskey(url, "login", {}, getPasskey);
}

/** Stop waiting on Cancel. `undo` runs if the answer still arrives. */
function untilCancelled<T>(answer: Promise<T>, signal: AbortSignal, undo: () => Promise<void>): Promise<T> {
  return new Promise((resolve, reject) => {
    const cancel = () => {
      reject(signal.reason);
      answer.then(undo).catch(() => {});
    };
    if (signal.aborted) return cancel();
    signal.addEventListener("abort", cancel, { once: true });
    answer.then(resolve, reject).finally(() => signal.removeEventListener("abort", cancel));
  });
}

async function connectWithPasskey(
  url: string,
  action: "register" | "login",
  request: Record<string, unknown>,
  usePasskey: (challenge: unknown, signal: AbortSignal) => Promise<unknown>,
): Promise<void> {
  const nextUrl = normalizedUrl(url);
  if (!/^https?:\/\//.test(nextUrl)) throw new Error("Host URL must start with http:// or https://");
  const generation = invalidateConnection();
  cancelRemoteConnection();
  const { signal } = (attempt = new AbortController());
  sessionStorage.setItem(REMOTE_URL_KEY, nextUrl);
  let codeUsed = false;
  try {
    const start = await responseValue<{ ceremony_id: string; options: unknown }>(
      await authFetch(nextUrl, `/api/auth/${action}/start`, {
        method: "POST",
        body: JSON.stringify(request),
        signal,
      }),
    );
    codeUsed = action === "register";
    requireCurrentConnection(generation);
    const credential = await usePasskey(start.options, signal);
    requireCurrentConnection(generation);
    const finish = authFetch(nextUrl, `/api/auth/${action}/finish`, {
      method: "POST",
      body: JSON.stringify({ ceremony_id: start.ceremony_id, credential }),
    });
    const session = await responseValue<{ draft_scope?: string }>(
      await untilCancelled(finish, signal, async () => {
        // The host may have signed this browser in although the owner cancelled.
        if (attempt?.signal !== signal) return;
        await authFetch(nextUrl, "/api/auth/logout", { method: "POST", body: "{}" });
      }),
    );
    requireCurrentConnection(generation);
    bindDraftSession(session.draft_scope);
    remoteSessionEnded.set(false);
    setRemoteAuthenticated(true);
    if (listeners.size > 0) startEventStream();
  } catch (error) {
    if (generation !== eventGeneration) throw error;
    clearRemoteConnection();
    throw codeUsed ? new PairingCodeUsedError(error) : error;
  }
}

export async function signOutRemoteConnection(): Promise<void> {
  const baseUrl = remoteUrl();
  const generation = invalidateConnection();
  endDraftSession();
  remoteSessionEnded.set(false);
  try {
    if (baseUrl) {
      await responseValue(
        await authFetch(baseUrl, "/api/auth/logout", { method: "POST", body: "{}" }),
      );
    }
  } finally {
    if (generation === eventGeneration) clearRemoteConnection();
  }
}
