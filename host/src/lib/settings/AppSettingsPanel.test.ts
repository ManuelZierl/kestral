import { fireEvent, render, screen } from "@testing-library/svelte";
import { beforeEach, describe, expect, it, vi } from "vitest";

import type { InstalledApp } from "$lib/api";
import AppSettingsPanel from "./AppSettingsPanel.svelte";

const { checkSecret, saveSecret } = vi.hoisted(() => ({ checkSecret: vi.fn(), saveSecret: vi.fn() }));

vi.mock("$lib/stores/config", async (original) => ({
  ...(await original<typeof import("$lib/stores/config")>()),
  checkSecret,
  saveSecret,
}));

function app(connectors: InstalledApp["manifest"]["connectors"]): InstalledApp {
  return {
    manifest: {
      app_id: "com.example.search",
      version: "1.0.0",
      display_name: "Search",
      description: "Search app",
      capabilities: [],
      surfaces: [],
      agents: [],
      skills: [],
      assistant_profiles: [],
      automations: [],
      connectors,
      config_declarations: [],
      artifact_types: [],
      extension_points: [],
      extension_contributions: [],
      grant_requests: [],
      event_subscriptions: [],
    },
    content_hash: "hash",
    installed_at: "2026-12-22T00:00:00Z",
  };
}

beforeEach(() => {
  vi.clearAllMocks();
  checkSecret.mockResolvedValue(false);
  saveSecret.mockResolvedValue(undefined);
});

describe("AppSettingsPanel", () => {
  it("stores each credential an app declares under that app", async () => {
    render(AppSettingsPanel, {
      props: {
        app: app([
          { name: "brave-search", description: "Sent only to Brave.", secret_names: ["brave_api_key"], config_schema: null },
        ]),
      },
    });

    expect(screen.getByRole("heading", { name: "brave-search credentials" })).toBeTruthy();
    expect(screen.getByText("Sent only to Brave.")).toBeTruthy();
    expect(await screen.findByText("Not set")).toBeTruthy();
    expect(checkSecret).toHaveBeenCalledWith("com.example.search", "brave_api_key");

    const input = document.querySelector('input[type="password"]') as HTMLInputElement;
    await fireEvent.input(input, { target: { value: "key-value" } });
    await fireEvent.click(screen.getByRole("button", { name: "Save key" }));
    expect(saveSecret).toHaveBeenCalledWith("com.example.search", "brave_api_key", "key-value");
    expect(screen.queryByText("This app has no configurable settings.")).toBeNull();
  });

  it("says so when an app declares neither settings nor credentials", () => {
    render(AppSettingsPanel, { props: { app: app([]) } });

    expect(screen.getByText("This app has no configurable settings.")).toBeTruthy();
    expect(document.querySelector('input[type="password"]')).toBeNull();
  });
});
