import type { Artifact } from "$lib/api";

export function readableArtifactPreview(content: Artifact["content"]): string {
  if (typeof content === "string") {
    return content;
  }
  if (content && typeof content === "object" && !Array.isArray(content)) {
    const object = content as Record<string, unknown>;
    // A model reply keeps its answer one level down.
    const message = object.message as { content?: unknown } | null | undefined;
    const readable = [object.title, object.body, object.text, object.summary, object.note, message?.content].find(
      (value) => typeof value === "string" && value.trim() !== "",
    );
    if (typeof readable === "string") {
      return readable;
    }
  }
  return JSON.stringify(content, null, 2);
}

/** Records the host makes for every model call, not things someone set out to keep. */
export function isModelReply(artifact: Artifact): boolean {
  return artifact.artifact_type === "llm-response";
}

export function artifactTitle(artifact: Artifact): string {
  // The stored title only says why the model stopped.
  return isModelReply(artifact) && !artifact.purge ? "Model reply" : artifact.title;
}

export function artifactPreview(artifact: Artifact): string {
  if (artifact.purge) return `Content purged on ${new Date(artifact.purge.at).toLocaleString()}`;
  return readableArtifactPreview(artifact.content);
}
