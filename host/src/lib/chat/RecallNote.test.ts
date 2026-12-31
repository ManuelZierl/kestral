import { cleanup, render, screen } from "@testing-library/svelte";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ChatRecallReceipt } from "$lib/api";
import { openAppPermissions } from "$lib/stores/navigation";
import RecallNote from "./RecallNote.svelte";

vi.mock("$lib/stores/navigation", () => ({ openAppPermissions: vi.fn(), openActivity: vi.fn() }));

const receipt = (outcome: ChatRecallReceipt["outcome"]): ChatRecallReceipt =>
  ({ app_id: "memory", app_name: "Memory", namespace: "personal", run_id: "run", outcome });
const show = (outcome: ChatRecallReceipt["outcome"]) =>
  render(RecallNote, { recalls: [receipt(outcome)], permissionHolder: "identity.a" });

describe("RecallNote", () => {
  afterEach(cleanup);

  it("lists what the model received and where it came from", () => {
    show({ kind: "used", memories: [{ text: "Minka is a cat", source: "a note" }] });
    expect(screen.getByText("1 memory from Memory used")).toBeTruthy();
    expect(screen.getByText("Minka is a cat")).toBeTruthy();
    expect(screen.getByText("a note")).toBeTruthy();
  });

  it("says when a reply was given without memory", () => {
    show({ kind: "timed-out" });
    expect(screen.getByText(/Answered without Memory: it did not answer in time/)).toBeTruthy();
    cleanup();
    show({ kind: "used", memories: [] });
    expect(screen.getByText(/found no related memories/)).toBeTruthy();
  });

  it("tells documents apart from memories", () => {
    const documents = { ...receipt({ kind: "used", memories: [{ text: "Revenue 4.7", source: "report.pdf, page 2" }] }), documents: true };
    render(RecallNote, { recalls: [documents, receipt({ kind: "timed-out" })], permissionHolder: "chat" });
    expect(screen.getByText("1 passage from your documents used")).toBeTruthy();
    expect(screen.getByText("report.pdf, page 2")).toBeTruthy();
    expect(screen.getByText(/Answered without Memory/)).toBeTruthy();
  });

  it("offers the permission of the conversation's own identity", () => {
    show({ kind: "not-allowed" });
    screen.getByRole("button", { name: "Open Permissions" }).click();
    expect(openAppPermissions).toHaveBeenCalledWith("identity.a");
  });
});
