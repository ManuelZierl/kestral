import { spawnSync } from "node:child_process";
import { once } from "node:events";
import { cpSync, mkdtempSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import type { AddressInfo } from "node:net";
import type { Page } from "@playwright/test";

import { command, composer, expect, test } from "./fixtures";
import { expectSoundLayout } from "./layout";

const apps = join(import.meta.dirname, "../../apps");
const shot = process.env.REVIEW_SHOTS;
const RATE = 16_000;

/** 16-bit mono sound; the callback gives each sample from -1 to 1. */
function wav(seconds: number, sample: (time: number) => number): Buffer {
  const data = Buffer.alloc(RATE * seconds * 2);
  for (let i = 0; i < data.length / 2; i++) data.writeInt16LE(Math.round(sample(i / RATE) * 32_000), i * 2);
  const header = Buffer.from("RIFF\0\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\0\0\0\0\0\0\0\0\x02\0\x10\0data\0\0\0\0", "latin1");
  header.writeUInt32LE(36 + data.length, 4);
  header.writeUInt32LE(RATE, 24);
  header.writeUInt32LE(RATE * 2, 28);
  header.writeUInt32LE(data.length, 40);
  return Buffer.concat([header, data]);
}

/** Syllables of a hoarse voice: two seconds of them, then a pause. Chrome plays the file in a loop. */
const folder = mkdtempSync(join(tmpdir(), "kestral-voice-"));
const spoken = join(folder, "spoken.wav");
writeFileSync(spoken, wav(9, (time) => {
  const at = time - 3;
  if (at < 0 || at > 2.1) return 0;
  const syllable = Math.max(0, Math.sin(at * 2 * Math.PI * 3.3));
  const pitch = 130 + 30 * Math.sin(at * 5);
  return syllable * 0.5 * (((time * pitch) % 1) - 0.5 + 0.3 * (Math.random() - 0.5));
}));

test.use({ launchOptions: { args: [
  "--use-fake-device-for-media-stream",
  "--use-fake-ui-for-media-stream",
  `--use-file-for-fake-audio-capture=${spoken}`,
] } });

/** Answers as the speech-to-text server and as Piper. */
async function speechServer() {
  const state = { words: ["Tell me about the harbour", "And the lighthouse?"], recordings: 0, spoken: [] as string[], seconds: 30 };
  const server = createServer(async (request, response) => {
    if (request.url === "/voices") return void response.end(JSON.stringify({ english: { language: { family: "en" } } }));
    const body = [];
    for await (const chunk of request) body.push(chunk);
    if (request.url === "/inference") {
      const text = state.words[state.recordings++];
      if (!text) response.writeHead(500);
      return void response.end(JSON.stringify({ text }));
    }
    state.spoken.push(JSON.parse(Buffer.concat(body).toString()).text);
    response.end(wav(state.seconds, () => 0));
  }).listen(0, "127.0.0.1");
  await once(server, "listening");
  return { state, url: `http://127.0.0.1:${(server.address() as AddressInfo).port}`, close: () => { server.closeAllConnections(); server.close(); } };
}

async function install(page: Page, packageDir: string) {
  const inspected = await command<{ staged_id: string; package_digest: string }>(page, "inspect_package", { packageDir });
  const installing = command(page, "install_app", { stagedId: inspected.staged_id, packageDigest: inspected.package_digest });
  await page.getByRole("button", { name: "Grant selected" }).click();
  await installing;
}

test("a spoken conversation takes turns, can be interrupted and ends when Kestral is hidden", async ({ chat: page }) => {
  const speech = await speechServer();
  const voice = page.getByRole("region", { name: "Voice conversation" });
  try {
    const dictation = join(folder, "dictation");
    cpSync(join(apps, "dictation"), dictation, { recursive: true });
    const built = spawnSync(process.execPath, ["build.mjs", "--endpoint", `${speech.url}/inference`], { cwd: dictation });
    expect(built.status, String(built.stderr)).toBe(0);
    await install(page, join(dictation, "dist"));
    await install(page, join(apps, "read-aloud/dist"));
    await command(page, "update_app_config", {
      appId: "com.ma-zierl.read-aloud", config: { server: "piper", url: speech.url, voice: "", model: "", other_computer: false },
    });

    await page.getByRole("button", { name: "Options" }).click();
    await page.getByRole("button", { name: "Talk", exact: true }).click();
    await expect(voice).toContainText("The microphone stays on until you end the conversation");
    // Every recording would need an answer on the screen until the owner decides otherwise.
    await expect(voice).toContainText("Local Dictation asks for your permission every time");
    await expectSoundLayout(page, "the terms of a voice conversation");
    if (shot) await page.screenshot({ path: `${shot}/voice-terms.png` });
    await voice.getByRole("button", { name: "Start", exact: true }).click();
    await expect(voice).toContainText("Microphone on. Speak now.");
    await expect(voice).toContainText("Listening to you…");
    if (shot) await page.screenshot({ path: `${shot}/voice-hearing.png` });

    await page.getByRole("button", { name: "Allow once" }).click();
    await expect(page.getByText("Answer to: Tell me about the harbour.", { exact: true })).toBeVisible();
    await expect(voice).toContainText("Microphone on. Speak to interrupt.");
    await expect.poll(() => speech.state.spoken.length).toBeGreaterThan(0);
    await expectSoundLayout(page, "a voice conversation");
    if (shot) await page.screenshot({ path: `${shot}/voice-speaking.png` });

    // The microphone plays the same words again, into the reply.
    await expect(voice).toContainText("Listening to you…", { timeout: 15_000 });
    await expect(page.getByRole("region", { name: "Reading aloud" })).toBeHidden();
    await page.getByRole("button", { name: "Allow once" }).click();
    await expect(page.getByText("Answer to: And the lighthouse?.", { exact: true })).toBeVisible();
    expect(speech.state.recordings).toBe(2);

    // Typing stays possible all the time.
    await composer(page).fill("typed");
    await expect(composer(page)).toHaveValue("typed");
    await page.evaluate(() => {
      Object.defineProperty(document, "visibilityState", { value: "hidden", configurable: true });
      document.dispatchEvent(new Event("visibilitychange"));
    });
    await expect(voice).toContainText("Ended because Kestral was no longer visible.");
    await page.evaluate(() => { delete (document as { visibilityState?: string }).visibilityState; });
    await voice.getByRole("button", { name: "Close" }).click();
    await expect(voice).toBeHidden();
  } finally {
    speech.close();
    for (const appId of ["com.ma-zierl.dictation", "com.ma-zierl.read-aloud"]) {
      await command(page, "uninstall_app", { appId, purgeSecrets: true, purgeData: true }).catch(() => undefined);
    }
  }
});
