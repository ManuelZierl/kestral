import { describe, expect, it } from "vitest";
import type { Routine } from "$lib/routinesApi";
import { budgetFreesAt, dailyClock, dailyCron, describeTrigger, duration, splitSeconds } from "./schedule";

describe("routine schedules", () => {
  it("states durations in the largest exact unit", () => {
    expect(duration(3600)).toBe("hour");
    expect(duration(5400)).toBe("90 minutes");
    expect(splitSeconds(86400)).toEqual({ count: 1, unit: 86400 });
  });

  it("converts a daily local time to UTC cron and back", () => {
    expect(dailyClock(dailyCron("08:05"))).toBe("08:05");
    expect(dailyClock("*/5 * * * *")).toBeNull();
  });

  it("describes triggers in words", () => {
    const name = () => "Inbox";
    expect(describeTrigger({ kind: "interval", seconds: 7200 }, name)).toBe("Every 2 hours");
    expect(describeTrigger(
      { kind: "event", topic: "app-data-changed", resource_ref: "r", change_kinds: ["created"] },
      name,
    )).toBe("When a new file appears in Inbox");
  });

  it("says when a used-up run limit frees a slot", () => {
    const routine = {
      spec: { budget: { max_runs: 2, window_seconds: 60 } },
      starts: ["2026-01-01T00:00:10Z", "2026-01-01T00:00:30Z"],
    } as Routine;
    expect(budgetFreesAt(routine, Date.parse("2026-01-01T00:00:40Z"))).toBe(Date.parse("2026-01-01T00:01:10Z"));
    expect(budgetFreesAt(routine, Date.parse("2026-01-01T00:02:00Z"))).toBeNull();
  });
});
