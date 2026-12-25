// Object identity distinguishes two logins even when they reopen the same profile.
let session = {};
let storageScope: string | null = null;

export function workspaceSession() {
  return session;
}

export function endWorkspaceSession() {
  session = {};
  storageScope = null;
}

export function bindWorkspaceStorage(host: string, profileId: string) {
  if (!host || !profileId) throw new Error("Missing workspace identity");
  storageScope = JSON.stringify([host, profileId]);
}

export function isWorkspaceBound() {
  return storageScope !== null;
}

export function workspaceKey(key: string) {
  if (!storageScope) throw new Error("Workspace identity is not available");
  return `${key}:${storageScope}`;
}

export function clearWorkspaceChatStorage() {
  if (!storageScope) return;
  for (const key of ["kernel.active-chat-thread", "kernel.pending-chat-sends"]) {
    localStorage.removeItem(workspaceKey(key));
  }
}
