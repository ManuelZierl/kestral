import { get, writable } from "svelte/store";
import { workspaceKey } from "./workspace";

// One opt-in window per browser tab. The public session ID is unrelated to
// the HttpOnly cookie. A new login must never inherit the old session's text.
const key = "kestral.tab-drafts.v1";
let session: string | null = null;
let drafts = new Map<string, string>();
export const tabDraftsAvailable = writable(false);
export const keepTabDrafts = writable(false);
export const tabDraftError = writable(false);

export function bindDraftSession(id: unknown) {
  session = typeof id === "string" && id.length > 0 ? id : null;
  drafts.clear();
  keepTabDrafts.set(false);
  tabDraftError.set(false);
  tabDraftsAvailable.set(session !== null);
  try {
    const raw = sessionStorage.getItem(key);
    if (!raw) return;
    const saved = JSON.parse(raw);
    if (!session || saved?.session !== session || !Array.isArray(saved.drafts) ||
        !saved.drafts.every((entry: unknown) => Array.isArray(entry) && entry.length === 2 &&
          typeof entry[0] === "string" && typeof entry[1] === "string")) {
      sessionStorage.removeItem(key);
      return;
    }
    drafts = new Map(saved.drafts);
    keepTabDrafts.set(true);
  } catch {
    tabDraftError.set(true);
  }
}

export function endDraftSession() {
  if (session) bindDraftSession(null);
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
  if (!get(keepTabDrafts)) return;
  const scoped = workspaceKey(id);
  if (text) drafts.set(scoped, text);
  else drafts.delete(scoped);
  flush();
}

export function recoverText(id: string) {
  return get(keepTabDrafts) ? drafts.get(workspaceKey(id)) : undefined;
}
