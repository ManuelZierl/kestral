// The rule that no step runs twice by itself, with a stop at every point.
import assert from "node:assert/strict";
import test from "node:test";

import { ScriptRun } from "../app/ui/runs.mjs";

/** `window.appHost` state and artifacts: survive any restart of the app. */
class Store {
  entry = { revision: 0, value: null };
  artifacts = [];
  /** Fails the n-th write from now on: "before" or "after" it is stored. */
  failure = null;

  async getState() {
    return structuredClone(this.entry);
  }

  async putState(_key, expected, value) {
    if (this.failure && this.failure.writes-- === 0) {
      const { when } = this.failure;
      this.failure = null;
      if (when === "after") this.entry = { revision: expected + 1, value: structuredClone(value) };
      throw new Error("stopped");
    }
    if (expected !== this.entry.revision) throw new Error("stale revision");
    this.entry = { revision: expected + 1, value: structuredClone(value) };
    return structuredClone(this.entry);
  }

  async listArtifacts() {
    return structuredClone(this.artifacts);
  }
}

/** The engine's contract for a script of two writes, counting effects. */
class Engine {
  effects = [0, 0];
  /** What the next step does: "ok", "deny", "fail", "reject" or "vanish". */
  next = "ok";

  constructor(store) {
    this.store = store;
  }

  report(journal, answers = null) {
    const { done, last } = journal;
    const next = done === 2
      ? { kind: "done", result: "2" }
      : { kind: "step", operation: `k-${done + 1}`, previous: last };
    return { kind: "progress", answers, steps: [], next, journal: JSON.stringify(journal) };
  }

  job = async (job) => {
    if (job.job === "start") return this.report({ done: 0, last: null });
    const journal = JSON.parse(job.journal);
    if (job.job === "show") return this.report(journal);
    assert.equal(job.operation, `k-${journal.done + 1}`);
    const behavior = this.next;
    this.next = "ok";
    if (journal.last?.kind === "failed" && !job.repeat) return { kind: "rejected", error: "failed before" };
    if (behavior === "reject") return { kind: "rejected", error: "no such tool" };
    if (behavior !== "deny") this.effects[journal.done] += 1;
    if (behavior === "vanish") throw new Error("Kestral stopped");
    if (behavior === "deny") {
      if (journal.last?.kind !== "failed") journal.last = { kind: "not-run" };
    } else if (behavior === "fail") {
      journal.last = { kind: "failed" };
    } else {
      journal.last = null;
      journal.done += 1;
    }
    const report = this.report(journal, job.attempt);
    const content = [{ role: "assistant", content: JSON.stringify(report) }];
    this.store.artifacts.push({ artifact_type: "agent-transcript", content });
    return report;
  };
}

async function setup() {
  const store = new Store();
  const engine = new Engine(store);
  const reopen = async () => {
    const run = new ScriptRun(store, engine.job);
    await run.load();
    return run;
  };
  const run = await reopen();
  await run.start("script", "goal");
  return { store, engine, run, reopen };
}

test("a run continues after a restart without repeating a finished step", async () => {
  const { engine, run, reopen } = await setup();
  await run.step();
  const reopened = await reopen();
  assert.equal(reopened.uncertain, false);
  await reopened.step();
  assert.equal(reopened.report.next.kind, "done");
  assert.deepEqual(engine.effects, [1, 1]);
  await assert.rejects(reopened.step(), /no step/);
});

test("a stop around any write never repeats a step by itself", async () => {
  // Writes of one step: 0 is the intent, 1 is the answer.
  for (const writes of [0, 1]) {
    for (const when of ["before", "after"]) {
      const { store, engine, run, reopen } = await setup();
      store.failure = { writes, when };
      await assert.rejects(run.step(), /stopped/);
      const ran = writes;
      assert.equal(engine.effects[0], ran);
      const reopened = await reopen();
      if (writes === 0 && when === "after") {
        // The intent is saved and nothing else is known.
        assert.equal(reopened.uncertain, true);
        await assert.rejects(reopened.step(), /may have taken effect/);
        assert.equal(engine.effects[0], 0);
        await reopened.step(true);
      } else {
        // Nothing was requested, or the recorded answer was found.
        assert.equal(reopened.uncertain, false);
        await reopened.step();
      }
      assert.deepEqual(engine.effects, ran ? [1, 1] : [1, 0], `${writes} ${when}`);
    }
  }
});

test("a step without an answer stays open until the owner repeats it", async () => {
  const { engine, run, reopen } = await setup();
  engine.next = "vanish";
  await assert.rejects(run.step(), /Kestral stopped/);
  assert.equal(run.uncertain, true);
  await assert.rejects(run.step(), /may have taken effect/);
  const reopened = await reopen();
  await assert.rejects(reopened.step(), /may have taken effect/);
  assert.deepEqual(engine.effects, [1, 0]);

  // Tries that do not run leave the first one unresolved, also when their
  // answers are only found after a restart.
  for (const behavior of ["deny", "reject"]) {
    engine.next = behavior;
    await reopened.step(true);
    assert.equal(reopened.uncertain, true, behavior);
    assert.equal((await reopen()).uncertain, true, behavior);
  }
  await reopened.step(true);
  assert.equal(reopened.uncertain, false);
  assert.deepEqual(engine.effects, [2, 0]);
});

test("the answer to an earlier try is not taken for the lost one", async () => {
  const { engine, run, reopen } = await setup();
  engine.next = "deny";
  await run.step();
  assert.equal(run.uncertain, false);
  engine.next = "vanish";
  await assert.rejects(run.step(), /Kestral stopped/);
  const reopened = await reopen();
  assert.equal(reopened.uncertain, true);
  assert.deepEqual(engine.effects, [1, 0]);
});

test("a failed step is repeated only by the owner", async () => {
  const { engine, run } = await setup();
  engine.next = "fail";
  await run.step();
  await assert.rejects(run.step(), /may have taken effect/);
  assert.deepEqual(engine.effects, [1, 0]);
});

test("two windows cannot both request the same step", async () => {
  const { engine, run, reopen } = await setup();
  const other = await reopen();
  await run.step();
  await assert.rejects(other.step(), /stale revision/);
  assert.deepEqual(engine.effects, [1, 0]);
});
