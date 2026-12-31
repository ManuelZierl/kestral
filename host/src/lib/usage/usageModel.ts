import type { Billing, UsageBudget, UsageBudgetView, UsageRange, UsageRow, UsageSums } from "$lib/api";

export const RANGES: { value: UsageRange; label: string }[] = [
  { value: "today", label: "Today" },
  { value: "week", label: "Last 7 days" },
  { value: "month", label: "Last 30 days" },
  { value: "this-month", label: "This month" },
  { value: "year", label: "Last 12 months" },
];

export const BILLING: Record<Billing, { title: string; note: string }> = {
  "per-use": { title: "Billed per use", note: "Estimated from list prices. The provider's bill counts." },
  subscription: { title: "Subscriptions", note: "Providers do not tell Kestral how much is left." },
  local: { title: "Local models", note: "On this computer or in its network." },
};
const BILLINGS = Object.keys(BILLING) as Billing[];

const iso = (date: Date) => date.toISOString().slice(0, 10);
const utc = (day: string) => new Date(`${day}T00:00:00Z`);

export const NOTHING: UsageSums = {
  requests: 0, not_completed: 0, input: 0, output: 0, cache_read: 0, cache_write: 0, cost: 0, without_tokens: 0, without_cost: 0, total_ms: 0,
};

export function sum(rows: UsageSums[]): UsageSums {
  const total = { ...NOTHING };
  for (const row of rows) {
    for (const key of Object.keys(NOTHING) as (keyof UsageSums)[]) total[key] += row[key];
  }
  return total;
}

export function byBilling(rows: UsageRow[]): { billing: Billing; sums: UsageSums }[] {
  return BILLINGS.map((billing) => ({ billing, sums: sum(rows.filter((row) => row.billing === billing)) }))
    .filter(({ sums }) => sums.requests > 0);
}

export type Grouping = "model" | "app" | "day";

export interface UsageGroup {
  key: string;
  row: UsageRow;
  /** Null when the group mixes who pays. */
  billing: Billing | null;
  sums: UsageSums;
}

/** Largest first; days newest first. */
export function group(rows: UsageRow[], by: Grouping): UsageGroup[] {
  const keyOf = (row: UsageRow) => by === "model" ? `${row.profile}\n${row.model}` : by === "app" ? row.app : row.day;
  const groups = new Map<string, UsageRow[]>();
  for (const row of rows) groups.set(keyOf(row), [...(groups.get(keyOf(row)) ?? []), row]);
  return [...groups].map(([key, members]) => ({
    key,
    row: members[0],
    billing: members.every(({ billing }) => billing === members[0].billing) ? members[0].billing : null,
    sums: sum(members),
  })).sort((left, right) => by === "day"
    ? right.key.localeCompare(left.key)
    : right.sums.input + right.sums.output - left.sums.input - left.sums.output || right.sums.requests - left.sums.requests);
}

export interface Bar {
  label: string;
  tokens: number;
  sums: UsageSums;
}

/** One bar per day, or per month for more than 31 days. Days without use count. */
export function bars(rows: UsageRow[], from: string, to: string): Bar[] {
  const days = (utc(to).getTime() - utc(from).getTime()) / 86_400_000 + 1;
  const monthly = days > 31;
  const format = new Intl.DateTimeFormat(undefined, monthly
    ? { month: "short", year: "numeric", timeZone: "UTC" }
    : { day: "numeric", month: "short", timeZone: "UTC" });
  const result: Bar[] = [];
  for (const at = utc(from); iso(at) <= to; monthly ? at.setUTCMonth(at.getUTCMonth() + 1) : at.setUTCDate(at.getUTCDate() + 1)) {
    const period = iso(at).slice(0, monthly ? 7 : 10);
    const sums = sum(rows.filter(({ day }) => day.startsWith(period)));
    result.push({ label: format.format(at), tokens: sums.input + sums.output, sums });
  }
  return result;
}

const whole = new Intl.NumberFormat();
const compact = new Intl.NumberFormat(undefined, { notation: "compact", maximumFractionDigits: 1 });
const dollars = new Intl.NumberFormat("en-US", { style: "currency", currency: "USD" });
const cents = new Intl.NumberFormat("en-US", { style: "currency", currency: "USD", maximumSignificantDigits: 2 });

export const count = (value: number) => whole.format(value);
export const short = (value: number) => value < 10_000 ? whole.format(value) : compact.format(value);
export const money = (value: number) => value > 0 && value < 0.1 ? cents.format(value) : dollars.format(value);

/** A sum of tokens, or that nobody reported any. */
export function tokensText(sums: UsageSums, value: number): string {
  return sums.requests > 0 && sums.without_tokens === sums.requests ? "Unknown" : short(value);
}

/** What a group cost. Never a zero that only means that nobody knows. */
export function costText(billing: Billing | null, sums: UsageSums): string {
  if (billing === "subscription") return "Subscription";
  if (billing === "local") return "Local";
  if (sums.cost === 0 && sums.without_cost > 0) return "Unknown";
  return `${sums.without_cost > 0 ? "At least " : ""}${money(sums.cost)}`;
}

/** What the sums leave out, or nothing. */
export function missingText(sums: UsageSums): string | null {
  const parts = [
    sums.without_tokens > 0 && `${requests(sums.without_tokens)} without a token count`,
    sums.without_cost > 0 && `${requests(sums.without_cost)} without a known price`,
  ].filter(Boolean);
  return parts.length ? `Not included: ${parts.join(", ")}.` : null;
}

export const requests = (value: number) => `${count(value)} ${value === 1 ? "request" : "requests"}`;

/** The name the owner gave a provider profile. */
export const profileName = (id: string) => id.replace(/^llm-provider\//, "");

/** Shown from here on, before the budget is used up. */
const NEARLY = 0.8;

export function budgetText({ budget, used, allowed }: UsageBudgetView): { text: string; level: "ok" | "near" | "over" } {
  const amounts = budget.unit === "dollars" ? `${money(used)} of ${money(budget.amount)}` : `${short(used)} of ${short(budget.amount)} tokens`;
  const spent = `${amounts} used ${budget.period === "day" ? "today" : "this month"}.`;
  if (used < budget.amount) return { level: used >= budget.amount * NEARLY ? "near" : "ok", text: spent };
  const effect = !budget.stops ? "Requests continue." : allowed ? "You allowed more requests." : "Requests are stopped.";
  return { level: "over", text: `${spent} ${effect}` };
}
