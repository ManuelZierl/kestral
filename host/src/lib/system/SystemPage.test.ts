import { fireEvent, render, screen } from "@testing-library/svelte";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { isRemoteTransport } from "$lib/hostTransport";
import { refreshSystemReset, systemReset } from "$lib/stores/systemReset";
import SystemPage from "./SystemPage.svelte";

const { getActiveKestralProfile, getConfigStorageInfo, requestSystemReset,
  cancelSystemReset, getSystemResetStatus } = vi.hoisted(() => ({
  cancelSystemReset: vi.fn(),
  getSystemResetStatus: vi.fn(),
  getActiveKestralProfile: vi.fn(),
  getConfigStorageInfo: vi.fn(),
  requestSystemReset: vi.fn(),
}));

vi.mock("$lib/api", async (importOriginal) => {
  const actual = await importOriginal<typeof import("$lib/api")>();
  return {
    ...actual,
    getActiveKestralProfile,
    getConfigStorageInfo,
    requestSystemReset,
    cancelSystemReset,
    getSystemResetStatus,
    listTrustedNotices: vi.fn(async () => []),
  };
});

vi.mock("$lib/hostTransport", async (importOriginal) => {
  const actual = await importOriginal<typeof import("$lib/hostTransport")>();
  return { ...actual, isRemoteTransport: vi.fn(() => false) };
});

beforeEach(() => {
  vi.clearAllMocks();
  getConfigStorageInfo.mockResolvedValue({
    config_path: "C:/data/host-config.json",
    secrets_path: "C:/data/host-secrets.json",
    chat_store_path: "C:/data/chat.json",
    file_resource_registry_path: "C:/data/file-resources.json",
    profile_registry_path: "C:/data/profiles.json",
  });
  getActiveKestralProfile.mockResolvedValue({
    profile_id: "profile-default",
    display_name: "Default Kestral profile",
    slug: "default",
    root: "C:/data",
    created_at: "2026-07-26T00:00:00Z",
    current_runtime: true,
    selected_for_next_launch: true,
    source: "managed",
    launch_args: ["--profile", "default"],
    restart_instructions: "Restart Kestral with: --profile default",
  });
  requestSystemReset.mockResolvedValue({ restart_required: false });
  cancelSystemReset.mockResolvedValue(undefined);
  getSystemResetStatus.mockResolvedValue({ pending_since: null, completed_at: null });
  systemReset.set({ pending_since: null, completed_at: null });
});

function renderStorage() {
  const view = render(SystemPage);
  void fireEvent.click(screen.getByRole("button", { name: "Storage and reset" }));
  return view;
}

describe("SystemPage", () => {
  it("renders storage paths returned by the backend", async () => {
    renderStorage();

    expect(await screen.findByText("C:/data/host-config.json")).toBeTruthy();
    expect(screen.getByText("C:/data/chat.json")).toBeTruthy();
    expect(getConfigStorageInfo).toHaveBeenCalledTimes(1);
  });

  it("renders the backend error instead of leaving storage in a loading state", async () => {
    getConfigStorageInfo.mockRejectedValueOnce(new Error("storage unavailable"));
    renderStorage();

    expect(await screen.findByText("Error: storage unavailable")).toBeTruthy();
    expect(screen.queryByText("Loading storage paths...")).toBeNull();
  });

  it("says that a browser must pair again after a reset", async () => {
    vi.mocked(isRemoteTransport).mockReturnValue(true);
    renderStorage();
    await userEvent.click(await screen.findByRole("button", { name: "Review system reset" }));

    expect(screen.getByText(/Every passkey is removed too/).textContent).toContain("host-server owner pair");
    vi.mocked(isRemoteTransport).mockReturnValue(false);
  });

  it("requires the exact profile phrase before requesting a reset", async () => {
    const user = userEvent.setup();
    localStorage.setItem("host-theme-preference", "dark");
    localStorage.setItem("host-custom-theme-profiles", '{"version":1,"profiles":[]}');
    localStorage.setItem("host-sidebar-layout", '{"version":1,"collapsed":false,"order":[],"hidden":[]}');
    localStorage.setItem("kernel.active-chat-thread", "thread-1");
    renderStorage();

    await user.click(await screen.findByRole("button", { name: "Review system reset" }));
    const resetButton = screen.getByRole("button", { name: "Reset and restart Kestral" }) as HTMLButtonElement;
    expect(resetButton.disabled).toBe(true);

    await user.type(screen.getByLabelText(/Type RESET default/), "RESET default");
    expect(resetButton.disabled).toBe(false);
    await user.click(resetButton);

    expect(requestSystemReset).toHaveBeenCalledWith("RESET default");
    expect(await screen.findByText("Reset scheduled. Kestral is restarting to finish it.")).toBeTruthy();
    // Nothing is removed from the browser until the reset has actually run.
    expect(localStorage.getItem("host-theme-preference")).toBe("dark");
    expect(localStorage.getItem("kernel.active-chat-thread")).toBe("thread-1");

    getSystemResetStatus.mockResolvedValue({
      pending_since: null,
      completed_at: "2026-07-26T10:00:00Z",
    });
    await refreshSystemReset();

    expect(localStorage.getItem("host-theme-preference")).toBeNull();
    expect(localStorage.getItem("host-custom-theme-profiles")).toBeNull();
    expect(localStorage.getItem("host-sidebar-layout")).toBeNull();
    expect(localStorage.getItem("kernel.active-chat-thread")).toBeNull();
  });

  it("cancels a pending reset when the owner keeps their data, also after a reload", async () => {
    const user = userEvent.setup();
    systemReset.set({ pending_since: "2026-07-26T09:00:00Z", completed_at: null });
    renderStorage();

    await user.click(await screen.findByRole("button", { name: "Keep my data" }));

    expect(cancelSystemReset).toHaveBeenCalledTimes(1);
    expect(await screen.findByRole("button", { name: "Review system reset" })).toBeTruthy();
  });
});
