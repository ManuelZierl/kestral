import { fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("$lib/api", async (importOriginal) => {
  const actual = await importOriginal<typeof import("$lib/api")>();
  return {
    ...actual,
    grantArtifactAccess: vi.fn(async () => undefined),
    listArtifacts: vi.fn(async () => []),
    purgeArtifact: vi.fn(),
    artifactRetention: vi.fn(async () => ({ report: 30 })),
    setArtifactRetention: vi.fn(async () => undefined),
    listGrants: vi.fn(async () => []),
  };
});

const clipboardWriteText = vi.fn(async () => undefined);

import StuffPage from "$lib/stuff/StuffPage.svelte";
import * as api from "$lib/api";
import type { Artifact, GrantView } from "$lib/api";
import { artifacts, artifactsLoaded } from "$lib/stores/artifacts";
import { grants, grantsLoaded } from "$lib/stores/grants";
import { shellError } from "$lib/stores/hostState";
import { artifactTarget } from "$lib/stores/navigation";
import { ARTIFACTS_APP_ID, CHAT_APP_ID } from "$lib/stuff/artifactAccess";

const artifact: Artifact = {
  artifact_id: "artifact-1",
  artifact_type: "report",
  title: "Weekly report",
  content: { text: "Summary" },
  provenance: {
    run_id: "run-1",
    capability: { provider: "reports", capability: "create" },
    grant_id: "grant-producer",
    produced_by: "reports",
    recorded_at: "2026-08-02T00:00:00Z",
  },
};

function broadGrant(capability: string): GrantView {
  return {
    grant_id: `grant-${capability}`,
    holder: CHAT_APP_ID,
    holder_display_name: "Chat",
    scope: { kind: "exact-capability", provider: ARTIFACTS_APP_ID, capability },
    data_scope: { kind: "all-resources" },
    condition: "requires-approval",
    issued_at: "2026-08-02T00:00:00Z",
    expires_at: null,
    status: "active",
    origin: "user-added",
  };
}

describe("StuffPage artifact access", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    Object.defineProperty(navigator, "clipboard", {
      value: { writeText: clipboardWriteText },
      configurable: true,
      writable: true,
    });
    artifacts.set([artifact]);
    artifactsLoaded.set(true);
    grants.set([]);
    grantsLoaded.set(true);
    shellError.set("");
    artifactTarget.set(null);
  });

  it("requires confirmation and replaces raw content with a tombstone", async () => {
    vi.mocked(api.purgeArtifact).mockResolvedValueOnce({
      ...artifact, title: "Purged artifact", content: null,
      purge: { version: "1", at: "2026-01-01T00:00:00Z", content_sha256: "a".repeat(64) },
    });
    render(StuffPage);
    await fireEvent.click(screen.getByText("Purge content"));
    expect(api.purgeArtifact).not.toHaveBeenCalled();
    await fireEvent.click(screen.getByText("Purge permanently"));
    expect(api.purgeArtifact).toHaveBeenCalledWith(artifact.artifact_id);
    expect(await screen.findByText("Purged artifact")).toBeTruthy();
    expect(screen.queryByText("View raw data")).toBeNull();
    expect(screen.queryByText("Allow Chat")).toBeNull();
  });

  it("says how many artifacts retention purges before applying it to that type only", async () => {
    render(StuffPage);
    await waitFor(() => expect(api.artifactRetention).toHaveBeenCalled());
    await waitFor(() => expect(screen.getByText(/report after 30 days/)).toBeTruthy());
    await fireEvent.change(screen.getByLabelText("Keep artifacts of type"), { target: { value: "report" } });
    const input = screen.getByRole("spinbutton") as HTMLInputElement;
    expect(input.value).toBe("30");
    await fireEvent.input(input, { target: { value: "7" } });
    expect(screen.getByText("1 item will be purged now")).toBeTruthy();
    expect(api.setArtifactRetention).not.toHaveBeenCalled();
    await fireEvent.click(screen.getByText("Apply retention"));
    expect(api.setArtifactRetention).toHaveBeenCalledWith("report", 7);
  });

  it("lists newest first, keeps model replies out until asked and pages the rest", async () => {
    const at = (index: number, over: Partial<Artifact> = {}): Artifact => ({
      ...artifact,
      artifact_id: `artifact-${index}`,
      title: `Report ${index}`,
      provenance: { ...artifact.provenance, recorded_at: new Date(Date.UTC(2026, 0, 1, 0, index)).toISOString() },
      ...over,
    });
    const reply = at(99, {
      artifact_type: "llm-response",
      title: "LLM response (stop)",
      content: { message: { role: "assistant", content: "The answer" }, finish_reason: "stop" },
    });
    artifacts.set([...Array.from({ length: 25 }, (_, index) => at((index * 7) % 25)), reply]);
    render(StuffPage);
    const titles = () => screen.getAllByRole("article").map((card) => card.querySelector("h2")?.textContent);

    expect(titles()).toHaveLength(20);
    expect(titles().slice(0, 3)).toEqual(["Report 24", "Report 23", "Report 22"]);
    await fireEvent.click(screen.getByRole("button", { name: "Older" }));
    expect(titles()).toEqual(["Report 4", "Report 3", "Report 2", "Report 1", "Report 0"]);

    await fireEvent.click(screen.getByLabelText("Show model replies (1)"));
    expect(titles()[0]).toBe("Model reply");
    expect(screen.getByText("The answer", { selector: "p.preview" })).toBeTruthy();
  });

  it("says there are only model replies, and speaks of filters only when one is set", async () => {
    artifacts.set([{ ...artifact, artifact_type: "llm-response", content: { message: { content: "Hi" } } }]);
    render(StuffPage);
    expect(screen.getByText("Only model replies so far")).toBeTruthy();
    expect(screen.queryByText("No matching artifacts")).toBeNull();
    await fireEvent.input(screen.getByRole("searchbox"), { target: { value: "nothing" } });
    expect(screen.getByText("No matching artifacts")).toBeTruthy();
  });

  it("lets the user allow one artifact without entering a resource id", async () => {
    render(StuffPage);

    await fireEvent.click(screen.getByRole("button", { name: "Allow Chat" }));

    await waitFor(() => expect(api.grantArtifactAccess).toHaveBeenCalledWith(CHAT_APP_ID, {
      kind: "artifact",
      artifact_id: "artifact-1",
    }));
  });

  it("offers broad access explicitly and reports it once granted", async () => {
    const view = render(StuffPage);
    await fireEvent.click(screen.getByRole("button", { name: "Allow all artifacts" }));
    await waitFor(() => expect(api.grantArtifactAccess).toHaveBeenCalledWith(CHAT_APP_ID, {
      kind: "all-artifacts",
    }));

    grants.set([
      broadGrant("artifacts.query"),
      broadGrant("artifacts.read"),
    ]);
    await view.rerender({});
    expect(screen.getByText("Chat can use all current and future artifacts")).toBeTruthy();
    expect(screen.getByText("Available to Chat")).toBeTruthy();
  });

  it("focuses and briefly highlights an artifact opened from elsewhere", async () => {
    artifactTarget.set({ request: 1, artifactId: "artifact-1" });
    render(StuffPage);

    const card = document.getElementById("artifact-artifact-1");
    expect(card).toBeTruthy();
    await waitFor(() => {
      expect(card?.classList.contains("highlighted")).toBe(true);
      expect(document.activeElement).toBe(card);
    });
  });

  it("copies the artifact id to the clipboard from the card", async () => {
    render(StuffPage);

    await fireEvent.click(screen.getByRole("button", { name: "Copy artifact ID" }));

    await waitFor(() => expect(clipboardWriteText).toHaveBeenCalledWith("artifact-1"));
    expect(await screen.findByRole("button", { name: "Copied artifact ID" })).toBeTruthy();
  });
});
