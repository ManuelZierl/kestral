import { fireEvent, render, screen } from "@testing-library/svelte";
import { beforeEach, describe, expect, it, vi } from "vitest";
import NotificationPanel from "./NotificationPanel.svelte";
import { describeNotice } from "./notices";
import { deviceName } from "./push";

const { listNoticeChannels, getPushStatus, sendTestNotice, isRemoteTransport } = vi.hoisted(() => ({
  listNoticeChannels: vi.fn(),
  getPushStatus: vi.fn(),
  sendTestNotice: vi.fn(),
  isRemoteTransport: vi.fn(),
}));
vi.mock("$lib/routinesApi", async (importOriginal) => ({
  ...(await importOriginal<typeof import("$lib/routinesApi")>()),
  listNoticeChannels,
  getPushStatus,
  sendTestNotice,
}));
vi.mock("$lib/hostTransport", async (importOriginal) => ({
  ...(await importOriginal<typeof import("$lib/hostTransport")>()),
  isRemoteTransport,
}));

const channel = { app_id: "com.example.push", name: "Example Push", allowed: true, push: true };

beforeEach(() => {
  vi.clearAllMocks();
  isRemoteTransport.mockReturnValue(true);
  listNoticeChannels.mockResolvedValue([channel]);
  getPushStatus.mockResolvedValue({ public_key: "key", devices: [{ id: "1", name: "Safari on iPhone", added_at: "2026-01-01T00:00:00Z" }] });
});

describe("NotificationPanel", () => {
  it("does not offer push where a browser could not receive it", async () => {
    vi.stubGlobal("isSecureContext", false);
    render(NotificationPanel);
    expect(await screen.findByText(/secure address \(https/)).toBeTruthy();
    expect(screen.getByRole("button", { name: "Remove Safari on iPhone" })).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Notify this browser" })).toBeNull();
    vi.unstubAllGlobals();
  });

  it("explains that the desktop window cannot be reached while closed", async () => {
    isRemoteTransport.mockReturnValue(false);
    render(NotificationPanel);
    expect(await screen.findByText(/Open Kestral in a browser/)).toBeTruthy();
  });

  it("does not use an app without permission", async () => {
    listNoticeChannels.mockResolvedValue([{ ...channel, allowed: false }]);
    render(NotificationPanel);
    expect(await screen.findByRole("button", { name: "Open Permissions" })).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Send a test" })).toBeNull();
    expect(getPushStatus).not.toHaveBeenCalled();
  });

  it("shows why a test was not sent", async () => {
    sendTestNotice.mockRejectedValue(new Error("No browser is registered"));
    render(NotificationPanel);
    await fireEvent.click(await screen.findByRole("button", { name: "Send a test" }));
    expect((await screen.findByRole("alert")).textContent).toBe("No browser is registered");
  });
});

describe("notification texts", () => {
  it("claims no more than the service said", () => {
    const notice = { id: "1", event: "failed" as const, run_id: null, app: "a", at: "", expires_at: "" };
    expect(describeNotice({ ...notice, state: { kind: "accepted", at: "", detail: "Accepted for Phone" } }, "Push")).toBe("Failed or paused: Accepted for Phone (Push)");
    expect(describeNotice({ ...notice, state: { kind: "not-sent", reason: "Given up" } }, "Push")).toBe("Failed or paused: not sent. Given up");
    expect(describeNotice({ ...notice, state: { kind: "waiting", next_at: "", attempts: 0, problem: null } }, "Push")).toBe("Failed or paused: being sent by Push");
  });

  it("names a browser so that its owner recognizes it", () => {
    expect(deviceName("Mozilla/5.0 (Linux; Android 10; K) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Mobile Safari/537.36")).toBe("Chrome on Android");
    expect(deviceName("Mozilla/5.0 (iPhone; CPU iPhone OS 18_5 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.5 Mobile/15E148 Safari/604.1")).toBe("Safari on iPhone");
    expect(deviceName("Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:140.0) Gecko/20100101 Firefox/140.0")).toBe("Firefox on Windows");
    expect(deviceName("something")).toBe("Browser");
  });
});
