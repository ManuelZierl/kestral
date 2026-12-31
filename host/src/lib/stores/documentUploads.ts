import {
  addChatDocument,
  cancelChatDocument,
  getChatDocumentProgress,
  getChatThread,
  getChatDocumentApp,
  putChatDocumentPart,
  type ChatDocumentProgress,
} from "$lib/api";
import { HostUnreachableError } from "$lib/commandError";
import { updateDraftAttachments } from "$lib/stores/chatThreads";
import { workspaceSession } from "$lib/stores/workspace";
import { derived, get, writable } from "svelte/store";

/** Below the host's limit of 512 KiB for a part. */
const PART_BYTES = 384 * 1024;
const PROGRESS_INTERVAL_MS = 1000;

export interface DocumentUpload {
  id: string;
  threadId: string;
  name: string;
  /** Share of the file the host has. */
  uploaded: number;
  /** How far the app is, once it reads the file. */
  reading: ChatDocumentProgress | null;
  error: string | null;
  /** Where the owner can solve the error. */
  remedy: "apps" | "permissions" | null;
}

class DocumentAppMissing extends Error {
  constructor(message: string, readonly remedy: "apps" | "permissions") {
    super(message);
  }
}

/** They live here, so a reply or another tab does not interrupt them. */
export const documentUploads = writable<DocumentUpload[]>([]);
export const readingThreadIds = derived(
  documentUploads,
  (uploads) => new Set(uploads.filter((upload) => !upload.error).map((upload) => upload.threadId)),
);

function change(id: string, update: Partial<DocumentUpload>) {
  documentUploads.update((uploads) => uploads.map((upload) => (upload.id === id ? { ...upload, ...update } : upload)));
}

const isActive = (id: string) => get(documentUploads).some((upload) => upload.id === id);
const discard = (id: string) => documentUploads.update((uploads) => uploads.filter((upload) => upload.id !== id));

/** Cancel an upload, or the reading of it, or put away one that failed. */
export function dismissDocumentUpload(id: string) {
  const upload = get(documentUploads).find((entry) => entry.id === id);
  discard(id);
  if (upload && !upload.error) void cancelChatDocument(id).catch(() => undefined);
}

export function resetDocumentUploads() {
  documentUploads.set([]);
}

export async function attachDocuments(threadId: string, files: File[]) {
  const session = workspaceSession();
  const queued = files.map((file) => ({ file, id: crypto.randomUUID() }));
  documentUploads.update((uploads) => [
    ...uploads,
    ...queued.map(({ file, id }) => ({ id, threadId, name: file.name, uploaded: 0, reading: null, error: null, remedy: null })),
  ]);
  // One after the other, so they keep their order.
  for (const { file, id } of queued) {
    if (session !== workspaceSession()) return;
    if (!isActive(id)) continue;
    try {
      await attachDocument(threadId, id, file);
      discard(id);
    } catch (error) {
      change(id, {
        error: String(error).replace(/^Error: /, ""),
        remedy: error instanceof DocumentAppMissing ? error.remedy : null,
      });
    }
  }
}

/** Ask before sending the file, so nothing is uploaded in vain. */
async function requireApp(threadId: string, name: string) {
  const app = await getChatDocumentApp(threadId, name);
  if (!app) throw new DocumentAppMissing("No installed app can use this file. Install one, for example Documents.", "apps");
  if (!app.allowed) throw new DocumentAppMissing(`${app.name} has no permission to read documents for this chat.`, "permissions");
}

async function attachDocument(threadId: string, id: string, file: File) {
  await requireApp(threadId, file.name);
  for (let start = 0; start === 0 || start < file.size; start += PART_BYTES) {
    if (!isActive(id)) return;
    const bytes = new Uint8Array(await file.slice(start, start + PART_BYTES).arrayBuffer());
    await putChatDocumentPart(threadId, id, {
      name: file.name,
      offsetBytes: start,
      totalBytes: file.size,
      contentBase64: base64(bytes),
    });
    change(id, { uploaded: Math.min(1, (start + bytes.length) / file.size) });
  }
  if (!isActive(id)) return;
  await read(threadId, id);
  // Read again, because the thread may have changed in the meantime.
  await updateDraftAttachments(threadId, () => getChatThread(threadId));
}

async function read(threadId: string, id: string) {
  let finished = false;
  let responseLost = false;
  const adding = addChatDocument(threadId, id).catch((error) => {
    // The host reads on without this page.
    if (!(error instanceof HostUnreachableError)) throw error;
    responseLost = true;
  }).finally(() => { finished = !responseLost; });
  while (!finished && isActive(id)) {
    await Promise.race([adding, new Promise((resolve) => setTimeout(resolve, PROGRESS_INTERVAL_MS))]);
    if (finished || !isActive(id)) break;
    const reading = await getChatDocumentProgress(id).catch(() => undefined);
    if (reading) change(id, { reading });
    if (reading === null && responseLost) {
      const thread = await getChatThread(threadId);
      const upload = get(documentUploads).find((entry) => entry.id === id);
      const attached = thread.draft_attachments?.some((entry) => entry.kind === "file" ? entry.name === upload?.name : entry.kind === "document" && entry.document_id === id);
      if (!attached) throw new Error("The connection was lost and the document could not be attached. Attach it again.");
      return;
    }
  }
  if (isActive(id)) await adding;
  else adding.catch(() => undefined);
}

function base64(bytes: Uint8Array): string {
  let binary = "";
  for (let start = 0; start < bytes.length; start += 0x8000) {
    binary += String.fromCharCode(...bytes.subarray(start, start + 0x8000));
  }
  return btoa(binary);
}
