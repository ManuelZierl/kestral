import { fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { beforeEach, describe, expect, it, vi } from "vitest";

import type { DataScope, LlmOAuthEvent } from "$lib/api";
import type { PendingRoutineApproval } from "$lib/routinesApi";
import {
  oauthSessionResults,
  pendingChromeRequests,
  startedOAuthSessions,
} from "$lib/stores/chromeState";
import { currentTab } from "$lib/stores/hostState";
import { activityTarget, permissionTarget } from "$lib/stores/navigation";
import { get } from "svelte/store";
import TrustedChrome from "$lib/chrome/TrustedChrome.svelte";

const mocks = vi.hoisted(() => ({
  handlers: new Map<string, (payload: unknown) => void>(),
  openUrl: vi.fn(),
  resolvePrompt: vi.fn(),
  cancelOAuth: vi.fn(),
  resolveApproval: vi.fn(),
  resolveInstallApproval: vi.fn(),
  listTimedOut: vi.fn(),
  getApprovalInput: vi.fn(),
  getAppDataEntry: vi.fn(),
  listInstalledApps: vi.fn(),
  remote: { value: false },
  dismissTimedOut: vi.fn(),
  listRoutineApprovals: vi.fn(),
  resolveRoutineApproval: vi.fn(),
}));

vi.mock("$lib/hostTransport", () => ({
  listenHostEvent: vi.fn(async (event: string, handler: (payload: unknown) => void) => {
    mocks.handlers.set(event, handler);
    return () => mocks.handlers.delete(event);
  }),
  openExternalUrl: mocks.openUrl,
  isRemoteTransport: () => mocks.remote.value,
}));

vi.mock("$lib/api", async (importOriginal) => {
  const actual = await importOriginal<typeof import("$lib/api")>();
  return {
    ...actual,
    resolveApproval: mocks.resolveApproval,
    getApprovalInput: mocks.getApprovalInput,
    getAppDataEntry: mocks.getAppDataEntry,
    listInstalledApps: mocks.listInstalledApps,
    listArtifacts: async () => [],
    listTrustedFileResources: async () => [],
    listIdentities: async () => [],
    listTimedOutRequests: mocks.listTimedOut,
    dismissTimedOutRequest: mocks.dismissTimedOut,
    resolveInstallApproval: mocks.resolveInstallApproval,
    resolveLlmOAuthPrompt: mocks.resolvePrompt,
    cancelLlmOAuth: mocks.cancelOAuth,
  };
});
vi.mock("$lib/routinesApi", async (importOriginal) => ({
  ...(await importOriginal<typeof import("$lib/routinesApi")>()),
  listRoutineApprovals: mocks.listRoutineApprovals,
  resolveRoutineApproval: mocks.resolveRoutineApproval,
}));

function emit(event: LlmOAuthEvent) {
  mocks.handlers.get("trusted-chrome:oauth")?.(event);
}

beforeEach(() => {
  vi.clearAllMocks();
  mocks.handlers.clear();
  mocks.openUrl.mockResolvedValue(undefined);
  mocks.resolvePrompt.mockResolvedValue(undefined);
  mocks.cancelOAuth.mockResolvedValue(undefined);
  mocks.resolveApproval.mockResolvedValue(undefined);
  mocks.resolveInstallApproval.mockResolvedValue(undefined);
  mocks.listTimedOut.mockResolvedValue([]);
  mocks.listInstalledApps.mockRejectedValue(new Error("kernel busy"));
  mocks.listRoutineApprovals.mockResolvedValue([]);
  mocks.resolveRoutineApproval.mockResolvedValue(undefined);
  mocks.remote.value = false;
  mocks.dismissTimedOut.mockResolvedValue(undefined);
  startedOAuthSessions.set([]);
  oauthSessionResults.set([]);
  currentTab.set("chat");
  activityTarget.set(null);
  permissionTarget.set(null);
});

describe("TrustedChrome notices", () => {
  it("keeps a timed-out request visible with a way to Permissions", async () => {
    mocks.listTimedOut.mockResolvedValue([
      {
        kind: "install-approval",
        request_id: 4,
        prompt: { app_id: "chat", app_display_name: "Chat", event: null, grants: [] },
      },
    ]);
    render(TrustedChrome, { onReady: vi.fn() });

    expect(await screen.findByText(/Nobody answered the permission request/)).toBeTruthy();
    await fireEvent.click(screen.getByRole("button", { name: "Open Permissions" }));

    expect(get(permissionTarget)).toMatchObject({ kind: "app", appId: "chat" });
    expect(mocks.dismissTimedOut).toHaveBeenCalledWith(4);
    expect(screen.queryByText(/Nobody answered the permission request/)).toBeNull();
  });

  it("opens the matching activity and exact permission from a grant-use notice", async () => {
    render(TrustedChrome, { onReady: vi.fn() });
    await waitFor(() => expect(mocks.handlers.has("trusted-chrome:notice")).toBe(true));
    mocks.handlers.get("trusted-chrome:notice")?.({
      sequence: 8,
      recorded_at: "2026-07-25T12:00:00Z",
      acknowledged_at: null,
      notice: {
        kind: "grant-use",
        app_id: "chat",
        capability: { provider: "notes", capability: "create" },
        grant_id: "grant-exact",
        run_id: "run-8",
      },
    });

    await fireEvent.click(await screen.findByRole("button", { name: "View activity: chat used: Create · notes" }));
    expect(get(currentTab)).toBe("system");
    expect(get(activityTarget)).toMatchObject({ runId: "run-8", grantId: "grant-exact" });

    await fireEvent.click(screen.getByRole("button", { name: "Open the permission used by chat" }));
    expect(get(currentTab)).toBe("settings");
    expect(get(permissionTarget)).toMatchObject({ grantId: "grant-exact" });
  });

  it("reports native download completion and its destination", async () => {
    render(TrustedChrome, { onReady: vi.fn() });
    await waitFor(() => expect(mocks.handlers.has("host-download:event")).toBe(true));

    mocks.handlers.get("host-download:event")?.({
      kind: "requested",
      file_name: "chat-plan.md",
      directory: "/home/user/Downloads",
    });
    expect(await screen.findByText("Saving chat-plan.md to /home/user/Downloads")).toBeTruthy();

    mocks.handlers.get("host-download:event")?.({
      kind: "finished",
      file_name: "chat-plan.md",
      directory: "/home/user/Downloads",
      success: true,
    });

    expect(await screen.findByText("Saved chat-plan.md to /home/user/Downloads")).toBeTruthy();
    expect(screen.queryByText("Saving chat-plan.md to /home/user/Downloads")).toBeNull();
  });

  it("reports a native download failure instead of claiming success", async () => {
    render(TrustedChrome, { onReady: vi.fn() });
    await waitFor(() => expect(mocks.handlers.has("host-download:event")).toBe(true));

    mocks.handlers.get("host-download:event")?.({
      kind: "failed",
      file_name: "chat-plan.md",
      error: "permission denied",
    });

    expect(await screen.findByText("Could not save chat-plan.md: permission denied")).toBeTruthy();
  });
});

describe("TrustedChrome install checklist", () => {
  const grant = (capability: string, dataScope: DataScope = { kind: "none" }) => ({
    app_id: "reader",
    app_display_name: "Reader",
    scope: { kind: "exact-capability" as const, provider: "files", capability },
    data_scope: dataScope,
    condition: "silent" as const,
    duration: { kind: "non-expiring" as const },
    reason: `Use ${capability}`,
  });

  function emitInstall() {
    mocks.handlers.get("trusted-chrome:request")?.({
      kind: "install-approval",
      request_id: 7,
      prompt: {
        app_id: "reader",
        app_display_name: "Reader",
        event: null,
        grants: [grant("read"), grant("write")],
      },
    });
  }

  it("grants every checked permission of one app in a single decision", async () => {
    render(TrustedChrome, { onReady: vi.fn() });
    await waitFor(() => expect(mocks.handlers.has("trusted-chrome:request")).toBe(true));
    emitInstall();

    expect(await screen.findByRole("heading", { name: "Review requested permissions" })).toBeTruthy();
    expect(screen.getAllByText("For Reader")).toHaveLength(2);
    // Both grants start checked; uncheck the second, then grant.
    const checkboxes = await screen.findAllByRole("checkbox");
    expect(checkboxes).toHaveLength(2);
    await fireEvent.click(checkboxes[1]);
    await fireEvent.click(screen.getByRole("button", { name: "Grant selected" }));

    expect(mocks.resolveInstallApproval).toHaveBeenCalledWith(7, null, [true, false]);
  });

  it("names what another app may do with the app being installed", async () => {
    render(TrustedChrome, { onReady: vi.fn() });
    await waitFor(() => expect(mocks.handlers.has("trusted-chrome:request")).toBe(true));
    mocks.handlers.get("trusted-chrome:request")?.({
      kind: "install-approval",
      request_id: 9,
      prompt: {
        app_id: "reader",
        app_display_name: "Reader",
        event: null,
        grants: [grant("read"), {
          ...grant("summarize"),
          app_id: "chat",
          app_display_name: "Chat",
          scope: { kind: "exact-capability" as const, provider: "reader", capability: "summarize" },
        }],
      },
    });

    expect(await screen.findByText("For Reader")).toBeTruthy();
    expect(screen.getByText("Let Chat use Reader")).toBeTruthy();
    await fireEvent.click(screen.getAllByRole("checkbox")[1]);
    await fireEvent.click(screen.getByRole("button", { name: "Grant selected" }));
    expect(mocks.resolveInstallApproval).toHaveBeenCalledWith(9, null, [true, false]);
  });

  it("denies the whole app request with one action", async () => {
    render(TrustedChrome, { onReady: vi.fn() });
    await waitFor(() => expect(mocks.handlers.has("trusted-chrome:request")).toBe(true));
    emitInstall();

    await fireEvent.click(await screen.findByRole("button", { name: "Don't allow" }));
    expect(mocks.resolveInstallApproval).toHaveBeenCalledWith(7, null, [false, false]);
  });

  it("does not offer to grant an empty selection, and says why", async () => {
    render(TrustedChrome, { onReady: vi.fn() });
    await waitFor(() => expect(mocks.handlers.has("trusted-chrome:request")).toBe(true));
    emitInstall();

    for (const checkbox of await screen.findAllByRole("checkbox")) await fireEvent.click(checkbox);

    expect((screen.getByRole("button", { name: "Grant selected" }) as HTMLButtonElement).disabled).toBe(true);
    expect(screen.getByText(/Tick a permission to grant it/)).toBeTruthy();
  });

  it("sets a request aside on Escape without answering it, and returns focus", async () => {
    const composer = document.body.appendChild(document.createElement("textarea"));
    composer.focus();
    render(TrustedChrome, { onReady: vi.fn() });
    await waitFor(() => expect(mocks.handlers.has("trusted-chrome:request")).toBe(true));
    emitInstall();

    await fireEvent.keyDown(await screen.findByRole("alertdialog"), { key: "Escape" });

    expect(mocks.resolveInstallApproval).not.toHaveBeenCalled();
    expect(await screen.findByRole("button", { name: "Review pending approvals" })).toBeTruthy();
    await waitFor(() => expect(document.activeElement).toBe(composer));
    composer.remove();
  });

  it("requires an explicit selection for all current and future resources", async () => {
    render(TrustedChrome, { onReady: vi.fn() });
    await waitFor(() => expect(mocks.handlers.has("trusted-chrome:request")).toBe(true));
    mocks.handlers.get("trusted-chrome:request")?.({
      kind: "install-approval",
      request_id: 8,
      prompt: {
        app_id: "reader",
        app_display_name: "Reader",
        event: null,
        grants: [grant("read", { kind: "all-resources" as const })],
      },
    });

    expect(await screen.findByText("Data scope: All current and future resources")).toBeTruthy();
    expect(screen.getByText("Broad data access, including resources added later.")).toBeTruthy();
    expect((await screen.findByRole("checkbox") as HTMLInputElement).checked).toBe(false);
  });

  it("removes an approval when the backend timeout denies it", async () => {
    render(TrustedChrome, { onReady: vi.fn() });
    await waitFor(() => expect(mocks.handlers.has("trusted-chrome:request-expired")).toBe(true));
    emitInstall();
    expect(await screen.findByRole("heading", { name: "Review requested permissions" })).toBeTruthy();
    expect(get(pendingChromeRequests)).toBe(1);

    mocks.handlers.get("trusted-chrome:request-expired")?.(7);

    await waitFor(() => expect(screen.queryByRole("heading", { name: "Review requested permissions" })).toBeNull());
    expect(get(pendingChromeRequests)).toBe(0);
  });
});

describe("TrustedChrome OAuth", () => {
  it("preserves the safe approval decision path", async () => {
    render(TrustedChrome, { onReady: vi.fn() });
    await waitFor(() => expect(mocks.handlers.has("trusted-chrome:request")).toBe(true));
    mocks.handlers.get("trusted-chrome:request")?.({
      kind: "capability-approval",
      request_id: 42,
      prompt: {
        app_id: "notes",
        app_display_name: "Notes",
        capability: { provider: "files", capability: "write" },
        capability_description: "Write a note to the selected external workspace",
        effect: "external-write",
        input_summary: '{\n  "path": "projects/plan.md",\n  "text": "Review this"\n}',
        input_summary_truncated: false,
        data_scope: { kind: "none" },
        grant_id: "grant-1",
        run_id: "run-1",
        goal: "Save a note",
      },
    });

    expect(
      await screen.findByText("Write a note to the selected external workspace"),
    ).toBeTruthy();
    expect(screen.getByText("Provider-declared effect: Writes to an external system")).toBeTruthy();
    expect(screen.getByRole("region", { name: "Exact action input" }).textContent).toContain(
      '"path": "projects/plan.md"',
    );
    await fireEvent.click(await screen.findByRole("button", { name: "Don't allow" }));
    expect(mocks.resolveApproval).toHaveBeenCalledWith(42, false);
  });

  it("labels a truncated capability input as a preview", async () => {
    render(TrustedChrome, { onReady: vi.fn() });
    await waitFor(() => expect(mocks.handlers.has("trusted-chrome:request")).toBe(true));
    mocks.handlers.get("trusted-chrome:request")?.({
      kind: "capability-approval",
      request_id: 43,
      prompt: {
        app_id: "notes",
        app_display_name: "Notes",
        capability: { provider: "files", capability: "write" },
        capability_description: "Write a large note",
        effect: "external-write",
        input_summary: '{\n  "text": "partial',
        input_summary_truncated: true,
        data_scope: { kind: "none" },
        grant_id: "grant-1",
        run_id: "run-2",
        goal: "save a large note",
      },
    });

    expect(await screen.findByText("Action input preview (first 4 KB)")).toBeTruthy();
    expect(screen.getByRole("region", { name: "Action input preview" })).toBeTruthy();
  });

  it("does not auto-open an auth URL and exposes explicit manual recovery", async () => {
    const onReady = vi.fn();
    render(TrustedChrome, { onReady });
    await waitFor(() => expect(onReady).toHaveBeenCalledOnce());

    emit({
      kind: "auth-url",
      session_id: "session-1",
      url: "https://login.example/oauth",
      instructions: null,
    });

    expect(await screen.findByText("https://login.example/oauth")).toBeTruthy();
    expect(mocks.openUrl).not.toHaveBeenCalled();
    await fireEvent.click(screen.getByRole("button", { name: "Open sign-in page" }));
    expect(mocks.openUrl).toHaveBeenCalledWith("https://login.example/oauth");

    emit({
      kind: "device-code",
      session_id: "session-1",
      user_code: "ABCD-EFGH",
      verification_uri: "https://device.example",
      interval_seconds: 5,
      expires_in_seconds: 600,
    });
    expect(await screen.findByText("ABCD-EFGH")).toBeTruthy();
    expect(screen.getByText("https://device.example")).toBeTruthy();
  });

  it("correlates prompt submit and safe cancel without echoing a secret", async () => {
    render(TrustedChrome, { onReady: vi.fn() });
    await waitFor(() => expect(mocks.handlers.has("trusted-chrome:oauth")).toBe(true));

    emit({
      kind: "prompt",
      session_id: "session-secret",
      prompt_id: "secret-prompt",
      prompt: { type: "secret", message: "Account secret", placeholder: null },
    });
    const secret = await screen.findByLabelText("Account secret");
    expect(secret.getAttribute("type")).toBe("password");
    await fireEvent.input(secret, { target: { value: "not-for-display" } });
    await fireEvent.click(screen.getByRole("button", { name: "Continue" }));

    expect(mocks.resolvePrompt).toHaveBeenCalledWith(
      "session-secret",
      "secret-prompt",
      "not-for-display",
      false,
    );
    expect(screen.queryByDisplayValue("not-for-display")).toBeNull();

    emit({
      kind: "prompt",
      session_id: "session-secret",
      prompt_id: "manual-prompt",
      prompt: { type: "manual_code", message: "Paste the code", placeholder: "Code" },
    });
    await screen.findByLabelText("Paste the code");
    await fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(mocks.resolvePrompt).toHaveBeenLastCalledWith(
      "session-secret",
      "manual-prompt",
      null,
      true,
    );

    emit({
      kind: "prompt",
      session_id: "session-secret",
      prompt_id: "select-prompt",
      prompt: {
        type: "select",
        message: "Choose an account",
        options: [{ id: "work", label: "Work", description: "Company account" }],
      },
    });
    await fireEvent.click(await screen.findByRole("radio", { name: /Work/ }));
    await fireEvent.click(screen.getByRole("button", { name: "Continue" }));
    expect(mocks.resolvePrompt).toHaveBeenLastCalledWith(
      "session-secret",
      "select-prompt",
      "work",
      false,
    );
  });

  it("keeps a failed prompt response visible and allows retry", async () => {
    mocks.resolvePrompt.mockRejectedValueOnce(new Error("temporarily busy"));
    render(TrustedChrome, { onReady: vi.fn() });
    await waitFor(() => expect(mocks.handlers.has("trusted-chrome:oauth")).toBe(true));
    emit({
      kind: "prompt",
      session_id: "retry-session",
      prompt_id: "retry-prompt",
      prompt: { type: "text", message: "Email", placeholder: null },
    });

    const input = await screen.findByLabelText("Email");
    await fireEvent.input(input, { target: { value: "person@example.com" } });
    await fireEvent.click(screen.getByRole("button", { name: "Continue" }));
    expect((await screen.findByRole("alert")).textContent).toContain("temporarily busy");
    expect(screen.getByLabelText("Email")).toBeTruthy();

    await fireEvent.click(screen.getByRole("button", { name: "Continue" }));
    expect(mocks.resolvePrompt).toHaveBeenCalledTimes(2);
  });

  it("Escape cancels an active OAuth session", async () => {
    render(TrustedChrome, { onReady: vi.fn() });
    await waitFor(() => expect(mocks.handlers.has("trusted-chrome:oauth")).toBe(true));
    emit({ kind: "progress", session_id: "escape-session", message: "Waiting" });

    await fireEvent.keyDown(await screen.findByRole("alertdialog"), { key: "Escape" });
    expect(mocks.cancelOAuth).toHaveBeenCalledWith("escape-session");
  });

  it("announces completion and keeps terminal failures closable", async () => {
    render(TrustedChrome, { onReady: vi.fn() });
    await waitFor(() => expect(mocks.handlers.has("trusted-chrome:oauth")).toBe(true));
    emit({ kind: "progress", session_id: "complete-session", message: "Working" });
    emit({ kind: "completed", session_id: "complete-session" });

    const completion = await screen.findByText(/model account is connected/);
    expect(completion.getAttribute("aria-live")).toBe("assertive");
    await fireEvent.click(screen.getByRole("button", { name: "Close" }));

    emit({ kind: "progress", session_id: "failed-session", message: "Working" });
    emit({ kind: "failed", session_id: "failed-session", message: "Provider rejected sign-in" });
    expect((await screen.findByRole("alert")).textContent).toContain("Provider rejected sign-in");
    expect(screen.getByRole("button", { name: "Close" })).toBeTruthy();
  });

  it("does not bring back a sign-in that already ended", async () => {
    render(TrustedChrome, { onReady: vi.fn() });
    await waitFor(() => expect(mocks.handlers.has("trusted-chrome:oauth")).toBe(true));

    emit({ kind: "failed", session_id: "old-session", message: "request cancelled" });

    expect(screen.queryByRole("alertdialog")).toBeNull();
    expect(get(pendingChromeRequests)).toBe(0);
  });

  it("closes quietly when a sign-in is cancelled", async () => {
    render(TrustedChrome, { onReady: vi.fn() });
    await waitFor(() => expect(mocks.handlers.has("trusted-chrome:oauth")).toBe(true));
    emit({ kind: "progress", session_id: "session", message: "Working" });
    await screen.findByRole("alertdialog");

    emit({ kind: "cancelled", session_id: "session" });

    await waitFor(() => expect(screen.queryByRole("alertdialog")).toBeNull());
    expect(screen.queryByText(/Sign-in failed/)).toBeNull();
  });

  it("preselects the device code on a remote host", async () => {
    mocks.remote.value = true;
    render(TrustedChrome, { onReady: vi.fn() });
    await waitFor(() => expect(mocks.handlers.has("trusted-chrome:oauth")).toBe(true));

    emit({
      kind: "prompt",
      session_id: "session",
      prompt_id: "method",
      prompt: {
        type: "select",
        message: "Choose how to sign in",
        options: [
          { id: "browser", label: "Browser login (default)", description: null },
          { id: "device_code", label: "Device code login (headless)", description: null },
        ],
      },
    });

    const device = await screen.findByRole("radio", { name: "Device code login (headless)" });
    await waitFor(() => expect((device as HTMLInputElement).checked).toBe(true));
    expect(screen.getByRole("radio", { name: "Browser login" })).toBeTruthy();
  });
});

describe("requests settled elsewhere", () => {
  const request = (request_id: number) => ({
    kind: "capability-approval",
    request_id,
    expires_at: new Date(Date.now() + 252_000).toISOString(),
    prompt: {
      app_id: "notes",
      app_display_name: "Notes",
      capability: { provider: "files", capability: "write" },
      capability_description: `Request ${request_id}`,
      effect: "external-write",
      input_summary: "{}",
      input_summary_truncated: false,
      data_scope: { kind: "none" },
      grant_id: "grant-1",
      run_id: "run-1",
      goal: "Save a note",
    },
  });

  it("closes a request answered in another window and says how", async () => {
    render(TrustedChrome, { onReady: vi.fn() });
    await waitFor(() => expect(mocks.handlers.has("trusted-chrome:request-resolved")).toBe(true));
    mocks.handlers.get("trusted-chrome:request")?.(request(7));
    expect(await screen.findByText(/denied automatically in 4:1/)).toBeTruthy();

    mocks.handlers.get("trusted-chrome:request-resolved")?.({ request_id: 7, approved: true });

    await waitFor(() => expect(screen.queryByText("Request 7")).toBeNull());
    expect(screen.getByText("Already allowed in another window.")).toBeTruthy();
    expect(get(pendingChromeRequests)).toBe(0);
  });

  it("does not report a refusal that did not count", async () => {
    mocks.resolveApproval.mockResolvedValue("already-allowed");
    render(TrustedChrome, { onReady: vi.fn() });
    await waitFor(() => expect(mocks.handlers.has("trusted-chrome:request")).toBe(true));
    mocks.handlers.get("trusted-chrome:request")?.(request(8));

    await fireEvent.click(await screen.findByRole("button", { name: "Don't allow" }));

    expect(await screen.findByText("Already allowed in another window.")).toBeTruthy();
  });
});

describe("TrustedChrome model requests", () => {
  it("shows the message being sent and keeps the JSON under details", async () => {
    render(TrustedChrome, { onReady: vi.fn() });
    await waitFor(() => expect(mocks.handlers.has("trusted-chrome:request")).toBe(true));
    mocks.handlers.get("trusted-chrome:request")?.({
      kind: "capability-approval",
      request_id: 21,
      expires_at: "2099-01-01T00:00:00Z",
      prompt: {
        app_id: "chat",
        app_display_name: "Chat",
        capability: { provider: "engine", capability: "agent.run" },
        capability_description: "Run the agent.",
        effect: "external-write",
        input_summary: '{"system_prompt": "You are',
        input_summary_truncated: true,
        data_scope: { kind: "none" },
        grant_id: "grant-1",
        run_id: "run-1",
        goal: "Invoke engine/agent.run",
      },
      facts: {
        model_request: {
          message: "What is due today?",
          message_truncated: false,
          earlier_messages: 2,
          instruction_chars: 4200,
          other_fields: ["profile", "tools"],
        },
      },
    });

    expect(await screen.findByText("What is due today?")).toBeTruthy();
    expect(screen.getByText(/2 earlier messages/).textContent).toContain("4,200 characters");
    expect(screen.getByText("The input also contains: profile, tools.")).toBeTruthy();
    expect(screen.getByText("Exact input as JSON (first 4 KB)").closest("details")?.open).toBe(false);
    expect(screen.queryByText(/The app says:/)).toBeNull();
  });
});

describe("TrustedChrome action input", () => {
  const importRequest = {
    kind: "capability-approval",
    request_id: 31,
    expires_at: "2099-01-01T00:00:00Z",
    prompt: {
      app_id: "chat",
      app_display_name: "Chat",
      capability: { provider: "documents", capability: "document.import" },
      capability_description: "Import a document",
      effect: "local-write",
      input_summary: '{"data_base64": "AAAA',
      input_summary_truncated: true,
      data_scope: { kind: "none" },
      grant_id: "grant-1",
      run_id: "run-1",
      goal: "Invoke documents/document.import",
    },
    facts: {
      binary: [{ field: "data_base64", media_type: "application/pdf", bytes: 9000 }],
      outline: { text: '{"data_base64": "(9000 bytes of binary data)", "name": "salaries.pdf"}', truncated: false },
    },
  };

  async function open(request: unknown) {
    render(TrustedChrome, { onReady: vi.fn() });
    await waitFor(() => expect(mocks.handlers.has("trusted-chrome:request")).toBe(true));
    mocks.handlers.get("trusted-chrome:request")?.(request);
    return screen.findByRole("alertdialog");
  }

  it("keeps the other fields in sight and shows the complete input on request", async () => {
    mocks.getApprovalInput.mockResolvedValue('{"data_base64": "AAAA", "name": "salaries.pdf", "last": 1}');
    await open(importRequest);

    expect(screen.getByRole("region", { name: "Input without the binary data" }).textContent).toContain("salaries.pdf");
    await fireEvent.click(screen.getByText("Show complete input"));

    expect(mocks.getApprovalInput).toHaveBeenCalledWith(31);
    expect(await screen.findByText(/"last": 1/)).toBeTruthy();
    expect(screen.queryByText(/first 4 KB/)).toBeNull();
    expect(mocks.resolveApproval).not.toHaveBeenCalled();
  });

  it("says that a file may be replaced when its target could not be looked up", async () => {
    const dialog = await open({
      ...importRequest,
      facts: {
        file_write: {
          resource_name: null, relative_path: "plan.md", replaces_existing: null,
          bytes: 4, text: "plan", text_truncated: false,
        },
      },
    });

    expect(dialog.textContent).toContain("It may be replaced");
    expect(dialog.textContent).toContain("not known to Kestral just now");
  });

  it("does not call an app uninstalled, or count artifacts, before the lists were read", async () => {
    mocks.listInstalledApps.mockRejectedValueOnce(new Error("kernel busy")).mockResolvedValue([
      { id: "chat", display_name: "Chat", bundled: true, signature: "bundled", publisher: null },
    ]);
    const dialog = await open({
      kind: "grant-issuance",
      request_id: 32,
      expires_at: "2099-01-01T00:00:00Z",
      prompt: {
        app_id: "chat",
        app_display_name: "Chat",
        scope: { kind: "exact-capability", provider: "com.ma-zierl.kestral-artifacts", capability: "artifacts.read" },
        data_scope: { kind: "all-resources" },
        condition: "requires-approval",
        duration: { kind: "non-expiring" },
        reason: "read",
      },
    });

    await waitFor(() => expect(mocks.listInstalledApps).toHaveBeenCalled());
    expect(dialog.textContent).not.toContain("Not installed yet");
    expect(dialog.textContent).toContain("All current and future artifacts");
    expect(dialog.textContent).not.toContain("0 now");
    // The read that failed is tried again while the question is open.
    await waitFor(() => expect(dialog.textContent).toContain("Chat: Part of Kestral"), { timeout: 3000 });
  });

  it("does not offer to uncheck permissions when an app only asks for events", async () => {
    const dialog = await open({
      kind: "install-approval",
      request_id: 33,
      expires_at: "2099-01-01T00:00:00Z",
      prompt: {
        app_id: "reader",
        app_display_name: "Reader",
        event: { app_id: "reader", app_display_name: "Reader", topics: ["run-ended"] },
        grants: [],
      },
    });

    expect(dialog.textContent).not.toContain("Uncheck");
    await fireEvent.click(screen.getByRole("button", { name: "Allow subscription" }));
    expect(mocks.resolveInstallApproval).toHaveBeenCalledWith(33, true, []);
  });
});

describe("TrustedChrome stored app data", () => {
  const id = "app-data:com.example.review:tasks:record:5f0c3a52";
  const data_scope = { kind: "resources", resource_ids: [id] };
  const scope = { kind: "exact-capability", provider: "com.example.review", capability: "propose_task_title" };
  const grant = {
    app_id: "chat", app_display_name: "Chat", scope, data_scope,
    condition: "requires-approval", duration: { kind: "non-expiring" }, reason: "Rename it",
  };

  beforeEach(() => mocks.getAppDataEntry.mockImplementation(async (asked: string) => ({
    state: "found",
    fields: [{ name: "title", value: asked === id ? "Buy milk" : "Another entry", truncated: false }],
    omitted: 0,
    content_bytes: null,
  })));

  it.each([
    ["a use", {
      kind: "capability-approval",
      facts: {},
      prompt: {
        app_id: "chat", app_display_name: "Chat",
        capability: { provider: scope.provider, capability: scope.capability },
        capability_description: "Propose a title", effect: "local-write",
        input_summary: "{}", input_summary_truncated: false, data_scope,
        grant_id: "grant-1", run_id: "run-1", goal: "Rename",
      },
    }],
    ["a permission", { kind: "grant-issuance", prompt: grant }],
    ["a checklist", {
      kind: "install-approval",
      prompt: { app_id: "chat", app_display_name: "Chat", event: null, grants: [grant] },
    }],
  ])("quotes the one entry that %s is about, with its id under details", async (_, request) => {
    render(TrustedChrome, { onReady: vi.fn() });
    await waitFor(() => expect(mocks.handlers.has("trusted-chrome:request")).toBe(true));
    mocks.handlers.get("trusted-chrome:request")?.({
      request_id: 51, expires_at: "2099-01-01T00:00:00Z", ...request,
    });

    expect(await screen.findByText("Buy milk")).toBeTruthy();
    expect(screen.getByText(id).closest("details")?.open).toBe(false);
  });

  it("quotes the entry that a routine step is about", async () => {
    mocks.listRoutineApprovals.mockResolvedValue([{
      run_id: "run-1", routine_name: "Morning", capability: { provider: scope.provider, capability: scope.capability },
      input: {}, data_scope, expires_at: "2099-01-01T00:00:00Z", holder: "routines", effect: "local-write",
      description: "Propose a title", origin: "routine",
    }]);
    render(TrustedChrome, { onReady: vi.fn() });
    await fireEvent.click(await screen.findByRole("button", { name: "Review pending approvals" }));
    expect(await screen.findByText("Buy milk")).toBeTruthy();
  });
});

describe("TrustedChrome routine approvals", () => {
  it("waits in a banner until the owner asks to review it", async () => {
    mocks.listRoutineApprovals.mockResolvedValue([{
      run_id: "run-1",
      routine_name: "Morning",
      capability: { provider: "p", capability: "c" },
      input: {},
      data_scope: { kind: "none" },
      expires_at: new Date(Date.now() + 252_000).toISOString(),
      holder: "routines",
      effect: "read-only",
      description: "Reads things",
    }]);
    render(TrustedChrome, { onReady: vi.fn() });
    const review = await screen.findByRole("button", { name: "Review pending approvals" });
    expect(screen.getByText(/The next request expires in 4:1/)).toBeTruthy();
    expect(screen.queryByRole("alertdialog")).toBeNull();
    await fireEvent.click(review);
    expect(await screen.findByRole("button", { name: "Allow once" })).toBeTruthy();
  });
});

describe("TrustedChrome routine approval inbox", () => {
  const pending: PendingRoutineApproval = {
    run_id: "run-step",
    holder: "routines",
    routine_name: "Daily review",
    capability: { provider: "notes", capability: "create" },
    input: { title: "Exact title" },
    data_scope: { kind: "none" },
    expires_at: "2026-07-25T12:00:00Z",
    effect: "local-write",
    description: "Create a note",
    origin: "routine",
  };

  async function openInbox(item: PendingRoutineApproval = pending) {
    mocks.listRoutineApprovals.mockResolvedValue([item]);
    render(TrustedChrome, { onReady: vi.fn() });
    await fireEvent.click(await screen.findByRole("button", { name: "Review pending approvals" }));
    return screen.findByRole("alertdialog", { name: "Allow this routine action?" });
  }

  it("shows the exact request and approves it once", async () => {
    const dialog = await openInbox();
    expect(dialog.textContent).toContain("Daily review");
    expect(dialog.textContent).toContain("Exact title");

    await fireEvent.click(screen.getByRole("button", { name: "Allow once" }));

    expect(mocks.resolveRoutineApproval).toHaveBeenCalledExactlyOnceWith("run-step", true);
    await waitFor(() => expect(screen.queryByRole("alertdialog")).toBeNull());
  });

  it("states a file write in words, like any other approval", async () => {
    const dialog = await openInbox({
      ...pending,
      facts: {
        file_write: {
          resource_name: "Journal", relative_path: "today.md", replaces_existing: true,
          bytes: 8, text: "new text", text_truncated: false,
        },
      },
    });
    expect(dialog.textContent).toContain("Replaces an existing file");
    expect(dialog.textContent).toContain("new text");
    expect(screen.getByText("Exact input as JSON").closest("details")?.open).toBe(false);
  });

  it("denies the request", async () => {
    await openInbox();

    await fireEvent.click(screen.getByRole("button", { name: "Deny" }));

    expect(mocks.resolveRoutineApproval).toHaveBeenCalledExactlyOnceWith("run-step", false);
    await waitFor(() => expect(screen.queryByRole("alertdialog")).toBeNull());
  });

  it("keeps a request pending when the owner reviews it later", async () => {
    await openInbox();

    await fireEvent.click(screen.getByRole("button", { name: "Review later" }));

    await waitFor(() => expect(screen.queryByRole("alertdialog")).toBeNull());
    expect(mocks.resolveRoutineApproval).not.toHaveBeenCalled();
    // Chat would otherwise say that its own reply waits for an approval.
    expect(get(pendingChromeRequests)).toBe(0);

    await fireEvent.click(screen.getByRole("button", { name: /Review/ }));
    expect(await screen.findByRole("alertdialog", { name: "Allow this routine action?" })).toBeTruthy();
  });

  it("keeps the request open when the decision did not land", async () => {
    mocks.resolveRoutineApproval.mockRejectedValue("Approval no longer pending");
    await openInbox();

    await fireEvent.click(screen.getByRole("button", { name: "Allow once" }));

    expect((await screen.findByRole("alert")).textContent).toContain("Approval no longer pending");
    expect(screen.getByRole("alertdialog")).toBeTruthy();
  });

  it.each([
    ["step", "This is one step of a running routine"],
    ["interrupted-step", "The interrupted routine Run will not continue"],
  ] as const)("explains what approving a %s continues", async (origin, text) => {
    const dialog = await openInbox({ ...pending, origin });
    expect(dialog.textContent).toContain(text);
  });
});
