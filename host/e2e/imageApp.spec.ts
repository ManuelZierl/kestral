import { createServer } from "node:http";
import type { AddressInfo } from "node:net";
import { join } from "node:path";
import type { Page } from "@playwright/test";

import { command, expect, send, test } from "./fixtures";
import { expectSoundLayout } from "./layout";

const packageDir = join(import.meta.dirname, "../../apps/images/dist");
const APP = "com.ma-zierl.images";
const shot = process.env.REVIEW_SHOTS;
/** A real server for a look at real pictures, for example stable-diffusion.cpp. */
const REAL_SERVER = process.env.KESTRAL_E2E_IMAGE_SERVER;

/** Paints a picture of the wanted size, and keeps what it was asked for. */
async function imageServer(page: Page) {
  const seen: { path: string; body: string }[] = [];
  const paint = async (color: string) => (await page.evaluate((fill) => {
    const canvas = Object.assign(document.createElement("canvas"), { width: 768, height: 512 });
    const context = canvas.getContext("2d")!;
    context.fillStyle = fill;
    context.fillRect(0, 0, 768, 512);
    return canvas.toDataURL("image/png");
  }, color)).split(",")[1];
  const pictures = { "/v1/images/generations": await paint("firebrick"), "/v1/images/edits": await paint("steelblue") };
  const server = createServer(async (request, response) => {
    const chunks: Buffer[] = [];
    for await (const chunk of request) chunks.push(chunk as Buffer);
    seen.push({ path: request.url!, body: Buffer.concat(chunks).toString("latin1") });
    if (seen.at(-1)!.body.includes("forbidden")) {
      response.writeHead(400).end(JSON.stringify({ error: { message: "This is against the rules." } }));
    } else {
      response.end(JSON.stringify({ data: [{ b64_json: pictures[request.url as keyof typeof pictures] }] }));
    }
  }).listen(0, "127.0.0.1");
  await new Promise((resolve) => server.once("listening", resolve));
  return { seen, url: `http://127.0.0.1:${(server.address() as AddressInfo).port}/v1`, close: () => server.close() };
}

