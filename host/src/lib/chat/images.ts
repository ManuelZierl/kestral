import { getChatAttachment } from "$lib/api";

export const IMAGE_TYPES = ["image/png", "image/jpeg", "image/webp", "image/gif"];
/** Models scale larger images down themselves. */
const MAX_SIDE = 2048;
/** Eight images of this size fit into one message. */
const PREFERRED_BYTES = 1_250_000;
const CACHED_IMAGES = 40;

export function isImageFile(file: { type: string }): boolean {
  return file.type.startsWith("image/");
}

export function fittedSize(width: number, height: number): { width: number; height: number } {
  const scale = Math.min(1, MAX_SIDE / Math.max(width, height));
  return { width: Math.max(1, Math.round(width * scale)), height: Math.max(1, Math.round(height * scale)) };
}

/**
 * Turn a chosen file into a data URL that is small enough to send. Drawing it
 * again removes everything but the pixels, such as the place a photo was taken.
 */
export async function prepareImage(file: File): Promise<string> {
  let bitmap: ImageBitmap;
  try {
    bitmap = await createImageBitmap(file);
  } catch {
    throw new Error("This browser cannot read the file as an image. Use a PNG, JPEG, WebP or GIF file.");
  }
  try {
    const { width, height } = fittedSize(bitmap.width, bitmap.height);
    const canvas = document.createElement("canvas");
    canvas.width = width;
    canvas.height = height;
    const context = canvas.getContext("2d");
    if (!context) throw new Error("This browser cannot prepare images.");
    context.drawImage(bitmap, 0, 0, width, height);
    if (file.type !== "image/jpeg") {
      const lossless = canvas.toDataURL("image/png");
      if (byteLength(lossless) <= PREFERRED_BYTES) return lossless;
      // JPEG has no transparency and would turn it black.
      context.globalCompositeOperation = "destination-over";
      context.fillStyle = "white";
      context.fillRect(0, 0, width, height);
    }
    const jpeg = canvas.toDataURL("image/jpeg", 0.9);
    return byteLength(jpeg) <= PREFERRED_BYTES ? jpeg : canvas.toDataURL("image/jpeg", 0.75);
  } finally {
    bitmap.close();
  }
}

export function base64Of(dataUrl: string): string {
  return dataUrl.slice(dataUrl.indexOf(",") + 1);
}

export function byteLength(dataUrl: string): number {
  const base64 = base64Of(dataUrl);
  const padding = base64.endsWith("==") ? 2 : base64.endsWith("=") ? 1 : 0;
  return (base64.length / 4) * 3 - padding;
}

/** Data URLs of attachments, because the page may not load `blob:` images. */
const cached = new Map<string, Promise<string>>();

function remember(sha256: string, dataUrl: Promise<string>) {
  cached.delete(sha256);
  cached.set(sha256, dataUrl);
  for (const oldest of cached.keys()) {
    if (cached.size <= CACHED_IMAGES) break;
    cached.delete(oldest);
  }
}

/** Keep an image this page has just uploaded instead of loading it back. */
export async function rememberImage(dataUrl: string): Promise<void> {
  const bytes = Uint8Array.from(atob(base64Of(dataUrl)), (character) => character.charCodeAt(0));
  const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", bytes));
  remember(Array.from(digest, (byte) => byte.toString(16).padStart(2, "0")).join(""), Promise.resolve(dataUrl));
}

export function forgetImages() {
  cached.clear();
}

export function attachedImage(threadId: string, sha256: string): Promise<string> {
  const known = cached.get(sha256);
  if (known) return known;
  const loading = getChatAttachment(threadId, sha256).then(
    ({ mime_type, content_base64 }) => `data:${mime_type};base64,${content_base64}`,
  );
  remember(sha256, loading);
  loading.catch(() => cached.delete(sha256));
  return loading;
}
