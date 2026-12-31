import type { Artifact } from "$lib/api";

/** One file an app created, as its artifact describes it. */
export interface CreatedFile {
  name: string;
  mime_type: string;
  size_bytes: number;
  sha256: string;
}

export interface CreatedFiles {
  artifactId: string;
  files: CreatedFile[];
  /** How the files were made, as [label, text]. */
  record: [string, string][];
}

const isObject = (value: unknown): value is Record<string, unknown> =>
  typeof value === "object" && value !== null && !Array.isArray(value);

const isFile = (value: unknown): value is CreatedFile =>
  isObject(value) && typeof value.name === "string" && typeof value.mime_type === "string"
  && typeof value.size_bytes === "number" && /^[0-9a-f]{64}$/.test(String(value.sha256));

/** The files of an artifact whose content follows the file output contract. */
export function createdFiles(artifact: Artifact): CreatedFiles | null {
  const content: unknown = artifact.content;
  if (artifact.purge || !isObject(content) || !Array.isArray(content.files) || !content.files.every(isFile)) return null;
  const record = isObject(content.record) ? Object.entries(content.record) : [];
  if (!content.files.length && !record.length) return null;
  return {
    artifactId: artifact.artifact_id,
    files: content.files,
    record: record.map(([name, value]) => [
      name.replaceAll("_", " "),
      typeof value === "string" ? value : JSON.stringify(value, null, 2),
    ]),
  };
}

const IMAGES = ["image/svg+xml", "image/png", "image/jpeg", "image/webp", "image/gif"];

/** What this page can show without running or opening the file. */
export function previewKind({ mime_type }: Pick<CreatedFile, "mime_type">): "image" | "text" | null {
  if (IMAGES.includes(mime_type)) return "image";
  return mime_type.startsWith("text/") || mime_type === "application/json" ? "text" : null;
}

export function bytesOf(base64: string): Uint8Array<ArrayBuffer> {
  return Uint8Array.from(atob(base64), (character) => character.charCodeAt(0));
}

/** Save bytes under a name, as a download of this browser or window. */
export function download(name: string, content: BlobPart, type: string) {
  const url = URL.createObjectURL(new Blob([content], { type }));
  const link = document.createElement("a");
  link.href = url;
  link.download = name;
  document.body.append(link);
  link.click();
  link.remove();
  // Webviews may resolve the object URL after the click handler returns.
  setTimeout(() => URL.revokeObjectURL(url), 1_000);
}
