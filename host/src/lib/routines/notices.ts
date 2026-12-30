import type { Notice, NoticeEvent } from "$lib/routinesApi";
import { localTime } from "./schedule";

export const NOTICE_EVENTS: [NoticeEvent, string][] = [
  ["completed", "finishes"],
  ["failed", "fails or pauses"],
  ["approval-needed", "needs approval"],
];

const SUBJECTS: Record<NoticeEvent, string> = {
  completed: "Finished",
  failed: "Failed or paused",
  "approval-needed": "Approval needed",
};

/** What is known about one notification. "Accepted" never means "seen". */
export function describeNotice(notice: Notice, appName: string): string {
  const { state } = notice;
  const subject = SUBJECTS[notice.event];
  if (state.kind === "accepted") return `${subject}: ${state.detail} (${appName})`;
  if (state.kind === "not-sent") return `${subject}: not sent. ${state.reason}`;
  return state.problem
    ? `${subject}: ${appName} tries again at ${localTime(state.next_at)}. ${state.problem}`
    : `${subject}: being sent by ${appName}`;
}
