import { createHash } from "node:crypto";
import { writeFile } from "node:fs/promises";

export const EVIDENCE_FORMAT = "kestral-cross-machine-qualification";

export function sha256(bytes) {
  return createHash("sha256").update(bytes).digest("hex");
}

/**
 * Records every check with what was observed. A failed check stops the run,
 * and the record is still written, so a partial pass can never look complete.
 */
export class Evidence {
  #path;
  #record;
  #onFailure;

  constructor(path, header, onFailure = async () => {}) {
    this.#path = path;
    this.#onFailure = onFailure;
    this.#record = {
      format: EVIDENCE_FORMAT,
      format_version: 1,
      outcome: "running",
      started_at: new Date().toISOString(),
      finished_at: null,
      ...header,
      checks: [],
    };
  }

  /** Runs one check. `run` returns the JSON-safe observation to record. */
  async check(id, title, run) {
    const started = performance.now();
    const elapsed = () => Math.round(performance.now() - started);
    try {
      const observed = (await run()) ?? null;
      this.#record.checks.push({ id, title, status: "passed", duration_ms: elapsed(), observed });
      console.log(`ok   ${id} (${elapsed()} ms)`);
      return observed;
    } catch (error) {
      const message = error instanceof Error ? error.message : String(error);
      this.#record.checks.push({ id, title, status: "failed", duration_ms: elapsed(), error: message });
      console.error(`FAIL ${id}: ${message}`);
      await this.#onFailure(id).catch((failure) => console.error(`diagnostics failed: ${failure}`));
      await this.finish("failed");
      throw error;
    }
  }

  async finish(outcome, summary = {}) {
    Object.assign(this.#record, summary);
    this.#record.outcome = outcome;
    this.#record.finished_at = new Date().toISOString();
    await writeFile(this.#path, `${JSON.stringify(this.#record, null, 2)}\n`);
  }
}
