import { get } from "svelte/store";
import { afterEach, describe, expect, it, vi } from "vitest";
import * as routinesApi from "$lib/routinesApi";
import { activeAppId, currentTab, hostInitialized } from "$lib/stores/hostState";
import { settingsSection } from "$lib/stores/navigation";
import { routineReview } from "$lib/stores/routineReview";
import { applyAddress, startAddressSync } from "$lib/shell/address";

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

  it("does not overwrite an address that was opened a moment ago", async () => {
    hostInitialized.set(true);
    const stop = startAddressSync();
    await Promise.resolve();
    location.hash = "#/apps/routines";
    // Something else changes before the browser reports the new address.
    settingsSection.set("files");
    await vi.waitFor(() => expect(get(currentTab)).toBe("apps"));
    expect(get(activeAppId)).toBe("routines");
    expect(location.hash).toBe("#/apps/routines");
    stop();
  });

  it("ignores an address part that cannot be read", () => {
    location.hash = "#/apps/%";
    const stop = startAddressSync();
    expect(get(currentTab)).toBe("apps");
    expect(get(activeAppId)).toBeNull();
    stop();
  });

  it("leads from a notification to its run and keeps no trace of it", async () => {
    hostInitialized.set(true);
    const approvals = vi.spyOn(routinesApi, "listRoutineApprovals");
    approvals.mockResolvedValue([{ run_id: "run-1" } as routinesApi.PendingRoutineApproval]);
    location.hash = "#/run/run-1";
    const stop = startAddressSync();
    await vi.waitFor(() => expect(get(routineReview)).toBe("run-1"));
    expect(location.hash).toBe("#/apps/routines");

    routineReview.set(null);
    approvals.mockResolvedValue([]);
    applyAddress("#/run/run-1");
    await vi.waitFor(() => expect(location.hash).toBe("#/system"));
    expect(get(routineReview)).toBeNull();
    stop();
  });
});
