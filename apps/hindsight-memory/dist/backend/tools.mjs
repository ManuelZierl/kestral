// The single source of truth for this app's capabilities. The build writes
// these declarations into dist/app.json and the MCP server advertises the
// same names and input schemas, so the manifest and backend cannot drift.

const NAMESPACE = { type: "string", pattern: "^[a-z0-9][a-z0-9-]{0,47}$" };
// Ordinary Chat threads act as `chat`; a named identity acts as its own
// `identity.<uuid>` kernel principal.
export const PRINCIPAL_PATTERN = "^(chat|identity\\.[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12})$";
// `sync_thread` and `set_thread_policy` take the principal Kestral states in
// Chat's `thread-principal-actions` context; the card passes it on unchanged.
const PRINCIPAL = { type: "string", pattern: PRINCIPAL_PATTERN };
const BANK_ID = { type: "string", pattern: "^[A-Za-z0-9][A-Za-z0-9_.-]{0,127}$" };
const THREAD_ID = { type: "string", minLength: 1, maxLength: 256 };
const CHAT_THREAD_ID = { ...THREAD_ID, "x-kestral-host-input": "current-chat-thread-id" };
const DOCUMENT_ID = { type: "string", minLength: 1, maxLength: 256 };
const MEMORY_ID = { type: "string", minLength: 1, maxLength: 128 };
// Hindsight sets no limit, and a memory whose text did not fit could never be
// forgotten, so only the host's own input limit applies.
const STORED_TEXT = { type: "string" };
const ARTIFACT_ID = { type: "string", minLength: 1, maxLength: 128 };
const QUERY = { type: "string", minLength: 1, maxLength: 2000 };
const SCALAR = { type: ["string", "number", "integer", "boolean"] };

function strict(properties, required = []) {
  return { type: "object", additionalProperties: false, required, properties };
}

// Kestral's scoped memory contract (v1): the host scopes each call to the
// exact `memory-ns:<namespace>` resource (plus the artifact for put), so a
// grant covers only the namespaces it names. The host adds `_kestral` with
// the calling principal and Run before the backend sees the call.
function scopedMemory(properties, required) {
  return { ...strict({ namespace: NAMESPACE, ...properties }, ["namespace", ...required]), "x-kestral-memory-v1": true };
}

const CHAT_MESSAGE = strict(
  {
    message_id: { type: "string", minLength: 1, maxLength: 256 },
    sequence: { type: "integer", minimum: 0 },
    role: { enum: ["user", "assistant"] },
    text: { type: "string", maxLength: 20000 },
    created_at: { type: "string", maxLength: 64 },
  },
  ["message_id", "sequence", "role", "text", "created_at"],
);

