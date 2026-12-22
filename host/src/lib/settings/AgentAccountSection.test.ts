import { fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { AppManifest, InvocationResult } from "$lib/api";
import { agentAccountSurface } from "$lib/apps/agentAccount";
import { standaloneSurfaces } from "$lib/apps/standaloneSurfaces";
import AgentAccountSection from "./AgentAccountSection.svelte";

const api = vi.hoisted(() => ({
  openSurface: vi.fn(),
  closeSurface: vi.fn(),
  submitAction: vi.fn(),
  cancelSurfaceAction: vi.fn(),
}));
vi.mock("$lib/api", () => api);

const id = "com.example.engine";
const names = ["agent.account-status", "agent.connect", "agent.disconnect"];
const surface = {
  name: "account",
  kind: "panel",
  title: "Account",
  description: "",
  intents: names.map((capability) => ({ provider: id, capability })),
};
const manifest = {
  app_id: id,
  display_name: "Example engine",
  capabilities: names.map((name) => ({ name })),
  surfaces: [surface],
  extension_contributions: [],
} as unknown as AppManifest;
const binding = { app_id: id, surface: "account", binding_id: "b" };
const outcome = (result: InvocationResult) => ({ run_id: "run-1", result });
const completed = (result: Record<string, unknown>) =>
  outcome({ kind: "completed", result: result as never, artifacts: [] });

beforeEach(() => {
  vi.resetAllMocks();
  api.openSurface.mockResolvedValue(binding);
  api.closeSurface.mockResolvedValue(undefined);
  api.cancelSurfaceAction.mockResolvedValue(undefined);
  render(AgentAccountSection, { manifest, surface: "account" });
});
const press = (name: string) => fireEvent.click(screen.getByRole("button", { name }));

describe("AgentAccountSection", () => {
  it("asks the app only on request and shows its answer as plain text", async () => {
    expect(api.submitAction).not.toHaveBeenCalled();
    api.submitAction.mockResolvedValue(completed({
      state: "signed-in",
      billing_source: "paid-usage",
      billing_detail: "API key",
      model: "<b>gemini</b>",
      quota: "80% left",
      notes: ["Tasks are refused"],
    }));
    await press("Check status");
    expect(await screen.findByText("Signed in")).toBeTruthy();
    for (const text of ["Paid usage", "API key", "<b>gemini</b>", "80% left", "Tasks are refused"]) {
      expect(screen.getByText(text)).toBeTruthy();
    }
    expect(screen.getByText(/not verified by Kestral/)).toBeTruthy();
    expect(screen.getByRole("button", { name: "Reconnect" })).toBeTruthy();
    expect(api.submitAction.mock.calls[0][1]).toMatchObject({
      capability: { provider: id, capability: "agent.account-status" },
      input: {},
    });
    expect(api.closeSurface).toHaveBeenCalledWith(binding);
  });

  it("drops an old status when a later request fails or is denied", async () => {
    api.submitAction.mockResolvedValueOnce(completed({ state: "signed-in", billing_source: "unknown" }));
    await press("Check status");
    await screen.findByText("Not confirmed");
    api.submitAction.mockResolvedValueOnce(outcome({ kind: "refused", reason: "approval-denied" }));
    await press("Disconnect");
    expect((await screen.findByRole("alert")).textContent).toBe("You denied the request.");
    expect(screen.queryByText("Signed in")).toBeNull();
    api.submitAction.mockResolvedValueOnce(outcome({ kind: "failed", error: "No browser" }));
    await press("Connect");
    await waitFor(() => expect(screen.getByRole("alert").textContent).toBe("No browser"));
  });

  it("can cancel a sign-in that is waiting for the browser", async () => {
    let finish = (_: unknown) => {};
    api.submitAction.mockImplementation((_binding, _intent, progress) => {
      progress({ kind: "invocation-start", run_id: "run-1" });
      return new Promise((resolve) => (finish = resolve));
    });
    await press("Connect");
    await fireEvent.click(await screen.findByRole("button", { name: "Cancel" }));
    expect(api.cancelSurfaceAction).toHaveBeenCalledWith(binding, "run-1");
    finish(outcome({ kind: "refused", reason: "cancelled" }));
    await screen.findByRole("alert");
    expect(api.closeSurface).toHaveBeenCalledOnce();
  });
});

describe("agent account surface", () => {
  it("belongs to Settings and never becomes an app screen", () => {
    expect(agentAccountSurface(manifest)?.name).toBe("account");
    expect(standaloneSurfaces(manifest)).toEqual([]);
    const foreign = { ...manifest, app_id: "com.example.other" } as AppManifest;
    expect(agentAccountSurface(foreign)).toBeUndefined();
  });
});
