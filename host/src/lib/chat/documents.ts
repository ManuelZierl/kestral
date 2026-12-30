import type { ChatAttachment } from "$lib/api";

export type AttachedDocument = Extract<ChatAttachment, { kind: "document" }>;
export type AttachedImage = Extract<ChatAttachment, { kind: "image" }>;

export type AttachedFile = Extract<ChatAttachment, { kind: "file" }>;

export const DOCUMENT_EXTENSIONS = [
  ".pdf", ".docx", ".xlsx", ".csv", ".md", ".markdown", ".txt", ".json", ".tsv", ".ods", ".xls", ".xml",
];

export function documentsOf(attachments: ChatAttachment[] = []): AttachedDocument[] {
  return attachments.filter((attachment) => attachment.kind === "document");
}

export function imagesOf(attachments: ChatAttachment[] = []): AttachedImage[] {
  return attachments.filter((attachment) => attachment.kind === "image");
}

export function filesOf(attachments: ChatAttachment[] = []): AttachedFile[] {
  return attachments.filter((attachment) => attachment.kind === "file");
}

export function byteSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} bytes`;
  if (bytes < 1024 * 1024) return `${Math.round(bytes / 1024)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

/** "1 page", "12 pages". The app names the unit in the plural. */
export function documentLength({ size, unit }: Pick<AttachedDocument, "size" | "unit">): string {
  return `${size.toLocaleString()} ${size === 1 && /^\w+s$/.test(unit) ? unit.slice(0, -1) : unit}`;
}