export const TOOLS = [
  {
    name: "status",
    description: "Show Hindsight Memory settings, namespaces, stored sources, recent imports, and whether the configured Hindsight server is reachable.",
    effect: "read-only",
    input_schema: strict({}),
  },
  {
    name: "probe_llm",
    description: "Ask the Hindsight server to verify that its configured model for one namespace's bank is reachable. This may run one model call on the server.",
    effect: "read-only",
    input_schema: strict({ namespace: NAMESPACE }, ["namespace"]),
  },
  {
    name: "configure",
    description: "Save the Hindsight server address, the owner's external-processing acknowledgement, recall size, and default namespace.",
    effect: "local-write",
    input_schema: strict({
      server_url: { type: "string", pattern: "^https?://[^\\s]+$", maxLength: 512 },
      processing: strict(
        {
          acknowledged: { type: "boolean" },
          location: { enum: ["local", "external"] },
          description: { type: "string", maxLength: 1000 },
        },
        ["acknowledged", "location", "description"],
      ),
      recall_max_results: { type: "integer", minimum: 1, maximum: 25 },
      default_namespace: NAMESPACE,
    }),
  },
  {
    name: "configure_namespace",
    description: "Create or update one memory namespace: its title, Hindsight bank, the principal (Chat or one named identity) it belongs to, whether Chat may use it, retention, and per-bank Hindsight processing overrides.",
    effect: "external-write",
    input_schema: strict(
      {
        namespace: NAMESPACE,
        title: { type: "string", minLength: 1, maxLength: 80 },
        bank_id: BANK_ID,
        principal: PRINCIPAL,
        chat_access: { type: "boolean" },
        retention_days: { type: ["integer", "null"], minimum: 1, maximum: 36500 },
        bank_config: { type: "object", maxProperties: 32, additionalProperties: SCALAR },
      },
      ["namespace", "title", "bank_id", "principal", "chat_access", "retention_days", "bank_config"],
    ),
  },
  {
    name: "delete_namespace",
    description: "Delete a non-default namespace and, when requested, its entire Hindsight bank.",
    effect: "destructive",
    input_schema: strict({ namespace: NAMESPACE, delete_bank: { type: "boolean" } }, ["namespace", "delete_bank"]),
  },
  {
    name: "search",
    description: "Search one namespace's memories from the Hindsight Memory dashboard.",
    effect: "read-only",
    input_schema: strict(
      { namespace: NAMESPACE, query: { type: "string", minLength: 1, maxLength: 2000 }, max_results: { type: "integer", minimum: 1, maximum: 50 } },
      ["namespace", "query"],
    ),
  },
  {
    name: "list_memories",
    description: "List stored memories in one namespace with their source provenance.",
    effect: "read-only",
    input_schema: strict(
      {
        namespace: NAMESPACE,
        filter: { type: "string", maxLength: 200 },
        include_forgotten: { type: "boolean" },
        offset: { type: "integer", minimum: 0, maximum: 100000 },
        limit: { type: "integer", minimum: 1, maximum: 100 },
      },
      ["namespace"],
    ),
  },
  {
    name: "list_sources",
    description: "List the conversations, imports, and notes this app has stored in one namespace.",
    effect: "read-only",
    input_schema: strict(
      {
        namespace: NAMESPACE,
        origin: { enum: ["imported-conversation", "imported-memory", "imported-instructions", "chat-capture", "explicit-note"] },
        offset: { type: "integer", minimum: 0, maximum: 1000000 },
        limit: { type: "integer", minimum: 1, maximum: 200 },
      },
      ["namespace"],
    ),
  },
  {
    name: "correct_memory",
    description: "Replace the text of one stored memory with a correction. State its exact stored text in current_text, so that the owner sees which memory changes; any other text is refused.",
    effect: "external-write",
    input_schema: strict(
      { namespace: NAMESPACE, memory_id: MEMORY_ID, current_text: STORED_TEXT, text: { type: "string", minLength: 1, maxLength: 4000 }, reason: { type: "string", maxLength: 500 } },
      ["namespace", "memory_id", "current_text", "text"],
    ),
  },
  {
    name: "forget_memory",
    description: "Retire one stored memory so it is no longer recalled. Hindsight keeps an archived audit copy; forget its source to erase it. State the memory's exact stored text, so that the owner sees which memory is retired; any other text is refused.",
    effect: "destructive",
    input_schema: strict({ namespace: NAMESPACE, memory_id: MEMORY_ID, text: STORED_TEXT, reason: { type: "string", maxLength: 500 } }, ["namespace", "memory_id", "text"]),
  },
  {
    name: "forget_source",
    description: "Delete one stored source document and every memory Hindsight extracted from it.",
    effect: "destructive",
    input_schema: strict({ namespace: NAMESPACE, document_id: DOCUMENT_ID }, ["namespace", "document_id"]),
  },
  {
    name: "reindex_source",
    description: "Ask Hindsight to re-extract memories from one stored source with its current processing settings.",
    effect: "external-write",
    input_schema: strict({ namespace: NAMESPACE, document_id: DOCUMENT_ID }, ["namespace", "document_id"]),
  },
  {
    name: "apply_retention",
    description: "Delete stored sources that are older than their namespace's retention period.",
    effect: "destructive",
    input_schema: strict({ namespace: NAMESPACE }, ["namespace"]),
  },
  {
    name: "import_items",
    description: "Store one batch of normalized ChatGPT, Claude, Gemini, or manual export items in a namespace. Unchanged items are skipped.",
    effect: "external-write",
    input_schema: strict(
      {
        import_id: { type: "string", pattern: "^[A-Za-z0-9-]{8,64}$" },
        namespace: NAMESPACE,
        format: { type: "string", minLength: 1, maxLength: 64 },
        total_items: { type: "integer", minimum: 0, maximum: 1000000 },
        items: { type: "array", minItems: 1, maxItems: 200, items: { type: "object" } },
      },
      ["import_id", "namespace", "format", "total_items", "items"],
    ),
  },
  {
    name: "sync_thread",
    description: "Store the current Chat conversation in a namespace of its own principal, unless memory is off for that conversation or its identity has no namespace.",
    effect: "external-write",
    input_schema: strict(
      {
        thread_id: THREAD_ID,
        principal: PRINCIPAL,
        title: { type: "string", maxLength: 200 },
        messages: { type: "array", maxItems: 500, items: CHAT_MESSAGE },
      },
      ["thread_id", "principal", "title", "messages"],
    ),
  },
  {
    name: "set_thread_policy",
    description: "Turn memory off or on for one Chat conversation, or bind it to a namespace of its own principal.",
    effect: "local-write",
    input_schema: strict({ thread_id: THREAD_ID, principal: PRINCIPAL, excluded: { type: "boolean" }, namespace: { anyOf: [NAMESPACE, { type: "null" }] } }, ["thread_id", "principal"]),
  },
  {
    name: "memory.recall",
    description: "Recall memories related to a message just sent in Chat, before the model answers it. The message is sent to your Hindsight server.",
    effect: "read-only",
    input_schema: {
      ...scopedMemory({ thread_id: CHAT_THREAD_ID, query: QUERY, recent: { type: "string", maxLength: 2100 } }, ["thread_id", "query", "recent"]),
      // Chat asks only while the owner has this setting on.
      "x-kestral-recall-setting": "auto_recall",
    },
  },
  {
    name: "memory.query",
    description: "Recall long-term memories relevant to a query from one memory namespace. Results include where each memory came from.",
    effect: "read-only",
    input_schema: scopedMemory({ thread_id: CHAT_THREAD_ID, query: QUERY, max_results: { type: "integer", minimum: 1, maximum: 25 } }, ["thread_id", "query"]),
  },
  {
    name: "memory.summarize",
    description: "Ask Hindsight to reason over one memory namespace and answer a query, with the memories it relied on.",
    effect: "read-only",
    input_schema: scopedMemory({ thread_id: CHAT_THREAD_ID, query: QUERY }, ["thread_id", "query"]),
  },
  {
    name: "memory.put",
    description: "Remember the content of one approved Kestral artifact in a memory namespace. Putting the same artifact again replaces its copy.",
    effect: "external-write",
    input_schema: scopedMemory({ thread_id: CHAT_THREAD_ID, artifact_id: ARTIFACT_ID }, ["thread_id", "artifact_id"]),
  },
  {
    name: "memory.delete",
    description: "Delete the remembered copy of one artifact, and every memory Hindsight extracted from it, from a memory namespace.",
    effect: "destructive",
    input_schema: scopedMemory({ thread_id: CHAT_THREAD_ID, artifact_id: ARTIFACT_ID }, ["thread_id", "artifact_id"]),
  },
];

export function capabilityDeclarations() {
  return TOOLS.map(({ name, description, effect, input_schema }) => ({ name, description, effect, input_schema }));
}

export function mcpTools() {
  return TOOLS.map(({ name, description, input_schema }) => ({ name, description, inputSchema: input_schema }));
}
