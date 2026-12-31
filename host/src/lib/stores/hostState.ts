import { stopReading } from "$lib/stores/readAloud";
import { HostUnreachableError, isKernelBusy } from "$lib/commandError";
import type { HostStateChanged } from "$lib/hostContract";
import { get, writable } from "svelte/store";
import { bootstrapStartupApps, getActiveKestralProfile, ledgerRecords, type LedgerRecord } from "$lib/api";
import { isRemoteTransport, listenHostEvent, reconnectRemoteEvents, remoteUrlDefault } from "$lib/hostTransport";
import { resetDocumentUploads } from "$lib/stores/documentUploads";
import { resetImageUploads } from "$lib/stores/imageUploads";
import { chatDrafts, ensureChatThread, reconcileSends, refreshChatThreads, resetChatThreads } from "$lib/stores/chatThreads";
import { holdDrafts } from "$lib/stores/tabDrafts";
import { refreshApps, resetApps } from "$lib/stores/apps";
import { refreshArtifacts, resetArtifacts } from "$lib/stores/artifacts";
import { refreshConfig, resetConfig } from "$lib/stores/config";
import { refreshGrants, resetGrants } from "$lib/stores/grants";
import { resetIdentities } from "$lib/stores/identities";
import { refreshSystemReset, resetSystemResetStatus } from "./systemReset";
import { bindWorkspaceStorage, endWorkspaceSession, workspaceSession, isWorkspaceBound } from "./workspace";
import { fileResources, fileResourcesLoaded } from "./fileResources";
import { trustedNotices } from "./trustedNotices";
import { pendingChromeRequests, startedOAuthSessions, oauthSessionResults } from "./chromeState";
import { activityTarget, appSettingsTarget, artifactTarget, permissionTarget, settingsSection } from "./navigation";

export type Tab = "chat" | "apps" | "stuff" | "settings" | "system";

export const currentTab = writable<Tab>("chat");
export const activeAppId = writable<string | null>(null);
export const shellError = writable<string | null>(null);
export const records = writable<LedgerRecord[]>([]);
export const recordsLoaded = writable(false);
export const hostInitialized = writable(false);

let initialized = false;
let poller: ReturnType<typeof setInterval> | null = null;
let stateUnlisten: Promise<() => void> | null = null;
let refreshInFlight: Promise<void> | null = null;
let refreshIncludesRecords = false;
let recordsRefreshInFlight: Promise<void> | null = null;
const SAFETY_REFRESH_MS = 30_000;
const STATE_SCOPES = ["apps", "artifacts", "chat", "config", "grants", "records"] as const;
type StateScope = typeof STATE_SCOPES[number];
const pendingScopes = new Set<StateScope>();
let invalidationInFlight: Promise<void> | null = null;
// A bootstrap failure is a persistent condition, not a transient blip. Latch it
// so the routine refresh poll below cannot silently clear the banner (which
// previously made startup failures flash for one frame and vanish).
let bootstrapError: string | null = null;
// True while startup bootstrap has failed and a retry is the way forward.
// The shell renders a retry action against this, so a transient failure does
// not force the user to quit and relaunch the app.
export const bootstrapFailed = writable(false);

// Discards out-of-order poll responses so stale ledger data can't overwrite
// fresh, mainly under the HTTP transport.
let recordsSequence = 0;

export function refreshRecords(): Promise<void> {
  if (recordsRefreshInFlight) return recordsRefreshInFlight;
  const sequence = ++recordsSequence;
  const refresh = ledgerRecords().then((next) => {
    if (sequence !== recordsSequence) return;
    records.set(next);
    recordsLoaded.set(true);
  }).finally(() => {
    if (recordsRefreshInFlight === refresh) recordsRefreshInFlight = null;
  });
  recordsRefreshInFlight = refresh;
  return refresh;
}

function reportRefreshError(error: unknown): void {
  // A busy or unreachable host is shown by the connection status, if at all.
  if (isKernelBusy(error) || error instanceof HostUnreachableError) return;
  shellError.set(String(error));
}

async function refreshHostOnce(includeRecords: boolean) {
  const session = workspaceSession();
  try {
    // Kernel reads use a non-blocking mutex. Sequence them so one poll cannot
    // manufacture its own `kernel busy` failures under the split transport.
    for (const refresh of [refreshApps, refreshArtifacts, refreshGrants,
      ...(includeRecords ? [refreshRecords] : []), refreshConfig, refreshChatThreads]) {
      await refresh();
      if (session !== workspaceSession()) return;
    }
    // Keep a latched bootstrap failure visible; only a clean state clears it.
    shellError.set(bootstrapError);
  } catch (error) {
    if (session !== workspaceSession()) return;
    reportRefreshError(error);
  }
}

export function refreshHost(options: { includeRecords?: boolean } = {}): Promise<void> {
  const session = workspaceSession();
  const includeRecords = options.includeRecords ?? true;
  if (refreshInFlight) {
    return includeRecords && !refreshIncludesRecords
      ? refreshInFlight.then(() => session === workspaceSession() ? refreshRecords() : undefined)
      : refreshInFlight;
  }
  refreshIncludesRecords = includeRecords;
  const refresh = refreshHostOnce(includeRecords).finally(() => {
    if (refreshInFlight === refresh) {
      refreshInFlight = null;
      refreshIncludesRecords = false;
    }
  });
  refreshInFlight = refresh;
  return refresh;
}

