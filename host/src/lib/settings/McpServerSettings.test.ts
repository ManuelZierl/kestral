import { fireEvent, render, screen } from "@testing-library/svelte";
import { beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
  listMcpServers: vi.fn(),
  connectMcpServer: vi.fn(),
  cancelMcpConnect: vi.fn(),
  refreshHost: vi.fn(async () => undefined),
}));

vi.mock("$lib/api", () => ({
  clearMcpHttpAuthSecret: vi.fn(async () => undefined),
  connectMcpServer: mocks.connectMcpServer,
  cancelMcpConnect: mocks.cancelMcpConnect,
  deleteMcpServer: vi.fn(async () => undefined),
  disconnectMcpServer: vi.fn(async () => undefined),
  hasMcpHttpAuthSecret: vi.fn(async () => false),
  listMcpServers: mocks.listMcpServers,
  putMcpHttpAuthSecret: vi.fn(async () => undefined),
  upsertMcpServer: vi.fn(async (server) => server),
}));

vi.mock("$lib/stores/hostState", () => ({ refreshHost: mocks.refreshHost }));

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

describe("McpServerSettings", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    mocks.listMcpServers.mockResolvedValue([server]);
  });

  it("keeps a failed connection visible through the final status refresh and retries the connection", async () => {
    mocks.connectMcpServer
      .mockRejectedValueOnce(new Error("MCP endpoint answered HTTP 401 Unauthorized"))
      .mockResolvedValueOnce(undefined);
    render(McpServerSettings);

    await fireEvent.click(await screen.findByRole("button", { name: "Connect" }));

    expect((await screen.findByRole("alert")).textContent).toContain("Authentication failed");
    expect(mocks.listMcpServers).toHaveBeenCalledTimes(2);
    const retry = screen.getByRole("button", { name: "Retry connection" });
    await fireEvent.click(retry);
    await vi.waitFor(() => expect(mocks.connectMcpServer).toHaveBeenCalledTimes(2));
    expect(screen.queryByText(/Authentication failed/)).toBeNull();
  });
});

describe("McpServerSettings isolation choice", () => {
  const local = {
    id: "local",
    display_name: "Local tools",
    transport: { kind: "stdio" as const, command: "node", args: [] },
    connected: false,
  };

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
      new Error("The server ran isolated (no network) and failed: stopped.\nIts last output:\nboom"),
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
