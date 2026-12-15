// Export adapters shared by the dashboard (inlined at build time) and the
// backend (imported). They turn one parsed export file into normalized,
// source-attributed items and report every record they could not read.
// Adapters never contact a server; they only parse.

const MAX_TITLE_CHARS = 200;
const MAX_MESSAGE_CHARS = 200000;

export const NORMALIZED_FORMAT_VERSION = 1;
export const SOURCES = ["chatgpt", "claude", "gemini", "manual"];
export const ITEM_KINDS = ["conversation", "memory", "instructions"];
export const ROLES = ["user", "assistant", "system", "tool"];

function isObject(value) {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

function text(value) {
  return typeof value === "string" ? value : "";
}

function clip(value, max) {
  return value.length > max ? value.slice(0, max) : value;
}

function title(value, fallback) {
  const cleaned = text(value).replace(/\s+/g, " ").trim();
  return clip(cleaned || fallback, MAX_TITLE_CHARS);
}

// Accept epoch seconds (ChatGPT), epoch milliseconds, or an ISO-like string.
// Anything else becomes null instead of a guessed date.
export function isoTime(value) {
  if (value === null || value === undefined || value === "") return null;
  let date;
  if (typeof value === "number" && Number.isFinite(value)) {
    date = new Date(value < 1e11 ? value * 1000 : value);
  } else if (typeof value === "string") {
    date = new Date(value);
  } else {
    return null;
  }
  return Number.isNaN(date.getTime()) ? null : date.toISOString();
}

function failure(index, sourceId, reason) {
  return { index, source_id: sourceId === undefined || sourceId === null ? null : String(sourceId), reason };
}

function message({ sourceId, parentId, role, authorName, createdAt, body, attachments }) {
  return {
    source_id: String(sourceId),
    parent_id: parentId === null || parentId === undefined ? null : String(parentId),
    role,
    author_name: authorName ? clip(String(authorName), MAX_TITLE_CHARS) : null,
    created_at: createdAt,
    text: clip(body, MAX_MESSAGE_CHARS),
    attachments,
  };
}

function conversation({ source, sourceId, name, createdAt, updatedAt, messages, branchMessages }) {
  if (messages.length === 0) throw new Error("conversation has no readable messages");
  return {
    kind: "conversation",
    source,
    source_id: String(sourceId),
    title: title(name, "Untitled conversation"),
    created_at: createdAt,
    updated_at: updatedAt,
    messages,
    omitted_branch_messages: branchMessages,
  };
}

// --- ChatGPT conversations.json ------------------------------------------

function chatgptParts(content) {
  const attachments = [];
  const pieces = [];
  if (!isObject(content)) return { body: "", attachments };
  if (Array.isArray(content.parts)) {
    for (const part of content.parts) {
      if (typeof part === "string") {
        pieces.push(part);
      } else if (isObject(part)) {
        if (typeof part.text === "string") pieces.push(part.text);
        if (typeof part.asset_pointer === "string") {
          attachments.push({ name: text(part.asset_pointer), kind: text(part.content_type) || "asset", source_id: text(part.asset_pointer) || null });
        }
      }
    }
  } else if (typeof content.text === "string") {
    pieces.push(content.text);
  } else if (typeof content.result === "string") {
    pieces.push(content.result);
  }
  return { body: pieces.join("\n").trim(), attachments };
}

function chatgptAttachments(metadata) {
  if (!isObject(metadata) || !Array.isArray(metadata.attachments)) return [];
  return metadata.attachments
    .filter(isObject)
    .map((item) => ({ name: title(item.name, "attachment"), kind: text(item.mime_type) || "file", source_id: item.id ? String(item.id) : null }));
}

function chatgptConversation(raw) {
  if (!isObject(raw) || !isObject(raw.mapping)) throw new Error("missing mapping");
  const sourceId = raw.conversation_id ?? raw.id;
  if (typeof sourceId !== "string" || sourceId === "") throw new Error("missing conversation id");
  const nodes = raw.mapping;
  // Follow the visible branch from current_node to the root. Edited prompts
  // create sibling branches; those are counted, not silently merged.
  let cursor = typeof raw.current_node === "string" && nodes[raw.current_node] ? raw.current_node : null;
  if (cursor === null) {
    const leaves = Object.keys(nodes).filter((id) => isObject(nodes[id]) && (!Array.isArray(nodes[id].children) || nodes[id].children.length === 0));
    cursor = leaves.length > 0 ? leaves[leaves.length - 1] : null;
  }
  const path = [];
  const seen = new Set();
  while (cursor !== null && cursor !== undefined && !seen.has(cursor)) {
    seen.add(cursor);
    const node = nodes[cursor];
    if (!isObject(node)) break;
    path.push(node);
    cursor = typeof node.parent === "string" ? node.parent : null;
  }
  path.reverse();
  const messages = [];
  let parent = null;
  for (const node of path) {
    const entry = node.message;
    if (!isObject(entry) || !isObject(entry.author)) continue;
    const role = text(entry.author.role);
    if (!ROLES.includes(role) || role === "system") continue;
    if (isObject(entry.metadata) && entry.metadata.is_visually_hidden_from_conversation === true) continue;
    const { body, attachments } = chatgptParts(entry.content);
    const allAttachments = [...attachments, ...chatgptAttachments(entry.metadata)];
    if (body === "" && allAttachments.length === 0) continue;
    const id = entry.id ?? node.id;
    messages.push(message({ sourceId: id, parentId: parent, role, authorName: entry.author.name, createdAt: isoTime(entry.create_time), body, attachments: allAttachments }));
    parent = String(id);
  }
  const counted = Object.values(nodes).filter((node) => isObject(node) && isObject(node.message)).length;
  return conversation({
    source: "chatgpt",
    sourceId,
    name: raw.title,
    createdAt: isoTime(raw.create_time),
    updatedAt: isoTime(raw.update_time),
    messages,
    branchMessages: Math.max(0, counted - path.filter((node) => isObject(node.message)).length),
  });
}

// --- Claude conversations.json -------------------------------------------

function claudeBody(raw) {
  if (Array.isArray(raw.content)) {
    const parts = raw.content.filter(isObject).map((part) => (part.type === "text" ? text(part.text) : "")).filter(Boolean);
    if (parts.length > 0) return parts.join("\n").trim();
  }
  return text(raw.text).trim();
}

function claudeAttachments(raw) {
  const items = [];
  for (const key of ["attachments", "files"]) {
    if (!Array.isArray(raw[key])) continue;
    for (const item of raw[key].filter(isObject)) {
      items.push({ name: title(item.file_name, "attachment"), kind: text(item.file_type) || "file", source_id: item.uuid ? String(item.uuid) : null });
    }
  }
  return items;
}

function claudeConversation(raw) {
  if (!isObject(raw) || !Array.isArray(raw.chat_messages)) throw new Error("missing chat_messages");
  if (typeof raw.uuid !== "string" || raw.uuid === "") throw new Error("missing conversation uuid");
  const messages = [];
  let previous = null;
  for (const item of raw.chat_messages) {
    if (!isObject(item) || typeof item.uuid !== "string") continue;
    const role = item.sender === "human" ? "user" : item.sender === "assistant" ? "assistant" : null;
    if (role === null) continue;
    const body = claudeBody(item);
    const attachments = claudeAttachments(item);
    if (body === "" && attachments.length === 0) continue;
    const parentId = typeof item.parent_message_uuid === "string" ? item.parent_message_uuid : previous;
    messages.push(message({ sourceId: item.uuid, parentId, role, authorName: null, createdAt: isoTime(item.created_at), body, attachments }));
    previous = item.uuid;
  }
  return conversation({ source: "claude", sourceId: raw.uuid, name: raw.name, createdAt: isoTime(raw.created_at), updatedAt: isoTime(raw.updated_at), messages, branchMessages: 0 });
}

function claudeProject(raw) {
  if (!isObject(raw) || typeof raw.uuid !== "string") throw new Error("missing project uuid");
  const instructions = text(raw.prompt_template).trim();
  const description = text(raw.description).trim();
  const body = [description && `Project description: ${description}`, instructions && `Project instructions: ${instructions}`].filter(Boolean).join("\n\n");
  if (body === "") throw new Error("project has no description or instructions");
  return {
    kind: "instructions",
    source: "claude",
    source_id: `project:${raw.uuid}`,
    title: title(raw.name, "Claude project"),
    created_at: isoTime(raw.created_at),
    updated_at: isoTime(raw.updated_at ?? raw.created_at),
    text: clip(body, MAX_MESSAGE_CHARS),
  };
}

// --- Gemini (Google Takeout "Gemini Apps" My Activity) -----------------------

function stripHtml(value) {
  return value
    .replace(/<br\s*\/?>/gi, "\n")
    .replace(/<\/(p|div|li|h[1-6])>/gi, "\n")
    .replace(/<[^>]*>/g, "")
    .replace(/&nbsp;/g, " ")
    .replace(/&lt;/g, "<")
    .replace(/&gt;/g, ">")
    .replace(/&quot;/g, "\"")
    .replace(/&#39;/g, "'")
    .replace(/&amp;/g, "&")
    .replace(/\n{3,}/g, "\n\n")
    .trim();
}

function geminiActivity(raw) {
  if (!isObject(raw) || typeof raw.time !== "string") throw new Error("missing activity time");
  const prompt = text(raw.title).replace(/^Prompted\s+/, "").trim();
  if (prompt === "") throw new Error("activity has no prompt");
  const response = Array.isArray(raw.safeHtmlItem)
    ? raw.safeHtmlItem.filter(isObject).map((item) => stripHtml(text(item.html))).filter(Boolean).join("\n\n")
    : "";
  const createdAt = isoTime(raw.time);
  if (createdAt === null) throw new Error("invalid activity time");
  // Takeout activity has no conversation identity. The prompt time plus text is
  // the most stable identity available; it is documented as such.
  const sourceId = `activity:${createdAt}:${fingerprint(prompt)}`;
  const messages = [message({ sourceId: `${sourceId}:prompt`, parentId: null, role: "user", authorName: null, createdAt, body: clip(prompt, MAX_MESSAGE_CHARS), attachments: [] })];
  if (response !== "") {
    messages.push(message({ sourceId: `${sourceId}:response`, parentId: `${sourceId}:prompt`, role: "assistant", authorName: null, createdAt, body: response, attachments: [] }));
  }
  return conversation({ source: "gemini", sourceId, name: prompt, createdAt, updatedAt: createdAt, messages, branchMessages: 0 });
}

// --- Plain memory/instruction text (any provider) --------------------------

function manualLines(textValue, source, kind) {
  const lines = textValue.split(/\r?\n/).map((line) => line.replace(/^\s*(?:[-*•]|\d+[.)])\s+/, "").trim()).filter(Boolean);
  if (kind === "instructions") {
    const body = lines.join("\n");
    if (body === "") return { items: [], failures: [failure(0, null, "instruction text is empty")] };
    return { items: [{ kind, source, source_id: `instructions:${fingerprint(body)}`, title: `${sourceLabel(source)} custom instructions`, created_at: null, updated_at: null, text: clip(body, MAX_MESSAGE_CHARS) }], failures: [] };
  }
  return {
    items: lines.map((line) => ({ kind: "memory", source, source_id: `memory:${fingerprint(line)}`, title: title(line, "Saved memory"), created_at: null, updated_at: null, text: clip(line, MAX_MESSAGE_CHARS) })),
    failures: [],
  };
}

// FNV-1a over UTF-16 code units: a small, dependency-free stable identity for
// sources that carry none. It is not a security digest.
export function fingerprint(value) {
  let hash = 0x811c9dc5;
  for (let index = 0; index < value.length; index += 1) {
    hash ^= value.charCodeAt(index);
    hash = Math.imul(hash, 0x01000193) >>> 0;
  }
  return hash.toString(16).padStart(8, "0");
}

export function sourceLabel(source) {
  return { chatgpt: "ChatGPT", claude: "Claude", gemini: "Gemini", manual: "Manual" }[source] ?? source;
}

function eachRecord(records, read) {
  const items = [];
  const failures = [];
  records.forEach((record, index) => {
    try {
      items.push(read(record));
    } catch (error) {
      const id = isObject(record) ? record.conversation_id ?? record.id ?? record.uuid ?? null : null;
      failures.push(failure(index, id, error instanceof Error ? error.message : String(error)));
    }
  });
  return { items, failures };
}

export const FORMATS = {
  "chatgpt-conversations": {
    label: "ChatGPT conversations.json",
    detect: (data) => Array.isArray(data) && data.some((item) => isObject(item) && isObject(item.mapping)),
    read: (data) => eachRecord(data, chatgptConversation),
  },
  "claude-conversations": {
    label: "Claude conversations.json",
    detect: (data) => Array.isArray(data) && data.some((item) => isObject(item) && Array.isArray(item.chat_messages)),
    read: (data) => eachRecord(data, claudeConversation),
  },
  "claude-projects": {
    label: "Claude projects.json (project instructions)",
    detect: (data) => Array.isArray(data) && data.some((item) => isObject(item) && "prompt_template" in item && typeof item.uuid === "string"),
    read: (data) => eachRecord(data, claudeProject),
  },
  "gemini-activity": {
    label: "Gemini Apps activity (Google Takeout MyActivity.json)",
    detect: (data) => Array.isArray(data) && data.some((item) => isObject(item) && typeof item.header === "string" && /gemini|bard/i.test(item.header)),
    read: (data) => eachRecord(data, geminiActivity),
  },
};

export const TEXT_FORMATS = {
  "memory-text": { label: "Saved memories (one per line)", kind: "memory" },
  "instructions-text": { label: "Custom instructions text", kind: "instructions" },
};

export function detectFormat(data) {
  for (const [name, format] of Object.entries(FORMATS)) {
    if (format.detect(data)) return name;
  }
  return null;
}

// Parse one JSON export. Unsupported shapes are refused as a whole; malformed
// records inside a supported file are reported individually so valid records
// are never lost to one bad entry.
export function readJsonExport(data, formatName = detectFormat(data)) {
  if (formatName === null || !FORMATS[formatName]) {
    return { format: null, items: [], failures: [failure(0, null, "unsupported export format: expected ChatGPT, Claude, or Gemini JSON")] };
  }
  if (!Array.isArray(data)) {
    return { format: formatName, items: [], failures: [failure(0, null, "export root must be a JSON array")] };
  }
  const { items, failures } = FORMATS[formatName].read(data);
  return { format: formatName, items: dedupeItems(items, failures), failures };
}

export function readTextExport(value, formatName, source) {
  const format = TEXT_FORMATS[formatName];
  if (!format) return { format: null, items: [], failures: [failure(0, null, "unsupported text format")] };
  if (!SOURCES.includes(source)) return { format: formatName, items: [], failures: [failure(0, null, `unknown source '${source}'`)] };
  const { items, failures } = manualLines(text(value), source, format.kind);
  return { format: formatName, items: dedupeItems(items, failures), failures };
}

function dedupeItems(items, failures) {
  const seen = new Set();
  const unique = [];
  items.forEach((item, index) => {
    const key = `${item.source}:${item.kind}:${item.source_id}`;
    if (seen.has(key)) {
      failures.push(failure(index, item.source_id, "duplicate record in this export; first occurrence kept"));
      return;
    }
    seen.add(key);
    unique.push(item);
  });
  return unique;
}

export function summarize(items) {
  const times = items.flatMap((item) => [item.created_at, item.updated_at]).filter(Boolean).sort();
  return {
    conversations: items.filter((item) => item.kind === "conversation").length,
    memories: items.filter((item) => item.kind === "memory").length,
    instructions: items.filter((item) => item.kind === "instructions").length,
    messages: items.reduce((total, item) => total + (item.kind === "conversation" ? item.messages.length : 0), 0),
    attachments: items.reduce((total, item) => total + (item.kind === "conversation" ? item.messages.reduce((sum, entry) => sum + entry.attachments.length, 0) : 0), 0),
    earliest: times[0] ?? null,
    latest: times[times.length - 1] ?? null,
  };
}

function optionalString(value) {
  return value === undefined || value === null || typeof value === "string";
}

// Validate one normalized item at the backend boundary. Returns an error
// string, or null when the item is acceptable.
export function validateItem(item) {
  if (!isObject(item)) return "item must be an object";
  if (!ITEM_KINDS.includes(item.kind)) return "unknown item kind";
  if (!SOURCES.includes(item.source)) return "unknown source";
  if (typeof item.source_id !== "string" || item.source_id.length < 1 || item.source_id.length > 512) return "invalid source_id";
  if (typeof item.title !== "string" || item.title.length > MAX_TITLE_CHARS) return "invalid title";
  for (const key of ["created_at", "updated_at"]) {
    if (item[key] !== null && (typeof item[key] !== "string" || isoTime(item[key]) === null)) return `invalid ${key}`;
  }
  if (item.kind === "conversation") {
    if (!Array.isArray(item.messages)) return "conversation messages must be an array";
    if (item.messages.length === 0) return "conversation has no readable messages";
    for (const entry of item.messages) {
      if (!isObject(entry) || !ROLES.includes(entry.role) || typeof entry.text !== "string" || typeof entry.source_id !== "string") return "invalid message";
      if (!optionalString(entry.author_name)) return "invalid message author_name";
      if (entry.created_at !== null && isoTime(entry.created_at) === null) return "invalid message created_at";
      if (!Array.isArray(entry.attachments)) return "invalid message attachments";
      for (const attachment of entry.attachments) {
        if (!isObject(attachment) || !optionalString(attachment.name) || !optionalString(attachment.kind)) return "invalid message attachment";
      }
    }
    if (item.omitted_branch_messages !== undefined && !(Number.isInteger(item.omitted_branch_messages) && item.omitted_branch_messages >= 0)) {
      return "invalid omitted_branch_messages";
    }
    return null;
  }
  if (typeof item.text !== "string" || item.text.trim() === "") return "memory text is empty";
  return null;
}