async function refreshChangedState(scopes: ReadonlySet<StateScope>): Promise<void> {
  const session = workspaceSession();
  if (refreshInFlight) await refreshInFlight;
  if (session !== workspaceSession()) return;
  try {
    const reads = { apps: refreshApps, artifacts: refreshArtifacts, grants: refreshGrants,
      records: refreshRecords, config: refreshConfig, chat: refreshChatThreads };
    for (const scope of STATE_SCOPES) {
      if (!scopes.has(scope) || (scope === "records" && get(currentTab) !== "system")) continue;
      await reads[scope]();
      if (session !== workspaceSession()) return;
    }
    shellError.set(bootstrapError);
  } catch (error) {
    if (session !== workspaceSession()) return;
    reportRefreshError(error);
  }
}

function queueStateRefresh(scopes: Iterable<StateScope>): void {
  for (const scope of scopes) pendingScopes.add(scope);
  if (invalidationInFlight) return;
  const session = workspaceSession();
  const refresh = (async () => {
    while (session === workspaceSession() && pendingScopes.size > 0) {
      const next = new Set(pendingScopes);
      pendingScopes.clear();
      await refreshChangedState(next);
    }
  })().finally(() => {
    if (invalidationInFlight === refresh) invalidationInFlight = null;
  });
  invalidationInFlight = refresh;
}

function stateChanged(payload: { scopes?: unknown }): void {
  if (!Array.isArray(payload?.scopes)) {
    console.error("Remote host state notification is malformed", payload);
    queueStateRefresh(STATE_SCOPES);
    return;
  }
  const scopes = payload.scopes.filter(
    (scope): scope is StateScope => typeof scope === "string" && STATE_SCOPES.includes(scope as StateScope),
  );
  queueStateRefresh(scopes);
}

function refreshVisibleHost(): void {
  if (typeof document !== "undefined" && document.visibilityState !== "visible") return;
  void refreshHost({ includeRecords: get(currentTab) === "system" });
}

/// The page may have been suspended or moved to another network. Nothing
/// reports work or events lost in between, so read them again.
function resumeHost(): void {
  if (document.visibilityState !== "visible") return;
  if (isRemoteTransport()) {
    reconnectRemoteEvents();
    reconcileSends();
  }
  refreshVisibleHost();
}

export async function initializeHost() {
  if (initialized) return;
  const session = workspaceSession();
  initialized = true;
  hostInitialized.set(false);
  bootstrapError = null;
  bootstrapFailed.set(false);
  shellError.set(null);
  try {
    const host = isRemoteTransport() ? remoteUrlDefault().replace(/\/+$/, "") : "desktop";
    const profile = await getActiveKestralProfile();
    if (session !== workspaceSession()) return;
    bindWorkspaceStorage(host, profile.profile_id);
    // Before any stored chat state is read, and without holding back startup.
    await refreshSystemReset().catch((error) => console.error("Read reset status failed", error));
    if (session !== workspaceSession()) return;
    await refreshConfig();
    if (session !== workspaceSession()) return;
    await bootstrapStartupApps();
    if (session !== workspaceSession()) return;
    await refreshHost();
    if (session !== workspaceSession()) return;
    await ensureChatThread();
    if (session !== workspaceSession()) return;
    hostInitialized.set(true);
  } catch (error) {
    if (session !== workspaceSession()) return;
    const message = `Bootstrap failed: ${String(error)}`;
    // Log too: the banner may be replaced by later UI, but the console record
    // survives for diagnosis.
    console.error(message, error);
    bootstrapError = message;
    shellError.set(message);
    bootstrapFailed.set(true);
    hostInitialized.set(false);
    // Release the latch so the shell's retry action can run bootstrap again.
    initialized = false;
  }
}

export function startPolling() {
  if (poller || stateUnlisten) return;
  const session = workspaceSession();
  stateUnlisten = Promise.all([
    listenHostEvent<HostStateChanged>("host-state:changed", (payload) => {
      if (session === workspaceSession()) stateChanged(payload);
    }),
    listenHostEvent("host-remote:event-gap", () => {
      if (session !== workspaceSession()) return;
      reconcileSends();
      queueStateRefresh(STATE_SCOPES);
    }),
  ]).then(([unlistenState, unlistenGap]) => () => {
    unlistenState();
    unlistenGap();
  });
  poller = setInterval(refreshVisibleHost, SAFETY_REFRESH_MS);
  document.addEventListener("visibilitychange", resumeHost);
  window.addEventListener("online", resumeHost);
  window.addEventListener("pageshow", resumeHost);
}

export function stopPolling() {
  if (poller) clearInterval(poller);
  poller = null;
  document.removeEventListener("visibilitychange", resumeHost);
  window.removeEventListener("online", resumeHost);
  window.removeEventListener("pageshow", resumeHost);
  const unlisten = stateUnlisten;
  stateUnlisten = null;
  void unlisten?.then((stop) => stop());
  pendingScopes.clear();
}

export function disconnectWorkspace() {
  if (isWorkspaceBound()) holdDrafts(get(chatDrafts));
  endWorkspaceSession();
  stopPolling();
  initialized = false;
  bootstrapError = null;
  recordsSequence += 1;
  recordsRefreshInFlight = refreshInFlight = invalidationInFlight = null;
  hostInitialized.set(false);
  bootstrapFailed.set(false);
  currentTab.set("chat");
  settingsSection.set("general");
  activeAppId.set(null);
  shellError.set(null);
  records.set([]);
  recordsLoaded.set(false);
  resetChatThreads();
  resetDocumentUploads();
  resetImageUploads();
  stopReading();
  resetApps();
  resetArtifacts();
  resetGrants();
  resetConfig();
  resetIdentities();
  resetSystemResetStatus();
  fileResources.set([]);
  fileResourcesLoaded.set(false);
  trustedNotices.set([]);
  pendingChromeRequests.set(0);
  startedOAuthSessions.set([]);
  oauthSessionResults.set([]);
  activityTarget.set(null);
  appSettingsTarget.set(null);
  artifactTarget.set(null);
  permissionTarget.set(null);
}
