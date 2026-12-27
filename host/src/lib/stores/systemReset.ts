import { get, writable } from "svelte/store";

import { getSystemResetStatus, type SystemResetStatus } from "$lib/api";
import { resetSidebarLayout } from "./sidebarLayout";
import { resetThemeState } from "./theme";
import { clearWorkspaceChatStorage } from "./workspace";

const NONE: SystemResetStatus = { pending_since: null, completed_at: null };
const CLEARED_KEY = "kernel.system-reset-cleared";

export const systemReset = writable<SystemResetStatus>(NONE);

// The browser's own state is only removed once the host reports that the reset
// ran, so a cancelled reset keeps themes, layout and unsent messages.
function clearResetUiState(completedAt: string): void {
  if (typeof localStorage === "undefined") return;
  if (localStorage.getItem(CLEARED_KEY) === completedAt) return;
  resetThemeState();
  resetSidebarLayout();
  clearWorkspaceChatStorage();
  localStorage.removeItem("kernel.active-chat-thread");
  localStorage.removeItem("kernel.pending-chat-sends");
  localStorage.setItem(CLEARED_KEY, completedAt);
}

/** Call only once the workspace storage scope is bound. */
export async function refreshSystemReset(): Promise<void> {
  const next = await getSystemResetStatus();
  if (next.completed_at) clearResetUiState(next.completed_at);
  const current = get(systemReset);
  if (current.pending_since !== next.pending_since || current.completed_at !== next.completed_at) {
    systemReset.set(next);
  }
}

export function resetSystemResetStatus(): void {
  systemReset.set(NONE);
}
