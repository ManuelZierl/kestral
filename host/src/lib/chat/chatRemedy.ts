import type { LedgerRecord } from "$lib/api";

/** Chat calls these itself; they are never offered to the model as tools. */
export function isModelRequest(capability: string): boolean {
  return ["llm.generate", "llm.generate-with-images", "agent.run"].includes(capability);
}

/** Where a person can act on a failed reply, read from what the runs recorded. */
export type ChatRemedy = "providers" | "permissions" | "engine";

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
    if (!isModelRequest(capability)) continue;
    if (event.kind === "capability-failed") {
      remedy = capability === "agent.run" ? "engine" : "providers";
    } else {
      // Without a model to name, there is no permission to review yet.
      remedy = capability !== "agent.run" && event.reason === "no-grant" && event.data_scope.kind === "none"
        ? "providers"
        : "permissions";
    }
  }
  return remedy;
}
