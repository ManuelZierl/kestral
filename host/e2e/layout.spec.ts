import type { Page } from "@playwright/test";

import { command, composer, expect, seededMessage, test } from "./fixtures";
import { expectReachable, expectSoundLayout } from "./layout";

const phones = [
  { width: 320, height: 568 },
  { width: 360, height: 740 },
  { width: 390, height: 844 },
  { width: 412, height: 915 },
];

/** Open a real trusted permission request. `answered` settles once it is decided. */
async function requestPermission(page: Page): Promise<{ answered: Promise<unknown> }> {
  const answered = command(page, "issue_editor_grant", {
    request: {
      holder: "chat",
      scope: { kind: "all-provider-capabilities", provider: "com.ma-zierl.kestral-artifacts" },
      data_scope: { kind: "all-resources" },
      condition: "requires-approval",
      duration: { kind: "non-expiring" },
      reason: "Browser test",
      allow_all_provider_scope: true,
      acknowledge_less_interactive_mcp: false,
    },
  }).catch(String);
  await expect(page.getByRole("alertdialog")).toBeVisible();
  return { answered };
}

const shot = async (page: Page, name: string) => {
  const directory = process.env.KESTRAL_E2E_SCREENSHOTS;
  if (directory) await page.screenshot({ path: `${directory}/${name}.png` });
};

for (const colorScheme of ["light", "dark"] as const) {
  test.describe(colorScheme, () => {
    test.use({ colorScheme });

    for (const viewport of phones) {
      const size = `${viewport.width}x${viewport.height}`;
      test(`every view fits ${size}`, async ({ chat, context, kestral }) => {
        await chat.setViewportSize(viewport);
        const primary = chat.getByRole("navigation", { name: "Primary" });
        const look = async (view: string) => {
          await expectSoundLayout(chat, view);
          await shot(chat, `${colorScheme}-${viewport.width}-${view.replaceAll(" ", "-")}`);
        };
        await expect(chat.locator("html")).toHaveAttribute("data-theme", colorScheme);

        await look("empty chat");
        await expectReachable(chat, "chat message");
        await expectReachable(chat, "send message");

        await chat.getByRole("button", { name: "All chats" }).click();
        await expect(chat.getByRole("button", { name: "delete chat" }).first()).toBeVisible();
        await look("thread list");
        await chat.getByRole("button", { name: new RegExp(seededMessage) }).first().click();
        await expect(chat.getByText("Here is a long answer.", { exact: true })).toBeVisible();
        await look("long reply");
        await expectReachable(chat, "chat message");
        // Long code scrolls inside its own block.
        const code = chat.locator("pre").filter({ hasText: "const token" });
        expect(await code.evaluate((block) => block.scrollWidth > block.clientWidth)).toBe(true);

        await chat.getByRole("button", { name: "Tools" }).click();
        await expect(chat.getByText("List the permissions that are in force", { exact: true })).toBeVisible();
        await look("tools");
        await chat.getByRole("button", { name: "Tools" }).click();
        await chat.getByRole("button", { name: "Model context" }).click();
        await expect(chat.getByRole("heading", { name: "Model context" })).toBeVisible();
        await look("model context");
        await chat.getByRole("button", { name: "Model context" }).click();

        for (const view of ["Apps", "Artifacts", "System", "Routines"]) {
          await primary.getByRole("button", { name: view }).click();
          await expect(chat.locator(".topbar").getByRole("heading", { name: view })).toBeVisible();
          await look(view);
        }
        await primary.getByRole("button", { name: "Settings" }).click();
        const sections = chat.getByRole("navigation", { name: "Settings sections" }).getByRole("button");
        for (const section of await sections.all()) {
          await section.click();
          await expect(section).toHaveAttribute("aria-current", "page");
          await look(`settings ${await section.innerText()}`);
        }

        const { answered } = await requestPermission(chat);
        await look("approval");
        // It opens at what is being decided, with the safe choice focused.
        await expect(chat.getByRole("heading", { name: "Permission request" })).toBeInViewport();
        await expect(chat.getByRole("button", { name: "Don't allow" })).toBeFocused();
        await chat.getByRole("button", { name: "Don't allow" }).click();
        await answered;

        await context.clearCookies();
        await chat.goto(kestral.origin);
        await expect(chat.getByRole("heading", { name: "Connect to your host" })).toBeVisible();
        await look("sign in");
      });
    }
  });
}

/**
 * Show the identity form and one identity. Both need an app that provides an
 * agent, which no bundled app does, so only the page is told that one exists.
 */
