// Memory operations behind every capability. The service owns policy:
// processing consent, namespace isolation, per-conversation exclusion,
// idempotent imports, provenance, and retention. Hindsight owns extraction
// and retrieval. Kestral's grants decide which principal may reach which
// namespace through the scoped memory tools.

import { createHash, randomUUID } from "node:crypto";

import { HindsightError } from "./hindsight.mjs";
import { sourceLabel, validateItem } from "./adapters.mjs";

export class UserError extends Error {
  constructor(message) {
    super(message);
    this.name = "UserError";
  }
}

const STATED_ORIGINS = new Set(["explicit-note", "imported-memory", "imported-instructions"]);
// Below this many words a message is taken as a follow-up.
const FOLLOW_UP_WORDS = 8;
const MAX_TRANSCRIPT_CHARS = 600000;
const MAX_IMPORT_CONTENT_CHARS = 2000000;
const MAX_ARTIFACT_CHARS = 200000;
const CHAT = "chat";

function sha256(value) {
  return createHash("sha256").update(value).digest("hex");
}

function documentId(prefix, value) {
  const candidate = `${prefix}:${value}`;
  return candidate.length <= 200 ? candidate : `${prefix}:sha256-${sha256(value)}`;
}

function sourceKey(namespace, docId) {
  return `${namespace}|${docId}`;
}

function originFor(item) {
  return { conversation: "imported-conversation", memory: "imported-memory", instructions: "imported-instructions" }[item.kind];
}

// Every further item would fail the same way, so the batch pauses instead.
function stopsBatch(error) {
  return error.outage || error.status === 401;
}

function lineTime(value) {
  return value ? ` (${value})` : "";
}

function roleLabel(role) {
  return { user: "User", assistant: "Assistant", tool: "Tool", system: "System" }[role] ?? role;
}

export function formatConversation(item) {
  const lines = [`Conversation: ${item.title}`, `Source: ${sourceLabel(item.source)} export, conversation ${item.source_id}`, ""];
  for (const entry of item.messages) {
    lines.push(`${entry.author_name || roleLabel(entry.role)}${lineTime(entry.created_at)}: ${entry.text}`);
    for (const attachment of entry.attachments) {
      lines.push(`[attachment: ${attachment.name || "unnamed"} (${attachment.kind || "file"}); content not imported]`);
    }
  }
  if (item.omitted_branch_messages > 0) {
    lines.push("", `[${item.omitted_branch_messages} messages on edited, non-visible branches were not imported]`);
  }
  return lines.join("\n");
}

function stringMetadata(record) {
  return Object.fromEntries(
    Object.entries(record)
      .filter(([, value]) => value !== null && value !== undefined)
      .map(([key, value]) => [key, String(value)]),
  );
}

// State maps are plain objects keyed by owner- or host-supplied names. Read
// only own entries, so a name such as "constructor" never resolves to an
// inherited Object.prototype member, and write own data properties, so
// "__proto__" stays an ordinary key instead of replacing a prototype.
function own(map, key) {
  return Object.hasOwn(map, key) ? map[key] : undefined;
}

function setOwn(map, key, value) {
  Object.defineProperty(map, key, { value, enumerable: true, writable: true, configurable: true });
}

// The consent decision names exactly this address. Credentials, a query, or a
// fragment would make the saved address mean something other than what the
// owner reads in the dashboard, so they are refused.
export function normalizeServerUrl(value) {
  let url;
  try {
    url = new URL(value);
  } catch {
    throw new UserError(`'${value}' is not a valid server address.`);
  }
  if (url.protocol !== "http:" && url.protocol !== "https:") throw new UserError("The Hindsight server address must start with http:// or https://.");
  if (url.username || url.password) throw new UserError("Put no user name or password in the Hindsight server address.");
  if (url.search || url.hash) throw new UserError("The Hindsight server address cannot contain a query or fragment.");
  return `${url.origin}${url.pathname.replace(/\/+$/, "")}`;
}

function principalOf(config) {
  return config.principal ?? CHAT;
}

function describeBasis(origin) {
  return STATED_ORIGINS.has(origin) ? "stated-by-user" : origin ? "conversation-evidence" : "unknown";
}

