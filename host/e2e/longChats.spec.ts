import type { Page } from "@playwright/test";
import { command, composer, expect, send, test } from "./fixtures";
import { expectSoundLayout } from "./layout";

const shot = process.env.REVIEW_SHOTS;

const FACTS = ["We decided to store everything in SQLite, because the backup is one file.", "The deadline is the 14th of March.", "Do not use the old export."];

/** A chat of 60 messages, about 6,000 tokens long. */
async function longChat(page: Page): Promise<string> {
  const messages = Array.from({ length: 60 }, (_, index) => ({
    source_id: `s${index}`, role: index % 2 ? "assistant" : "user", created_at: new Date(1_760_000_000_000 + index * 60_000).toISOString(), attachments: [],
    text: index < 6 && index % 2 === 0 ? FACTS[index / 2] : `Part ${index} of a long discussion. ${"It goes on about many small things. ".repeat(12)}`,
  }));
  const chat = { source_id: "long", title: "Planning the archive", created_at: messages[0].created_at, updated_at: messages[59].created_at, messages, omitted: { other_versions: 0, tool_steps: 0, other: 0 } };
  await command(page, "put_chat_import_part", { part: { import_id: "long-chat", index: 0, text: JSON.stringify([chat]) } });
  await command(page, "finish_chat_import", { request: { import_id: "long-chat", source: "chatgpt", file_name: "long.zip", identity_id: null } });
  const threads = await command<{ id: string; title: string }[]>(page, "list_chat_threads");
  return threads.find((thread) => thread.title === "Planning the archive")!.id;
}

test("a long chat says what the model gets, summarizes and pins", async ({ chat: page, kestral }) => {
  // A small limit, chosen in Settings.
  await page.getByRole("button", { name: "Settings", exact: true }).first().click();
  await page.getByRole("button", { name: "Chat", exact: true }).last().click();
  await page.locator("summary", { hasText: "Long chats" }).click();
  await page.getByRole("spinbutton", { name: /Earlier messages, in tokens/ }).fill("2000");
  await expectSoundLayout(page, "long chat settings");
  if (shot) await page.locator("details", { hasText: "When a chat gets long, send" }).screenshot({ path: `${shot}/long-settings.png` });
  await page.getByRole("button", { name: /^Save/ }).first().click();
  await expect(page.getByText("Saved", { exact: false }).first()).toBeVisible();
  await longChat(page);
  await page.getByRole("button", { name: "Chat", exact: true }).first().click();
  await page.getByRole("button", { name: "All chats" }).click();
  await page.getByRole("button", { name: /Planning the archive/ }).click();

  const note = page.getByRole("note");
  await expect(note).toContainText("The model no longer gets the messages above.");
  await note.scrollIntoViewIfNeeded();
  await expectSoundLayout(page, "long chat note");
  if (shot) await page.screenshot({ path: `${shot}/long-note.png` });

  // Without a summary, the decision is lost, unless it is pinned.
  await page.locator("[data-message]").first().getByRole("button", { name: "Pin", exact: true }).click();
  await expect(page.locator("[data-message]").first().getByRole("button", { name: "Pinned", exact: true })).toBeVisible();
  await composer(page).fill("What about it?");
  await send(page, "What about it?");
  await expect(page.getByText("Answer to: What about it?.", { exact: true })).toBeVisible();
  const first = kestral.model.requests.at(-1)!;
  expect(first).toContain(FACTS[0]);
  expect(first).not.toContain(FACTS[1]);

  // With one, it reaches the model in the words of the summary.
  kestral.model.replies["Write the notes in at most"] = "- Store: SQLite, one file to back up\n- Deadline: 14 March";
  await note.getByRole("button", { name: "Send a summary of them" }).click();
  await expect(note).toContainText("With your next message");
  await composer(page).fill("And the date?");
  await send(page, "And the date?");
  await expect(page.getByText("Answer to: And the date?.", { exact: true })).toBeVisible();
  expect(kestral.model.requests.at(-1)).toContain("Deadline: 14 March");
  await expect(note).toContainText("The model gets the messages above as a summary.");

  await note.getByRole("button", { name: "Show summary" }).click();
  const panel = page.locator("#chat-model-context-inspector");
  await expect(panel).toContainText("scripted takes 128,000");
  await panel.getByText(/Summary of the first/).click();
  await expect(panel).toContainText("Store: SQLite");
  await expect(panel).toContainText("Pinned messages");
  await expectSoundLayout(page, "model context");
  if (shot) {
    await page.screenshot({ path: `${shot}/long-context.png` });
    await page.emulateMedia({ colorScheme: "dark" });
    await page.screenshot({ path: `${shot}/long-context-dark.png` });
    await page.setViewportSize({ width: 1280, height: 900 });
    await page.screenshot({ path: `${shot}/long-context-wide.png` });
    await page.emulateMedia({ colorScheme: "light" });
    await page.setViewportSize({ width: 360, height: 740 });
  }

  // The model may be sent everything it takes; nothing stays behind then.
  await panel.getByRole("combobox", { name: "When a chat gets long" }).selectOption({ label: "As much as the model takes" });
  await expect(note).toHaveCount(0);
  await page.keyboard.press("Escape");

  await composer(page).fill("x".repeat(600_000));
  await expect(page.getByText(/This message is about 150,000 tokens long/)).toBeVisible();
  await composer(page).fill("");
});
