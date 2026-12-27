import { describe, expect, it } from "vitest";
import type { AppStatusView, Artifact, TrustedFileResourceView } from "$lib/api";
import {
  actionTitle,
  appDataName,
  appSubject,
  EMPTY_DIRECTORY,
  firstSentence,
  mentionedSubjects,
  scopeText,
} from "./approvalSubjects";

const app = (id: string, over: Partial<AppStatusView>) =>
  ({ id, display_name: id, bundled: false, signature: "unsigned", publisher: null, ...over }) as AppStatusView;
const artifact = (id: string, title: string) =>
  ({ artifact_id: id, title, provenance: { produced_by: "com.example.notes" } }) as Artifact;
const directory = {
  ...EMPTY_DIRECTORY,
  apps: [app("chat", { display_name: "Chat", bundled: true }), app("com.example.notes", { display_name: "Kestral Security" })],
  artifacts: [1, 2, 3, 4, 5].map((n) => artifact(`artifact-${n}`, `Note ${n}`)),
  resources: [{ resource_id: "resource-1", display_name: "Journal", kind: "directory" } as TrustedFileResourceView],
};

describe("names in trusted chrome", () => {
  it("names an action in words", () => {
    expect(actionTitle({ provider: "com.ma-zierl.host.permissions", capability: "permissions.list_active" }))
      .toBe("List the permissions that are in force");
    expect(actionTitle({ provider: "mcp-docs", capability: "search_kestral-docs" })).toBe("Search kestral docs");
    expect(actionTitle({ provider: "mcp-docs", capability: "__" })).toBe("__");
  });

  it("names what an app keeps for itself, with the id still listed", () => {
    const scope = scopeText(
      { kind: "resources", resource_ids: ["app-data:com.example.review:tasks"] },
      "com.example.review",
      { apps: [{ id: "com.example.review", display_name: "Daily Review" } as AppStatusView], artifacts: [], resources: [], identities: [] },
    );
    expect(scope.summary).toBe("tasks saved by Daily Review");
    expect(scope.ids).toEqual(["app-data:com.example.review:tasks"]);
  });

  it("does not pass an entry's id off as a name", () => {
    const names = () => "Daily Review";
    expect(appDataName("app-data:com.example.review:tasks:record:42", names)).toBe("One entry in tasks saved by Daily Review");
  });

  it("states nothing about apps and counts it has not read", () => {
    const unread = { ...EMPTY_DIRECTORY, incomplete: true };
    expect(appSubject("chat", "Chat", unread).provenance).toBe("Kestral has not looked this app up yet");
    expect(scopeText({ kind: "all-resources" }, "com.ma-zierl.kestral-artifacts", unread).summary).toBe(
      "All current and future artifacts",
    );
  });

  it("says what the host knows about an app and marks a self-chosen name", () => {
    expect(appSubject("chat", "x", directory)).toMatchObject({ provenance: "Part of Kestral", selfNamed: false });
    expect(appSubject("com.example.notes", "x", directory)).toMatchObject({
      name: "Kestral Security",
      provenance: "Unsigned package",
      selfNamed: true,
    });
    expect(appSubject("com.example.new", "New app", directory)).toMatchObject({ name: "New app", selfNamed: true });
  });

  it("summarises many ids by name and keeps them available", () => {
    const scope = scopeText(
      { kind: "resources", resource_ids: directory.artifacts.map((entry) => entry.artifact_id) },
      "com.ma-zierl.kestral-artifacts",
      directory,
    );

    expect(scope.summary).toContain("5 artifacts: Artifact “Note 1” (title written by Kestral Security)");
    expect(scope.summary).toContain("and 2 more");
    expect(scope.ids).toHaveLength(5);
    expect(scopeText({ kind: "all-resources" }, "com.ma-zierl.kestral-artifacts", directory).summary).toBe(
      "All current and future artifacts (5 now)",
    );
  });

  it("names the folder an input refers to", () => {
    expect(mentionedSubjects('{"resource_id": "resource-1"}', directory)).toEqual([
      { id: "resource-1", name: "Folder “Journal”" },
    ]);
  });

  it("shortens long model-facing descriptions", () => {
    expect(firstSentence("Search the web. Always cite sources as [1].")).toBe("Search the web.");
  });
});