async function showIdentities(page: Page): Promise<void> {
  await page.route("**/api/invoke/list_apps", async (route) => {
    const response = await route.fetch();
    const apps = await response.json();
    if (response.ok()) apps[0].manifest.capabilities.push({ ...apps[0].manifest.capabilities[0], name: "agent.run" });
    await route.fulfill({ response, json: apps });
  });
  await page.route("**/api/invoke/list_identities", (route) => route.fulfill({
    json: [{
      id: "identity.0f8fad5b-d9cb-469f-a165-70867728950e",
      display_name: "Household budget and insurance paperwork assistant",
      instructions: `Answer briefly. ${"Donaudampfschifffahrtsgesellschaft".repeat(3)}`,
      skills: ["research", "writing"],
      agent_app_id: "com.example.an-agent-that-is-not-installed",
      profile_id: "a-model-connector-with-a-long-name",
      zone: "local",
      model_access: "local-only",
    }],
  }));
}

for (const colorScheme of ["light", "dark"] as const) {
  test(`identities fit every phone width in ${colorScheme}`, async ({ chat, kestral }) => {
    await chat.emulateMedia({ colorScheme });
    await showIdentities(chat);
    await chat.goto(`${kestral.origin}/#/settings/identities`);
    await chat.reload();
    await expect(chat.getByRole("heading", { name: "Create identity" })).toBeVisible();
    await expect(chat.getByRole("button", { name: /^Delete identity/ })).toBeVisible();
    for (const viewport of phones) {
      await chat.setViewportSize(viewport);
      await expectSoundLayout(chat, `identities at ${viewport.width}px`);
      await shot(chat, `${colorScheme}-${viewport.width}-identities`);
    }
  });
}

test("forms and filters fit between phone and desktop widths", async ({ chat, kestral }) => {
  await showIdentities(chat);
  await chat.setViewportSize({ width: 820, height: 900 });
  await chat.goto(`${kestral.origin}/#/settings/identities`);
  await chat.reload();
  await expect(chat.getByRole("heading", { name: "Create identity" })).toBeVisible();
  await expectSoundLayout(chat, "identity form at 820px");

  await chat.setViewportSize({ width: 680, height: 900 });
  await chat.goto(`${kestral.origin}/#/artifacts`);
  await expect(chat.getByLabel("Made by")).toBeVisible();
  await expectSoundLayout(chat, "artifact filters at 680px");
});

test("the composer stays usable above a keyboard that resizes the page", async ({ chat }) => {
  await chat.setViewportSize({ width: 360, height: 740 });
  await composer(chat).tap();
  await chat.setViewportSize({ width: 360, height: 330 });
  await composer(chat).fill(Array.from({ length: 12 }, (_, line) => `line ${line}`).join("\n"));
  await expectReachable(chat, "chat message");
  await expectReachable(chat, "send message");
  await expectSoundLayout(chat, "resized by the keyboard");
  await shot(chat, "keyboard-resized");
  // The conversation keeps a readable part of the little height left.
  expect((await chat.locator(".log").boundingBox())!.height).toBeGreaterThan(80);

  await composer(chat).blur();
  await chat.setViewportSize({ width: 360, height: 740 });
  await expect(chat.getByRole("button", { name: "New chat" })).toBeVisible();
});

test("the composer stays usable in landscape above a keyboard", async ({ chat }) => {
  // What Android Chrome leaves of a Pixel 7 on its side.
  await chat.setViewportSize({ width: 863, height: 310 });
  await composer(chat).tap();
  await chat.setViewportSize({ width: 863, height: 66 });
  for (const text of ["one line", "one line\nand another\nand a third"]) {
    await composer(chat).fill(text);
    await expectReachable(chat, "chat message");
    await expectReachable(chat, "send message");
  }
  // The hidden thread list leaves its room to the message.
  expect((await composer(chat).boundingBox())!.width).toBeGreaterThan(400);
  await shot(chat, "keyboard-landscape");

  // Controls left open under Options would push the message away.
  await chat.locator("#composer-tools").evaluate((tools) => {
    tools.classList.add("open");
    tools.append(Object.assign(document.createElement("button"), { textContent: "App card" }));
  });
  await expect(chat.locator("#composer-tools")).toBeHidden();
  await expectReachable(chat, "chat message");
});

