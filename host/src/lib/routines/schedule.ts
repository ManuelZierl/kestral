import type { Routine, RoutineBudget, RoutineTrigger } from "$lib/routinesApi";
import { APP_DATA_CHANGED_TOPIC, TIME_UNITS } from "./constants";

/** A time in the owner's zone; the date only when it is not today. */
export function localTime(value: string | number | Date, now = new Date()): string {
  const at = new Date(value);
  const time = at.toLocaleTimeString(undefined, { hour: "2-digit", minute: "2-digit" });
  return at.toDateString() === now.toDateString()
    ? time
    : `${at.toLocaleDateString(undefined, { dateStyle: "medium" })} ${time}`;
}

/** The largest unit that states the duration exactly. */
export function splitSeconds(seconds: number): { count: number; unit: number } {
  const unit = [...TIME_UNITS].reverse().find((entry) => seconds % entry.seconds === 0) ?? TIME_UNITS[0];
  return { count: seconds / unit.seconds, unit: unit.seconds };
}

export function duration(seconds: number): string {
  const { count, unit } = splitSeconds(seconds);
  const name = TIME_UNITS.find((entry) => entry.seconds === unit)!.name;
  return count === 1 ? name : `${count} ${name}s`;
}

/** Schedules run in UTC; this converts a daily time the owner typed. */
export function dailyCron(localClock: string): string {
  const [hours, minutes] = localClock.split(":").map(Number);
  const at = new Date();
  at.setHours(hours, minutes, 0, 0);
  return `${at.getUTCMinutes()} ${at.getUTCHours()} * * *`;
}

/** The local clock time of a cron expression that runs once a day, else null. */
export function dailyClock(expression: string): string | null {
  const match = /^(\d{1,2}) (\d{1,2}) \* \* \*$/.exec(expression.trim());
  if (!match) return null;
  const at = new Date();
  at.setUTCHours(Number(match[2]), Number(match[1]), 0, 0);
  return [at.getHours(), at.getMinutes()].map((part) => String(part).padStart(2, "0")).join(":");
}

export function describeTrigger(trigger: RoutineTrigger, resourceName: (id: string) => string): string {
  if (trigger.kind === "interval") return `Every ${duration(trigger.seconds)}`;
  if (trigger.kind === "cron") {
    const clock = dailyClock(trigger.expression);
    return clock ? `Every day at ${clock}` : `Cron ${trigger.expression} (UTC)`;
  }
  if (trigger.topic !== APP_DATA_CHANGED_TOPIC) return `After each “${trigger.topic}” event`;
  const where = trigger.resource_ref ? resourceName(trigger.resource_ref) : "any watched data";
  return trigger.change_kinds?.join() === "created"
    ? `When a new file appears in ${where}`
    : `When ${where} changes`;
}

export function describeBudget(budget: RoutineBudget): string {
  return `At most ${budget.max_runs} ${budget.max_runs === 1 ? "run" : "runs"} per ${duration(budget.window_seconds)}`;
}

/** When a used-up run limit frees a slot, or null while one is free. */
export function budgetFreesAt(routine: Routine, now = Date.now()): number | null {
  const window = routine.spec.budget.window_seconds * 1000;
  const counted = (routine.starts ?? []).map((at) => Date.parse(at)).filter((at) => at > now - window).sort();
  if (counted.length < routine.spec.budget.max_runs) return null;
  return counted[counted.length - routine.spec.budget.max_runs] + window;
}
