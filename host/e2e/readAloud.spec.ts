import { createServer } from "node:http";
import { once } from "node:events";
import { join } from "node:path";
import type { AddressInfo } from "node:net";
import type { Page } from "@playwright/test";

import { command, expect, send, test } from "./fixtures";
import { expectSoundLayout } from "./layout";

const packageDir = join(import.meta.dirname, "../../apps/read-aloud/dist");
const APP = "com.ma-zierl.read-aloud";

/** Silence of the given length, which the browser plays like any sound. */
function wav(seconds: number): Buffer {
  const data = Buffer.alloc(8000 * seconds, 0x80);
  const header = Buffer.from("RIFF\0\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x40\x1f\0\0\x40\x1f\0\0\x01\0\x08\0data\0\0\0\0", "latin1");
  header.writeUInt32LE(36 + data.length, 4);
  header.writeUInt32LE(data.length, 40);
  return Buffer.concat([header, data]);
}

/** Stands in for Piper: two voices, and speech of any length on demand. */
async function speechServer() {
  const state = { seconds: 1, down: false, hang: false, spoken: [] as { text: string; voice: string }[], abandoned: 0 };
  const server = createServer(async (request, response) => {
    if (state.down) return void response.writeHead(500).end();
    if (request.url === "/voices") {
      return void response.end(JSON.stringify({ english: { language: { family: "en" } }, german: { language: { family: "de" } } }));
    }
    const body = [];
    for await (const chunk of request) body.push(chunk);
    state.spoken.push(JSON.parse(Buffer.concat(body).toString()));
    if (state.hang) return void response.on("close", () => state.abandoned++);
    response.end(wav(state.seconds));
  }).listen(0, "127.0.0.1");
  await once(server, "listening");
  return { state, url: `http://127.0.0.1:${(server.address() as AddressInfo).port}`, close: () => { server.closeAllConnections(); server.close(); } };
}

const bar = (page: Page) => page.getByRole("region", { name: "Reading aloud" });
const button = (page: Page, name: string) => bar(page).getByRole("button", { name });

test("a reply is read aloud, paused, sped up, continued after a failure and stopped", async ({ chat: page }) => {
  const speech = await speechServer();
  try {
    const inspected = await command<{ staged_id: string; package_digest: string }>(page, "inspect_package", { packageDir });
    const installing = command(page, "install_app", { stagedId: inspected.staged_id, packageDigest: inspected.package_digest });
    await page.getByRole("button", { name: "Grant selected" }).click();
    await installing;
    await command(page, "update_app_config", {
      appId: APP, config: { server: "piper", url: speech.url, voice: "", model: "", other_computer: false },
    });

    // The model repeats the question, so this makes a long German reply.
    const sentence = "Der Hafen ist nicht groß, und die Schiffe liegen bei Ebbe auf der Reede.";
    await send(page, Array.from({ length: 14 }, () => sentence).join(" "));
    const listen = page.locator("article.entry.assistant").getByRole("button", { name: "Read aloud" });
    await expect(listen).toBeVisible();
    expect(speech.state.spoken).toEqual([]);

    speech.state.seconds = 60;
    await listen.click();
    await expect(button(page, "Pause")).toBeVisible();
    await expect(bar(page).getByText("Part 1 of 4", { exact: true })).toBeVisible();
    expect(speech.state.spoken.every(({ voice }) => voice === "german")).toBe(true);
    // Only the current and the next part are requested.
    await expect.poll(() => speech.state.spoken.length).toBe(2);
    await expectSoundLayout(page, "a message being read aloud");
    if (process.env.REVIEW_SHOTS) await page.screenshot({ path: `${process.env.REVIEW_SHOTS}/read-aloud.png` });

    await button(page, "Pause").click();
    await expect(button(page, "Play")).toBeVisible();
    await button(page, "Play").click();
    await expect(button(page, "Pause")).toBeVisible();

    // Short parts follow each other on their own.
    speech.state.seconds = 1;
    await bar(page).getByLabel("Reading speed").selectOption("2");
    await bar(page).getByLabel("Position in the message").fill("2");
    await expect(bar(page).getByText("Part 4 of 4", { exact: true })).toBeVisible();
    await expect(bar(page)).toBeHidden();

    speech.state.down = true;
    await listen.click();
    await expect(bar(page).getByRole("alert")).toContainText("HTTP 500");
    if (process.env.REVIEW_SHOTS) await page.screenshot({ path: `${process.env.REVIEW_SHOTS}/read-aloud-failed.png` });
    speech.state.down = false;
    speech.state.hang = true;
    await button(page, "Try again").click();
    await expect(bar(page).getByText(/preparing/)).toBeVisible();
    await expect.poll(() => speech.state.spoken.length).toBeGreaterThan(4);

    // Stopping also stops the server's work, and so does another chat.
    await button(page, "Stop").click();
    await expect.poll(() => speech.state.abandoned).toBe(1);
    await listen.click();
    await expect(bar(page)).toBeVisible();
    await page.getByRole("button", { name: "New chat" }).click();
    await expect(bar(page)).toBeHidden();
    await expect.poll(() => speech.state.abandoned).toBe(2);
  } finally {
    speech.close();
    await command(page, "uninstall_app", { appId: APP, purgeSecrets: false, purgeData: true });
  }
});
