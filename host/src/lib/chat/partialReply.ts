import type { ChatMessageView } from "$lib/api";

/** How the host opens the explanation it stores behind a reply that stopped
 * part-way (`keep_partial_reply` in the host). */
const INCOMPLETE_PREFIX = "The reply above is incomplete.";

/** Whether `messages[index]` explains why the reply right before it stopped. */
export function isIncompleteReplyNote(messages: ChatMessageView[], index: number): boolean {
  const note = messages[index];
  const reply = messages[index - 1];
  return (
    note?.role === "assistant" &&
    reply?.role === "assistant" &&
    (note.status === "failed" || note.status === "cancelled") &&
    reply.status === note.status &&
    reply.run_id === note.run_id &&
    note.text.startsWith(INCOMPLETE_PREFIX)
  );
}

/** The explanation to show as part of the kept reply at `index`, if any. */
export function incompleteReplyNote(messages: ChatMessageView[], index: number): string | null {
  return isIncompleteReplyNote(messages, index + 1) ? messages[index + 1].text : null;
}

/** The host's notice that the model stopped at a length limit. */
export function isCutOffNote(message: ChatMessageView): boolean {
  return message.role === "system" && message.text.startsWith("This reply was cut off");
}
