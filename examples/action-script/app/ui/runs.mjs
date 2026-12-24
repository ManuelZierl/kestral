// The saved script run and the rule that no step runs twice by itself.
//
// Before a step is requested, the try gets an ID that is saved as `attempt`. It
// is cleared only together with the answer. If the app, the browser or Kestral
// stops in between, the ID is still there: the step may have happened, and
// only the owner can decide to run it again.
export const KEY = "run";
const FORMAT = 1;

/** The report inside an `agent.run` transcript, or null. */
export function reportIn(artifact) {
  if (artifact?.artifact_type !== "agent-transcript") return null;
  try {
    return JSON.parse(artifact.content.at(-1).content);
  } catch {
    return null;
  }
}

function randomId() {
  const bytes = crypto.getRandomValues(new Uint8Array(12));
  return Array.from(bytes, (byte) => byte.toString(16).padStart(2, "0")).join("");
}

export class ScriptRun {
  /**
   * `store`: `getState`, `putState` and `listArtifacts` of `window.appHost`.
   * `job(job)`: runs one engine job; resolves to its report, or rejects when
   * the outcome is not known.
   */
  constructor(store, job) {
    this.store = store;
    this.job = job;
    this.revision = 0;
    /** `{format, goal, journal, attempt, doubt}` or null. */
    this.saved = null;
    this.report = null;
  }

  /** Whether the next step may already have happened. */
  get uncertain() {
    if (this.saved === null) return false;
    const { attempt, doubt } = this.saved;
    return attempt !== null || doubt || this.report?.next.previous?.kind === "failed";
  }

  async load() {
    const { revision, value } = await this.store.getState(KEY);
    this.revision = revision;
    this.saved = value;
    this.report = null;
    if (value === null) return;
    if (value.format !== FORMAT) throw new Error("This saved run is from another version.");
    if (value.attempt !== null) await this.recover();
    const report = await this.job({ job: "show", journal: this.saved.journal });
    if (report.kind !== "progress") {
      throw new Error(`The saved run is kept but cannot continue now: ${report.error}`);
    }
    this.report = report;
  }

  /** Look for an answer that Kestral recorded but this app never saved. */
  async recover() {
    const artifacts = await this.store.listArtifacts().catch(() => []);
    const answer = artifacts
      .map(reportIn)
      .find((report) => report?.kind === "progress" && report.answers === this.saved.attempt);
    if (answer) await this.settle(answer);
  }

  async start(source, goal) {
    const report = await this.job({ job: "start", key: randomId(), source });
    if (report.kind === "progress") {
      const { journal } = report;
      await this.save({ format: FORMAT, goal, journal, attempt: null, doubt: false });
      this.report = report;
    }
    return report;
  }

  /** Run the next step. `repeat` is the owner's decision about an open one. */
  async step(repeat = false) {
    const next = this.report?.next;
    if (next?.kind !== "step") throw new Error("There is no step to run.");
    const doubt = this.uncertain;
    if (doubt && !repeat) throw new Error("The last try of this step may have taken effect.");
    const attempt = randomId();
    await this.save({ ...this.saved, attempt, doubt });
    const { journal } = this.saved;
    const report = await this.job({ job: "step", journal, operation: next.operation, attempt, repeat });
    await this.settle(report);
    return report;
  }

  /** Save an answer. A try that did not run leaves an earlier doubt open. */
  async settle(report) {
    const ran = report.kind === "progress" && report.next.previous?.kind !== "not-run";
    const journal = report.kind === "progress" ? report.journal : this.saved.journal;
    await this.save({ ...this.saved, journal, attempt: null, doubt: !ran && this.saved.doubt });
    if (report.kind === "progress") this.report = report;
  }

  async discard() {
    await this.save(null);
    this.report = null;
  }

  async save(value) {
    // Rejects when another window changed the run since it was loaded.
    const { revision } = await this.store.putState(KEY, this.revision, value);
    this.revision = revision;
    this.saved = value;
  }
}
