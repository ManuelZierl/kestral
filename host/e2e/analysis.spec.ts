import { readFile } from "node:fs/promises";
import { join } from "node:path";

import { command, expect, send, test } from "./fixtures";
import { expectSoundLayout } from "./layout";

const packageDir = join(import.meta.dirname, "../../apps/analysis/dist");
const APP = "com.ma-zierl.analysis";
const shot = process.env.REVIEW_SHOTS;

const program = `const rows = readTable("sales.tsv");
const totals = Object.values(rows.reduce((all, { month, amount }) => {
  (all[month] ??= { month, amount: 0 }).amount += amount;
  return all;
}, {}));
save("sales by month.svg", { title: "Sales by month", data: { values: totals }, mark: "bar",
  encoding: { x: { field: "month", type: "ordinal", sort: null }, y: { field: "amount", type: "quantitative" } } });
save("totals.xlsx", totals);
save("report.pdf", "# Sales\\n\\nThe total is **32.5**.");
save("notes.md", "# Notes\\n\\nFebruary was better.");
console.log(totals);`;

test("an attached table becomes a chart and files that can be saved and removed", async ({ chat: page, kestral }) => {
  const { toolUses } = kestral.model;
  try {
    // Without an app that can use it, the owner learns so before the upload.
    const attach = page.locator('input[type="file"]');
    const table = { name: "sales.tsv", mimeType: "text/tab-separated-values", buffer: Buffer.from("month\tamount\nJan\t10\nJan\t4\nFeb\t18.5\n") };
    await attach.setInputFiles(table);
    const attached = page.getByRole("list", { name: "Attached documents" });
    await expect(attached.getByRole("alert")).toContainText("No installed app can use this file");
    await attached.getByRole("button", { name: "Dismiss sales.tsv" }).click();

    const inspected = await command<{ staged_id: string; package_digest: string }>(page, "inspect_package", { packageDir });
    const installing = command(page, "install_app", { stagedId: inspected.staged_id, packageDigest: inspected.package_digest });
    await page.getByRole("button", { name: "Grant selected" }).click();
    await installing;

    await attach.setInputFiles(table);
    await expect(attached.getByText("The model does not see the content")).toBeVisible();
    if (shot) await page.screenshot({ path: `${shot}/analysis-attached.png` });
    await expectSoundLayout(page, "an attached data file");

    let result = "";
    toolUses["Chart the sales"] = {
      tool: "analysis_run",
      arguments: { code: program, files: ["sales.tsv"] },
      answer: (output) => {
        result = output;
        return "February was better.";
      },
    };
    await send(page, "Chart the sales");
    const reply = page.locator("article.entry.assistant").last();
    await expect(reply.getByText("February was better.", { exact: true })).toBeVisible({ timeout: 30_000 });
    // The model learns the numbers and the names, but receives no file.
    expect(result).toContain('{\\"month\\":\\"Feb\\",\\"amount\\":18.5}');
    expect(result).toContain("sales by month.svg");
    expect(result).not.toMatch(/base64|sha256|readTable/);

    const chart = reply.getByRole("img", { name: "sales by month.svg" });
    await expect(chart).toBeVisible();
    expect(await chart.evaluate((image: HTMLImageElement) => image.naturalWidth)).toBeGreaterThan(100);
    await reply.getByRole("button", { name: "Preview notes.md" }).click();
    await expect(reply.getByText("# Notes February was better.", { exact: true })).toBeVisible();
    const downloading = page.waitForEvent("download");
    await reply.getByRole("button", { name: "Download report.pdf" }).click();
    const download = await downloading;
    expect(download.suggestedFilename()).toBe("report.pdf");
    expect((await readFile((await download.path())!)).subarray(0, 5).toString()).toBe("%PDF-");
    await reply.getByText("How these files were made").click();
    await expect(reply.getByText('readTable("sales.tsv")')).toBeVisible();
    await expectSoundLayout(page, "a reply with created files");
    if (shot) {
      await reply.screenshot({ path: `${shot}/analysis-reply.png` });
      await page.emulateMedia({ colorScheme: "dark" });
      await chart.scrollIntoViewIfNeeded();
      await page.screenshot({ path: `${shot}/analysis-reply-dark.png` });
      await page.emulateMedia({ colorScheme: "light" });
    }

    await reply.getByRole("button", { name: "Open in Artifacts" }).click();
    const card = page.locator("article.card").filter({ hasText: "report.pdf" });
    await expect(card.getByRole("img", { name: "sales by month.svg" })).toBeVisible();
    await expectSoundLayout(page, "an artifact with files");
    if (shot) await card.screenshot({ path: `${shot}/analysis-artifact.png` });
    const [artifact] = (await command<{ artifact_id: string; content: { files: { sha256: string }[] } }[]>(page, "list_artifacts"))
      .filter(({ content }) => content?.files);
    await card.getByRole("button", { name: "Purge content" }).click();
    await card.getByRole("button", { name: "Purge permanently" }).click();
    await expect(page.getByText("Purged artifact")).toBeVisible();
    await expect(command(page, "get_artifact_file", { artifactId: artifact.artifact_id, sha256: artifact.content.files[0].sha256 }))
      .rejects.toThrow(/no such file/);
  } finally {
    delete toolUses["Chart the sales"];
    await command(page, "uninstall_app", { appId: APP, purgeSecrets: true, purgeData: true }).catch(() => undefined);
    await page.reload();
  }
});
