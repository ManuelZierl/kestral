import { describe, expect, it, vi } from "vitest";

vi.mock("$lib/api", () => ({ invoke: vi.fn() }));

import type { AppDataChangeKind } from "$lib/api";
import { validateCronExpression, validateRoutineSpec, type RoutineSpec } from "$lib/routinesApi";

const base: RoutineSpec = {
  name: "Daily notes",
  identity_id: null,
  capability: { provider: "notes", capability: "list_notes" },
  input: { limit: 10 },
  data_scope: { kind: "none" },
  trigger: { kind: "interval", seconds: 60 },
  budget: {
    max_runs: 10,
    window_seconds: 3600,
    max_concurrent: 1,
    max_children: 0,
    max_failures: 2,
  },
  approval_ttl_seconds: 300,
};

describe("routine validation", () => {
  it("requires five UTC cron fields", () => {
    expect(validateCronExpression("0 * * *")).toContain("five");
    expect(validateCronExpression("0 * * * *")).toBeNull();
  });

  it("accepts a zero child budget and rejects invalid intervals", () => {
    expect(validateRoutineSpec(base)).toBeNull();
    expect(validateRoutineSpec({
      ...base,
      trigger: { kind: "interval", seconds: 0 },
    })).toContain("positive");
  });

  it("accepts only kernel event topics and resource filters on app-data changes", () => {
    const event = (topic: string, resource_ref: string | null): RoutineSpec => ({
      ...base,
      trigger: { kind: "event", topic, resource_ref, change_kinds: null },
    });
    expect(validateRoutineSpec(event("app-data-changed", "folder-1"))).toBeNull();
    expect(validateRoutineSpec(event("run-ended", null))).toBeNull();
    expect(validateRoutineSpec(event("artifact-created", null))).toContain("supported event topic");
    expect(validateRoutineSpec(event("run-ended", "folder-1"))).toContain("app-data-changed");
  });

  it("allows change-kind filters only on app-data-changed events", () => {
    const event = (topic: string, change_kinds: AppDataChangeKind[] | null): RoutineSpec => ({
      ...base,
      trigger: { kind: "event", topic, resource_ref: null, change_kinds },
    });
    expect(validateRoutineSpec(event("app-data-changed", ["created"]))).toBeNull();
    expect(validateRoutineSpec(event("app-data-changed", null))).toBeNull();
    expect(validateRoutineSpec(event("app-data-changed", []))).toContain("Change kinds");
    expect(validateRoutineSpec(event("run-ended", ["created"]))).toContain("Change kinds");
  });
});
