import { describe, expect, it } from "vitest";
import type { LedgerEvent, LedgerRecord } from "$lib/api";
import { chatRemedy } from "./chatRemedy";

const records = (...events: LedgerEvent[]): LedgerRecord[] =>
  events.map((event, sequence) => ({ sequence, recorded_at: "", event }));

const child: LedgerEvent = {
  kind: "run-started",
  run_id: "child",
  initiator: { kind: "run", app_id: "chat", parent_run_id: "parent" },
  goal: "",
};
const failed = (run_id: string, capability: string): LedgerEvent => ({
  kind: "capability-failed",
  run_id,
  capability: { provider: "app", capability },
  grant_id: "grant",
  error: "words that must not matter",
  data_scope: { kind: "none" },
});
const refused = (capability: string, data_scope: { kind: "none" } | { kind: "all-resources" }): LedgerEvent => ({
  kind: "invocation-refused",
  run_id: "child",
  capability: { provider: "app", capability },
  reason: "no-grant",
  data_scope,
});

describe("chatRemedy", () => {
  it("sends a failed model call to the providers and a failed engine to Plain LLM", () => {
    expect(chatRemedy(records(child, failed("child", "llm.generate")), "parent")).toBe("providers");
    expect(chatRemedy(records(child, failed("child", "agent.run")), "parent")).toBe("engine");
  });

  it("separates a missing permission from a missing model", () => {
    expect(chatRemedy(records(child, refused("agent.run", { kind: "none" })), "parent")).toBe("permissions");
    expect(chatRemedy(records(child, refused("llm.generate", { kind: "none" })), "parent")).toBe("providers");
    expect(chatRemedy(records(child, refused("llm.generate", { kind: "all-resources" })), "parent")).toBe("permissions");
  });

  it("ignores other runs and tool failures", () => {
    expect(chatRemedy(records(failed("other", "llm.generate")), "parent")).toBeNull();
    expect(chatRemedy(records(child, failed("child", "notes.create")), "parent")).toBeNull();
  });
});
