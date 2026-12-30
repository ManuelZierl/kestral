import { Uint8ArrayWriter, TextReader, ZipWriter } from "@zip.js/zip.js/lib/zip-core-external.js";
import { chatgptConversation, chatgptNode, claudeConversation } from "../src/lib/chat/import/fixtures";
import { command, composer, expect, send, test } from "./fixtures";
import { expectSoundLayout } from "./layout";

const shot = process.env.REVIEW_SHOTS;

async function exported(conversations: unknown[]): Promise<{ name: string; mimeType: string; buffer: Buffer }> {
  const zip = new ZipWriter(new Uint8ArrayWriter(), { useWebWorkers: false });
  await zip.add("conversations.json", new TextReader(JSON.stringify(conversations)));
  return { name: "export.zip", mimeType: "application/zip", buffer: Buffer.from((await zip.close()) as Uint8Array) };
}

/** Enough text for several requests to the host. */
const long = (index: number) => ({
  id: `long-${index}`, conversation_id: `long-${index}`, title: `Long talk ${index}`, create_time: 1700000000 + index, update_time: 1700000000 + index, current_node: "b2",
  mapping: { b1: chatgptNode("b1", null, ["b2"], "user", { content_type: "text", parts: [`Question ${index} "quoted" \\ 😀`] }), b2: chatgptNode("b2", "b1", [], "assistant", { content_type: "text", parts: [`Größe ${index} 😀 `.repeat(3000)] }) },
});

test("chats of another assistant are previewed, imported, continued and removed again", async ({ chat: page, kestral }) => {
  await page.getByRole("button", { name: "Settings", exact: true }).first().click();
  await page.getByRole("button", { name: "Chat", exact: true }).last().click();
  const section = page.getByRole("region", { name: "Import chats" });
  await section.scrollIntoViewIfNeeded();
  const file = await exported([chatgptConversation, ...Array.from({ length: 12 }, (_, index) => long(index))]);
  const prompts = kestral.model.prompts.length;
  await section.getByLabel("Choose export file").setInputFiles(file);
  await expect(section.getByText("ChatGPT · 13 chats")).toBeVisible();
  await expect(section.getByText(/Not taken over: 2 messages from other versions/)).toBeVisible();
  await expectSoundLayout(page, "import preview");
  if (shot) await section.screenshot({ path: `${shot}/import-preview.png` });
  await section.getByRole("checkbox", { name: /Long talk 3/ }).uncheck();
  await section.getByRole("button", { name: "Import 12 chats" }).click();
  await expect(section.getByText("12 chats added.")).toBeVisible();
  if (shot) await section.screenshot({ path: `${shot}/import-done.png` });

  // The same file again offers only what is missing.
  await section.getByLabel("Choose export file").setInputFiles(file);
  await expect(section.getByRole("button", { name: "Import 1 chat" })).toBeVisible();
  await expect(section.getByRole("checkbox", { name: /Straßen in Köln.*Already imported/ })).toBeDisabled();
  await section.getByRole("button", { name: "Cancel" }).click();
  expect(kestral.model.prompts).toHaveLength(prompts);

  await section.getByRole("button", { name: "Open Chat" }).or(page.getByRole("button", { name: "Chat", exact: true }).first()).first().click();
  await page.getByRole("button", { name: "All chats" }).click();
  await page.getByRole("searchbox", { name: "Search chats" }).fill("koln");
  await page.getByRole("button", { name: /Straßen in Köln/ }).click();
  await expect(page.getByText("Imported from ChatGPT on")).toBeVisible();
  await expect(page.getByText("Not imported: map.png")).toBeVisible();
  await expect(page.getByRole("link", { name: "Stadt" })).toBeVisible();
  await expect(page.locator("article.assistant").first()).toContainText("ChatGPT");
  await expectSoundLayout(page, "imported chat");
  if (shot) {
    await page.locator(".log").evaluate((log) => (log.scrollTop = 0));
    await page.screenshot({ path: `${shot}/import-chat.png` });
    await page.emulateMedia({ colorScheme: "dark" });
    await page.screenshot({ path: `${shot}/import-chat-dark.png` });
    await page.emulateMedia({ colorScheme: "light" });
  }

  // Another model goes on with it.
  await composer(page).fill("And now?");
  await send(page, "And now?");
  await expect(page.getByText("Answer to: And now?.", { exact: true })).toBeVisible();

  // Undoing keeps the chat that was continued.
  await page.getByRole("button", { name: "Settings", exact: true }).first().click();
  await page.getByRole("button", { name: "Chat", exact: true }).last().click();
  await section.getByRole("button", { name: "Undo import" }).click();
  await expect(section.getByText("1 chat you continued here stays.")).toBeVisible();
  if (shot) await section.screenshot({ path: `${shot}/import-undo.png` });
  await section.getByRole("button", { name: "Delete 11 chats" }).click();
  await expect(section.getByText("11 chats removed. 1 chat kept")).toBeVisible();
  const titles = (await command<{ title: string }[]>(page, "list_chat_threads")).map(({ title }) => title);
  expect(titles).toContain("Straßen in Köln");
  expect(titles.filter((title) => title.startsWith("Long talk"))).toEqual([]);
});

test("a Claude export is recognised and a wrong file is refused", async ({ chat: page }) => {
  await page.getByRole("button", { name: "Settings", exact: true }).first().click();
  await page.getByRole("button", { name: "Chat", exact: true }).last().click();
  const section = page.getByRole("region", { name: "Import chats" });
  await section.getByLabel("Choose export file").setInputFiles({ name: "other.json", mimeType: "application/json", buffer: Buffer.from("{}") });
  await expect(section.getByRole("alert")).toHaveText("This file holds no chats from ChatGPT or Claude.");
  await section.getByLabel("Choose export file").setInputFiles(await exported([claudeConversation]));
  await expect(section.getByText("Claude · 1 chat")).toBeVisible();
});
