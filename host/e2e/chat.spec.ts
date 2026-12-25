import { composer, expect, seededMessage, send, test } from "./fixtures";

test("the previewed instructions are the ones the model receives", async ({ chat, kestral }) => {
  const own = "Answer like a patient gardener.";
  const save = async () => {
    await chat.getByRole("button", { name: "Save Chat settings" }).click();
    await expect(chat.getByText("Chat settings saved.")).toBeVisible();
  };
  const openChatSettings = async () => {
    await chat.getByRole("navigation", { name: "Primary" }).getByRole("button", { name: "Settings" }).click();
    await chat.getByRole("navigation", { name: "Settings sections" }).getByRole("button", { name: "Chat", exact: true }).click();
  };
  await openChatSettings();
  // On a phone the section list fills the screen, so the choice must show.
  await expect(chat.getByRole("heading", { name: "Assistant behavior" })).toBeInViewport();
  await chat.getByRole("radio", { name: /^Custom/ }).check();
  await chat.getByLabel("Custom instructions").fill(own);
  await chat.getByText("Prompt preview", { exact: true }).click();
  const preview = chat.locator(".system-prompt");
  await expect(preview).toContainText(own);
  const previewed = (await preview.textContent())!.trim();
  await save();

  await chat.goto(kestral.origin);
  await chat.getByRole("button", { name: "New chat" }).click();
  await send(chat, "what do you know");
  await expect(chat.getByText("Answer to: what do you know.", { exact: true })).toBeVisible();
  const sent = kestral.model.systemPrompts[kestral.model.prompts.indexOf("what do you know")];
  expect(sent.trim()).toBe(previewed);

  await openChatSettings();
  await chat.getByRole("radio", { name: /^Kestral default/ }).check();
  await save();
});

test("text typed while another chat opens belongs to that chat", async ({ chat }) => {
  await composer(chat).fill("for the empty chat");
  // A slow host widens the moment in which the previous chat is still known.
  await chat.route("**/api/invoke/get_chat_thread", async (route) => {
    await new Promise((resolve) => setTimeout(resolve, 1_000));
    await route.continue();
  });
  await chat.getByRole("button", { name: "All chats" }).click();
  await chat.getByRole("button", { name: new RegExp(seededMessage) }).first().click();
  await composer(chat).fill("for the long chat");
  await expect(chat.getByText("Here is a long answer.", { exact: true })).toBeVisible();
  await expect(composer(chat)).toHaveValue("for the long chat");

  await chat.unroute("**/api/invoke/get_chat_thread");
  await chat.getByRole("button", { name: "New chat" }).click();
  await expect(chat.getByRole("heading", { name: "Ask anything" })).toBeVisible();
  await expect(composer(chat)).not.toHaveValue("for the long chat");
});
