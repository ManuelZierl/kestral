import { readFile } from "node:fs/promises";
import { join } from "node:path";

import { command, expect, test } from "../e2e/fixtures";
import { newChat, report, scorecard, slow, useModel } from "./model";

// Asks the model under test questions that need the real web: Wikipedia and
// arXiv. A model on a processor alone would need minutes to read the default
// amount of page text.
//
//   KESTRAL_QUALIFY_WEB_SEARCH  another build of the package, for a network
//                               that needs different launch arguments
const packageDir = process.env.KESTRAL_QUALIFY_WEB_SEARCH ?? join(import.meta.dirname, "../../apps/web-search/dist");
const cited = (fact: string) => new RegExp(`^(?=[\\s\\S]*(?:${fact}))[\\s\\S]*\\[src:[0-9a-f]{16}\\]`);

test("web research", async ({ chat: page }, info) => {
  test.setTimeout(5 * slow);
  await useModel(page);
  const inspected = await command<{ staged_id: string; package_digest: string }>(page, "inspect_package", { packageDir });
  const installing = command(page, "install_app", { stagedId: inspected.staged_id, packageDigest: inspected.package_digest });
  await page.getByRole("button", { name: "Grant selected" }).click();
  await installing;

  const { manifest } = JSON.parse(await readFile(join(packageDir, "app.json"), "utf8"));
  const settings = manifest.config_declarations[0].default;
  await command(page, "update_app_config", { appId: "com.ma-zierl.web-search", config: { ...settings, research_characters: 5000 } });
  const { rows, task } = scorecard(page);
  const ask = async (...[name, expected, prompt]: Parameters<typeof task>) => {
    await newChat(page);
    await task(name, expected, prompt);
    const unmatched = await page.locator("article.entry .citation.unmatched").count();
    if (unmatched) rows.at(-1)!.result += `, ${unmatched} citations without a source`;
  };
  await ask("summary of a paper", cited("Transformer|attention"), "Summarize https://arxiv.org/pdf/1706.03762 in three sentences and cite it.");
  await ask("two facts from the web", cited("1928"), "Research on the web who discovered penicillin and in which year. Cite your sources.");
  await ask("address that does not exist", /not|unable|could ?n.t|cannot|404/i, "Read https://example.com/this-page-does-not-exist and tell me what it says.");
  await report(rows, info);
  expect(await page.locator(".citation.unmatched").count()).toBe(0);
});
