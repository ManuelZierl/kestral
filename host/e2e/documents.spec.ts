import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import type { Page } from "@playwright/test";

import { DOCUMENT_APP, writeDocumentApp } from "./documentApp";
import { command, expect, send, test } from "./fixtures";
import { expectSoundLayout } from "./layout";

const attached = (page: Page) => page.getByRole("list", { name: "Attached documents" });
const attach = (page: Page, ...files: { name: string; mimeType: string; buffer: Buffer }[]) =>
  page.locator("form.composer input[type=file]").setInputFiles(files);
const text = (name: string, content: string) => ({ name, mimeType: "text/plain", buffer: Buffer.from(content) });
const shot = async (page: Page, name: string) => {
  if (process.env.REVIEW_SHOTS) await page.screenshot({ path: `${process.env.REVIEW_SHOTS}/${name}.png` });
};

test("documents are read by an app, sent with every question, and forgotten when removed", async ({ chat: page, kestral }) => {
  await attach(page, text("early.pdf", "x"));
  await expect(attached(page).getByRole("alert")).toContainText("No installed app can read documents");
  await expect(attached(page).getByRole("button", { name: "Open Apps" })).toBeVisible();
  await page.getByRole("button", { name: "Dismiss early.pdf" }).click();

  const directory = await mkdtemp(join(tmpdir(), "kestral-documents-"));
  try {
    const inspected = await command<{ staged_id: string; package_digest: string }>(page, "inspect_package", { packageDir: await writeDocumentApp(directory) });
    const installing = command(page, "install_app", { stagedId: inspected.staged_id, packageDigest: inspected.package_digest });
    await page.getByRole("button", { name: "Grant selected" }).click();
    await installing;

    await attach(page, text("report.pdf", "Harbour annual report\nThe revenue was 4.7 million euro\nStaff: 214"), text("locked.pdf", "%broken"));
    await expect(attached(page).getByText("read by Paper Reader")).toBeVisible();
    await expect(attached(page).getByRole("alert")).toContainText("needs a password");
    await attached(page).getByText("report.pdf").click();
    await expect(attached(page).getByText("page 2: 1 image region(s) not read")).toBeVisible();
    await expectSoundLayout(page, "a chat with documents");
    await shot(page, "documents-draft");
    await page.getByRole("button", { name: "Dismiss locked.pdf" }).click();

    await attach(page, text("endless.md", "slow"));
    await expect(attached(page).getByText(/Reading, \d+ of 100 pages/)).toBeVisible();
    await expect(page.getByRole("button", { name: "send message" })).toBeDisabled();
    await shot(page, "documents-reading");
    await page.getByRole("button", { name: "Cancel endless.md" }).click();
    await expect(attached(page).getByText("endless.md")).toBeHidden();

    await send(page, "How high was the revenue?");
    await expect(page.getByText(/^Answer to: How high was the revenue\?/)).toBeVisible();
    await page.getByText("1 passage from your documents used").click();
    await expect(page.getByText("report.pdf, page 2", { exact: true })).toBeVisible();
    await expectSoundLayout(page, "a reply from documents");
    await shot(page, "documents-reply");

    // The next question still knows the document.
    await send(page, "How many staff?");
    await expect(page.getByText(/^Answer to: How many staff\?/)).toBeVisible();
    await expect(page.getByText("1 passage from your documents used")).toHaveCount(2);

    await command(page, "uninstall_app", { appId: DOCUMENT_APP, purgeSecrets: true, purgeData: true });
    await send(page, "And without the app?");
    await expect(page.getByText(/Answered without your documents\. Paper Reader: it is not installed/)).toBeVisible();
    expect(kestral.model.prompts.at(-1)).toContain("And without the app?");
  } finally {
    await command(page, "uninstall_app", { appId: DOCUMENT_APP, purgeSecrets: true, purgeData: true }).catch(() => undefined);
    await rm(directory, { recursive: true, force: true });
  }
});
