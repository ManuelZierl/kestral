// @vitest-environment jsdom

import { cleanup, fireEvent, render, screen, within } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import * as api from "$lib/api";
import McpExportSettings from "./McpExportSettings.svelte";

vi.mock("$lib/hostTransport", () => ({ listenHostStateScope: vi.fn(async () => () => {}) }));
vi.mock("$lib/api", () => ({
  deleteMcpExportProfile: vi.fn(),
  hasMcpExportToken: vi.fn(async () => false),
  listApps: vi.fn(async () => [{
    manifest: { app_id: "tools", display_name: "Tools", capabilities: [{ name: "search", description: "Search" }, { name: "create", description: "Create" }] },
  }]),
  listMcpExportProfiles: vi.fn(),
  listMcpShareableCapabilities: vi.fn(async () => [{ provider: "tools", capability: "search" }, { provider: "tools", capability: "create" }]),
  mcpExportRecentActivity: vi.fn(async () => [{ at: "2026-01-01T00:00:00Z", event: "tool-call-failed", profile: "laptop", tool: "tools__search", reason: "unknown tool" }]),
  mcpGatewayStatus: vi.fn(async () => ({ running: false, local_address: null })),
  revokeMcpExportToken: vi.fn(),
  rotateMcpExportToken: vi.fn(async () => "mcp_secret"),
  setMcpExportEnabled: vi.fn(),
  startMcpGateway: vi.fn(),
  stopMcpGateway: vi.fn(),
  upsertMcpExportProfile: vi.fn(async (profile) => profile),
}));

const saved = {
  id: "laptop",
  display_name: "Laptop",
  enabled: false,
  capabilities: [{ provider: "tools", capability: "search" }, { provider: "host.files", capability: "file.read" }],
  interaction: "notify" as const,
  expires_after_seconds: null,
  rate_limit_per_minute: 7,
  expose_results: true,
  expose_artifacts: false,
};

beforeEach(() => {
  vi.mocked(api.listMcpExportProfiles).mockResolvedValue([structuredClone(saved)]);
});
afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

describe("McpExportSettings", () => {
  it("edits with the saved values and saves them unchanged", async () => {
    render(McpExportSettings);
    expect(await screen.findByText("No credential")).toBeTruthy();
    await fireEvent.click(screen.getByRole("button", { name: "Edit" }));

    expect((screen.getByLabelText("Display name") as HTMLInputElement).value).toBe("Laptop");
    expect((screen.getByRole("checkbox", { name: /Tools: search/ }) as HTMLInputElement).checked).toBe(true);
    expect((screen.getByRole("checkbox", { name: /Tools: create/ }) as HTMLInputElement).checked).toBe(false);
    // A saved action that cannot be shared stays visible, so it can be removed.
    expect((screen.getByRole("checkbox", { name: /host.files: file.read/ }) as HTMLInputElement).checked).toBe(true);

    await fireEvent.click(screen.getByRole("button", { name: "Save changes" }));
    expect(api.upsertMcpExportProfile).toHaveBeenCalledWith(saved);
  });

  it("shows a new credential in its profile card and copies it", async () => {
    const writeText = vi.fn(async () => {});
    Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
    render(McpExportSettings);
    await fireEvent.click(await screen.findByRole("button", { name: "Generate credential" }));

    const token = await screen.findByText("mcp_secret");
    expect(token.closest("section")?.textContent).toContain("Laptop");
    await fireEvent.click(screen.getByRole("button", { name: "Copy" }));
    expect(writeText).toHaveBeenCalledWith("mcp_secret");
    expect(screen.getByText(/tool call failed · tools__search · unknown tool · \(laptop\)/)).toBeTruthy();
  });

  it("never lets a new profile replace one that has the same ID", async () => {
    render(McpExportSettings);
    await screen.findByText("Laptop");
    await fireEvent.click(screen.getByRole("button", { name: "Create export profile" }));
    await fireEvent.input(screen.getByLabelText("Profile ID"), { target: { value: "laptop" } });
    await fireEvent.input(screen.getByLabelText("Display name"), { target: { value: "Phone" } });
    await fireEvent.click(screen.getByRole("checkbox", { name: /Tools: create/ }));
    await fireEvent.click(screen.getByRole("button", { name: "Save (starts disabled)" }));

    expect(screen.getByRole("alert").textContent).toContain("already exists");
    expect(api.upsertMcpExportProfile).not.toHaveBeenCalled();
  });

  it("keeps a new credential on screen while another profile's is revoked", async () => {
    vi.mocked(api.hasMcpExportToken).mockImplementation(async (id) => id === "phone");
    vi.mocked(api.listMcpExportProfiles).mockResolvedValue([
      structuredClone(saved), { ...structuredClone(saved), id: "phone", display_name: "Phone" },
    ]);
    render(McpExportSettings);
    await fireEvent.click(await screen.findByRole("button", { name: "Generate credential" }));
    await screen.findByText("mcp_secret");

    const phone = screen.getByText("Phone").closest("section")!;
    await fireEvent.click(within(phone).getByRole("button", { name: "Revoke credential" }));
    await fireEvent.click(within(phone).getByRole("button", { name: "Revoke" }));

    expect(await within(phone).findByText("No credential")).toBeTruthy();
    expect(screen.getByText("mcp_secret")).toBeTruthy();
  });
});
