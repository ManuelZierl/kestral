import { createServer } from "node:http";
import { once } from "node:events";
import { join } from "node:path";
import type { AddressInfo } from "node:net";

import { command, expect, send, test } from "./fixtures";
import { expectSoundLayout } from "./layout";

const packageDir = join(import.meta.dirname, "../../apps/web-search/dist");
const APP = "com.ma-zierl.web-search";

test("one approval covers a research run, whose sources and failures are listed", async ({ chat: page, kestral }) => {
  // A search service of the owner. Its results point to an address that is
  // never public, so this test contacts no other computer.
  let answer = () => {};
  const waiting = new Promise<void>((resolve) => (answer = resolve));
  const search = createServer(async (request, response) => {
    if (request.url!.includes("quay")) await waiting;
    response.end(JSON.stringify({ results: [
      { url: `https://192.0.2.1/${request.url!.includes("quay") ? "quay" : "depth"}`, title: "Harbour report", content: "The basin is 14 metres deep." },
    ] }));
  }).listen(0, "127.0.0.1");
  await once(search, "listening");
  const { toolUses } = kestral.model;
  try {
    const inspected = await command<{ staged_id: string; package_digest: string }>(page, "inspect_package", { packageDir });
    const installing = command(page, "install_app", { stagedId: inspected.staged_id, packageDigest: inspected.package_digest });
    await page.getByRole("button", { name: "Grant selected" }).click();
    await installing;
    await command(page, "update_app_config", { appId: APP, config: {
      backend: "searxng", searxng_url: `http://127.0.0.1:${(search.address() as AddressInfo).port}`,
      max_results: 3, timeout_seconds: 10, max_response_kib: 512, max_page_characters: 6000,
      max_pdf_mib: 10, research_pages: 4, research_seconds: 45, research_characters: 16000,
    } });

    toolUses["How deep is the harbour"] = {
      tool: "web_research",
      arguments: { question: "How deep is the harbour?", queries: ["harbour depth", "quay depth"], urls: ["https://10.0.0.7/private"] },
      answer: (result) => `It is 14 metres deep ${/\[src:[0-9a-f]{16}\]/.exec(result)![0]}, and nobody checked it [src:0000000000000000].`,
    };
    await send(page, "How deep is the harbour?");
    const approval = page.getByRole("alertdialog");
    // The owner sees everything that leaves before it leaves.
    for (const text of ["harbour depth", "quay depth", "https://10.0.0.7/private"]) await expect(approval.getByText(text)).toBeVisible();
    if (process.env.REVIEW_SHOTS) await page.screenshot({ path: `${process.env.REVIEW_SHOTS}/research-approval.png` });
    await approval.getByRole("button", { name: "Allow once" }).click();
    await expect(page.getByText("Using Web Search")).toBeVisible();
    answer();

    const reply = page.locator("article.entry.assistant").last();
    await expect(reply.getByRole("link", { name: "Source 1: Harbour report" })).toHaveAttribute("href", "https://192.0.2.1/depth");
    await expect(page.getByText("Using Web Search")).toBeHidden();
    await reply.getByText("Retrieved sources (2, 3 failed)").click();
    await expect(reply.getByText(/https:\/\/10\.0\.0\.7\/private.*not a public address/)).toBeVisible();
    await expectSoundLayout(page, "a reply from web research");
    if (process.env.REVIEW_SHOTS) await page.screenshot({ path: `${process.env.REVIEW_SHOTS}/research-sources.png` });
  } finally {
    delete toolUses["How deep is the harbour"];
    search.closeAllConnections();
    search.close();
    await command(page, "uninstall_app", { appId: APP, purgeSecrets: true, purgeData: true }).catch(console.error);
  }
});
