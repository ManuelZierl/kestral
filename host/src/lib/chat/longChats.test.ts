import { describe, expect, it } from "vitest";
import type { ChatContextView, ChatThread } from "$lib/api";
import { NOTHING } from "$lib/usage/usageModel";
import { notSentText, roughTokens, tooLongText } from "./longChats";

const context: ChatContextView = {
  model: "small", mode: "newest", context_window: 8_000, reply_tokens: 2_000, other_tokens: 1_000, history_tokens: 3_000, messages: 40,
  billing: "local", budget: null, usage: NOTHING,
  history: { first_message_id: "m", sent: 10, pinned: [], summarized: 0, summary_digest: null, left_out: 30 },
};
const thread = { history: undefined } as ChatThread;
const failed = { history: { mode: null, pinned: [], summary: null, problem: "The model took too long." } } as unknown as ChatThread;

describe("long chats", () => {
  it("counts letters of other scripts higher", () => {
    expect(roughTokens("a".repeat(400))).toBe(100);
    expect(roughTokens("語".repeat(400))).toBeGreaterThan(300);
  });

  it("says what the model gets of older messages", () => {
    expect(notSentText({ ...context, history: null }, thread)).toBeNull();
    expect(notSentText(context, thread)).toContain("no longer gets");
    expect(notSentText({ ...context, mode: "everything" }, thread)).toContain("no longer fit into small");
    expect(notSentText({ ...context, mode: "summary" }, thread)).toContain("With your next message");
    expect(notSentText({ ...context, mode: "summary", history: { ...context.history!, left_out: 0 } }, thread)).toContain("as a summary");
    expect(notSentText({ ...context, mode: "summary" }, failed)).toContain("The model took too long.");
    // The failure of a summary nobody wants any more does not matter.
    expect(notSentText(context, failed)).toContain("no longer gets");
  });

  it("warns only when the size of the model is known", () => {
    const long = "word ".repeat(5_000);
    expect(tooLongText("Hello", context)).toBeNull();
    expect(tooLongText(long, { ...context, context_window: 0 })).toBeNull();
    expect(tooLongText(long, null)).toBeNull();
    expect(tooLongText(long, context)).toContain("has room for about 5,000");
  });
});
