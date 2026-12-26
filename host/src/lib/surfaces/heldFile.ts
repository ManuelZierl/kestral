// The file the host holds for an open surface, as the confirmation names it.
// Size and hash come from the host. The name is the owner's name of a
// registered file; content the app page sent has no name the host can vouch for.

import type {
  JsonObject,
  SurfaceActionOutcome,
  SurfaceFileRequest,
  SurfaceFileResource,
  SurfaceFileStatus,
} from "$lib/api";
import { sizeLabel } from "$lib/chrome/approvalSubjects";

export interface HeldFile {
  sha256: string;
  bytes: number;
  name: string | null;
}

export function heldFromPage(status: SurfaceFileStatus): HeldFile | null {
  return status.sha256 === null
    ? null
    : { sha256: status.sha256, bytes: status.total_bytes, name: null };
}

export function heldFromRead(
  outcome: SurfaceActionOutcome,
  request: SurfaceFileRequest,
  resources: SurfaceFileResource[],
): HeldFile | null {
  if (outcome.result.kind !== "completed") return null;
  const read = outcome.result.result as { sha256: string; total_bytes: number; truncated: boolean };
  if (read.truncated) return null;
  const resource = resources.find((entry) => entry.resource_id === request.resourceId);
  const path = request.relativePath ? `/${request.relativePath}` : "";
  return {
    sha256: read.sha256,
    bytes: read.total_bytes,
    // The host read it, so it is a registered file even if its name is unknown.
    name: (resource?.display_name ?? "from a registered file or folder") + path,
  };
}

/** What an action sends, if its capability takes a file from the app's page. */
export function heldFileLine(
  held: HeldFile | null,
  input: JsonObject,
  schema: JsonObject | undefined,
): string | null {
  if (schema?.["x-kestral-file-input-v1"] !== true) return null;
  if (held === null || input.file !== held.sha256) return "A file this page did not just hand over";
  return held.name === null
    ? `One whole file from the app's page (${sizeLabel(held.bytes)})`
    : `The whole file ${held.name} (${sizeLabel(held.bytes)})`;
}
