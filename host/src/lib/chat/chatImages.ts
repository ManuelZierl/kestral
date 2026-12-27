// Images in Chat messages. The host stores PNG and JPEG files; this page turns
// whatever the browser can show into one of them before it is sent.

import { getChatImage, putChatImagePart, type ChatImage, type ChatImageRef } from "$lib/api";

export const MAX_IMAGES_PER_MESSAGE = 4;
const MAX_BYTES = 2 * 1024 * 1024;
/** Model providers shrink larger images themselves. */
const MAX_EDGE_PX = 2000;
/** 384 KiB per part; a multiple of four, so each part is valid base64. */
const PART_CHARS = 512 * 1024;

/** An image in the composer. Until it is sent, `sha256` is only a local name. */
export interface DraftImage extends ChatImage {
  /** Base64 to upload; null once the host has the image. */
  content: string | null;
}

const urls = new Map<string, Promise<string>>();
/** Enough for the messages on screen; older ones are read again. */
const MAX_REMEMBERED = 40;

function rememberUrl(sha256: string, url: Promise<string>) {
  urls.delete(sha256);
  urls.set(sha256, url);
  for (const oldest of urls.keys()) {
    if (urls.size <= MAX_REMEMBERED) break;
    urls.delete(oldest);
  }
}

/** A `data:` address, which the page's content policy allows for images. */
export function imageUrl(image: ChatImage | DraftImage): Promise<string> {
  if ("content" in image && image.content !== null) {
    return Promise.resolve(`data:${image.media_type};base64,${image.content}`);
  }
  const known = urls.get(image.sha256);
  if (known) return known;
  const url = getChatImage(image.sha256).then(
    ({ media_type, content_base64 }) => `data:${media_type};base64,${content_base64}`,
  );
  rememberUrl(image.sha256, url);
  // A failed read is tried again the next time the message is shown.
  url.catch(() => urls.delete(image.sha256));
  return url;
}

export function forgetImages() {
  urls.clear();
}

export function imageFiles(data: DataTransfer | null): File[] {
  return Array.from(data?.files ?? []).filter((file) => file.type.startsWith("image/"));
}

export function base64Bytes(content: string): number {
  return (content.length / 4) * 3 - (content.endsWith("==") ? 2 : content.endsWith("=") ? 1 : 0);
}

function encode(canvas: HTMLCanvasElement, type: ChatImage["media_type"], quality?: number) {
  const url = canvas.toDataURL(type, quality);
  const content = url.slice(url.indexOf(",") + 1);
  return base64Bytes(content) <= MAX_BYTES ? { media_type: type, content } : null;
}

/**
 * Draw the image again at a size a model can use. This also drops what a photo
 * file says besides the picture, such as the place it was taken.
 */
export async function prepareImage(file: File): Promise<DraftImage> {
  let bitmap: ImageBitmap;
  try {
    bitmap = await createImageBitmap(file);
  } catch {
    throw new Error(`${file.name || "This file"} can't be opened as an image.`);
  }
  const canvas = document.createElement("canvas");
  const context = canvas.getContext("2d");
  const draw = (edge: number, background: boolean) => {
    const scale = Math.min(1, edge / Math.max(bitmap.width, bitmap.height));
    canvas.width = Math.max(1, Math.round(bitmap.width * scale));
    canvas.height = Math.max(1, Math.round(bitmap.height * scale));
    if (!context) return;
    if (background) {
      // JPEG has no transparency and would turn it black.
      context.fillStyle = "white";
      context.fillRect(0, 0, canvas.width, canvas.height);
    }
    context.drawImage(bitmap, 0, 0, canvas.width, canvas.height);
  };
  try {
    // PNG keeps the text of a screenshot sharp. Photos are smaller as JPEG.
    let encoded = null;
    if (file.type !== "image/jpeg") {
      draw(MAX_EDGE_PX, false);
      encoded = encode(canvas, "image/png");
    }
    for (const edge of [MAX_EDGE_PX, MAX_EDGE_PX / 2]) {
      if (encoded) break;
      draw(edge, true);
      encoded = encode(canvas, "image/jpeg", 0.9);
    }
    if (!encoded) throw new Error(`${file.name || "This image"} is too large to send.`);
    return { sha256: `draft-${crypto.randomUUID()}`, name: file.name || "Pasted image", ...encoded };
  } finally {
    bitmap.close();
  }
}

/** Hand the images of one send to the host and return what the message names. */
export async function uploadImages(
  requestId: string,
  images: DraftImage[],
  onImage: (position: number) => void,
): Promise<ChatImageRef[]> {
  const sent: ChatImageRef[] = [];
  for (const [index, { content, sha256, name }] of images.entries()) {
    if (content === null) {
      sent.push({ sha256, name });
      continue;
    }
    onImage(index + 1);
    let stored: string | null = null;
    for (let start = 0; start < content.length; start += PART_CHARS) {
      const status = await putChatImagePart(requestId, index, {
        offsetBytes: (start / 4) * 3,
        totalBytes: base64Bytes(content),
        contentBase64: content.slice(start, start + PART_CHARS),
      });
      stored = status.sha256;
    }
    if (stored === null) throw new Error(`${name} did not arrive completely.`);
    sent.push({ sha256: stored, name });
  }
  return sent;
}
