import { DatabaseSync } from "node:sqlite";
import { createInterface } from "node:readline";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const id = { type: "string", minLength: 1, maxLength: 128 };
const namespace = { ...id, pattern: "^[A-Za-z0-9._-]+$" };
const search = { query: { type: "string", minLength: 1, maxLength: 256 } };
export const tools = [
  ["memory.put", "Index an approved artifact in this namespace. Shared views require a released identity summary.", { artifact_id: id }],
  ["memory.query", "Find indexed facts and their original Run and artifact IDs by keywords.", search],
  ["memory.summarize", "Return an extractive digest of matching facts with sources.", search],
  ["memory.delete", "Remove an indexed copy by source artifact ID.", { artifact_id: id }],
].map(([name, description, fields]) => ({
  name, description, inputSchema: {
    type: "object", additionalProperties: false, "x-kestral-memory-v1": true,
    required: ["namespace", ...Object.keys(fields)], properties: { namespace, ...fields },
  },
}));

export function open(file) {
  const db = new DatabaseSync(file);
  const version = db.prepare("PRAGMA user_version").get().user_version;
  if (version === 0) db.exec(`
    BEGIN;
    CREATE VIRTUAL TABLE facts USING fts5(ns UNINDEXED, artifact UNINDEXED,
      source_run UNINDEXED, writer UNINDEXED, indexed_run UNINDEXED, body);
    PRAGMA user_version=1;
    COMMIT;`);
  else if (version !== 1) throw new Error("Unsupported memory format");
  const remove = db.prepare("DELETE FROM facts WHERE ns=? AND artifact=?");
  const insert = db.prepare("INSERT INTO facts VALUES (?,?,?,?,?,?)");
  const lookup = db.prepare(`SELECT artifact AS artifact_id, source_run, writer, indexed_run, body
    FROM facts WHERE ns=? AND facts MATCH ? ORDER BY rank, artifact LIMIT 8`);
  function call(name, input) {
    const { namespace: ns, _kestral: { caller, run_id, source }, artifact_id: artifact } = input;
    if (!caller || !run_id || typeof ns !== "string" || !/^[A-Za-z0-9._-]{1,128}$/.test(ns)) throw new Error("Missing binding");
    const shared = ns.startsWith("shared.");
    if (!shared && ns !== caller) throw new Error("Private namespace");
    if (name === "memory.delete") return { deleted: remove.run(ns, artifact).changes };
    if (name === "memory.put") {
      if (source?.artifact_id !== artifact || !source.provenance.run_id) throw new Error("Missing source");
      if (shared && (source.data_class !== "standard" || source.artifact_type !== "identity-summary" ||
          source.provenance.produced_by !== caller || !caller.startsWith("identity."))) throw new Error("Release required");
      const body = shared ? source.content.summary : JSON.stringify(source.content);
      if (typeof body !== "string" || Buffer.byteLength(body) > 65536) throw new Error("Invalid source");
      db.exec("BEGIN IMMEDIATE");
      try {
        remove.run(ns, artifact);
        insert.run(ns, artifact, source.provenance.run_id, caller, run_id, body);
        db.exec("COMMIT");
      } catch (error) {
        db.exec("ROLLBACK");
        throw error;
      }
      return { artifact_id: artifact, source_run: source.provenance.run_id, indexed_run: run_id };
    }
    if (!["memory.query", "memory.summarize"].includes(name)) throw new Error("Unknown tool");
    const terms = input.query.match(/[\p{L}\p{N}]+/gu);
    if (!terms || terms.length > 16) throw new Error("Use one to sixteen words");
    const hits = lookup.all(ns, terms.map(word => `"${word}"`).join(" AND "));
    const limit = name === "memory.summarize" ? 280 : 4000;
    return { namespace: ns, facts: hits.map(({ body, ...origin }) => ({
      ...origin, excerpt: body.slice(0, limit), truncated: body.length > limit,
    })) };
  }
  return { call, close: () => db.close() };
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const store = open(join(process.env.APP_HOST_DATA_DIR, "memory.sqlite"));
  const lines = createInterface({ input: process.stdin });
  lines.on("close", store.close);
  lines.on("line", line => {
    const { id, method, params } = JSON.parse(line);
    if (id == null) return;
    const send = result => process.stdout.write(JSON.stringify({ jsonrpc: "2.0", id, result }) + "\n");
    if (method === "initialize") return send({ protocolVersion: params.protocolVersion, capabilities: { tools: {} }, serverInfo: { name: "scoped-memory", version: "0.1.0" } });
    if (method === "tools/list") return send({ tools });
    if (method === "ping") return send({});
    try {
      if (method !== "tools/call") throw new Error("Unsupported method");
      const data = store.call(params.name, params.arguments);
      send({ structuredContent: data, content: [{ type: "text", text: JSON.stringify(data) }] });
    } catch (error) {
      send({ isError: true, content: [{ type: "text", text: `Memory operation refused: ${error.message}` }] });
    }
  });
}
