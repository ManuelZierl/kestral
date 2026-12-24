import { describe, expect, it } from "vitest";
import type { InstalledApp } from "$lib/api";
import { appName } from "./appName";

describe("appName", () => {
  it("names installed apps and says when one has been removed", () => {
    const apps = [{ manifest: { app_id: "reports", display_name: "Reports" } }] as InstalledApp[];
    expect(appName(apps, "reports")).toBe("Reports");
    expect(appName(apps, "mcp-old")).toBe("removed app mcp-old");
    expect(appName([], "reports")).toBe("reports");
  });
});
