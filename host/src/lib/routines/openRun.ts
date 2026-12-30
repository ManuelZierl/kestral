import { listRoutineApprovals } from "$lib/routinesApi";
import { activeAppId, currentTab } from "$lib/stores/hostState";
import { openActivity } from "$lib/stores/navigation";
import { routineReview } from "$lib/stores/routineReview";

/**
 * Where a notification about a run leads. A run that waits opens the approval
 * dialog of trusted chrome; the address itself decides nothing.
 */
export async function openRun(runId: string): Promise<void> {
  const waiting = (await listRoutineApprovals().catch(() => [])) ?? [];
  if (!waiting.some((request) => request.run_id === runId)) return openActivity(runId);
  activeAppId.set("routines");
  currentTab.set("apps");
  routineReview.set(runId);
}
