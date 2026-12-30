// Reads the exports of other assistants. A file is only taken apart here;
// nothing in it is run, fetched or sent anywhere.
import type { ChatImportOmissions, ChatImportSource } from "$lib/api";

export interface ImportedMessage {
  source_id: string;
  role: "user" | "assistant";
  created_at: string;
  text: string;
  /** Names of files that stay behind. */
  attachments: string[];
}

/** One conversation in the shape the host expects (`chat_import.rs`). */
export interface ImportedChat {
  source_id: string;
  title: string;
  created_at: string;
  updated_at: string;
  omitted: ChatImportOmissions;
  messages: ImportedMessage[];
}

export interface ChatExport {
  source: ChatImportSource;
  chats: ImportedChat[];
  /** Conversations that could not be read, by title. */
  unreadable: string[];
}

type Raw = Record<string, unknown>;

const MAX_NAME_CHARS = 200;
/** Larger files do not fit into one string in every browser. */
const MAX_JSON_BYTES = 400 * 1024 * 1024;

const isRaw = (value: unknown): value is Raw => typeof value === "object" && value !== null && !Array.isArray(value);
const string = (value: unknown): string => (typeof value === "string" ? value : "");
const list = (value: unknown): Raw[] => (Array.isArray(value) ? value.filter(isRaw) : []);
const oneLine = (value: string): string => value.replace(/\s+/g, " ").trim().slice(0, MAX_NAME_CHARS);

/** ChatGPT writes seconds, Claude ISO dates. */
function time(value: unknown): string | null {
  const date = new Date(typeof value === "number" ? value * 1000 : string(value));
  return Number.isNaN(date.getTime()) ? null : date.toISOString();
}

type Draft = Omit<ImportedMessage, "created_at"> & { created_at: string | null };

/** Fills in what an export leaves out. Returns null if there is nothing to show. */
function finished(raw: Raw, id: unknown, title: unknown, created: unknown, updated: unknown, drafts: Draft[], omitted: ChatImportOmissions): ImportedChat | null {
  const messages = drafts.filter((draft) => draft.text !== "" || draft.attachments.length > 0);
  if (!string(id)) throw new Error("the conversation has no ID");
  if (messages.length === 0) return null;
  const known = messages.map((message) => message.created_at).find((at) => at !== null);
  const createdAt = time(raw[created as string]) ?? known ?? new Date().toISOString();
  let last = createdAt;
  const dated = messages.map((message) => ({ ...message, created_at: (last = message.created_at ?? last) }));
  return {
    source_id: string(id),
    title: oneLine(string(title)) || oneLine(messages[0].text).slice(0, 60) || "Untitled chat",
    created_at: createdAt,
    updated_at: time(raw[updated as string]) ?? last,
    omitted,
    messages: dated,
  };
}

/** The messages from the start to `leaf`, following the parent of each. */
function branch<T>(leaf: string, nodes: Map<string, T>, parentOf: (node: T) => unknown): T[] {
  const path: T[] = [];
  const seen = new Set<string>();
  for (let id: unknown = leaf; typeof id === "string" && !seen.has(id); ) {
    const node = nodes.get(id);
    if (!node) break;
    seen.add(id);
    path.push(node);
    id = parentOf(node);
  }
  return path.reverse();
}

