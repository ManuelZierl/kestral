import { describe, expect, it } from "vitest";
import type { ChatMessageView } from "$lib/api";
import { incompleteReplyNote, isIncompleteReplyNote } from "./partialReply";

const reply = (text: string, status: ChatMessageView["status"] = "cancelled") =>
  ({ id: text, role: "assistant", text, status, run_id: "run-1", artifact_ids: [] }) as unknown as ChatMessageView;

describe("a reply that stopped part-way", () => {
  it("carries its explanation instead of showing it as a second reply", () => {
    const messages = [reply("tok0 tok1"), reply("The reply above is incomplete. Request cancelled.")];

    expect(incompleteReplyNote(messages, 0)).toBe(messages[1].text);
    expect(isIncompleteReplyNote(messages, 1)).toBe(true);
    expect(isIncompleteReplyNote(messages, 0)).toBe(false);
  });

  it("leaves unrelated replies apart", () => {
    const messages = [reply("done", "completed"), reply("The reply above is incomplete. Request cancelled.")];

    expect(incompleteReplyNote(messages, 0)).toBeNull();
    expect(incompleteReplyNote([reply("Request cancelled.")], 0)).toBeNull();
  });
});
