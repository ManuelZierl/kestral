// The single source of truth for this app's capabilities. The build writes
// these declarations into dist/app.json and the MCP server advertises the
// same names and input schemas, so the manifest and backend cannot drift.

const NAMESPACE = { type: "string", pattern: "^[a-z0-9][a-z0-9-]{0,47}$" };
const BANK_ID = { type: "string", pattern: "^[A-Za-z0-9][A-Za-z0-9_.-]{0,127}$" };
const THREAD_ID = { type: "string", minLength: 1, maxLength: 256 };
const CHAT_THREAD_ID = { ...THREAD_ID, "x-kestral-host-input": "current-chat-thread-id" };
const DOCUMENT_ID = { type: "string", minLength: 1, maxLength: 256 };
const MEMORY_ID = { type: "string", minLength: 1, maxLength: 128 };
const SCALAR = { type: ["string", "number", "integer", "boolean"] };

function strict(properties, required = []) {
  return { type: "object", additionalProperties: false, required, properties };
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
    description: "Create or update one memory namespace: its title, Hindsight bank, whether Chat may use it, retention, and per-bank Hindsight processing overrides.",
    effect: "external-write",
    input_schema: strict(
      {
        namespace: NAMESPACE,
        title: { type: "string", minLength: 1, maxLength: 80 },
        bank_id: BANK_ID,
        chat_access: { type: "boolean" },
        retention_days: { type: ["integer", "null"], minimum: 1, maximum: 36500 },
        bank_config: { type: "object", maxProperties: 32, additionalProperties: SCALAR },
      },
      ["namespace", "title", "bank_id", "chat_access", "retention_days", "bank_config"],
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
    description: "Replace the text of one stored memory with a correction.",
    effect: "external-write",
    input_schema: strict(
      { namespace: NAMESPACE, memory_id: MEMORY_ID, text: { type: "string", minLength: 1, maxLength: 4000 }, reason: { type: "string", maxLength: 500 } },
      ["namespace", "memory_id", "text"],
    ),
  },
  {
    name: "forget_memory",
    description: "Retire one stored memory so it is no longer recalled. Hindsight keeps an archived audit copy; forget its source to erase it.",
    effect: "destructive",
    input_schema: strict({ namespace: NAMESPACE, memory_id: MEMORY_ID, reason: { type: "string", maxLength: 500 } }, ["namespace", "memory_id"]),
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
    description: "Store the current Chat conversation (capture) and return recalled context for its next turn (recall), unless memory is off for that conversation. With retract_context, return a newer context revision for withdrawing earlier recalled context when recall does not run.",
    effect: "external-write",
    input_schema: strict(
      {
        thread_id: THREAD_ID,
        title: { type: "string", maxLength: 200 },
        capture: { type: "boolean" },
        recall: { type: "boolean" },
        messages: { type: "array", maxItems: 500, items: CHAT_MESSAGE },
        retract_context: { type: "boolean" },
      },
      ["thread_id", "title", "capture", "recall", "messages"],
    ),
  },
  {
    name: "set_thread_policy",
    description: "Turn memory off or on for one Chat conversation, or bind it to a namespace.",
    effect: "local-write",
    input_schema: strict({ thread_id: THREAD_ID, excluded: { type: "boolean" }, namespace: { anyOf: [NAMESPACE, { type: "null" }] } }, ["thread_id"]),
  },
  {
    name: "recall",
    description: "Recall long-term memories relevant to a query from the namespace bound to the current conversation. Results include where each memory came from.",
    effect: "read-only",
    input_schema: strict(
      { thread_id: CHAT_THREAD_ID, query: { type: "string", minLength: 1, maxLength: 2000 }, max_results: { type: "integer", minimum: 1, maximum: 25 } },
      ["thread_id", "query"],
    ),
  },
  {
    name: "remember",
    description: "Store a fact the user explicitly asked to remember in the namespace bound to the current conversation.",
    effect: "external-write",
    input_schema: strict({ thread_id: CHAT_THREAD_ID, text: { type: "string", minLength: 1, maxLength: 4000 } }, ["thread_id", "text"]),
  },
  {
    name: "reflect",
    description: "Ask Hindsight to reason over the current conversation's memory namespace and answer a question, with the memories it relied on.",
    effect: "read-only",
    input_schema: strict({ thread_id: CHAT_THREAD_ID, question: { type: "string", minLength: 1, maxLength: 2000 } }, ["thread_id", "question"]),
  },
];

export function capabilityDeclarations() {
  return TOOLS.map(({ name, description, effect, input_schema }) => ({ name, description, effect, input_schema }));
}

export function mcpTools() {
  return TOOLS.map(({ name, description, input_schema }) => ({ name, description, inputSchema: input_schema }));
}
