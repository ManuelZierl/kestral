import type { Page } from "@playwright/test";

import { composer, expect, send, test } from "./fixtures";

async function installabilityErrors(page: Page): Promise<string[]> {
  const session = await page.context().newCDPSession(page);
  const { installabilityErrors } = await session.send("Page.getInstallabilityErrors");
  // Test pages run in a private context, where no app can be installed.
  return installabilityErrors.map((error) => error.errorId).filter((error) => error !== "in-incognito");
}

test("Chromium accepts the client as an installable app", async ({ chat, kestral }) => {
  expect(await installabilityErrors(chat)).toEqual([]);
  // The same check has to be able to fail.
  await chat.goto(`${kestral.origin}/kestral-192.png`);
  expect(await installabilityErrors(chat)).toContain("no-manifest");
});

test("nothing keeps Chat data or credentials in the browser", async ({ page, kestral }) => {
  const responses: { url: string; cache: string | undefined }[] = [];
  page.on("response", (response) => {
    if (response.url().includes("/api/")) {
      responses.push({ url: response.url(), cache: response.headers()["cache-control"] });
    }
  });
  await page.goto(kestral.origin);
  await kestral.signIn(page);
  await page.getByRole("button", { name: "New chat" }).click();
  await send(page, "a private sentence");
  await expect(page.getByText("Answer to: a private sentence.", { exact: true })).toBeVisible();
  await composer(page).fill("an unsent private sentence");

  const stored = () => page.evaluate(async () => ({
    workers: (await navigator.serviceWorker.getRegistrations()).length,
    caches: await caches.keys(),
    databases: (await indexedDB.databases()).map((database) => database.name),
    storage: JSON.stringify([{ ...localStorage }, { ...sessionStorage }]),
    cookies: document.cookie,
  }));
  const session = (await page.context().cookies(`${kestral.origin}/api`))[0];
  expect(session).toMatchObject({ httpOnly: true, sameSite: "Strict" });
  const seen = await stored();
  expect(seen).toMatchObject({ workers: 0, caches: [], databases: [], cookies: "" });
  for (const secret of ["private sentence", "Answer to", session.value]) {
    expect(seen.storage).not.toContain(secret);
  }
  expect(responses.length).toBeGreaterThan(10);
  expect(responses.filter((response) => !response.cache?.includes("no-store"))).toEqual([]);

  page.once("dialog", (dialog) => void dialog.accept()); // Signing out loses the unsent text.
  await page.getByRole("button", { name: "Sign out" }).click();
  await expect(page.getByRole("heading", { name: "Connect to your host" })).toBeVisible();
  await page.goBack().catch(() => null);
  await page.goto(kestral.origin);
  await expect(page.getByRole("heading", { name: "Connect to your host" })).toBeVisible();
  await expect(page.getByText("a private sentence")).toHaveCount(0);
});

test("a relaunched app is still signed in", async ({ page, context, kestral }) => {
  // The home-screen app starts without the tab storage of the browser tab
  // that signed in. Only the session cookie is shared.
  await context.addCookies(kestral.cookies);
  await page.goto(kestral.origin);
  await expect(composer(page)).toBeVisible();
});
