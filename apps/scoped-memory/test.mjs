import test from "node:test";
import assert from "node:assert/strict";
import { open } from "./dist/backend/server.mjs";

const source = {
  artifact_id: "a1", provenance: { run_id: "origin", produced_by: "identity.finance" },
  content: { summary: "rent paid" }, data_class: "local-only", artifact_type: "identity-summary",
};
function args(namespace, caller = "identity.finance") {
  return { namespace, artifact_id: "a1", query: "rent", _kestral: { caller, run_id: "index", source } };
}

test("private recall isolates identities, preserves provenance, removes indexed copies", t => {
  const db = open(":memory:");
  t.after(db.close);
  const input = args("identity.finance");
  db.call("memory.put", input);
  db.call("memory.put", input);
  assert.throws(() => db.call("memory.query", args(input.namespace, "identity.cloud")), /Private/);
  assert.deepEqual(db.call("memory.query", args("identity.cloud", "identity.cloud")).facts, []);
  const { facts } = db.call("memory.summarize", input);
  assert.equal(facts.length, 1);
  assert.equal(facts[0].source_run, "origin");
  assert.equal(facts[0].artifact_id, "a1");
  assert.equal(facts[0].indexed_run, "index");
  db.call("memory.delete", input);
  assert.deepEqual(db.call("memory.query", input).facts, []);
});
test("shared recall requires a released summary from the writer", t => {
  const db = open(":memory:");
  t.after(db.close);
  const input = args("shared.budget");
  assert.throws(() => db.call("memory.put", input), /Release/);
  input._kestral.source = { ...source, data_class: "standard" };
  db.call("memory.put", input);
  assert.equal(db.call("memory.query", args(input.namespace, "identity.cloud")).facts[0].excerpt, "rent paid");
});
