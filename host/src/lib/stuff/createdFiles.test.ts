import type { Artifact } from "$lib/api";
import { createdFiles, previewKind } from "$lib/stuff/createdFiles";
import { describe, expect, it } from "vitest";

const file = { name: "a.csv", mime_type: "text/csv", size_bytes: 3, sha256: "a".repeat(64) };
const artifact = (content: unknown, purge?: unknown) =>
  ({ artifact_id: "artifact-1", content, purge: purge ?? null }) as unknown as Artifact;

describe("createdFiles", () => {
  it("reads the files and how they were made", () => {
    const created = createdFiles(artifact({
      output: "3", files: [file], record: { code: "return 3", inputs: [{ name: "b.csv" }] },
    }));
    expect(created).toEqual({
      artifactId: "artifact-1",
      files: [file],
      record: [["code", "return 3"], ["inputs", '[\n  {\n    "name": "b.csv"\n  }\n]']],
    });
  });

  it("leaves every other artifact to its own view", () => {
    for (const content of [null, "text", [], {}, { files: "a.csv" }, { files: [] }, { files: [{ name: "a.csv" }] }]) {
      expect(createdFiles(artifact(content))).toBeNull();
    }
    expect(createdFiles(artifact({ files: [file] }, { kind: "v1" }))).toBeNull();
  });

  it("previews only pictures and text", () => {
    const kinds = ["image/svg+xml", "text/html", "application/json", "application/pdf", "image/tiff"];
    expect(kinds.map((mime_type) => previewKind({ mime_type }))).toEqual(["image", "text", "text", null, null]);
  });
});
