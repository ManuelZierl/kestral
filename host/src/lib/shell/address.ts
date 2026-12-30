// The page and Settings section are kept in the address, so reload, bookmarks
// and the browser's Back button work.

import { get } from "svelte/store";
import { activeAppId, currentTab, hostInitialized, type Tab } from "$lib/stores/hostState";
import { openRun } from "$lib/routines/openRun";
import { settingsSection, SETTINGS_SECTIONS, type SettingsSection } from "$lib/stores/navigation";

const PAGES: Record<Tab, string> = {
  chat: "chat",
  apps: "apps",
  stuff: "artifacts",
  settings: "settings",
  system: "system",
};

export function formatAddress(tab: Tab, appId: string | null, section: SettingsSection): string {
  const detail = tab === "apps" ? appId : tab === "settings" ? section : null;
  return `#/${PAGES[tab]}${detail ? `/${encodeURIComponent(detail)}` : ""}`;
}

/** An address can be typed or damaged, so a part that cannot be read is ignored. */
function decoded(part: string | undefined): string | null {
  try {
    return part ? decodeURIComponent(part) : null;
  } catch {
    return null;
  }
}

export function applyAddress(hash: string): void {
  const [page, detail] = hash.replace(/^#\/?/, "").split("/");
  // Only notifications use this one; it leads to one of the pages below.
  if (page === "run" && detail) {
    history.replaceState(history.state, "", formatAddress(get(currentTab), get(activeAppId), get(settingsSection)));
    return void openRun(decoded(detail) ?? "");
  }
  const tab = (Object.keys(PAGES) as Tab[]).find((candidate) => PAGES[candidate] === page) ?? "chat";
  if (tab === "apps") activeAppId.set(decoded(detail));
  if (tab === "settings") {
    const section = SETTINGS_SECTIONS.find((candidate) => candidate === detail);
    if (section) settingsSection.set(section);
  }
  currentTab.set(tab);
}

/** Follow the address while the workspace is open. Returns how to stop. */
export function startAddressSync(): () => void {
  // A page opened while the workspace was still loading wins over the address.
  if (get(currentTab) === "chat" && location.hash.startsWith("#/")) applyAddress(location.hash);
  // The address as last read or written here. The browser reports a new one a
  // moment later, and until then nothing may overwrite it.
  let known = location.hash;
  let queued = false;
  const write = () => {
    if (queued) return;
    queued = true;
    // Opening a page can change several stores; they make one history entry.
    queueMicrotask(() => {
      queued = false;
      // A closing workspace resets its stores; the address must survive that.
      if (!get(hostInitialized) || location.hash !== known) return;
      const next = formatAddress(get(currentTab), get(activeAppId), get(settingsSection));
      if (location.hash === next || (!location.hash && next === "#/chat")) return;
      location.hash = next;
      known = location.hash;
    });
  };
  const follow = () => {
    applyAddress(location.hash);
    known = location.hash;
  };
  const stops = [currentTab, activeAppId, settingsSection].map((store) => store.subscribe(write));
  // A notification that was opened while this page already runs.
  const open = (event: MessageEvent) => {
    const link: unknown = event.data?.kestralLink;
    if (typeof link === "string" && link.startsWith("#/")) location.hash = link;
  };
  window.addEventListener("hashchange", follow);
  navigator.serviceWorker?.addEventListener("message", open);
  return () => {
    window.removeEventListener("hashchange", follow);
    navigator.serviceWorker?.removeEventListener("message", open);
    for (const stop of stops) stop();
  };
}