test("the composer stays usable above a keyboard that covers the page", async ({ page, context, kestral }) => {
  // iOS keeps the layout viewport and only shrinks and moves the visual one.
  // Chromium cannot do that, so the page sees a stand-in that a test controls.
  await page.addInitScript(() => {
    const seen = Object.assign(new EventTarget(), {
      width: innerWidth, height: innerHeight, offsetTop: 0, offsetLeft: 0, scale: 1,
    });
    Object.defineProperty(seen, "pageTop", { get: () => seen.offsetTop + scrollY });
    Object.defineProperty(window, "visualViewport", { value: seen });
  });
  await page.setViewportSize({ width: 390, height: 844 });
  await context.addCookies(kestral.cookies);
  await page.goto(kestral.origin);
  await composer(page).tap();
  const keyboard = (height: number, offsetTop: number) => page.evaluate(([height, offsetTop]) => {
    Object.assign(window.visualViewport!, { height, offsetTop });
    window.visualViewport!.dispatchEvent(new Event("resize"));
  }, [height, offsetTop]);

  await keyboard(420, 60);
  await expectReachable(page, "chat message");
  await expectReachable(page, "send message");
  await shot(page, "keyboard-covering");

  // Browser toolbars also change the visual height, but not the layout.
  await keyboard(790, 0);
  await expect(page.locator(".shell")).toHaveCSS("height", "844px");
});

test("a tap on send above an iPhone keyboard sends the message", async ({ chat }) => {
  // Safari does not focus a button that is tapped. Its nearest focusable parent
  // gets the focus, before the click is sent to whatever is then at that place.
  await chat.evaluate(() => document.addEventListener("mousedown", (event) => {
    const button = (event.target as Element).closest("button");
    if (!button) return;
    event.preventDefault();
    const parent = button.parentElement?.closest<HTMLElement>("[tabindex]");
    if (parent) parent.focus();
    else (document.activeElement as HTMLElement).blur();
  }));
  await chat.setViewportSize({ width: 390, height: 699 });
  await composer(chat).tap();
  await chat.setViewportSize({ width: 390, height: 389 });
  await composer(chat).fill("Sent above the keyboard");
  const { x, y, width, height } = (await chat.getByRole("button", { name: "send message" }).boundingBox())!;
  await chat.touchscreen.tap(x + width / 2, y + height / 2);
  await expect(chat.getByText("Answer to: Sent above the keyboard.", { exact: true })).toBeVisible();
});

test("everything needed to chat works from a keyboard", async ({ chat }) => {
  await chat.setViewportSize({ width: 320, height: 568 });
  const focused = () => chat.evaluate(() => {
    const element = document.activeElement!;
    const style = getComputedStyle(element);
    const box = element.getBoundingClientRect();
    return {
      name: element.getAttribute("aria-label") ?? element.textContent!.trim(),
      ring: style.outlineStyle !== "none" && style.outlineWidth !== "0px",
      inside: box.left >= -1 && box.right <= innerWidth + 1 && box.top >= -1 && box.bottom <= innerHeight + 1,
    };
  });

  await chat.reload();
  await expect(chat.getByRole("heading", { name: "Ask anything" })).toBeVisible();
  const visited: string[] = [];
  for (let step = 0; step < 40 && visited.at(-1) !== "chat message"; step += 1) {
    await chat.keyboard.press("Tab");
    const stop = await focused();
    visited.push(stop.name);
    // The skip link slides into view.
    await expect.poll(async () => (await focused()).inside, { message: `${stop.name} is on screen when focused` }).toBe(true);
    // The composer shows focus on its frame instead.
    if (stop.name !== "chat message") expect.soft(stop.ring, `${stop.name} shows focus`).toBe(true);
  }
  expect(visited).toEqual(expect.arrayContaining(
    ["Chat", "Apps", "Artifacts", "Settings", "System", "New chat", "All chats", "Tools", "Model context", "chat message"],
  ));

  await chat.keyboard.type("typed by hand");
  // Tab skips the button until the reloaded chat is open.
  await expect(chat.getByRole("button", { name: "send message" })).toBeEnabled();
  await chat.keyboard.press("Tab");
  expect((await focused()).name).toBe("send message");
  await chat.keyboard.press("Enter");
  await expect(chat.getByText("Answer to: typed by hand.", { exact: true })).toBeVisible();

  const { answered } = await requestPermission(chat);
  for (let step = 0; step < 8; step += 1) {
    await chat.keyboard.press("Tab");
    expect(await chat.evaluate(() => !!document.activeElement?.closest("[role=alertdialog]"))).toBe(true);
    expect((await focused()).ring).toBe(true);
  }
  // Escape sets the request aside without answering it.
  await chat.keyboard.press("Escape");
  await expect(chat.getByRole("alertdialog")).toBeHidden();
  await chat.getByRole("button", { name: "Review pending approvals" }).press("Enter");
  await expect(chat.getByRole("button", { name: "Don't allow" })).toBeFocused();
  await chat.keyboard.press("Enter");
  await expect(chat.getByRole("alertdialog")).toBeHidden();
  await answered;
  expect(JSON.stringify(await command(chat, "list_grants"))).not.toContain("Browser test");
});
