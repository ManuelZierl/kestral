import { fireEvent, render, screen } from "@testing-library/svelte";
import { beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
  listMcpServers: vi.fn(),
  connectMcpServer: vi.fn(),
  cancelMcpConnect: vi.fn(),
  disconnectMcpServer: vi.fn(),
  refreshHost: vi.fn(async () => undefined),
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
  upsertMcpServer: vi.fn(async (server) => server),
}));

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