function fenced(code: string, language: string): string {
  const longest = Math.max(2, ...(code.match(/`+/g) ?? []).map((run) => run.length));
  const fence = "`".repeat(longest + 1);
  return `${fence}${language.replace(/[^\w+#.-]/g, "")}\n${code}\n${fence}`;
}

// --- ChatGPT --------------------------------------------------------------

/** ChatGPT marks sources with private characters and lists the links beside the text. */
function withSources(text: string, metadata: Raw): string {
  for (const reference of list(metadata.content_references)) {
    const mark = string(reference.matched_text);
    if (mark.trim() !== "" && /[\ue200-\ue206]/.test(mark)) text = text.replaceAll(mark, () => string(reference.alt));
  }
  return text.replace(/\ue200[^\ue201]*\ue201/g, "").replace(/[\ue200-\ue206]/g, "");
}

function chatgptText(content: Raw): string {
  if (content.content_type === "code") return fenced(string(content.text), string(content.language).replace("unknown", ""));
  const parts = Array.isArray(content.parts) ? content.parts : [content.text];
  return parts.map((part) => (isRaw(part) ? string(part.text) : string(part))).filter(Boolean).join("\n").trim();
}

function chatgptFiles(content: Raw, metadata: Raw): string[] {
  const files = list(metadata.attachments);
  const images = list(content.parts).map((part) => string(part.asset_pointer)).filter(Boolean);
  const unnamed = images.filter((pointer) => !files.some((file) => string(file.id) !== "" && pointer.includes(string(file.id))));
  return [...files.map((file) => oneLine(string(file.name)) || "file"), ...unnamed.map(() => "image")];
}

const CHATGPT_TEXT = ["text", "multimodal_text", "code"];

function chatgptChat(raw: Raw): ImportedChat | null {
  if (!isRaw(raw.mapping)) throw new Error("the conversation has no messages");
  const nodes = new Map(Object.entries(raw.mapping).filter((entry): entry is [string, Raw] => isRaw(entry[1])));
  const current = string(raw.current_node);
  // Without a current message, the newest end of the conversation.
  const leaf = nodes.has(current) ? current : [...nodes].findLast(([, node]) => list(node.children).length === 0 && !(Array.isArray(node.children) && node.children.length > 0))?.[0];
  const path = leaf ? branch(leaf, nodes, (node) => node.parent) : [];
  const omitted = { other_versions: 0, tool_steps: 0, other: 0 };
  const visible = new Set(path);
  for (const node of nodes.values()) {
    if (visible.has(node) || !isRaw(node.message) || !isRaw(node.message.author) || !isRaw(node.message.content)) continue;
    const role = node.message.author.role;
    if ((role === "user" || role === "assistant") && chatgptText(node.message.content) !== "") omitted.other_versions += 1;
  }
  const drafts: Draft[] = [];
  for (const { message } of path) {
    if (!isRaw(message) || !isRaw(message.author) || !isRaw(message.content)) continue;
    const { content } = message;
    const metadata = isRaw(message.metadata) ? message.metadata : {};
    const role = message.author.role;
    const text = chatgptText(content);
    const files = chatgptFiles(content, metadata);
    if (text === "" && files.length === 0) {
      if (list(content.thoughts).length > 0) omitted.other += 1;
      continue;
    }
    const draft = { source_id: string(message.id), created_at: time(message.create_time) };
    if (role === "tool" && files.length > 0 && metadata.is_visually_hidden_from_conversation !== true) {
      // A picture the assistant made comes from a tool.
      drafts.push({ ...draft, role: "assistant", text: "", attachments: files });
    } else if (role === "tool" || (role === "assistant" && string(message.recipient) !== "" && message.recipient !== "all")) {
      omitted.tool_steps += 1;
    } else if ((role !== "user" && role !== "assistant") || metadata.is_visually_hidden_from_conversation === true || !CHATGPT_TEXT.includes(string(content.content_type) || "text")) {
      omitted.other += 1;
    } else {
      drafts.push({ ...draft, role, text: withSources(text, metadata), attachments: files });
    }
  }
  return finished(raw, raw.conversation_id ?? raw.id, raw.title, "create_time", "update_time", drafts, omitted);
}

// --- Claude ---------------------------------------------------------------

function claudeMessage(raw: Raw, omitted: ChatImportOmissions): Draft | null {
  const role = raw.sender === "human" ? "user" : raw.sender === "assistant" ? "assistant" : null;
  if (role === null) {
    omitted.other += 1;
    return null;
  }
  const texts: string[] = [];
  for (const part of list(raw.content)) {
    const input = isRaw(part.input) ? part.input : {};
    if (part.type === "text") texts.push(string(part.text));
    else if (part.type === "tool_use" && part.name === "artifacts" && string(input.content) !== "") {
      // A document the assistant wrote beside the conversation.
      texts.push(`**${oneLine(string(input.title)) || "Document"}**\n\n${fenced(string(input.content), string(input.language))}`);
    } else if (part.type === "tool_use") omitted.tool_steps += 1;
    else if (part.type === "thinking") omitted.other += 1;
  }
  const text = texts.filter((part) => part.trim() !== "").join("\n\n").trim();
  return {
    source_id: string(raw.uuid),
    role,
    created_at: time(raw.created_at),
    text: text || (Array.isArray(raw.content) && raw.content.length > 0 ? "" : string(raw.text).trim()),
    attachments: [...list(raw.attachments), ...list(raw.files)].map((file) => oneLine(string(file.file_name)) || "file"),
  };
}

function claudeChat(raw: Raw): ImportedChat | null {
  const all = list(raw.chat_messages);
  const nodes = new Map(all.map((message) => [string(message.uuid), message]));
  const parentOf = (message: Raw) => string(message.parent_message_uuid);
  const parents = all.map(parentOf).filter((parent) => nodes.has(parent));
  // Older exports name no parents. Then the list is the conversation.
  const branched = new Set(parents).size < parents.length;
  const current = string(raw.current_leaf_message_uuid);
  const leaf = nodes.has(current) ? current : string(all.at(-1)?.uuid);
  const path = branched ? branch(leaf, nodes, parentOf) : all;
  const omitted = { other_versions: all.length - path.length, tool_steps: 0, other: 0 };
  const drafts = path.map((message) => claudeMessage(message, omitted)).filter((draft) => draft !== null);
  return finished(raw, raw.uuid, raw.name, "created_at", "updated_at", drafts, omitted);
}

// --- Files ----------------------------------------------------------------

function read(records: unknown[]): ChatExport {
  const source = records.some((record) => isRaw(record) && "mapping" in record) ? "chatgpt"
    : records.some((record) => isRaw(record) && "chat_messages" in record) ? "claude" : null;
  if (source === null) throw new Error("This file holds no chats from ChatGPT or Claude.");
  const chats: ImportedChat[] = [];
  const unreadable: string[] = [];
  for (const record of records) {
    try {
      if (!isRaw(record)) throw new Error("not a conversation");
      const chat = source === "chatgpt" ? chatgptChat(record) : claudeChat(record);
      if (chat?.messages.some((message) => message.source_id === "")) throw new Error("a message has no ID");
      // An opened conversation in which nobody wrote anything is not worth a word.
      if (chat) chats.push(chat);
    } catch {
      unreadable.push(isRaw(record) ? oneLine(string(record.title) || string(record.name)) || "Untitled chat" : "Untitled chat");
    }
  }
  return { source, chats: chats.toSorted((a, b) => b.updated_at.localeCompare(a.updated_at)), unreadable };
}

function parse(text: string): unknown[] {
  let data: unknown;
  try {
    data = JSON.parse(text);
  } catch {
    throw new Error("This file is damaged or is not an export.");
  }
  return Array.isArray(data) ? data : [data];
}

/** The JSON files with conversations in a ZIP. Large exports have several. */
async function unzipped(file: Blob): Promise<unknown[]> {
  const { BlobReader, TextWriter, ZipReader } = await import("@zip.js/zip.js/lib/zip-core-custom.js");
  // The page's content policy allows no workers.
  const zip = new ZipReader(new BlobReader(file), { useWebWorkers: false });
  try {
    const entries = (await zip.getEntries()).filter((entry) => !entry.directory && /(^|\/)conversations[^/]*\.json$/.test(entry.filename));
    if (entries.length === 0) throw new Error("This ZIP file has no conversations.json. Choose the file you got from ChatGPT or Claude.");
    if (entries.some((entry) => entry.uncompressedSize > MAX_JSON_BYTES)) throw tooLarge();
    const records: unknown[] = [];
    for (const entry of entries.toSorted((a, b) => a.filename.localeCompare(b.filename))) {
      if (!entry.directory) records.push(...parse(await entry.getData(new TextWriter())));
    }
    return records;
  } finally {
    await zip.close();
  }
}

const tooLarge = () => new Error("This export is too large to be read here.");

export async function readChatExport(file: File): Promise<ChatExport> {
  const start = new Uint8Array(await file.slice(0, 4).arrayBuffer());
  const isZip = start[0] === 0x50 && start[1] === 0x4b;
  if (isZip) return read(await unzipped(file));
  if (file.size > MAX_JSON_BYTES) throw tooLarge();
  return read(parse(await file.text()));
}
