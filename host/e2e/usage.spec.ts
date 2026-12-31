import { readFile } from "node:fs/promises";
import { composer, expect, send, test } from "./fixtures";
import { expectSoundLayout } from "./layout";

const shot = process.env.REVIEW_SHOTS;

test("usage is counted per chat and model, and a used budget stops requests", async ({ chat: page, kestral }) => {
  await page.getByRole("button", { name: "New chat" }).first().click();
  await composer(page).fill("a private question");
  await send(page, "a private question");
  await expect(page.getByText("Answer to: a private question.", { exact: true })).toBeVisible();

  await page.getByRole("button", { name: "Model context" }).click();
  await expect(page.getByText(/So far this chat used [\d,]+ tokens in 1 request\./)).toBeVisible();
  await expect(page.getByText("The selected model runs locally.")).toBeVisible();
  await page.getByRole("button", { name: "Open Usage" }).click();

  const usage = page.locator(".usage");
  await expect(usage.getByRole("region", { name: "Local models" })).toContainText(/tokens/);
  await expect(usage.getByRole("row", { name: /scripted/ })).toContainText("Local");
  await expectSoundLayout(page, "usage");
  if (shot) await page.screenshot({ path: `${shot}/usage.png` });

  // The export names models and numbers, never what was said.
  const downloading = page.waitForEvent("download");
  await usage.getByRole("button", { name: "Export as CSV" }).click();
  const csv = await readFile((await (await downloading).path())!, "utf8");
  const last = kestral.model.reported.at(-1)!;
  expect(csv.trimEnd().split("\n").at(-1)).toContain(`,${last.prompt_tokens},${last.completion_tokens},`);
  expect(csv).not.toContain("private");

  await usage.getByRole("button", { name: /^Set budget for/ }).click();
  await usage.getByRole("spinbutton", { name: "Amount" }).fill("10");
  await usage.getByRole("combobox", { name: "Per", exact: true }).selectOption("day");
  await expectSoundLayout(page, "usage budget");
  if (shot) await usage.locator("form").screenshot({ path: `${shot}/usage-budget.png` });
  await usage.getByRole("button", { name: "Save budget" }).click();
  await expect(usage.getByText(/tokens used today\. Requests are stopped\./)).toBeVisible();

  await page.getByRole("button", { name: "Chat", exact: true }).first().click();
  await expect(page.getByText(/^Budget for .*Requests are stopped\./)).toBeVisible();
  const asked = kestral.model.prompts.length;
  await composer(page).fill("one more");
  await send(page, "one more");
  await expect(page.getByText(/The budget for this model provider is used up/)).toBeVisible();
  expect(kestral.model.prompts.length).toBe(asked);
  await expectSoundLayout(page, "used budget");
  if (shot) await page.screenshot({ path: `${shot}/usage-stopped.png` });

  await page.locator("[data-message]").last().getByRole("button", { name: "Open Usage" }).click();
  await usage.getByRole("button", { name: "Allow more today" }).click();
  await expect(usage.getByText(/You allowed more requests\./)).toBeVisible();
  await page.getByRole("button", { name: "Chat", exact: true }).first().click();
  await composer(page).fill("and now");
  await send(page, "and now");
  await expect(page.getByText("Answer to: and now.", { exact: true })).toBeVisible();

  // Without a budget, nothing is said about it.
  await page.getByRole("button", { name: "Open Usage" }).last().click();
  await usage.getByRole("button", { name: /^Change budget for/ }).click();
  await usage.getByRole("button", { name: "Remove budget" }).click();
  await expect(usage.getByText("No budget")).toBeVisible();
  await usage.getByRole("button", { name: "Delete records" }).click();
  await usage.getByRole("button", { name: "Delete all records" }).click();
  await expect(usage.getByText("No model was used in this time.")).toBeVisible();
});

test("usage of several providers stays readable", async ({ chat: page }) => {
  const to = new Date();
  const from = new Date(to.getTime() - 29 * 86_400_000);
  const day = (date: Date) => date.toISOString().slice(0, 10);
  const none = { not_completed: 0, cache_write: 0, cost: 0, without_tokens: 0, without_cost: 0 };
  const rows = Array.from({ length: 30 }, (_, index) => {
    const date = day(new Date(from.getTime() + index * 86_400_000));
    const size = [3, 9, 5, 0, 1, 7, 12][index % 7] * 1000;
    return [
      { ...none, day: date, profile: "llm-provider/openrouter", model: "vendor/a-model-with-a-long-name-2026", billing: "per-use", app: "chat", requests: 12, input: size * 8, output: size, cache_read: size * 5, cost: size / 90_000, without_cost: index === 3 ? 2 : 0, not_completed: index === 5 ? 1 : 0, total_ms: 48_000 },
      { ...none, day: date, profile: "llm-provider/codex", model: "subscribed", billing: "subscription", app: "chat", requests: 3, input: size * 2, output: 400, cache_read: 0, total_ms: 9_000 },
      { ...none, day: date, profile: "llm-provider/ollama", model: "small", billing: "local", app: "com.example.agent", requests: 1, input: 0, output: 0, cache_read: 0, without_tokens: 1, total_ms: 3_000 },
    ];
  }).flat();
  const budget = (profile: string, used: number, amount: number, stops: boolean) =>
    ({ profile, used, uncounted: 2, allowed: false, budget: { period: "month", unit: "dollars", amount, stops } });
  await page.route("**/api/invoke/get_usage", (route) => route.fulfill({ json: {
    from: day(from), to: day(to), rows,
    profiles: [{ id: "llm-provider/openrouter", billing: "per-use" }, { id: "llm-provider/codex", billing: "subscription" }, { id: "llm-provider/ollama", billing: "local" }],
    budgets: [budget("llm-provider/openrouter", 17.1, 20, true)],
  } }));
  await page.getByRole("button", { name: "Settings", exact: true }).first().click();
  await page.getByRole("button", { name: "Usage", exact: true }).click();
  const usage = page.locator(".usage");
  await expect(usage.getByRole("region", { name: "Billed per use" })).toContainText("At least $");
  await expect(usage.getByRole("row", { name: /^small/ })).toContainText("Unknown");
  await expectSoundLayout(page, "usage of several providers");
  await usage.getByRole("row", { name: /^small/ }).scrollIntoViewIfNeeded();
  if (shot) await page.screenshot({ path: `${shot}/usage-many.png` });
  await page.setViewportSize({ width: 1280, height: 900 });
  await page.emulateMedia({ colorScheme: "dark" });
  await expectSoundLayout(page, "usage of several providers on a desktop");
  await usage.locator(".slot").nth(20).hover();
  await expect(usage.locator("figcaption")).toContainText(/tokens, 16 requests/);
  if (shot) await page.screenshot({ path: `${shot}/usage-many-wide.png` });
});
