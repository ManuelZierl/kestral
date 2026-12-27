import type { Page } from "@playwright/test";

import { composer, expect, send, test } from "./fixtures";

// Every scripted answer names its prompt, so no other thread can satisfy a test.
const answer = (page: Page, prompt: string, rest = "") => page.getByText(`Answer to: ${prompt}.${rest}`, { exact: true });
const runs = (prompts: string[], text: string) => prompts.filter((prompt) => prompt === text).length;

test("a reply survives a lost connection and is generated once", async ({ chat, kestral }) => {
  await send(chat, "slow answer across a cut");
  await expect(answer(chat, "slow answer across a cut")).toBeVisible();

  kestral.gateway.cut();
  kestral.model.say(" Said while offline.");
  await chat.waitForTimeout(500);
  kestral.gateway.restore();
  await chat.evaluate(() => window.dispatchEvent(new Event("online")));

  // The part streamed while nobody listened appears before the reply is done.
  await expect(answer(chat, "slow answer across a cut", " Said while offline.")).toBeVisible();
  await expect(chat.getByRole("button", { name: "Cancel" })).toBeVisible();
  kestral.model.finish();
  await expect(chat.getByRole("button", { name: "Cancel" })).toBeHidden();
  await expect(answer(chat, "slow answer across a cut", " Said while offline.")).toHaveCount(1);
  expect(runs(kestral.model.prompts, "slow answer across a cut")).toBe(1);

  // The thread is healthy afterwards.
  await send(chat, "and another");
  await expect(answer(chat, "and another")).toBeVisible();
});

test("a reply that finishes while the page is gone is there afterwards", async ({ chat, kestral }) => {
  await send(chat, "slow answer without a page");
  await expect(answer(chat, "slow answer without a page")).toBeVisible();
  // What a browser does to a suspended tab that it later discards.
  await chat.goto("about:blank");
  kestral.model.say(" Finished alone.");
  kestral.model.finish();
  await chat.goto(kestral.origin);
  await expect(answer(chat, "slow answer without a page", " Finished alone.")).toBeVisible();
  await expect(chat.getByRole("button", { name: "Cancel" })).toBeHidden();
  expect(runs(kestral.model.prompts, "slow answer without a page")).toBe(1);
});

test("a reloaded page follows a reply that is still running", async ({ chat, kestral }) => {
  await send(chat, "slow answer across a reload");
  await expect(answer(chat, "slow answer across a reload")).toBeVisible();
  await chat.reload();
  await expect(chat.getByRole("button", { name: "Cancel" })).toBeVisible();
  await expect(answer(chat, "slow answer across a reload")).toBeVisible();
  kestral.model.say(" The rest.");
  await expect(answer(chat, "slow answer across a reload", " The rest.")).toBeVisible();
  kestral.model.finish();
  await expect(chat.getByRole("button", { name: "Cancel" })).toBeHidden();
  await expect(answer(chat, "slow answer across a reload", " The rest.")).toHaveCount(1);
  expect(runs(kestral.model.prompts, "slow answer across a reload")).toBe(1);
});

test("a recovered reply can still be cancelled", async ({ chat }) => {
  await send(chat, "slow answer to cancel");
  await expect(answer(chat, "slow answer to cancel")).toBeVisible();
  await chat.reload();
  await chat.getByRole("button", { name: "Cancel" }).click();
  await expect(chat.getByRole("button", { name: "Cancel" })).toBeHidden();
  await expect(composer(chat)).toBeEnabled();
});

test("text that never reached the host returns to the composer", async ({ chat, kestral }) => {
  kestral.gateway.cut();
  await send(chat, "typed in a tunnel");
  await chat.waitForTimeout(500);
  kestral.gateway.restore();
  await expect(chat.getByText("Kestral did not receive your last message.")).toBeVisible();
  await expect(composer(chat)).toHaveValue("typed in a tunnel");
  expect(runs(kestral.model.prompts, "typed in a tunnel")).toBe(0);

  await composer(chat).press("Enter");
  await expect(answer(chat, "typed in a tunnel")).toBeVisible();
  await expect(chat.getByText("Kestral did not receive your last message.")).toBeHidden();
  expect(runs(kestral.model.prompts, "typed in a tunnel")).toBe(1);
});

test("a draft kept for this tab survives a discarded page", async ({ chat }) => {
  await chat.getByRole("checkbox", { name: /Keep unsent text/ }).check();
  await composer(chat).fill("half a thought");
  await chat.reload();
  await expect(composer(chat)).toHaveValue("half a thought");
});

test("a backend restart is reported and never repeats the work", async ({ chat, context, kestral }) => {
  await send(chat, "slow answer across a restart");
  await expect(answer(chat, "slow answer across a restart")).toBeVisible();
  await composer(chat).fill("half a thought");
  await kestral.restartBackend();
  // Sessions end with the host process, so the owner signs in again.
  await expect(chat.getByRole("heading", { name: "Connect to your host" })).toBeVisible({ timeout: 30_000 });
  await kestral.signIn(chat);
  kestral.cookies = await context.cookies(`${kestral.origin}/api`);
  await expect(chat.getByRole("button", { name: "Send again" })).toBeVisible();
  // The same passkey gets its unsent text back.
  await expect(composer(chat)).toHaveValue("half a thought");
  await expect(chat.locator(".entry.user").getByText("slow answer across a restart", { exact: true })).toBeVisible();
  expect(runs(kestral.model.prompts, "slow answer across a restart")).toBe(1);

  // The interrupted message does not block the chat.
  await send(chat, "after the restart");
  await expect(answer(chat, "after the restart")).toBeVisible();
  expect(runs(kestral.model.prompts, "slow answer across a restart")).toBe(1);
});
