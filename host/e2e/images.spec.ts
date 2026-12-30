import type { Page } from "@playwright/test";
import { command, composer, expect, send, test } from "./fixtures";
import { expectSoundLayout } from "./layout";

/** Draw a picture in the page and hand it to the app as a file. */
async function picture(page: Page, options: { width: number; height: number; type?: string; color?: string }) {
  const bytes = await page.evaluate(async ({ width, height, type, color }) => {
    const canvas = new OffscreenCanvas(width, height);
    const context = canvas.getContext("2d")!;
    context.fillStyle = color ?? "teal";
    context.fillRect(0, 0, width, height);
    context.fillStyle = "white";
    context.font = `${height / 5}px sans-serif`;
    context.fillText("Kestral", width / 10, height / 2);
    return [...new Uint8Array(await (await canvas.convertToBlob({ type: type ?? "image/png" })).arrayBuffer())];
  }, options);
  return Buffer.from(bytes);
}

async function attach(page: Page, ...files: { name: string; mimeType: string; buffer: Buffer }[]) {
  await page.locator("form.composer input[type=file]").setInputFiles(files);
}

const attached = (page: Page) => page.getByRole("list", { name: "Attached images" });
const sendButton = (page: Page) => page.getByRole("button", { name: "send message" });

test("an image is attached, sent, shown and still known after a restart", async ({ chat: page, kestral }) => {
  await attach(page, { name: "holiday.jpg", mimeType: "image/jpeg", buffer: await picture(page, { width: 3000, height: 1500, type: "image/jpeg" }) });
  await expect(attached(page).getByRole("img", { name: "holiday.jpg" })).toBeVisible();
  await expect(page.getByText("does not know whether scripted can read images")).toBeVisible();
  await expectSoundLayout(page, "a chat with images");
  await send(page, "What is in this picture?");
  await expect(page.getByText("Answer to: What is in this picture?.", { exact: true })).toBeVisible();
  await expect(attached(page)).toBeHidden();

  const [url] = kestral.model.images.at(-1)!;
  expect(url).toMatch(/^data:image\/jpeg;base64,/);
  const size = await page.evaluate(async (url) => {
    const image = new Image();
    image.src = url;
    await image.decode();
    return [image.naturalWidth, image.naturalHeight];
  }, url);
  expect(size).toEqual([2048, 1024]);

  // The next question still refers to the picture.
  await send(page, "And which colour?");
  await expect(page.getByText("Answer to: And which colour?.", { exact: true })).toBeVisible();
  expect(kestral.model.images.at(-1)).toEqual([url]);

  await kestral.restartBackend();
  await expect(page.getByRole("heading", { name: "Connect to your host" })).toBeVisible({ timeout: 30_000 });
  await kestral.signIn(page);
  kestral.cookies = await page.context().cookies(`${kestral.origin}/api`);
  await page.getByRole("button", { name: "Open holiday.jpg" }).click();
  await expect(page.getByRole("dialog", { name: "holiday.jpg" })).toBeVisible();
  await expectSoundLayout(page, "a chat with images");
  await page.keyboard.press("Escape");
  await expect(page.getByRole("dialog", { name: "holiday.jpg" })).toBeHidden();
});

test("an image can be sent alone, removed, pasted and dropped", async ({ chat: page, kestral }) => {
  const buffer = await picture(page, { width: 300, height: 200, color: "purple" });
  await attach(page, { name: "one.png", mimeType: "image/png", buffer }, { name: "two.png", mimeType: "image/png", buffer: await picture(page, { width: 200, height: 300 }) });
  await expect(attached(page).getByRole("img")).toHaveCount(2);
  await page.getByRole("button", { name: "Remove one.png" }).click();
  await expect(attached(page).getByRole("img")).toHaveCount(1);

  for (const kind of ["paste", "drop"] as const) {
    await composer(page).evaluate(async (target, { kind, bytes }) => {
      const data = new DataTransfer();
      data.items.add(new File([new Uint8Array(bytes)], `${kind}.png`, { type: "image/png" }));
      target.dispatchEvent(kind === "paste"
        ? new ClipboardEvent("paste", { clipboardData: data, bubbles: true, cancelable: true })
        : new DragEvent("drop", { dataTransfer: data, bubbles: true, cancelable: true }));
    }, { kind, bytes: [...await picture(page, { width: 100, height: 100, color: kind === "paste" ? "red" : "blue" })] });
    await expect(attached(page).getByRole("img", { name: `${kind}.png` })).toBeVisible();
  }

  await expect(sendButton(page)).toBeEnabled();
  await sendButton(page).click();
  await expect(page.getByRole("button", { name: "Open drop.png" })).toBeVisible();
  await expect(page.getByText(/^Answer to: /).last()).toBeVisible();
  expect(kestral.model.images.at(-1)).toHaveLength(3);
});

test("files that are no images are refused and the draft stays", async ({ chat: page }) => {
  await composer(page).fill("Look at this");
  await attach(page, { name: "notes.png", mimeType: "image/png", buffer: Buffer.from("not a picture") });
  await expect(attached(page).getByRole("alert")).toContainText("cannot read the file as an image");
  await expect(composer(page)).toHaveValue("Look at this");
  await page.getByRole("button", { name: "Dismiss notes.png" }).click();
  await expect(attached(page)).toBeHidden();

  // The host checks for itself: neither the name nor the browser decides.
  const threads = await command<{ id: string }[]>(page, "list_chat_threads");
  const upload = (threadId: string, content: Buffer) => command(page, "put_chat_image_part", {
    threadId, uploadId: "direct",
    part: { name: "a.png", offsetBytes: 0, totalBytes: content.length, contentBase64: content.toString("base64") },
  });
  await expect(upload(threads[0].id, Buffer.from("<svg xmlns='http://www.w3.org/2000/svg'/>"))).rejects.toThrow("accepts PNG");
  await expect(command(page, "get_chat_attachment", { threadId: threads[0].id, sha256: "0".repeat(64) })).rejects.toThrow("no such attachment");
});
