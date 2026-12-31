import { fireEvent, render, screen } from "@testing-library/svelte";
import { beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
  listMcpServers: vi.fn(),
  connectMcpServer: vi.fn(),
  cancelMcpConnect: vi.fn(),
  disconnectMcpServer: vi.fn(),
  refreshHost: vi.fn(async () => undefined),
  startMcpSignIn: vi.fn(),
  cancelMcpSignIn: vi.fn(async () => undefined),
  signOutMcpServer: vi.fn(),
  openExternalUrl: vi.fn(),
  upsertMcpServer: vi.fn(async (server) => server),
}));

vi.mock("$lib/api", () => ({
  clearMcpHttpAuthSecret: vi.fn(async () => undefined),
  connectMcpServer: mocks.connectMcpServer,
  cancelMcpConnect: mocks.cancelMcpConnect,
  deleteMcpServer: vi.fn(async () => undefined),
  disconnectMcpServer: mocks.disconnectMcpServer,
  hasMcpHttpAuthSecret: vi.fn(async () => false),
  listMcpServers: mocks.listMcpServers,
  putMcpHttpAuthSecret: vi.fn(async () => undefined),
  upsertMcpServer: mocks.upsertMcpServer,
  startMcpSignIn: mocks.startMcpSignIn,
  cancelMcpSignIn: mocks.cancelMcpSignIn,
  signOutMcpServer: mocks.signOutMcpServer,
  getMcpSignInReturnAddress: vi.fn(async () => "http://127.0.0.1:41739/callback"),
}));

vi.mock("$lib/hostTransport", () => ({ openExternalUrl: mocks.openExternalUrl }));
vi.mock("$lib/stores/hostState", () => ({ refreshHost: mocks.refreshHost }));

import { CommandError } from "$lib/commandError";
import McpServerSettings from "$lib/settings/McpServerSettings.svelte";

const server = {
  id: "x",
  display_name: "X tools",
  transport: {
    kind: "streamable-http" as const,
    url: "https://api.x.com/mcp",
    authentication: { kind: "none" as const },
  },
  connected: false,
};

const local = {
  id: "local",
  display_name: "Local tools",
  transport: { kind: "stdio" as const, command: "node", args: [] },
  connected: false,
};

describe("McpServerSettings", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    mocks.listMcpServers.mockResolvedValue([server]);
  });

  it("keeps a failed connection visible through the final status refresh and retries the connection", async () => {
    mocks.connectMcpServer
      .mockRejectedValueOnce(
        new CommandError("mcp_authentication_failed", "The endpoint refused the credential", false),
      )
      .mockResolvedValueOnce(undefined);
    render(McpServerSettings);

    await fireEvent.click(await screen.findByRole("button", { name: "Connect" }));

    expect((await screen.findByRole("alert")).textContent).toBe(
      "Authentication failed (401 Unauthorized). Update the stored credential, then retry.",
    );
    expect(mocks.listMcpServers).toHaveBeenCalledTimes(2);
    const retry = screen.getByRole("button", { name: "Retry connection" });
    await fireEvent.click(retry);
    await vi.waitFor(() => expect(mocks.connectMcpServer).toHaveBeenCalledTimes(2));
    expect(screen.queryByText(/Authentication failed/)).toBeNull();
  });

  it("offers an unisolated connection only for the sandbox error code", async () => {
    mocks.connectMcpServer
      .mockRejectedValueOnce(new CommandError("command_failed", "MCP stdio sandbox unavailable: HTTP 401", false))
      .mockRejectedValueOnce(new CommandError("mcp_sandbox_unavailable", "reworded", false))
      .mockResolvedValueOnce(undefined);
    mocks.listMcpServers.mockResolvedValue([local]);
    render(McpServerSettings);

    await fireEvent.click(await screen.findByRole("button", { name: "Connect" }));
    expect((await screen.findByRole("alert")).textContent).toBe("MCP stdio sandbox unavailable: HTTP 401");
    expect(screen.queryByRole("button", { name: "Connect without isolation" })).toBeNull();

    await fireEvent.click(screen.getByRole("button", { name: "Retry connection" }));
    await fireEvent.click(await screen.findByRole("button", { name: "Connect without isolation" }));
    await vi.waitFor(() => expect(mocks.connectMcpServer).toHaveBeenLastCalledWith("local", true));
  });
});

