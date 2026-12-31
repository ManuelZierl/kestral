import { cancelChatImageUpload, putChatImagePart, type ChatThread } from "$lib/api";
import { base64Of, byteLength, forgetImages, prepareImage, rememberImage } from "$lib/chat/images";
import { updateDraftAttachments } from "$lib/stores/chatThreads";
import { workspaceSession } from "$lib/stores/workspace";
import { derived, get, writable } from "svelte/store";

/** Base64 characters per part: 384 KiB of the file, below the host's limit. */
const PART_CHARACTERS = 512 * 1024;

export interface ImageUpload {
  id: string;
  threadId: string;
  name: string;
  /** Set once the image has been read. */
  dataUrl: string | null;
  progress: number;
  error: string | null;
}

/** They live here, so a reply or another tab does not interrupt them. */
export const imageUploads = writable<ImageUpload[]>([]);
export const uploadingThreadIds = derived(
  imageUploads,
  (uploads) => new Set(uploads.filter((upload) => !upload.error).map((upload) => upload.threadId)),
);

function change(id: string, update: Partial<ImageUpload>) {
  imageUploads.update((uploads) => uploads.map((upload) => (upload.id === id ? { ...upload, ...update } : upload)));
}

function isActive(id: string): boolean {
  return get(imageUploads).some((upload) => upload.id === id);
}

/** Cancel a running upload or put away one that failed. */
export function dismissImageUpload(id: string) {
  const upload = get(imageUploads).find((entry) => entry.id === id);
  imageUploads.update((uploads) => uploads.filter((entry) => entry.id !== id));
  if (upload && !upload.error) void cancelChatImageUpload(id).catch(() => undefined);
}

export function resetImageUploads() {
  imageUploads.set([]);
  forgetImages();
}

export async function attachImages(threadId: string, files: File[]) {
  const session = workspaceSession();
  const queued = files.map((file) => ({
    file,
    upload: { id: crypto.randomUUID(), threadId, name: file.name, dataUrl: null, progress: 0, error: null },
  }));
  imageUploads.update((uploads) => [...uploads, ...queued.map(({ upload }) => upload)]);
  // One after the other, so they keep their order.
  for (const { file, upload } of queued) {
    if (session !== workspaceSession()) return;
    if (!isActive(upload.id)) continue;
    try {
      await attachImage(threadId, upload.id, file);
      imageUploads.update((uploads) => uploads.filter((entry) => entry.id !== upload.id));
    } catch (error) {
      change(upload.id, { error: String(error).replace(/^Error: /, "") });
    }
  }
}

async function attachImage(threadId: string, uploadId: string, file: File) {
  const dataUrl = await prepareImage(file);
  change(uploadId, { dataUrl });
  const content = base64Of(dataUrl);
  const total = byteLength(dataUrl);
  for (let start = 0; start < content.length; start += PART_CHARACTERS) {
    if (!isActive(uploadId)) return;
    const part = {
      name: file.name,
      offsetBytes: (start / 4) * 3,
      totalBytes: total,
      contentBase64: content.slice(start, start + PART_CHARACTERS),
    };
    if (start + PART_CHARACTERS < content.length) {
      await putChatImagePart(threadId, uploadId, part);
      change(uploadId, { progress: (start + PART_CHARACTERS) / content.length });
      continue;
    }
    // The last part changes the thread, which a poll must not overwrite.
    await updateDraftAttachments(threadId, async (): Promise<ChatThread> => {
      const { thread } = await putChatImagePart(threadId, uploadId, part);
      if (!thread) throw new Error("The host did not receive the whole image. Attach it again.");
      return thread;
    });
    await rememberImage(dataUrl);
  }
}
