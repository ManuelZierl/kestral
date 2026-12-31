import { join } from "node:path";
import { command, expect, test } from "./fixtures";
import { expectSoundLayout } from "./layout";

const shot = process.env.REVIEW_SHOTS;

test("the owner signs in to a tool server, uses it as that account and signs out", async ({ chat: page, kestral }) => {
  test.setTimeout(90_000);
  const { startOAuthServer } = await import(join(import.meta.dirname, "../demo-mcp-server/oauth-server.mjs"));
  const provider = await startOAuthServer();
  const state = async () => (await fetch(`${provider.url}/state`)).json();
  const control = (changes: object) => fetch(`${provider.url}/control`, { method: "POST", body: JSON.stringify(changes) });
  const row = page.locator(".server-row", { hasText: "Team notes" });
  const picture = async (name: string) => {
    await expectSoundLayout(page, name);
    if (shot) await row.screenshot({ path: `${shot}/${name}.png` });
  };
  const answer = async (choice: "Allow" | "Deny") => {
    const opening = page.context().waitForEvent("page");
    await row.getByRole("button", { name: "Open sign-in page" }).click();
    const popup = await opening;
    await popup.getByRole("button", { name: choice }).click();
    return popup;
  };
  try {
    await page.getByRole("button", { name: "Settings", exact: true }).first().click();
    await page.getByRole("button", { name: "Tool servers", exact: true }).click();
    await page.getByRole("button", { name: "Add tool server" }).click();
    await page.getByLabel("Id", { exact: true }).fill("notes");
    await page.getByLabel("Name", { exact: true }).fill("Team notes");
    await page.getByLabel("Transport").selectOption("streamable-http");
    await page.getByLabel("Endpoint URL").fill(`${provider.url}/mcp`);

    // Without a sign-in the server refuses, and the row says what helps.
    await page.getByRole("button", { name: "Save server" }).click();
    await row.getByRole("button", { name: "Connect" }).click();
    await expect(row.getByRole("alert")).toContainText("does not work without a sign-in");
    await row.getByRole("button", { name: "Edit" }).click();
    await page.getByLabel("HTTP authentication").selectOption("oauth");
    await expect(page.getByText(`${kestral.origin}/api/mcp-oauth/callback`)).toBeVisible();
    await expectSoundLayout(page, "tool server form");
    if (shot) await page.locator("form.draft").screenshot({ path: `${shot}/sign-in-form.png` });
    await page.getByRole("button", { name: "Save server" }).click();
    await expect(row.getByRole("button", { name: "Connect" })).toBeDisabled();
    await picture("sign-in-out");

    await row.getByRole("button", { name: "Sign in", exact: true }).click();
    await expect(row.getByText("Access asked for: notes:read")).toBeVisible();
    await picture("sign-in-consent");
    const refused = await answer("Deny");
    await expect(refused.getByRole("heading", { name: "The sign-in did not work" })).toBeVisible();
    if (shot) await refused.screenshot({ path: `${shot}/sign-in-refused.png` });
    await refused.close();
    await expect(row.getByRole("alert")).toHaveText("The sign-in was refused: The account owner said no.");

    await row.getByRole("button", { name: "Sign in", exact: true }).click();
    const accepted = await answer("Allow");
    await expect(accepted.getByRole("heading", { name: "You are signed in" })).toBeVisible();
    // The address with the code is of no further use.
    await accepted.reload();
    await expect(accepted.getByRole("heading", { name: "This sign-in is over" })).toBeVisible();
    await accepted.close();
    await expect(row.getByText("Signed in at")).toBeVisible();
    await picture("sign-in-done");

    // The sign-in allowed no tool. Connecting asks about each.
    await row.getByRole("button", { name: "Connect" }).click();
    const prompt = page.getByRole("alertdialog");
    await expect(prompt).toContainText("whoami");
    await expect(prompt).toContainText("write_note");
    await prompt.getByRole("button", { name: "Grant selected" }).click();
    await expect(row.getByText("2 of 2 tools allowed")).toBeVisible();

    const call = async (capability: string, input: object) => {
      const binding = await command(page, "open_surface", { appId: "mcp-notes", surface: `${capability}-form` });
      const running = command(page, "submit_action", {
        binding,
        intent: { capability: { provider: "mcp-notes", capability }, input, data_scope: { kind: "none" }, goal: "Try a tool" },
      });
      await page.getByRole("alertdialog").getByRole("button", { name: /^(Allow|Approve|Run)/ }).first().click();
      return running;
    };
    expect(JSON.stringify(await call("whoami", {}))).toContain("ada");
    // Expired and withdrawn tokens never reach the page.
    expect(JSON.stringify(await call("write_note", { text: "x" }))).toContain("notes:write");
    await expect(async () => {
      await page.reload();
      await page.getByRole("button", { name: "Settings", exact: true }).first().click();
      await page.getByRole("button", { name: "Tool servers", exact: true }).click();
      await expect(row.getByText("A tool needs more access: notes:read, notes:write.")).toBeVisible({ timeout: 3000 });
    }).toPass();
    await picture("sign-in-more");
    await row.getByRole("button", { name: "Sign in again" }).click();
    await (await answer("Allow")).close();
    await expect(row.getByText("Access: notes:read, notes:write")).toBeVisible();
    expect(JSON.stringify(await call("write_note", { text: "x" }))).toContain("Written");

    await control({ fail_revocation: true });
    await row.getByRole("button", { name: "Disconnect" }).click();
    await row.getByRole("button", { name: "Sign out" }).click();
    await expect(row.getByRole("alert")).toContainText("did not confirm that it is over");
    await picture("sign-in-unconfirmed");
    const everything = JSON.stringify(await command(page, "ledger_records")) + await page.content();
    expect(everything).not.toMatch(/(access|refresh)-[0-9a-f]{8}-/);
    expect((await state()).calls.every((call: { account: string }) => call.account === "ada")).toBe(true);
  } finally {
    await command(page, "disconnect_mcp_server", { serverId: "notes" }).catch(() => undefined);
    await command(page, "delete_mcp_server", { serverId: "notes" }).catch(() => undefined);
    provider.close();
  }
});