describe("McpServerSettings failures", () => {
  beforeEach(() => {
    vi.clearAllMocks();
  });

  it("keeps saying that a disconnect failed after the list is refreshed", async () => {
    mocks.listMcpServers.mockResolvedValue([{ ...server, connected: true }]);
    mocks.disconnectMcpServer.mockRejectedValueOnce(new Error("still running a call"));
    render(McpServerSettings);

    await fireEvent.click(await screen.findByRole("button", { name: "Disconnect" }));

    await vi.waitFor(() => expect(mocks.listMcpServers).toHaveBeenCalledTimes(2));
    expect((await screen.findByRole("alert")).textContent).toContain("still running a call");
  });

  it("drops a load failure once a retry works", async () => {
    mocks.listMcpServers.mockRejectedValueOnce(new Error("host is gone")).mockResolvedValue([server]);
    render(McpServerSettings);

    await fireEvent.click(await screen.findByRole("button", { name: "Retry" }));

    expect(await screen.findByRole("button", { name: "Connect" })).toBeTruthy();
    expect(screen.queryByText(/host is gone/)).toBeNull();
  });

  it("reports the connection again when cancelling it did not work", async () => {
    let fail: (error: Error) => void = () => undefined;
    mocks.listMcpServers.mockResolvedValue([local]);
    mocks.connectMcpServer.mockReturnValue(new Promise((_, reject) => { fail = reject; }));
    mocks.cancelMcpConnect.mockRejectedValueOnce(new Error("no answer"));
    render(McpServerSettings);

    await fireEvent.click(await screen.findByRole("button", { name: "Connect" }));
    await fireEvent.click(await screen.findByRole("button", { name: "Cancel" }));
    await screen.findByText(/no answer/);
    fail(new Error("the server crashed"));

    expect(await screen.findByText(/the server crashed/)).toBeTruthy();
  });
});

describe("McpServerSettings isolation choice", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    mocks.listMcpServers.mockResolvedValue([local]);
  });

  it("does not offer to drop isolation for a command that was not found", async () => {
    mocks.connectMcpServer.mockRejectedValue(new Error("The command 'node' was not found on this computer."));
    render(McpServerSettings);

    await fireEvent.click(await screen.findByRole("button", { name: "Connect" }));

    expect((await screen.findByRole("alert")).textContent).toContain("was not found");
    expect(screen.queryByRole("button", { name: "Connect without isolation" })).toBeNull();
  });

  it("offers it separately after an isolated failure and keeps retry isolated", async () => {
    mocks.connectMcpServer.mockRejectedValue(
      new CommandError("mcp_isolated_start_failed", "It stopped.\nIts last output:\nboom", false),
    );
    render(McpServerSettings);
    await fireEvent.click(await screen.findByRole("button", { name: "Connect" }));
    expect((await screen.findByRole("alert")).textContent).toContain("boom");

    await fireEvent.click(await screen.findByRole("button", { name: "Retry connection" }));
    await vi.waitFor(() => expect(mocks.connectMcpServer).toHaveBeenLastCalledWith("local", false));
    await fireEvent.click(await screen.findByRole("button", { name: "Connect without isolation" }));
    await vi.waitFor(() => expect(mocks.connectMcpServer).toHaveBeenLastCalledWith("local", true));
  });

  it("can cancel a connect in flight", async () => {
    let fail: (error: Error) => void = () => undefined;
    mocks.connectMcpServer.mockReturnValue(new Promise((_, reject) => { fail = reject; }));
    mocks.cancelMcpConnect.mockImplementation(async () => fail(new Error("Connecting was cancelled.")));
    render(McpServerSettings);

    await fireEvent.click(await screen.findByRole("button", { name: "Connect" }));
    await fireEvent.click(await screen.findByRole("button", { name: "Cancel" }));

    expect(mocks.cancelMcpConnect).toHaveBeenCalledWith("local");
    await screen.findByRole("button", { name: "Connect" });
    expect(screen.queryByRole("alert")).toBeNull();
  });
});

