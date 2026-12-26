import { get, writable } from "svelte/store";
import { workspaceKey } from "./workspace";

// One opt-in window per browser tab. The session ID is public, names the
// passkey that signed in and is the same at its next sign-in. Text therefore
// survives a session that ended on its own, but only for that passkey: any
// other login erases it, and so does Sign out.
const key = "kestral.tab-drafts.v1";
let session: string | null = null;
let drafts = new Map<string, string>();
/** Unsent text held in memory only, while the owner signs in again. */
const held = new Map<string, string>();
/** Whose text `held` is. */
let heldFor: string | null = null;
export const tabDraftsAvailable = writable(false);
export const keepTabDrafts = writable(false);
export const tabDraftError = writable(false);

export function bindDraftSession(id: unknown) {
  if (session) heldFor = session;
  session = typeof id === "string" && id.length > 0 ? id : null;
  if (session && session !== heldFor) held.clear();
  drafts.clear();
  keepTabDrafts.set(false);
  tabDraftError.set(false);
  tabDraftsAvailable.set(session !== null);
  try {
    const raw = sessionStorage.getItem(key);
    if (!raw) return;
    const saved = JSON.parse(raw);
    if (!Array.isArray(saved?.drafts) ||
        !saved.drafts.every((entry: unknown) => Array.isArray(entry) && entry.length === 2 &&
          typeof entry[0] === "string" && typeof entry[1] === "string") ||
        (session && saved.session !== session)) {
      sessionStorage.removeItem(key);
      return;
    }
    if (!session) return;
    drafts = new Map(saved.drafts);
    keepTabDrafts.set(true);
    flush();
  } catch {
    tabDraftError.set(true);
  }
}

/** The session ended without the owner asking: keep what was not sent. */
export function interruptDraftSession() {
  if (session) bindDraftSession(null);
}

/** Sign out: nothing unsent stays behind. */
export function endDraftSession() {
  session = null;
  drafts.clear();
  held.clear();
  keepTabDrafts.set(false);
  tabDraftsAvailable.set(false);
  tabDraftError.set(false);
  try { sessionStorage.removeItem(key); } catch { /* Storage blocked: nothing was saved. */ }
}

export function holdDrafts(current: ReadonlyMap<string, { text: string }>) {
  for (const [id, draft] of current) {
    if (draft.text) held.set(workspaceKey(id), draft.text);
  }
}

export function hasUnsentText(): boolean {
  if (held.size > 0) return true;
  try {
    return Boolean(sessionStorage.getItem(key));
  } catch {
    return false;
  }
}

function flush() {
  try {
    if (get(keepTabDrafts)) {
      sessionStorage.setItem(key, JSON.stringify({ session, drafts: [...drafts] }));
    } else {
      sessionStorage.removeItem(key);
    }
    tabDraftError.set(false);
  } catch {
    // Avoid restoring an obsolete draft after an edit exceeded quota.
    tabDraftError.set(true);
    try { sessionStorage.removeItem(key); } catch { /* Storage blocked; error remains visible. */ }
  }
}

export function configureTabDrafts(enabled: boolean, current: ReadonlyMap<string, { text: string }>) {
  if (!session) return;
  drafts.clear();
  keepTabDrafts.set(enabled);
  if (enabled) {
    for (const [id, draft] of current) {
      if (draft.text) drafts.set(workspaceKey(id), draft.text);
    }
  }
  flush();
}

export function rememberText(id: string, text: string) {
  if (held.size > 0) held.delete(workspaceKey(id));
  if (!get(keepTabDrafts)) return;
  const scoped = workspaceKey(id);
  if (text) drafts.set(scoped, text);
  else drafts.delete(scoped);
  flush();
}

export function recoverText(id: string) {
  const scoped = workspaceKey(id);
  return held.get(scoped) ?? (get(keepTabDrafts) ? drafts.get(scoped) : undefined);
}