test("a described picture is created after approval, changed, kept and removed", async ({ chat: page, kestral }) => {
  if (REAL_SERVER) test.setTimeout(400_000);
  const slow = { timeout: REAL_SERVER ? 180_000 : 20_000 };
  const { toolUses } = kestral.model;
  const server = await imageServer(page);
  const prompts = ["Paint a boat", "Paint a second boat", "Make it blue", "Paint something else"];
  try {
    const inspected = await command<{ staged_id: string; package_digest: string }>(page, "inspect_package", { packageDir });
    const installing = command(page, "install_app", { stagedId: inspected.staged_id, packageDigest: inspected.package_digest });
    if (shot) await page.getByRole("alertdialog").screenshot({ path: `${shot}/images-install.png` });
    await page.getByRole("button", { name: "Grant selected" }).click();
    await installing;
    await command(page, "update_app_config", { appId: APP, config: {
      url: REAL_SERVER ?? server.url, model: "", other_computer: false, size: "512", quality: "server default", price_per_image: 0, images_per_month: 50,
    } });
    await page.reload();

    const prompt = "A red wooden sailing boat on a calm lake, morning light, watercolor";
    toolUses[prompts[0]] = { tool: "images_generate", arguments: { prompt, shape: "wide" }, answer: () => "Here is your boat." };
    const approval = page.getByRole("alertdialog");
    const reply = page.locator("article.entry.assistant").last();

    // A refusal reaches the model, and nothing reaches the server.
    await send(page, prompts[0]);
    await expect(approval).toContainText("A red wooden sailing boat");
    await expectSoundLayout(page, "approval of a picture");
    if (shot) await page.screenshot({ path: `${shot}/images-approval.png` });
    await approval.getByRole("button", { name: "Don't allow" }).click();
    await expect(reply).toContainText("Here is your boat.", slow);
    await expect(reply.getByRole("region", { name: "Created files" })).toHaveCount(0);
    expect(server.seen).toEqual([]);

    toolUses[prompts[1]] = { ...toolUses[prompts[0]], answer: (output) => {
      expect(output).toContain("A red wooden sailing boat on a calm lake.png");
      expect(output).not.toMatch(/base64|sha256/);
      return "Here is your second boat.";
    } };
    await send(page, prompts[1]);
    await approval.getByRole("button", { name: "Allow once" }).click();
    await expect(reply).toContainText("Here is your second boat.", slow);
    const name = "A red wooden sailing boat on a calm lake.png";
    const picture = reply.getByRole("img", { name });
    await expect(picture).toBeVisible();
    expect(await picture.evaluate((image: HTMLImageElement) => image.naturalWidth)).toBe(768);
    await expectSoundLayout(page, "a created picture");
    if (shot) await reply.screenshot({ path: `${shot}/images-created.png` });

    // Changing it takes the owner's hand: the picture goes into the next message.
    await reply.getByRole("button", { name: `Attach ${name} to the message` }).click();
    await expect(page.getByRole("list", { name: "Attached images" }).getByRole("img")).toBeVisible();
    if (shot) await page.screenshot({ path: `${shot}/images-attached.png` });
    toolUses[prompts[2]] = { tool: "images_edit", arguments: { prompt: "Make the boat blue", files: [name] }, answer: () => "Now it is blue." };
    await send(page, prompts[2]);
    await expect(approval).toContainText(name);
    if (shot) await page.screenshot({ path: `${shot}/images-approval-edit.png` });
    await approval.getByRole("button", { name: "Allow once" }).click();
    await expect(reply).toContainText("Now it is blue.", slow);
    await expect(reply.getByRole("img", { name: "Make the boat blue.png" })).toBeVisible();
    if (shot) await reply.screenshot({ path: `${shot}/images-edited.png` });
    // The model learns the name, so it can ask for that picture.
    expect(JSON.stringify(kestral.model.requests)).toContain(`[attached images: ${name}.`);
    if (REAL_SERVER) return;
    expect(server.seen.map(({ path }) => path)).toEqual(["/v1/images/generations", "/v1/images/edits"]);
    expect(server.seen[1].body).toContain(`filename="${name}"`);

    toolUses[prompts[3]] = { tool: "images_generate", arguments: { prompt: "forbidden" }, answer: (output) => {
      expect(output).toContain("HTTP 400. It says: This is against the rules.");
      return "The server refused.";
    } };
    await send(page, prompts[3]);
    await approval.getByRole("button", { name: "Allow once" }).click();
    await expect(reply).toContainText("The server refused.");

    // Without Chat: the app's own form shows the picture as well.
    await page.goto(`${kestral.origin}/`);
    await page.getByRole("button", { name: "Images", exact: true }).click();
    await page.getByLabel("Description").fill("A lighthouse");
    await page.getByRole("button", { name: "Create an image" }).click();
    await approval.getByRole("button", { name: "Allow once" }).click();
    await expect(page.getByRole("img", { name: "A lighthouse.png" })).toBeVisible();
    await expectSoundLayout(page, "the Images form");
    if (shot) await page.screenshot({ path: `${shot}/images-form.png`, fullPage: true });

    const artifacts = await command<{ artifact_id: string; content: { files: { name: string; sha256: string }[] } }[]>(page, "list_artifacts");
    const lighthouse = artifacts.find(({ content }) => content?.files?.[0]?.name === "A lighthouse.png")!;
    await page.getByRole("button", { name: "Artifacts", exact: true }).click();
    const card = page.locator("article.card").filter({ hasText: "A lighthouse.png" });
    await card.getByRole("button", { name: "Purge content" }).click();
    await card.getByRole("button", { name: "Purge permanently" }).click();
    await expect(command(page, "get_artifact_file", { artifactId: lighthouse.artifact_id, sha256: lighthouse.content.files[0].sha256 }))
      .rejects.toThrow(/no such file/);
  } finally {
    server.close();
    for (const text of prompts) delete toolUses[text];
    await command(page, "uninstall_app", { appId: APP, purgeSecrets: true, purgeData: true }).catch(() => undefined);
    await page.reload();
  }
});
