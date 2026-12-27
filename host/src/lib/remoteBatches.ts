import type { ChromeRequest } from "./api";

type RemoteEvent = { sequence: number; event: string; payload: unknown };
export interface RemoteEventBatch {
  instance_id: string;
  oldest_sequence: number;
  next_sequence: number;
  events: RemoteEvent[];
}
export interface RemoteApprovalBatch {
  instance_id: string;
  requests: Array<{ request_id: number; expires_at: string; kind: ChromeRequest["kind"]; prompt: Record<string, unknown>; facts?: Record<string, unknown> }>;
}

function object(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}
function sequence(value: unknown): value is number {
  return typeof value === "number" && Number.isSafeInteger(value) && value >= 0;
}

// Check the complete envelope before listeners see any part of the batch.
// Holes are valid: bounded retention can evict individual stream events.
export function eventBatch(value: unknown): RemoteEventBatch {
  if (!object(value) || typeof value.instance_id !== "string" || !value.instance_id ||
      !sequence(value.oldest_sequence) || !sequence(value.next_sequence) ||
      value.oldest_sequence > value.next_sequence || !Array.isArray(value.events)) {
    throw new Error("Invalid remote event batch");
  }
  const events: RemoteEvent[] = [];
  let minimum = value.oldest_sequence;
  for (const event of value.events) {
    if (!object(event) || !sequence(event.sequence) || event.sequence < minimum ||
        event.sequence >= value.next_sequence || typeof event.event !== "string" ||
        !event.event || !("payload" in event)) {
      throw new Error("Invalid remote event");
    }
    minimum = event.sequence + 1;
    events.push({ sequence: event.sequence, event: event.event, payload: event.payload });
  }
  return { instance_id: value.instance_id, oldest_sequence: value.oldest_sequence, next_sequence: value.next_sequence, events };
}

export function approvalBatch(value: unknown): RemoteApprovalBatch {
  if (!object(value) || typeof value.instance_id !== "string" || !value.instance_id || !Array.isArray(value.requests)) {
    throw new Error("Invalid remote approval batch");
  }
  const requests: RemoteApprovalBatch["requests"] = [];
  for (const row of value.requests) {
    if (!object(row) || !sequence(row.request_id) || !object(row.prompt) || typeof row.expires_at !== "string" ||
        (row.kind !== "grant-issuance" && row.kind !== "capability-approval" &&
         row.kind !== "event-subscription" && row.kind !== "install-approval")) {
      throw new Error("Invalid remote approval envelope");
    }
    requests.push({ request_id: row.request_id, expires_at: row.expires_at, kind: row.kind, prompt: row.prompt,
      ...(object(row.facts) ? { facts: row.facts } : {}) });
  }
  return { instance_id: value.instance_id, requests };
}
