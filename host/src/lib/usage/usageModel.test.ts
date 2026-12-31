import { describe, expect, it } from "vitest";
import type { Billing, UsageRow, UsageSums } from "$lib/api";
import { bars, budgetText, byBilling, costText, group, missingText, NOTHING, tokensText } from "./usageModel";

const sums = (changes: Partial<UsageSums>): UsageSums => ({ ...NOTHING, requests: 1, ...changes });
const row = (day: string, billing: Billing, changes: Partial<UsageSums>, model = "m"): UsageRow =>
  ({ day, profile: "p", model, billing, app: "chat", ...sums(changes) });

describe("usage", () => {
  it("never shows an unknown price or count as zero", () => {
    expect(costText("per-use", sums({ without_cost: 1 }))).toBe("Unknown");
    expect(costText("per-use", sums({ cost: 0.5, without_cost: 1 }))).toBe("At least $0.50");
    expect(costText("per-use", sums({ cost: 0.0012 }))).toBe("$0.0012");
    expect(costText("subscription", sums({}))).toBe("Subscription");
    expect(tokensText(sums({ without_tokens: 1 }), 0)).toBe("Unknown");
    expect(tokensText(sums({ requests: 2, input: 7, without_tokens: 1 }), 7)).toBe("7");
    expect(missingText(sums({ without_tokens: 2, without_cost: 1 })))
      .toBe("Not included: 2 requests without a token count, 1 request without a known price.");
    expect(missingText(sums({}))).toBeNull();
  });

  it("keeps apart who pays", () => {
    const rows = [row("2026-01-01", "per-use", { cost: 1 }), row("2026-01-01", "local", { input: 5 }), row("2026-01-02", "per-use", { cost: 2 })];
    expect(byBilling(rows).map(({ billing, sums }) => [billing, sums.cost])).toEqual([["per-use", 3], ["local", 0]]);
    const [newest, oldest] = group(rows, "day");
    expect([newest.key, newest.billing]).toEqual(["2026-01-02", "per-use"]);
    expect(oldest.billing).toBeNull();
    expect(group([row("2026-01-01", "local", { input: 1 }, "a"), row("2026-01-01", "local", { input: 9 }, "b")], "model").map(({ row }) => row.model))
      .toEqual(["b", "a"]);
  });

  it("shows days without use, and months for a year", () => {
    const rows = [row("2026-01-31", "local", { input: 5 }), row("2026-02-02", "local", { output: 3 })];
    expect(bars(rows, "2026-01-30", "2026-02-02").map(({ tokens }) => tokens)).toEqual([0, 5, 0, 3]);
    expect(bars(rows, "2025-03-01", "2026-02-15").map(({ tokens }) => tokens)).toEqual([...Array(10).fill(0), 5, 3]);
  });

  it("says what a used budget does", () => {
    const view = (used: number, stops: boolean, allowed = false) =>
      budgetText({ profile: "p", used, uncounted: 0, allowed, budget: { period: "month", unit: "dollars", amount: 10, stops } });
    expect(view(1, true)).toEqual({ level: "ok", text: "$1.00 of $10.00 used this month." });
    expect(view(8, true).level).toBe("near");
    expect(view(10, true)).toEqual({ level: "over", text: "$10.00 of $10.00 used this month. Requests are stopped." });
    expect(view(10, true, true).text).toContain("You allowed more requests.");
    expect(view(10, false).text).toContain("Requests continue.");
  });
});
