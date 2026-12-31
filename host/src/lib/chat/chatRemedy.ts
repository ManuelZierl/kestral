import type { LedgerRecord } from "$lib/api";

/** Where a person can act on a failed reply, read from what the runs recorded. */
export type ChatRemedy = "providers" | "usage" | "permissions" | "engine";

/** Named by `usage.rs`, also inside the failure an agent engine passes on. */
const BUDGET_USED_UP = "usage_budget_reached";

export function chatRemedy(records: LedgerRecord[], runId: string): ChatRemedy | null {
  const runs = new Set([runId]);
  let remedy: ChatRemedy | null = null;
  for (const { event } of records) {
    if (
      event.kind === "run-started"
      && event.initiator.kind === "run"
      && runs.has(event.initiator.parent_run_id)
    ) {
      runs.add(event.run_id);
      continue;
    }
    if (!runs.has(event.run_id)) continue;
    if (event.kind !== "capability-failed" && event.kind !== "invocation-refused") continue;
    const { capability } = event.capability;
    if (capability !== "llm.generate" && capability !== "agent.run") continue;
    if (event.kind === "capability-failed") {
      remedy = event.error.includes(BUDGET_USED_UP) ? "usage" : capability === "llm.generate" ? "providers" : "engine";
    } else {
      // Without a model to name, there is no permission to review yet.
      remedy = capability === "llm.generate" && event.reason === "no-grant" && event.data_scope.kind === "none"
        ? "providers"
        : "permissions";
    }
  }
  return remedy;
}
