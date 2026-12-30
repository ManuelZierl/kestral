import { join } from "node:path";
import type { Page } from "@playwright/test";

import { command, expect, send, test } from "./fixtures";
import { expectSoundLayout } from "./layout";

const app = join(import.meta.dirname, "../../apps/hindsight-memory");
const APP = "com.ma-zierl.hindsight-memory";

/** One confirmed action of the app's dashboard. */
async function act(page: Page, capability: string, input: Record<string, unknown>) {
  const binding = await command(page, "open_surface", { appId: APP, surface: "dashboard" });
  const outcome = await command<{ result: { kind: string } }>(page, "submit_action", {
    binding,
    intent: { capability: { provider: APP, capability }, input, data_scope: { kind: "none" }, goal: "Set up memory" },
  });
  expect(outcome.result, capability).toMatchObject({ kind: "completed" });
}

test("a new chat gets related memories before the first answer, and says when it cannot", async ({ chat: page, kestral }) => {
  const { startFakeHindsight } = await import(join(app, "test/fake-hindsight.mjs"));
  const hindsight = await startFakeHindsight();
  try {
    const inspected = await command<{ staged_id: string; package_digest: string }>(page, "inspect_package", { packageDir: join(app, "dist") });
    const installing = command(page, "install_app", { stagedId: inspected.staged_id, packageDigest: inspected.package_digest });
    await page.getByRole("button", { name: "Grant selected" }).click();
    await installing;
    await act(page, "configure", { server_url: hindsight.url, processing: { acknowledged: true, location: "local", description: "test" } });
    hindsight.plantMemory("kestral-personal", {
      id: "mem-1",
      text: "The user's cat is called Minka and eats only fish",
      tags: ["kestral-ns:personal"],
      metadata: { kestral_namespace: "personal", kestral_origin: "imported-conversation", kestral_source: "chatgpt", kestral_title: "Choosing a vet" },
    });

    // Nothing is asked before the owner turns automatic recall on.
    await send(page, "What does my cat eat?");
    await expect(page.getByText("Answer to: What does my cat eat?.", { exact: true })).toBeVisible();
    expect(hindsight.requests.some((request: { path: string }) => request.path.endsWith("/recall"))).toBe(false);

    await command(page, "update_app_config", { appId: APP, config: { auto_capture: false, auto_recall: true } });
    await page.getByRole("button", { name: "New chat" }).click();
    await send(page, "Which food should I buy for my cat?");
    const used = page.getByText("1 memory from Hindsight Memory used");
    await expect(used).toBeVisible();
    await used.click();
    await expect(page.getByText(/Minka and eats only fish/).first()).toBeVisible();
    await expect(page.getByText(/from ChatGPT conversation "Choosing a vet"/)).toBeVisible();
    expect(kestral.model.prompts.at(-1)).toContain("Which food should I buy for my cat?");
    await expectSoundLayout(page, "recalled memories");
    if (process.env.REVIEW_SHOTS) await page.screenshot({ path: `${process.env.REVIEW_SHOTS}/mem-used.png` });

    hindsight.setDown(true);
    await send(page, "And where does the cat sleep?");
    await expect(page.getByText("Answer to: And where does the cat sleep?.", { exact: true })).toBeVisible();
    await expect(page.getByText(/Answered without Hindsight Memory: .*503/)).toBeVisible();
    await expectSoundLayout(page, "a reply without memory");
    if (process.env.REVIEW_SHOTS) await page.screenshot({ path: `${process.env.REVIEW_SHOTS}/mem-failed.png` });
  } finally {
    await hindsight.close();
    await command(page, "uninstall_app", { appId: APP, purgeSecrets: true, purgeData: true }).catch(() => undefined);
  }
});
