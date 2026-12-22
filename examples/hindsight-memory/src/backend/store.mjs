// Durable app state in APP_HOST_DATA_DIR. One versioned JSON document,
// replaced atomically. A corrupt or newer file is refused rather than
// rewritten, so the owner's ledger is never silently lost.

import { mkdirSync, readFileSync, renameSync, rmSync, writeFileSync, openSync, fsyncSync, closeSync, existsSync } from "node:fs";
import { join } from "node:path";

import { PRINCIPAL_PATTERN } from "./tools.mjs";

export const STATE_FORMAT_VERSION = 1;
export const STATE_FILE = "memory-state.json";
const MAX_JOBS = 50;

export class StateError extends Error {
  constructor(message) {
    super(message);
    this.name = "StateError";
  }
}

export function defaultState() {
  return {
    format_version: STATE_FORMAT_VERSION,
    settings: {
      server_url: "http://127.0.0.1:8888",
      processing: { acknowledged: false, location: null, description: "", acknowledged_at: null },
      recall_max_results: 8,
      default_namespace: "personal",
      namespaces: {
        personal: { title: "Personal", bank_id: "kestral-personal", principal: "chat", chat_access: true, retention_days: null, bank_config: {} },
      },
    },
    threads: {},
    sources: {},
    jobs: {},
  };
}

function isObject(value) {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

export function validateState(state) {
  if (!isObject(state)) throw new StateError("state root must be an object");
  if (state.format_version !== STATE_FORMAT_VERSION) {
    throw new StateError(`unsupported state format_version ${JSON.stringify(state.format_version)}; this package reads format ${STATE_FORMAT_VERSION}`);
  }
  for (const key of ["settings", "threads", "sources", "jobs"]) {
    if (!isObject(state[key])) throw new StateError(`state.${key} must be an object`);
  }
  const { settings } = state;
  check(typeof settings.server_url === "string" && /^https?:\/\//.test(settings.server_url), "settings.server_url");
  const { processing } = settings;
  check(isObject(processing) && typeof processing.acknowledged === "boolean", "settings.processing");
  check(processing.location === null || processing.location === "local" || processing.location === "external", "settings.processing.location");
  check(typeof processing.description === "string", "settings.processing.description");
  check(processing.acknowledged_at === null || isTime(processing.acknowledged_at), "settings.processing.acknowledged_at");
  check(!processing.acknowledged || (processing.location !== null && isTime(processing.acknowledged_at)), "settings.processing acknowledgement");
  check(Number.isInteger(settings.recall_max_results) && settings.recall_max_results >= 1 && settings.recall_max_results <= 25, "settings.recall_max_results");
  check(isObject(settings.namespaces), "settings.namespaces");
  const banks = new Set();
  for (const [name, config] of Object.entries(settings.namespaces)) {
    const at = `settings.namespaces.${name}`;
    check(/^[a-z0-9][a-z0-9-]{0,47}$/.test(name) && isObject(config), at);
    check(typeof config.title === "string" && config.title.length > 0, `${at}.title`);
    check(typeof config.bank_id === "string" && /^[A-Za-z0-9][A-Za-z0-9_.-]{0,127}$/.test(config.bank_id) && !banks.has(config.bank_id), `${at}.bank_id`);
    banks.add(config.bank_id);
    // Files written before namespaces had principals belong to Chat.
    check(config.principal === undefined || (typeof config.principal === "string" && new RegExp(PRINCIPAL_PATTERN).test(config.principal)), `${at}.principal`);
    check(typeof config.chat_access === "boolean", `${at}.chat_access`);
    check(config.retention_days === null || (Number.isInteger(config.retention_days) && config.retention_days >= 1), `${at}.retention_days`);
    check(isObject(config.bank_config), `${at}.bank_config`);
  }
  check(typeof settings.default_namespace === "string" && isObject(settings.namespaces[settings.default_namespace]), "settings.default_namespace");
  for (const [id, policy] of Object.entries(state.threads)) {
    check(isObject(policy), `threads.${id}`);
    check(policy.excluded === undefined || typeof policy.excluded === "boolean", `threads.${id}.excluded`);
    check(policy.namespace === undefined || policy.namespace === null || typeof policy.namespace === "string", `threads.${id}.namespace`);
    check(policy.context_revision === undefined || Number.isInteger(policy.context_revision), `threads.${id}.context_revision`);
  }
  for (const [key, source] of Object.entries(state.sources)) {
    const at = `sources.${key}`;
    check(isObject(source) && source.key === key && typeof source.namespace === "string" && typeof source.document_id === "string", at);
    check(key === `${source.namespace}|${source.document_id}`, `${at}.key`);
    check(["retained", "failed"].includes(source.status) && typeof source.origin === "string", `${at}.status`);
    check(source.stored_at === undefined || isTime(source.stored_at), `${at}.stored_at`);
    check(source.attempt === undefined || (isObject(source.attempt) && typeof source.attempt.operation_id === "string" && typeof source.attempt.content_hash === "string"), `${at}.attempt`);
    check(source.status !== "retained" || (typeof source.content_hash === "string" && isTime(source.stored_at)), `${at}.content_hash`);
  }
  for (const [id, job] of Object.entries(state.jobs)) {
    check(isObject(job) && job.id === id && typeof job.namespace === "string" && isObject(job.outcomes), `jobs.${id}`);
  }
  return state;
}

function isTime(value) {
  return typeof value === "string" && !Number.isNaN(Date.parse(value));
}

function check(condition, field) {
  if (!condition) throw new StateError(`${STATE_FILE} has an invalid ${field}; it was left untouched`);
}

export function openStore(dataDir) {
  if (typeof dataDir !== "string" || dataDir === "") throw new StateError("APP_HOST_DATA_DIR is not set");
  mkdirSync(dataDir, { recursive: true });
  const path = join(dataDir, STATE_FILE);
  const temp = `${path}.tmp`;
  // A leftover temp file means a write was interrupted before its rename; the
  // previous complete file remains authoritative.
  if (existsSync(temp)) rmSync(temp, { force: true });

  let state;
  if (existsSync(path)) {
    let parsed;
    try {
      parsed = JSON.parse(readFileSync(path, "utf8"));
    } catch (error) {
      throw new StateError(`${STATE_FILE} is not valid JSON (${error.message}); it was left untouched`);
    }
    state = validateState(parsed);
  } else {
    state = defaultState();
  }

  function persist() {
    const bytes = `${JSON.stringify(state, null, 2)}\n`;
    writeFileSync(temp, bytes, "utf8");
    const handle = openSync(temp, "r+");
    try {
      fsyncSync(handle);
    } finally {
      closeSync(handle);
    }
    renameSync(temp, path);
  }

  return {
    path,
    get state() {
      return state;
    },
    // Apply a mutation to a copy and persist it; the in-memory state changes
    // only after the file replacement succeeds.
    update(mutate) {
      const previous = state;
      const candidate = structuredClone(state);
      const result = mutate(candidate);
      const jobs = Object.values(candidate.jobs).sort((a, b) => String(b.updated_at).localeCompare(String(a.updated_at)));
      for (const job of jobs.slice(MAX_JOBS)) delete candidate.jobs[job.id];
      validateState(candidate);
      state = candidate;
      try {
        persist();
      } catch (error) {
        state = previous;
        throw new StateError(`could not save ${STATE_FILE}: ${error.message}`);
      }
      return result;
    },
  };
}
