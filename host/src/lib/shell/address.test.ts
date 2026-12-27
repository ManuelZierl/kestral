import { get } from "svelte/store";
import { afterEach, describe, expect, it } from "vitest";
import { activeAppId, currentTab, hostInitialized } from "$lib/stores/hostState";
import { settingsSection } from "$lib/stores/navigation";
import { startAddressSync } from "$lib/shell/address";

afterEach(() => {
  hostInitialized.set(false);
  currentTab.set("chat");
  activeAppId.set(null);
  location.hash = "";
});

describe("page addresses", () => {
  it("opens the page in the address and records later navigation", async () => {
    hostInitialized.set(true);
    location.hash = "#/settings/permissions";
    const stop = startAddressSync();
    expect(get(currentTab)).toBe("settings");
    expect(get(settingsSection)).toBe("permissions");

    currentTab.set("apps");
    activeAppId.set("com.example.notes");
    await Promise.resolve();
    expect(location.hash).toBe("#/apps/com.example.notes");

    // A workspace that closes resets its stores without losing the address.
    hostInitialized.set(false);
    currentTab.set("chat");
    await Promise.resolve();
    expect(location.hash).toBe("#/apps/com.example.notes");
    stop();
  });

  it("keeps a page that was opened while the workspace was loading", async () => {
    location.hash = "#/settings";
    activeAppId.set("com.example.notes");
    currentTab.set("apps");
    hostInitialized.set(true);
    const stop = startAddressSync();
    await Promise.resolve();
    expect(get(currentTab)).toBe("apps");
    expect(location.hash).toBe("#/apps/com.example.notes");
    stop();
  });

  it("ignores an address part that cannot be read", () => {
    location.hash = "#/apps/%";
    const stop = startAddressSync();
    expect(get(currentTab)).toBe("apps");
    expect(get(activeAppId)).toBeNull();
    stop();
  });
});
