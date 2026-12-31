import { finishChatImport, putChatImportPart, type ChatImportRequest, type ChatImportResult, type ChatImportView } from "$lib/api";
import type { ImportedChat } from "./exports";

/** Leaves room for escaping within one request to the host. */
const PART_CHARS = 100_000;

/** Whether two imports hold the same conversation in the same state. */
const stateOf = (sourceId: string, messages: number, lastMessage: string) => JSON.stringify([sourceId, messages, lastMessage]);

export type ChatState = "new" | "present" | "changed";

/** Compares the chats of a file with what was imported from the same source. */
export function knownChats(imports: ChatImportView[], source: string): (chat: ImportedChat) => ChatState {
  const chats = imports.filter((entry) => entry.source === source).flatMap((entry) => entry.chats);
  const states = new Set(chats.map((chat) => stateOf(chat.source_id, chat.message_count, chat.last_message_id)));
  const ids = new Set(chats.map((chat) => chat.source_id));
  return (chat) => {
    if (states.has(stateOf(chat.source_id, chat.messages.length, chat.messages.at(-1)!.source_id))) return "present";
    return ids.has(chat.source_id) ? "changed" : "new";
  };
}

/** Splits text without tearing apart a character that needs two units. */
export function textParts(text: string, size = PART_CHARS): string[] {
  const parts: string[] = [];
  for (let start = 0; start < text.length; ) {
    let end = Math.min(start + size, text.length);
    const last = text.charCodeAt(end - 1);
    if (end < text.length && last >= 0xd800 && last <= 0xdbff) end -= 1;
    parts.push(text.slice(start, end));
    start = end;
  }
  return parts;
}

/** Hands the chosen chats to the host, which adds all of them or none. */
export async function importChats(request: Omit<ChatImportRequest, "import_id">, chats: ImportedChat[], onProgress: (share: number) => void): Promise<ChatImportResult> {
  const import_id = crypto.randomUUID();
  // Halves of a character cannot be stored as UTF-8.
  const parts = textParts(JSON.stringify(chats, (_, value) => (typeof value === "string" ? value.replace(/\p{Cs}/gu, "\ufffd") : value)));
  for (const [index, text] of parts.entries()) {
    onProgress(index / parts.length);
    await putChatImportPart({ import_id, index, text });
  }
  onProgress(1);
  return finishChatImport({ ...request, import_id });
}
