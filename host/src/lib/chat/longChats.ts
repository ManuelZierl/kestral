import type { ChatContextView, ChatThread, LongChats } from "$lib/api";

export const LONG_CHAT_MODES: { value: LongChats; label: string; description: string }[] = [
  { value: "newest", label: "Newest messages only", description: "Older messages stay behind. Pinned ones still go along." },
  { value: "summary", label: "Newest messages and a summary", description: "The selected model summarizes older messages. That uses extra tokens." },
  { value: "everything", label: "As much as the model takes", description: "Every message uses more tokens and takes longer." },
];

const NUMBERS = new Intl.NumberFormat(undefined, { maximumSignificantDigits: 2 });

/** An estimate, without digits that mean nothing. */
export const about = (tokens: number) => NUMBERS.format(tokens);
export const exact = (tokens: number) => tokens.toLocaleString();

/** About how many tokens a text takes; the host counts more exactly. */
export function roughTokens(text: string): number {
  const other = text.replace(/[\0-\x7f]/g, "").length;
  return Math.ceil((text.length - other) / 4 + other * 0.8);
}

/** What the model gets of the messages above the first one sent in full. */
export function notSentText(context: ChatContextView, thread: ChatThread): string | null {
  const history = context.history;
  if (!history) return null;
  if (context.mode === "summary" && thread.history?.problem) return `The summary could not be updated: ${thread.history.problem}`;
  if (context.mode === "summary") {
    return history.left_out > 0
      ? "With your next message, the messages above are summarized for the model."
      : "The model gets the messages above as a summary.";
  }
  return context.mode === "everything" && context.context_window > 0
    ? `The messages above no longer fit into ${context.model}.`
    : "The model no longer gets the messages above.";
}

/** Why a draft may be refused, or nothing. */
export function tooLongText(draft: string, context: ChatContextView | null): string | null {
  if (!context || context.context_window === 0) return null;
  const size = roughTokens(draft);
  const room = context.context_window - context.other_tokens - context.reply_tokens;
  if (size <= Math.max(room, 0) || size < 500) return null;
  return `This message is about ${about(size)} tokens long. ${context.model} has room for about ${about(Math.max(room, 0))}. Shorten it, or choose a model that takes more.`;
}
