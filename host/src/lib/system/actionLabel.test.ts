import { expect, it } from "vitest";
import type { InstalledApp } from "$lib/api";
import { grantUseLabel } from "./actionLabel";

const app = (app_id: string, display_name: string) => ({ manifest: { app_id, display_name } }) as InstalledApp;
const names = { apps: [app("chat", "Chat"), app("com.example.x", "Artifacts")], identities: [] };
const used = (app_id: string) =>
  grantUseLabel({ app_id, capability: { provider: "com.example.x", capability: "read_note" } }, names);

it("keeps the id of an app that names itself like one of Kestral's", () => {
  expect(used("chat")).toBe("Chat used: Read note · Artifacts (com.example.x)");
  expect(used("com.example.x")).toBe("Artifacts (com.example.x) used: Read note (Artifacts)");
});
