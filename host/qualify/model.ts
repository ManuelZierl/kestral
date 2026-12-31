import { join } from "node:path";
import type { Page, TestInfo } from "@playwright/test";

import { command, expect, send } from "../e2e/fixtures";

// KESTRAL_QUALIFY_KIND selects another provider kind and
// KESTRAL_QUALIFY_API_KEY its key, which needs a system credential store.
const { KESTRAL_QUALIFY_URL: url, KESTRAL_QUALIFY_MODEL: model, KESTRAL_QUALIFY_KIND: kind = "open-ai-compatible", KESTRAL_QUALIFY_API_KEY: key, KESTRAL_QUALIFY_SHOTS: shots } = process.env;
export const slow = 300_000;

export const cancel = (page: Page) => page.getByRole("button", { name: "Cancel", exact: true });
export const answers = (page: Page) => page.locator("article.entry.assistant");

/** Answer Kestral's own questions like an owner who agrees. */
export async function until(page: Page, done: () => Promise<void>) {
  const allow = page.getByRole("button", { name: /^(Grant permission|Allow once)$/ });
  await expect(async () => {
    if (await allow.isVisible()) await allow.click({ timeout: 1000 });
    await done();
  }).toPass({ timeout: slow, intervals: [100] });
}

export async function newChat(page: Page) {
  await page.getByRole("button", { name: "New chat" }).click();
  await expect(page.locator("article.entry")).toHaveCount(0);
}

/** Send one message and time the first visible text and the whole reply. */
async function ask(page: Page, text: string) {
  const count = await answers(page).count();
  const started = Date.now();
  await send(page, text);
  const answer = answers(page).nth(count);
  await until(page, () => expect(answer.locator(".text")).toContainText(/\p{L}|\d/u, { timeout: 100 }));
  const first = Date.now() - started;
  await until(page, () => expect(cancel(page)).toBeHidden({ timeout: 100 }));
  return { text: await answer.innerText(), first, total: Date.now() - started };
}

/** Make the model under test the default of a new chat. */
export async function useModel(page: Page) {
  if (!url || !model) throw new Error("Set KESTRAL_QUALIFY_URL and KESTRAL_QUALIFY_MODEL.");
  await command(page, "upsert_connector_config", {
    connector: { id: "llm-provider/qualified", kind, base_url: url, default_model: model, default_variant: null, default_text_verbosity: null, secret_refs: key ? { api_key: "llm-provider/qualified/api_key" } : {} },
    acknowledgeDataEgress: !/^(localhost|127\.0\.0\.1|\[::1\])$/.test(new URL(url).hostname),
  });
  if (key) await command(page, "put_secret", { owner: "llm-provider", secretName: "llm-provider/qualified/api_key", value: key });
  await command(page, "update_host_config", { patch: { host: { default_llm_profile: "qualified" } } });
}

/** Runs tasks and keeps one row for each. */
export function scorecard(page: Page) {
  const rows: Record<string, string>[] = [];
  const task = async (name: string, expected: RegExp, prompt: string) => {
    let row: Record<string, string>;
    try {
      const result = await ask(page, prompt);
      row = { task: name, result: expected.test(result.text) ? "correct" : `wrong: ${result.text.slice(0, 160)}`, "first text": `${(result.first / 1000).toFixed(1)} s`, total: `${(result.total / 1000).toFixed(1)} s` };
    } catch (error) {
      row = { task: name, result: `failed: ${String(error).split("\n")[0]}`, "first text": "", total: "" };
    }
    rows.push(row);
    console.log(Object.values(row).join(" | "));
    if (shots) await page.screenshot({ path: join(shots, `qualify-${rows.length}.png`) });
  };
  return { rows, task };
}

/** Print the results and fail for every task that did not pass. */
export async function report(rows: Record<string, string>[], info: TestInfo) {
  console.table(rows);
  await info.attach("results.json", { body: JSON.stringify(rows, null, 2), contentType: "application/json" });
  expect(rows.filter((row) => !/^(correct|stopped)$/.test(row.result))).toEqual([]);
}
