import { isKernelBusy } from "$lib/commandError";
import { get, writable } from "svelte/store";
import {
  issueEditorGrant,
  listGrants,
  replaceGrant,
  requestAppGrants,
  requestManifestGrant,
  requestPackagePermission,
  type PackagePermissionRequest,
  revokeGrant,
  type GrantEditorRequest,
  type GrantRequest,
  type GrantView,
} from "$lib/api";

export const grants = writable<GrantView[]>([]);
export const grantsRevision = writable(0);
export const grantsLoaded = writable(false);

interface RefreshBatch {
  forceRevision: boolean;
  promise: Promise<void>;
}

let refreshBatch: RefreshBatch | null = null;
let expiryTimer: ReturnType<typeof setTimeout> | null = null;

// Nothing announces that a permission ran out, so read again when the next one does.
function refreshAtNextExpiry(current: GrantView[]) {
  if (expiryTimer !== null) clearTimeout(expiryTimer);
  expiryTimer = null;
  const times = current
    .filter((grant) => grant.status === "active" && grant.expires_at)
    .map((grant) => Date.parse(grant.expires_at as string))
    .filter(Number.isFinite);
  if (times.length === 0) return;
  // The floor keeps a skewed browser clock from polling in a loop.
  const wait = Math.min(Math.max(Math.min(...times) - Date.now() + 500, 5_000), 2_147_000_000);
  expiryTimer = setTimeout(() => {
    expiryTimer = null;
    void refreshGrants().catch(() => refreshAtNextExpiry(get(grants)));
  }, wait);
}

export function resetGrants() {
  refreshBatch = null;
  refreshAtNextExpiry([]);
  grants.set([]);
  grantsLoaded.set(false);
  grantsRevision.set(0);
}
const BUSY_REFRESH_ATTEMPTS = 3;
const BUSY_REFRESH_DELAY_MS = 250;

function delay(milliseconds: number): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, milliseconds));
}

async function listGrantsAfterContention(batch: RefreshBatch): Promise<GrantView[]> {
  for (let attempt = 1; ; attempt += 1) {
    if (refreshBatch !== batch) return [];
    try {
      return await listGrants();
    } catch (failure) {
      if (attempt >= BUSY_REFRESH_ATTEMPTS || !isKernelBusy(failure)) {
        throw failure;
      }
      await delay(BUSY_REFRESH_DELAY_MS);
    }
  }
}

function grantsKey(value: GrantView[]): string {
  return JSON.stringify([...value].sort((left, right) => left.grant_id.localeCompare(right.grant_id)));
}

export function refreshGrants(forceRevision = false): Promise<void> {
  if (refreshBatch) {
    refreshBatch.forceRevision ||= forceRevision;
    return refreshBatch.promise;
  }

  const batch: RefreshBatch = { forceRevision, promise: Promise.resolve() };
  refreshBatch = batch;
  batch.promise = (async () => {
    // Defer the API call until after refreshBatch owns this operation, including
    // the unlikely case where a transport throws before returning a promise.
    await Promise.resolve();
    try {
      const next = await listGrantsAfterContention(batch);
      if (refreshBatch !== batch) return;
      const changed = grantsKey(get(grants)) !== grantsKey(next);
      if (changed) grants.set(next);
      if (changed || batch.forceRevision) grantsRevision.update((value) => value + 1);
      grantsLoaded.set(true);
      refreshAtNextExpiry(next);
    } finally {
      if (refreshBatch === batch) refreshBatch = null;
    }
  })();
  return batch.promise;
}

export async function revokeGrantAndRefresh(grantId: string) {
  await revokeGrant(grantId);
  await refreshGrants(true);
}

export async function requestAppGrantsAndRefresh(appId: string) {
  await requestAppGrants(appId);
  await refreshGrants(true);
}

export async function requestManifestGrantAndRefresh(appId: string, request: GrantRequest) {
  await requestManifestGrant(appId, request);
  await refreshGrants(true);
}

export async function requestPackagePermissionAndRefresh(entry: PackagePermissionRequest) {
  await requestPackagePermission(entry);
  await refreshGrants(true);
}

export async function issueEditorGrantAndRefresh(request: GrantEditorRequest) {
  await issueEditorGrant(request);
  await refreshGrants(true);
}

export async function replaceGrantAndRefresh(grantId: string, request: GrantEditorRequest) {
  await replaceGrant(grantId, request);
  await refreshGrants(true);
}
