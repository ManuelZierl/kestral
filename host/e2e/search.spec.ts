import { command, expect, send, test } from "./fixtures";
import { expectSoundLayout } from "./layout";

const shot = process.env.REVIEW_SHOTS;

test("a message is found by its words and shown where it was written", async ({ chat: page, kestral }) => {
  kestral.model.replies["Tell me about bridges"] = [
    ...Array.from({ length: 12 }, (_, index) => `Paragraph ${index} about rivers and towns, long enough to take some room on the page.`),
    "The **Göltzschtalbrücke** is made of 26 million bricks.",
    ...Array.from({ length: 12 }, (_, index) => `Paragraph ${index} about trains.`),
  ].join("\n\n");
  await page.getByRole("button", { name: "New chat" }).click();
  await send(page, "Tell me about bridges");
  await expect(page.getByText("Paragraph 11 about trains.")).toBeInViewport();
  await page.getByRole("button", { name: "New chat" }).click();
  await send(page, "Something else entirely");
  await expect(page.getByText("Answer to: Something else entirely.", { exact: true })).toBeVisible();

  await page.getByRole("button", { name: "All chats" }).click();
  const field = page.getByRole("searchbox", { name: "Search chats" });
  await field.fill("goltzschtalbrucke");
  const results = page.getByRole("region", { name: "Messages" });
  const result = results.getByRole("listitem");
  await expect(result).toHaveCount(1);
  await expect(result.locator("mark")).toHaveText("Göltzschtalbrücke");
  await expect(page.getByText("No chat title matches.")).toBeVisible();
  await expectSoundLayout(page, "chat search");
  if (shot) await page.screenshot({ path: `${shot}/search-phone.png` });

  await result.getByRole("button").click();
  await expect(page.getByRole("heading", { name: "Tell me about bridges" })).toBeVisible();
  const word = page.locator("article").getByText("Göltzschtalbrücke", { exact: true });
  await expect(word).toBeInViewport();
  // Nothing moves the reader away afterwards.
  await page.waitForTimeout(500);
  await expect(word).toBeInViewport();
  expect(await page.evaluate(() => CSS.highlights.get("chat-search")?.size)).toBe(1);
  if (shot) {
    await page.screenshot({ path: `${shot}/search-jump-light.png` });
    await page.emulateMedia({ colorScheme: "dark" });
    await page.screenshot({ path: `${shot}/search-jump-dark.png` });
    await page.setViewportSize({ width: 1280, height: 800 });
    await field.fill("about");
    await expect(result.first()).toBeVisible();
    await page.screenshot({ path: `${shot}/search-wide-dark.png` });
    await page.emulateMedia({ colorScheme: "light" });
    await page.getByLabel("Time").selectOption("dates");
    await expect(result.first()).toBeVisible();
    await page.screenshot({ path: `${shot}/search-wide-light.png` });
    await page.setViewportSize({ width: 390, height: 844 });
  } else {
    await page.getByRole("button", { name: "All chats" }).click();
  }

  // A deleted chat is not found any more.
  const threads = await command<{ id: string; title: string }[]>(page, "list_chat_threads");
  const thread = threads.find(({ title }) => title === "Tell me about bridges")!;
  await command(page, "delete_chat_thread", { threadId: thread.id });
  const search = { query: "goltzschtalbrucke", from: null, until: null, identity: { kind: "any" }, after: null };
  expect(await command(page, "search_chats", { search })).toEqual({ matches: [], next: null });
});