export function createService({ store, connect, apiKey = null, now = () => new Date() }) {
  const settings = () => store.state.settings;

  function client() {
    return connect(settings().server_url, { apiKey });
  }

  function namespaceConfig(namespace) {
    const config = own(settings().namespaces, namespace);
    if (!config) throw new UserError(`Unknown memory namespace '${namespace}'.`);
    return config;
  }

  function requireConsent() {
    const { processing } = settings();
    if (!processing.acknowledged) {
      throw new UserError(
        "Hindsight Memory is not set up yet: open the Hindsight Memory dashboard, state where your Hindsight server processes data, and confirm before anything is sent.",
      );
    }
  }

  function threadExcluded(threadId) {
    return own(store.state.threads, threadId)?.excluded === true;
  }

  // The namespace automatic memory uses for a conversation of `principal`, or
  // null. A choice saved for the conversation counts only while it names one
  // of that principal's namespaces, so an identity's conversation never falls
  // back to Chat's memory, even if an earlier version bound it there.
  function threadNamespace(threadId, principal) {
    const chosen = own(store.state.threads, threadId)?.namespace;
    const config = chosen ? own(settings().namespaces, chosen) : undefined;
    if (config && principalOf(config) === principal) return chosen;
    if (principal === CHAT) return settings().default_namespace;
    const owned = Object.keys(settings().namespaces).filter((name) => principalOf(settings().namespaces[name]) === principal);
    return owned.length === 1 ? owned[0] : null;
  }

  // Copies of a conversation that an earlier version, which could not see
  // identities, stored in another principal's namespace.
  function foreignCaptures(threadId, principal) {
    return Object.values(store.state.sources)
      .filter((source) => source.origin === "chat-capture" && source.thread_id === threadId && source.status === "retained")
      .map((source) => ({ source, config: own(settings().namespaces, source.namespace) }))
      .filter(({ config }) => config && principalOf(config) !== principal)
      .map(({ source, config }) => ({ namespace: source.namespace, namespace_title: config.title, document_id: source.document_id }));
  }

  // Kestral has already matched the call to an exact `memory-ns:<namespace>`
  // grant held by `_kestral.caller`. The namespace's own principal is a second
  // guard, so a grant issued to the wrong principal still recalls nothing.
  function scopedNamespace({ namespace, thread_id, _kestral }) {
    if (typeof _kestral?.caller !== "string" || typeof _kestral.run_id !== "string") {
      throw new UserError("Memory tools accept only calls that Kestral bound to a memory namespace.");
    }
    const config = namespaceConfig(namespace);
    if (principalOf(config) !== _kestral.caller) throw new UserError(`The '${config.title}' memory namespace belongs to another principal.`);
    if (!config.chat_access) throw new UserError(`The '${config.title}' memory namespace is not available to Chat.`);
    if (thread_id !== undefined && threadExcluded(thread_id)) throw new UserError("Memory is turned off for this conversation.");
    requireConsent();
    return config;
  }

  function provenance(metadata, namespace) {
    const docId = metadata?.document_id;
    const ledger = docId ? own(store.state.sources, sourceKey(namespace, docId)) : undefined;
    return {
      origin: metadata?.kestral_origin ?? ledger?.origin ?? null,
      basis: describeBasis(metadata?.kestral_origin ?? ledger?.origin),
      source: metadata?.kestral_source ?? ledger?.source ?? null,
      source_id: metadata?.kestral_source_id ?? ledger?.source_id ?? null,
      title: metadata?.kestral_title ?? ledger?.title ?? null,
      thread_id: metadata?.kestral_thread_id ?? ledger?.thread_id ?? null,
      stored_at: ledger?.stored_at ?? metadata?.kestral_stored_at ?? null,
      source_time: metadata?.kestral_source_time ?? ledger?.source_updated_at ?? null,
    };
  }

  // A result belongs to a namespace only with positive evidence: its metadata
  // stamp, its namespace tag (consolidated observations inherit tags, not
  // metadata), or a source document recorded in this namespace's ledger
  // (reflect evidence carries no metadata). Untagged results are rejected.
  function belongsTo(result, metadata, namespace) {
    if (metadata.kestral_namespace !== undefined) return metadata.kestral_namespace === namespace;
    if (Array.isArray(result.tags) && result.tags.some((tag) => tag.startsWith("kestral-namespace:"))) {
      return result.tags.includes(`kestral-namespace:${namespace}`);
    }
    return Boolean(metadata.document_id && own(store.state.sources, sourceKey(namespace, metadata.document_id)));
  }

  // Map Hindsight results into provenance-bearing memories, dropping any
  // without positive evidence of this namespace. A bank is the isolation
  // boundary; this is a second guard against a misconfigured shared bank.
  function mapResults(results, namespace) {
    const memories = [];
    let rejected = 0;
    for (const result of results ?? []) {
      const metadata = { ...(result.metadata ?? {}), document_id: result.document_id ?? result.metadata?.document_id };
      if (!belongsTo(result, metadata, namespace)) {
        rejected += 1;
        continue;
      }
      memories.push({
        id: result.id === null || result.id === undefined ? null : String(result.id),
        text: String(result.text ?? ""),
        type: result.type ?? result.fact_type ?? null,
        derivation: (result.type ?? result.fact_type) === "observation" ? "consolidated-observation" : "extracted-fact",
        occurred_at: result.occurred_start ?? result.date ?? null,
        mentioned_at: result.mentioned_at ?? null,
        document_id: metadata.document_id ?? null,
        state: result.state ?? "valid",
        provenance: provenance(metadata, namespace),
      });
    }
    return { memories, rejected };
  }

  // `record` keeps the outcome. An import collects the outcomes of one batch and
  // writes them together, because each write replaces the whole state file.
  async function retainRecord({ namespace, origin, docId, content, context, timestamp, metadata, ledger }, record = store.update) {
    const config = namespaceConfig(namespace);
    const contentHash = sha256(content);
    const key = sourceKey(namespace, docId);
    const existing = own(store.state.sources, key);
    const attempt = existing?.attempt;
    if (existing && !attempt && existing.status === "retained" && existing.content_hash === contentHash) {
      return { status: "unchanged", document_id: docId };
    }
    const storedAt = now().toISOString();
    // Hindsight ignores an operation_id it has already seen. Only a retry of
    // the same failed write reuses one; storing content again after it was
    // forgotten or replaced is a new write.
    const opId = attempt?.content_hash === contentHash ? attempt.operation_id : randomUUID();
    const item = {
      content,
      context,
      timestamp: timestamp ?? "unset",
      document_id: docId,
      metadata: stringMetadata({ ...metadata, kestral_namespace: namespace, kestral_origin: origin, kestral_stored_at: storedAt }),
      tags: [`kestral-namespace:${namespace}`, `kestral-origin:${origin}`],
      update_mode: "replace",
    };
    try {
      await client().retain(config.bank_id, [item], { operationId: opId });
    } catch (error) {
      record((state) => {
        state.sources[key] = { ...(existing ?? {}), ...ledger, key, namespace, origin, document_id: docId, status: existing?.status === "retained" ? "retained" : "failed", error: error.message, attempted_at: storedAt, attempt: { operation_id: opId, content_hash: contentHash } };
      });
      throw error;
    }
    record((state) => {
      state.sources[key] = { ...ledger, key, namespace, origin, document_id: docId, content_hash: contentHash, operation_id: opId, stored_at: storedAt, status: "retained", error: null };
    });
    return { status: existing?.status === "retained" ? "updated" : "retained", document_id: docId, operation_id: opId };
  }

  // Only the ledger knows who stored what, and deleting a namespace forgets
  // its ledger while its bank may stay. A namespace therefore never starts on
  // a bank that already holds memories, which could be another principal's.
  async function requireEmptyBank(bankId) {
    let listed;
    try {
      listed = await client().listMemories(bankId, { limit: 1 });
    } catch (error) {
      if (error instanceof HindsightError && error.status === 404) return;
      throw error;
    }
    if (listed?.items?.length > 0) {
      throw new UserError(`Bank '${bankId}' already holds memories. Choose a new bank ID for this namespace, or delete that bank in Hindsight first.`);
    }
  }

  // Kestral's approval shows the input of an action, not what is stored. The
  // text a caller states is therefore checked, or an approval could show one
  // memory and change another. The refusal never quotes the stored text: a
  // caller may hold this action without being allowed to read memories.
  async function requireStoredText(bankId, memoryId, stated) {
    const memory = await client().memory(bankId, memoryId);
    if (memory?.text !== stated) {
      throw new UserError("The stated text is not the stored text of this memory, so nothing was changed. List the memories again and repeat the text exactly.");
    }
  }

  async function health() {
    try {
      const [healthBody, version] = await Promise.all([client().health(), client().version().catch(() => null)]);
      return { reachable: true, server_url: settings().server_url, status: healthBody?.status ?? "ok", api_version: version?.api_version ?? null, features: version?.features ?? null, error: null };
    } catch (error) {
      return { reachable: false, server_url: settings().server_url, status: null, api_version: null, features: null, error: error.message };
    }
  }

  function retentionCutoff(config) {
    return config.retention_days === null ? null : new Date(now().getTime() - config.retention_days * 86400000).toISOString();
  }

  function namespaceSummary(namespace, config) {
    const sources = Object.values(store.state.sources).filter((source) => source.namespace === namespace);
    const cutoff = retentionCutoff(config);
    const byOrigin = {};
    for (const source of sources) byOrigin[source.origin] = (byOrigin[source.origin] ?? 0) + 1;
    return {
      namespace,
      ...config,
      principal: principalOf(config),
      resource_id: `memory-ns:${namespace}`,
      sources: sources.length,
      failed_sources: sources.filter((source) => source.status === "failed").length,
      by_origin: byOrigin,
      retention_due: cutoff === null ? 0 : sources.filter((source) => source.stored_at && source.stored_at < cutoff).length,
    };
  }

  const handlers = {
    async status() {
      const current = settings();
      return {
        settings: {
          server_url: current.server_url,
          processing: current.processing,
          recall_max_results: current.recall_max_results,
          default_namespace: current.default_namespace,
          api_key_saved: apiKey !== null,
        },
        namespaces: Object.entries(current.namespaces).map(([namespace, config]) => namespaceSummary(namespace, config)),
        threads: {
          excluded: Object.values(store.state.threads).filter((policy) => policy.excluded).length,
          bound: Object.values(store.state.threads).filter((policy) => policy.namespace).length,
        },
        jobs: Object.values(store.state.jobs)
          .sort((a, b) => String(b.updated_at).localeCompare(String(a.updated_at)))
          .slice(0, 10)
          .map(({ outcomes: _omitted, ...job }) => job),
        server: await health(),
      };
    },

    async probe_llm({ namespace }) {
      requireConsent();
      const config = namespaceConfig(namespace);
      return { namespace, bank_id: config.bank_id, result: await client().llmHealth(config.bank_id) };
    },

    async configure(input) {
      if (input.default_namespace !== undefined) {
        const config = namespaceConfig(input.default_namespace);
        if (principalOf(config) !== CHAT) throw new UserError(`The '${config.title}' memory namespace belongs to a named identity, so it cannot be Chat's default.`);
      }
      return store.update((state) => {
        const current = state.settings;
        const serverUrl = input.server_url === undefined ? undefined : normalizeServerUrl(input.server_url);
        if (serverUrl !== undefined && serverUrl !== current.server_url) {
          current.server_url = serverUrl;
          // Consent names a specific server; a new address needs a new decision.
          current.processing = { acknowledged: false, location: null, description: "", acknowledged_at: null };
        }
        if (input.processing !== undefined) {
          const { acknowledged, location, description } = input.processing;
          if (acknowledged && description.trim() === "") {
            throw new UserError("Describe where your Hindsight server and its models process data before confirming.");
          }
          current.processing = acknowledged
            ? { acknowledged: true, location, description: description.trim(), acknowledged_at: now().toISOString() }
            : { acknowledged: false, location, description: description.trim(), acknowledged_at: null };
        }
        for (const key of ["recall_max_results", "default_namespace"]) {
          if (input[key] !== undefined) current[key] = input[key];
        }
        return { settings: current };
      });
    },

    async configure_namespace({ namespace, title, bank_id, principal, chat_access, retention_days, bank_config }) {
      requireConsent();
      const existing = own(settings().namespaces, namespace);
      const stored = Object.values(store.state.sources).some((source) => source.namespace === namespace);
      if (existing && existing.bank_id !== bank_id && stored) {
        throw new UserError("This namespace already has stored sources. Delete them or create a new namespace instead of moving it to another bank.");
      }
      // Moving stored memories to another principal would hand one identity's
      // history to another; a new namespace makes that an explicit copy.
      if (existing && principalOf(existing) !== principal && stored) {
        throw new UserError("This namespace already has stored sources. Create a new namespace instead of moving them to another principal.");
      }
      if (principal !== CHAT && namespace === settings().default_namespace) {
        throw new UserError("The default namespace belongs to Chat; choose another namespace for a named identity.");
      }
      if (existing && principalOf(existing) !== principal && Object.values(store.state.threads).some((policy) => policy.namespace === namespace)) {
        throw new UserError("Conversations are bound to this namespace, so it cannot move to another principal; create a new namespace.");
      }
      const owner = Object.entries(settings().namespaces).find(([name, config]) => name !== namespace && config.bank_id === bank_id);
      if (owner) throw new UserError(`Bank '${bank_id}' already belongs to namespace '${owner[0]}'. Each namespace needs its own bank.`);
      if (!existing || existing.bank_id !== bank_id || principalOf(existing) !== principal) await requireEmptyBank(bank_id);
      await client().upsertBank(bank_id, { name: title });
      if (Object.keys(bank_config).length > 0) await client().updateBankConfig(bank_id, bank_config);
      store.update((state) => {
        setOwn(state.settings.namespaces, namespace, { title, bank_id, principal, chat_access, retention_days, bank_config });
      });
      return namespaceSummary(namespace, own(settings().namespaces, namespace));
    },

    async delete_namespace({ namespace, delete_bank }) {
      if (namespace === settings().default_namespace) throw new UserError("The default namespace cannot be deleted; choose another default first.");
      const config = namespaceConfig(namespace);
      if (delete_bank) {
        requireConsent();
        await client().deleteBank(config.bank_id);
      }
      store.update((state) => {
        delete state.settings.namespaces[namespace];
        for (const [key, source] of Object.entries(state.sources)) if (source.namespace === namespace) delete state.sources[key];
        for (const policy of Object.values(state.threads)) if (policy.namespace === namespace) policy.namespace = null;
      });
      return { deleted: namespace, bank_deleted: delete_bank };
    },

    async search({ namespace, query, max_results }) {
      requireConsent();
      return recallFrom(namespace, query, max_results ?? settings().recall_max_results);
    },

    async list_memories({ namespace, filter, include_forgotten, offset = 0, limit = 50 }) {
      requireConsent();
      const config = namespaceConfig(namespace);
      const response = await client().listMemories(config.bank_id, { q: filter || undefined, state: include_forgotten ? undefined : "valid", offset, limit });
      const { memories, rejected } = mapResults(response?.items ?? [], namespace);
      return { namespace, total: response?.total ?? memories.length, offset, limit, memories, rejected_foreign: rejected };
    },

    async list_sources({ namespace, origin, offset = 0, limit = 50 }) {
      const config = namespaceConfig(namespace);
      const cutoff = retentionCutoff(config);
      const sources = Object.values(store.state.sources)
        .filter((source) => source.namespace === namespace && (origin === undefined || source.origin === origin))
        .sort((a, b) => String(b.stored_at ?? b.attempted_at).localeCompare(String(a.stored_at ?? a.attempted_at)));
      return {
        namespace,
        total: sources.length,
        offset,
        limit,
        sources: sources.slice(offset, offset + limit).map((source) => ({ ...source, retention_due: cutoff !== null && Boolean(source.stored_at) && source.stored_at < cutoff })),
      };
    },

    async correct_memory({ namespace, memory_id, current_text, text, reason }) {
      requireConsent();
      const config = namespaceConfig(namespace);
      await requireStoredText(config.bank_id, memory_id, current_text);
      const updated = await client().updateMemory(config.bank_id, memory_id, { text, reason: reason || "Corrected by the owner in Kestral" });
      return { namespace, memory_id, updated };
    },

    async forget_memory({ namespace, memory_id, text, reason }) {
      requireConsent();
      const config = namespaceConfig(namespace);
      await requireStoredText(config.bank_id, memory_id, text);
      const updated = await client().updateMemory(config.bank_id, memory_id, { state: "invalidated", reason: reason || "Forgotten by the owner in Kestral" });
      return { namespace, memory_id, state: "invalidated", updated };
    },

    async forget_source({ namespace, document_id }) {
      requireConsent();
      const config = namespaceConfig(namespace);
      let deleted = 0;
      try {
        const response = await client().deleteDocument(config.bank_id, document_id);
        deleted = response?.memory_units_deleted ?? 0;
      } catch (error) {
        if (!(error instanceof HindsightError && error.status === 404)) throw error;
      }
      const key = sourceKey(namespace, document_id);
      const removed = own(store.state.sources, key) ?? null;
      store.update((state) => {
        delete state.sources[key];
      });
      return { namespace, document_id, memories_deleted: deleted, ledger_entry_removed: removed !== null };
    },

    async reindex_source({ namespace, document_id }) {
      requireConsent();
      const config = namespaceConfig(namespace);
      if (!own(store.state.sources, sourceKey(namespace, document_id))) throw new UserError("That source is not in this namespace's ledger.");
      return { namespace, document_id, result: await client().reprocessDocument(config.bank_id, document_id) };
    },

    async apply_retention({ namespace }) {
      requireConsent();
      const config = namespaceConfig(namespace);
      const cutoff = retentionCutoff(config);
      if (cutoff === null) return { namespace, cutoff: null, deleted: [], failed: [] };
      const due = Object.values(store.state.sources).filter((source) => source.namespace === namespace && source.stored_at && source.stored_at < cutoff);
      const deleted = [];
      const failed = [];
      for (const source of due) {
        try {
          await handlers.forget_source({ namespace, document_id: source.document_id });
          deleted.push(source.document_id);
        } catch (error) {
          failed.push({ document_id: source.document_id, error: error.message });
          if (error instanceof HindsightError && stopsBatch(error)) break;
        }
      }
      return { namespace, cutoff, deleted, failed };
    },

    async import_items({ import_id, namespace, format, total_items, items }) {
      requireConsent();
      namespaceConfig(namespace);
      const earlier = own(store.state.jobs, import_id);
      // Refuse before anything is sent, not after the batch reached the server.
      if (earlier && earlier.namespace !== namespace) throw new UserError("This import already targets another namespace; start a new import instead.");
      const startedAt = now().toISOString();
      const results = [];
      // If the app dies before these are written, the next import sends the same
      // items again. They replace the same documents, so nothing is doubled.
      const outcomesToRecord = [];
      let outage = null;
      for (const raw of items) {
        const sourceId = typeof raw?.source_id === "string" ? raw.source_id : null;
        const problem = validateItem(raw);
        if (problem) {
          results.push({ source_id: sourceId, kind: raw?.kind ?? null, status: "failed", error: problem });
          continue;
        }
        if (outage) {
          results.push({ source_id: sourceId, kind: raw.kind, status: "failed", error: outage });
          continue;
        }
        const origin = originFor(raw);
        const content = raw.kind === "conversation" ? formatConversation(raw) : raw.text;
        if (content.length > MAX_IMPORT_CONTENT_CHARS) {
          results.push({ source_id: sourceId, kind: raw.kind, status: "failed", error: "item is larger than this app's 2 MB per-source limit" });
          continue;
        }
        const docId = documentId(`import:${raw.source}:${raw.kind}`, raw.source_id);
        const label = sourceLabel(raw.source);
        const context =
          raw.kind === "conversation"
            ? `Imported ${label} conversation "${raw.title}". Evidence of what was discussed, not a statement of current facts.`
            : raw.kind === "memory"
              ? `A memory the user saved in ${label}.`
              : `Custom instructions the user wrote for ${label}.`;
        const messages = raw.kind === "conversation" ? raw.messages.length : 0;
        const attachments = raw.kind === "conversation" ? raw.messages.reduce((total, entry) => total + entry.attachments.length, 0) : 0;
        try {
          const outcome = await retainRecord({
            namespace,
            origin,
            docId,
            content,
            context,
            timestamp: raw.updated_at ?? raw.created_at ?? null,
            metadata: {
              kestral_source: raw.source,
              kestral_source_id: raw.source_id,
              kestral_title: raw.title,
              kestral_import_id: import_id,
              kestral_source_time: raw.updated_at ?? raw.created_at,
              kestral_message_count: messages || null,
            },
            ledger: {
              source: raw.source,
              source_id: raw.source_id,
              kind: raw.kind,
              title: raw.title,
              import_id,
              format,
              source_created_at: raw.created_at,
              source_updated_at: raw.updated_at,
              message_count: messages,
              attachment_count: attachments,
            },
          }, (outcome) => outcomesToRecord.push(outcome));
          results.push({ source_id: sourceId, kind: raw.kind, status: outcome.status, document_id: outcome.document_id });
        } catch (error) {
          if (error instanceof HindsightError && stopsBatch(error)) outage = error.message;
          results.push({ source_id: sourceId, kind: raw.kind, status: "failed", error: error.message });
        }
      }
      const job = store.update((state) => {
        for (const record of outcomesToRecord) record(state);
        const previous = own(state.jobs, import_id) ?? { id: import_id, namespace, format, started_at: startedAt, outcomes: {} };
        if (previous.namespace !== namespace) throw new UserError("This import already targets another namespace; start a new import instead.");
        // Track the latest outcome per source so resumed and repeated batches
        // report each item once.
        const outcomes = { ...previous.outcomes };
        for (const result of results) outcomes[`${result.kind}:${result.source_id}`] = result.status === "failed" ? { status: "failed", error: result.error } : { status: result.status };
        const values = Object.entries(outcomes);
        const failed = values.filter(([, outcome]) => outcome.status === "failed");
        const next = {
          id: import_id,
          namespace,
          format,
          started_at: previous.started_at,
          updated_at: now().toISOString(),
          total_items,
          outcomes,
          processed: values.length,
          stored: values.filter(([, outcome]) => outcome.status === "retained" || outcome.status === "updated").length,
          unchanged: values.filter(([, outcome]) => outcome.status === "unchanged").length,
          failed: failed.length,
          failures: failed.slice(0, 200).map(([key, outcome]) => ({ source_id: key.slice(key.indexOf(":") + 1), error: outcome.error })),
        };
        next.status = outage ? "interrupted" : values.length < total_items ? "running" : failed.length > 0 ? "complete-with-failures" : "complete";
        state.jobs[import_id] = next;
        const { outcomes: _omitted, ...summary } = next;
        return summary;
      });
      return { import_id, results, job, server_unavailable: outage };
    },

    async sync_thread({ thread_id, principal, title, messages }) {
      const excluded = threadExcluded(thread_id);
      const namespace = threadNamespace(thread_id, principal);
      const response = { thread_id, namespace, excluded, capture: { status: "excluded" }, foreign_captures: foreignCaptures(thread_id, principal) };
      if (excluded) return response;
      if (namespace === null) {
        response.capture.status = "no-namespace";
        response.available_namespaces = Object.values(settings().namespaces).filter((config) => principalOf(config) === principal).length;
        return response;
      }
      requireConsent();
      const ordered = [...messages].sort((a, b) => a.sequence - b.sequence);
      if (ordered.length === 0) {
        response.capture.status = "empty";
        return response;
      }
      const lines = [`Kestral Chat conversation: ${title || "Untitled"}`, ""];
      for (const entry of ordered) lines.push(`${roleLabel(entry.role)} (${entry.created_at}): ${entry.text}`);
      let content = lines.join("\n");
      // Keep the newest part: truncating the end would freeze the stored
      // document, so later messages would never be captured.
      if (content.length > MAX_TRANSCRIPT_CHARS) content = `${lines[0]}\n[earlier messages truncated by Hindsight Memory]\n${content.slice(-MAX_TRANSCRIPT_CHARS)}`;
      const first = ordered[0];
      const last = ordered[ordered.length - 1];
      try {
        const outcome = await retainRecord({
          namespace,
          origin: "chat-capture",
          docId: documentId("kestral-chat", thread_id),
          content,
          context: `Kestral Chat conversation "${title || "Untitled"}". Evidence of what was discussed.`,
          timestamp: last.created_at,
          metadata: { kestral_thread_id: thread_id, kestral_title: title || "Untitled", kestral_source: "kestral", kestral_source_id: thread_id, kestral_source_time: last.created_at },
          ledger: { source: "kestral", source_id: thread_id, kind: "conversation", title: title || "Untitled", thread_id, message_count: ordered.length, attachment_count: 0, source_created_at: first.created_at, source_updated_at: last.created_at },
        });
        response.capture = { status: outcome.status, document_id: outcome.document_id };
      } catch (error) {
        response.capture = { status: "failed", error: error.message };
      }
      return response;
    },

    async set_thread_policy({ thread_id, principal, excluded, namespace }) {
      if (namespace !== undefined && namespace !== null) {
        const config = namespaceConfig(namespace);
        if (principalOf(config) !== principal) throw new UserError(`The '${config.title}' memory namespace belongs to another principal, so this conversation cannot use it.`);
      }
      store.update((state) => {
        // Earlier versions counted revisions of context they had added to Chat.
        const { context_revision: _unused, ...policy } = own(state.threads, thread_id) ?? {};
        if (excluded !== undefined) policy.excluded = excluded;
        if (namespace !== undefined) policy.namespace = namespace;
        setOwn(state.threads, thread_id, policy);
      });
      return { thread_id, excluded: threadExcluded(thread_id), namespace: threadNamespace(thread_id, principal) };
    },

    // Kestral calls this with the message the owner just sent, before the
    // model answers. The answer is either memories or why there are none.
    async "memory.recall"(input) {
      const { namespace, thread_id, query, recent, _kestral } = input;
      if (threadExcluded(thread_id)) return { status: "skipped", reason: "Memory is off for this chat." };
      const config = scopedNamespace(input);
      const selected = threadNamespace(thread_id, _kestral.caller);
      if (selected === null) return { status: "skipped", reason: "This identity has several namespaces. Choose one with Change namespace." };
      if (selected !== namespace) return { status: "skipped", reason: `This chat uses the namespace "${namespaceConfig(selected).title}", which has no permission for automatic recall.` };
      // The message alone, so a new topic is not drowned by the old one. A
      // short follow-up means little without the exchange before it.
      const queries = [query];
      if (recent.trim() !== "" && query.split(/\s+/).length < FOLLOW_UP_WORDS) queries.push(`${recent.slice(-1500)}\n${query}`.slice(-2000));
      const found = await Promise.all(queries.map((text) => client().recall(config.bank_id, { query: text, budget: "low", max_tokens: 4096 })));
      const memories = new Map();
      for (const response of found) {
        for (const memory of mapResults(response?.results ?? [], namespace).memories) {
          // The model already reads this conversation.
          if (memory.provenance.origin === "chat-capture" && memory.provenance.thread_id === thread_id) continue;
          if (!memories.has(memory.text)) memories.set(memory.text, { text: memory.text, source: describeSource(memory) });
        }
      }
      return { status: "ok", memories: [...memories.values()].slice(0, settings().recall_max_results) };
    },

    async "memory.query"(input) {
      scopedNamespace(input);
      return recallFrom(input.namespace, input.query, input.max_results ?? settings().recall_max_results);
    },

    async "memory.summarize"(input) {
      const config = scopedNamespace(input);
      const response = await client().reflect(config.bank_id, { query: input.query, budget: "mid", include: { facts: {} } });
      const facts = response?.based_on?.memories;
      const { memories, rejected } = mapResults(Array.isArray(facts) ? facts : [], input.namespace);
      return { namespace: input.namespace, answer: response?.text ?? "", based_on: memories, rejected_foreign: rejected };
    },

    // Kestral supplies the approved artifact snapshot in `_kestral.source`;
    // the put grant names that exact artifact.
    async "memory.put"(input) {
      scopedNamespace(input);
      const { namespace, thread_id, artifact_id, _kestral } = input;
      const source = _kestral.source;
      if (source?.artifact_id !== artifact_id || typeof source.provenance?.run_id !== "string") throw new UserError("Kestral did not supply the approved artifact.");
      const title = String(source.title || artifact_id).slice(0, 200);
      if ((source.data_class ?? "local-only") === "local-only" && settings().processing.location === "external") {
        throw new UserError(`Artifact "${title}" is local-only, and your Hindsight server sends content to external models.`);
      }
      const body = typeof source.content === "string" ? source.content : JSON.stringify(source.content, null, 2);
      if (body.length > MAX_ARTIFACT_CHARS) throw new UserError("The artifact is larger than this app's 200,000-character limit.");
      const recordedAt = source.provenance.recorded_at ?? null;
      const outcome = await retainRecord({
        namespace,
        origin: "explicit-note",
        docId: documentId("kestral-artifact", artifact_id),
        content: `Kestral artifact: ${title}\n\n${body}`,
        context: `The Kestral artifact "${title}", which the user approved remembering.`,
        timestamp: recordedAt,
        metadata: { kestral_thread_id: thread_id, kestral_source: "kestral", kestral_source_id: artifact_id, kestral_title: title, kestral_source_time: recordedAt, kestral_source_run: source.provenance.run_id, kestral_writer: _kestral.caller },
        ledger: { source: "kestral", source_id: artifact_id, kind: "artifact", title, thread_id, source_run: source.provenance.run_id, writer: _kestral.caller, indexed_run: _kestral.run_id, source_created_at: recordedAt, message_count: 0, attachment_count: 0 },
      });
      return { namespace, artifact_id, document_id: outcome.document_id, status: outcome.status, source_run: source.provenance.run_id, indexed_run: _kestral.run_id };
    },

    async "memory.delete"(input) {
      scopedNamespace(input);
      const removed = await handlers.forget_source({ namespace: input.namespace, document_id: documentId("kestral-artifact", input.artifact_id) });
      return { namespace: input.namespace, artifact_id: input.artifact_id, deleted: removed.ledger_entry_removed ? 1 : 0, memories_deleted: removed.memories_deleted };
    },
  };

  async function recallFrom(namespace, query, maxResults) {
    const config = namespaceConfig(namespace);
    const response = await client().recall(config.bank_id, { query, budget: "mid", max_tokens: 4096 });
    const { memories, rejected } = mapResults(response?.results ?? [], namespace);
    return { namespace, namespace_title: config.title, memories: memories.slice(0, maxResults), rejected_foreign: rejected };
  }

  // One line that tells the owner and the model where a memory comes from.
  function describeSource({ provenance: source, derivation, occurred_at }) {
    const title = source.title ?? "untitled";
    const where =
      source.origin === "chat-capture"
        ? `Kestral chat "${title}"`
        : source.origin === "explicit-note"
          ? "a note the user asked to remember"
          : `${sourceLabel(source.source ?? "")} ${source.origin === "imported-conversation" ? "conversation" : "saved item"} "${title}"`;
    const basis = derivation === "consolidated-observation" ? "inferred across sources" : source.basis === "stated-by-user" ? "stated by the user" : "extracted from conversation";
    const when = occurred_at ?? source.source_time;
    return `${basis}; from ${where}${when ? `, ${String(when).slice(0, 10)}` : ""}`;
  }

  return { handlers };
}
