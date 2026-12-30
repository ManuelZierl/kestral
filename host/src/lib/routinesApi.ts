import { invoke } from "$lib/api";
import type { ApprovalFacts, Identity, AppDataChangeKind, CapabilityEffect, CapabilityRef, DataScope, JsonObject } from "$lib/api";
import type { Notice, NoticeChannel, NoticeEvent, Notify, PushStatus, PushSubscription } from "$lib/hostContract";

export type { Notice, NoticeChannel, NoticeEvent, Notify, PushStatus };

/** Event topics a routine can wait for: every Run ledger event kind plus
 * host app-data changes. A host test keeps this list equal to the kernel's
 * closed topic set. */
export const ROUTINE_EVENT_TOPICS = [
  "app-data-changed",
  "run-started",
  "capability-invoked",
  "capability-completed",
  "capability-failed",
  "invocation-refused",
  "invocation-cancelled",
  "approval-requested",
  "approval-granted",
  "approval-denied",
  "approval-expired",
  "artifact-produced",
  "run-ended",
] as const;

/** Only app-data changes carry a resource reference to filter on. */
export const RESOURCE_FILTER_TOPIC = "app-data-changed";

export type RoutineTrigger =
  | { kind: "interval"; seconds: number }
  | { kind: "cron"; expression: string }
  | {
    kind: "event";
    topic: string;
    resource_ref: string | null;
    /** `null` accepts every app-data change kind, including deletions. */
    change_kinds: AppDataChangeKind[] | null;
  };

export const APP_DATA_CHANGE_KINDS: AppDataChangeKind[] = [
  "created",
  "updated",
  "deleted",
  "completed",
  "availability-changed",
];

export interface RoutineBudget {
  max_runs: number;
  window_seconds: number;
  max_concurrent: number;
  max_children: number;
  max_failures: number;
}

export interface RoutineSpec {
  name: string;
  identity_id: string | null;
  capability: CapabilityRef;
  input: JsonObject;
  data_scope: DataScope;
  trigger: RoutineTrigger;
  budget: RoutineBudget;
  approval_ttl_seconds: number;
  /** Left out: no notifications. */
  notify?: Notify | null;
}

export interface RoutineIdentity {
  id: string;
  display_name: string;
  profile_id?: string;
  agent_app_id?: string;
  zone: string;
}

export interface RoutineHistoryEntry {
  at: string;
  run_id: string | null;
  message: string;
}

export interface Routine {
  id: string;
  spec: RoutineSpec;
  paused: boolean;
  pause_reason: string | null;
  history: RoutineHistoryEntry[];
  /** Null for event triggers. */
  next_at?: string | null;
  active?: string[];
  /** When the runs still counted against the budget started. */
  starts?: string[];
  failures?: number;
  /** Newest first. */
  notices?: Notice[];
}

export interface RoutinePreview {
  data_scope: DataScope | null;
  next_at: string | null;
}

export interface PendingRoutineApproval {
  run_id: string;
  routine_name: string;
  capability: CapabilityRef;
  input: JsonObject;
  data_scope: DataScope;
  expires_at: string;
  holder: string;
  effect: CapabilityEffect;
  description: string;
  /** What approving continues: the routine's own action, a step of a waiting
   * agent, or a step whose agent a restart interrupted. */
  origin: "routine" | "step" | "interrupted-step";
  /** What the host itself knows about the input. */
  facts?: ApprovalFacts;
}

export const listRoutines = () => invoke<Routine[]>("list_routines", {});
export const listIdentities = () => invoke<Identity[]>("list_identities", {});
export const createRoutine = (request: RoutineSpec) =>
  invoke<void>("create_routine", { request });
export const updateRoutine = (id: string, request: RoutineSpec) =>
  invoke<void>("update_routine", { id, request });
export const deleteRoutine = (id: string) => invoke<void>("delete_routine", { id });
export const previewRoutine = (request: RoutineSpec) =>
  invoke<RoutinePreview>("preview_routine", { request });
export const setRoutinePaused = (id: string, paused: boolean) =>
  invoke<void>("set_routine_paused", { id, paused });
export const testRoutine = (id: string) => invoke<void>("test_routine", { id });
export const listNoticeChannels = () => invoke<NoticeChannel[]>("list_notice_channels", {});
/** Resolves with what the service said, which is not proof of arrival. */
export const sendTestNotice = (appId: string) => invoke<string>("send_test_notice", { appId });
export const getPushStatus = (appId: string) => invoke<PushStatus>("get_push_status", { appId });
export const addPushDevice = (appId: string, name: string, subscription: PushSubscription) =>
  invoke<PushStatus>("add_push_device", { appId, name, subscription });
export const removePushDevice = (appId: string, id: string) =>
  invoke<PushStatus>("remove_push_device", { appId, id });
export const listRoutineApprovals = () =>
  invoke<PendingRoutineApproval[]>("list_routine_approvals", {});
export const resolveRoutineApproval = (runId: string, approved: boolean) =>
  invoke<void>("resolve_routine_approval", { runId, approved });

export function validateCronExpression(expression: string): string | null {
  if (expression.trim().split(/\s+/).length !== 5) {
    return "Cron expressions must contain exactly five UTC fields.";
  }
  return null;
}

export function validateRoutineSpec(spec: RoutineSpec): string | null {
  if (!spec.name.trim()) return "Give the routine a name.";
  if (!spec.capability.provider.trim() || !spec.capability.capability.trim()) {
    return "Enter both a capability provider and capability name.";
  }
  if (spec.trigger.kind === "interval" && (!Number.isInteger(spec.trigger.seconds) || spec.trigger.seconds < 1)) {
    return "The interval must be a positive whole number of seconds.";
  }
  if (spec.trigger.kind === "cron") {
    const error = validateCronExpression(spec.trigger.expression);
    if (error) return error;
  }
  if (spec.trigger.kind === "event") {
    if (!(ROUTINE_EVENT_TOPICS as readonly string[]).includes(spec.trigger.topic)) {
      return "Choose a supported event topic.";
    }
    if (spec.trigger.resource_ref !== null && spec.trigger.topic !== RESOURCE_FILTER_TOPIC) {
      return "Only app-data-changed events can filter by resource.";
    }
  }
  if (spec.trigger.kind === "event" && spec.trigger.change_kinds !== null &&
      (spec.trigger.topic !== "app-data-changed" || spec.trigger.change_kinds.length === 0)) {
    return "Change kinds apply only to app-data-changed events.";
  }
  const budgetValues = Object.entries(spec.budget);
  if (budgetValues.some(([key, value]) => !Number.isInteger(value) || value < (key === "max_children" ? 0 : 1))) {
    return "Budget limits must be positive whole numbers.";
  }
  if (!Number.isInteger(spec.approval_ttl_seconds) || spec.approval_ttl_seconds < 1) {
    return "Approval expiry must be a positive whole number of seconds.";
  }
  if (spec.data_scope.kind === "all-resources") {
    return "Routines may use no resource scope or an exact list of resources.";
  }
  if (spec.data_scope.kind === "resources" &&
      (spec.data_scope.resource_ids.length === 0 || spec.data_scope.resource_ids.some((id) => !id.trim()))) {
    return "Enter at least one exact resource ID.";
  }
  return null;
}
