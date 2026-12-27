import { CommandError, isKernelBusy } from "$lib/commandError";
import type { ChatThread, ChatThreadSummary } from "$lib/api";

export interface ChatWorkspaceState {
  activeThreadId: string | null;
  threadSummaries: ChatThreadSummary[];
}

export function deleteThreadAndChooseNext(
  state: ChatWorkspaceState,
  deletedThreadId: string,
): ChatWorkspaceState {
  const threadSummaries = state.threadSummaries.filter((thread) => thread.id !== deletedThreadId);
  const activeThreadId =
    state.activeThreadId === deletedThreadId ? (threadSummaries[0]?.id ?? null) : state.activeThreadId;
  return { activeThreadId, threadSummaries };
}

export function upsertThreadSummary(
  threadSummaries: ChatThreadSummary[],
  thread: ChatThread,
): ChatThreadSummary[] {
  const nextSummary: ChatThreadSummary = {
    id: thread.id,
    title: thread.title,
    created_at: thread.created_at,
    updated_at: thread.updated_at,
    message_count: thread.messages.length,
    identity_id: thread.identity_id,
  };
  return sortByLatest([nextSummary, ...threadSummaries.filter((item) => item.id !== thread.id)]);
}

/// Rename locally with the same reordering the backend will apply (it bumps
/// `updated_at`), so the list moves once now instead of jumping again when
/// the next poll returns the authoritative timestamp.
export function renameThreadSummary(
  threadSummaries: ChatThreadSummary[],
  threadId: string,
  title: string,
  renamedAt: string,
): ChatThreadSummary[] {
  return sortByLatest(
    threadSummaries.map((thread) =>
      thread.id === threadId ? { ...thread, title, updated_at: renamedAt } : thread,
    ),
  );
}

function sortByLatest(threadSummaries: ChatThreadSummary[]): ChatThreadSummary[] {
  return [...threadSummaries].sort((left, right) => right.updated_at.localeCompare(left.updated_at));
}

/// A send whose outcome only the host could tell. The message is for the owner.
export class ChatSendOutcomeError extends Error {
  constructor(readonly outcome: "unreceived" | "cancelled", message: string) {
    super(message);
  }
}

export const unreceivedSend = (textRestored: boolean) => new ChatSendOutcomeError(
  "unreceived",
  textRestored
    ? "Kestral did not receive your last message. Its text is back in the composer."
    : "Kestral did not accept your last message in this chat. If it is not in the composer, enter it again.",
);

export type ChatThreadAction =
  | "create"
  | "open"
  | "rename"
  | "delete"
  | "send"
  | "cancel"
  | "profile"
  | "model-profile"
  | "engine";

export function describeChatActionError(action: ChatThreadAction, error: unknown): string {
  const failure =
    action === "create"
      ? "Couldn't create a new chat."
      : action === "open"
        ? "Couldn't open that chat."
        : action === "rename"
          ? "Couldn't rename the chat."
          : action === "delete"
            ? "Couldn't delete the chat."
            : action === "cancel"
              ? "Couldn't stop the reply."
              : action === "profile"
                ? "Couldn't change the assistant profile."
                : action === "model-profile"
                  ? "Couldn't change the model profile."
                : action === "engine"
                  ? "Couldn't change the agent engine."
                  : "Couldn't send your message.";
  if (isKernelBusy(error)) return `${failure} The host is busy — try again.`;
  // A rejected command carries the host's own explanation. Anything else, such
  // as a lost connection, has none worth showing.
  const reason = error instanceof CommandError ? error.message : typeof error === "string" ? error : "";
  if (!reason) return `${failure} Try again.`;
  const sentence = reason.charAt(0).toUpperCase() + reason.slice(1);
  return `${failure} ${/[.!?]$/.test(sentence) ? sentence : `${sentence}.`}`;
}