describe("McpServerSettings sign-in", () => {
  const signedOut = { account: null, waiting: false, error: null, missing_scopes: [] as string[] };
  const withSignIn = (sign_in: object, connected = false) => ({
    ...server,
    connected,
    transport: { ...server.transport, authentication: { kind: "oauth" as const, client_id: null } },
    sign_in: { ...signedOut, ...sign_in },
  });
  const account = { issuer: "https://accounts.example/login", scopes: ["notes:read"] };

  beforeEach(() => {
    vi.clearAllMocks();
    mocks.startMcpSignIn.mockResolvedValue({
      url: "https://accounts.example/authorize?state=x",
      resource: "https://api.x.com/mcp",
      scopes: ["notes:read"],
    });
  });

  it("says where the page leads before it opens it", async () => {
    mocks.listMcpServers.mockResolvedValue([withSignIn({})]);
    render(McpServerSettings);
    const connect = await screen.findByRole<HTMLButtonElement>("button", { name: "Connect" });
    expect(connect.disabled).toBe(true);

    mocks.listMcpServers.mockResolvedValue([withSignIn({ waiting: true })]);
    await fireEvent.click(screen.getByRole("button", { name: "Sign in" }));
    const open = await screen.findByRole("button", { name: "Open sign-in page" });
    expect(screen.getByText("accounts.example")).toBeTruthy();
    expect(screen.getByText("Access asked for: notes:read")).toBeTruthy();
    expect(mocks.openExternalUrl).not.toHaveBeenCalled();
    await fireEvent.click(open);
    expect(mocks.openExternalUrl).toHaveBeenCalledWith("https://accounts.example/authorize?state=x");

    // The host learns the outcome, and the row follows.
    mocks.listMcpServers.mockResolvedValue([withSignIn({ account })]);
    await screen.findByRole("button", { name: "Sign out" }, { timeout: 3000 });
    expect(connect.disabled).toBe(false);
  });

  it("cancels, and shows why a sign-in did not work", async () => {
    mocks.listMcpServers.mockResolvedValue([withSignIn({ waiting: true })]);
    render(McpServerSettings);
    mocks.listMcpServers.mockResolvedValue([withSignIn({ error: "The sign-in was refused: No." })]);
    await fireEvent.click(await screen.findByRole("button", { name: "Cancel sign-in" }));
    expect(mocks.cancelMcpSignIn).toHaveBeenCalledWith("x");
    expect((await screen.findByRole("alert")).textContent).toBe("The sign-in was refused: No.");

    mocks.startMcpSignIn.mockRejectedValueOnce(new Error("accounts.example could not be reached."));
    await fireEvent.click(await screen.findByRole("button", { name: "Sign in" }));
    expect((await screen.findByRole("alert")).textContent).toBe("accounts.example could not be reached.");
  });

  it("reports a sign-out that the provider did not confirm", async () => {
    mocks.listMcpServers.mockResolvedValue([withSignIn({ account })]);
    mocks.signOutMcpServer.mockResolvedValue(false);
    render(McpServerSettings);
    const signOut = await screen.findByRole("button", { name: "Sign out" });
    mocks.listMcpServers.mockResolvedValue([withSignIn({})]);
    await fireEvent.click(signOut);
    expect((await screen.findByRole("alert")).textContent).toContain("accounts.example did not confirm");
  });

  it("lets a connected server get more access without disconnecting it", async () => {
    mocks.listMcpServers.mockResolvedValue([withSignIn({ account, missing_scopes: ["notes:write"] }, true)]);
    render(McpServerSettings);
    expect(await screen.findByText(/A tool needs more access: notes:write/)).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Sign out" })).toBeNull();
    await fireEvent.click(screen.getByRole("button", { name: "Sign in again" }));
    expect(mocks.startMcpSignIn).toHaveBeenCalledWith("x");
  });

  it("keeps an entered client ID", async () => {
    mocks.listMcpServers.mockResolvedValue([server]);
    render(McpServerSettings);
    await fireEvent.click(await screen.findByRole("button", { name: "Edit" }));
    await fireEvent.change(screen.getByLabelText("HTTP authentication"), { target: { value: "oauth" } });
    expect(await screen.findByText("http://127.0.0.1:41739/callback")).toBeTruthy();
    await fireEvent.input(screen.getByLabelText("Client ID"), { target: { value: " kestral-1 " } });
    await fireEvent.click(screen.getByRole("button", { name: "Save server" }));
    expect(mocks.upsertMcpServer).toHaveBeenCalledWith(expect.objectContaining({
      transport: expect.objectContaining({ authentication: { kind: "oauth", client_id: "kestral-1" } }),
    }));
  });
});
