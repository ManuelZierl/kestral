import { fireEvent, render, screen, waitFor, within } from "@testing-library/svelte";
import { beforeEach, describe, expect, it, vi } from "vitest";
import RoutinesSurface from "./RoutinesSurface.svelte";
import type { Routine } from "$lib/routinesApi";

const { listRoutines, listIdentities, createRoutine, setRoutinePaused, testRoutine } = vi.hoisted(() => ({
  listRoutines: vi.fn(),
  listIdentities: vi.fn(),
  createRoutine: vi.fn(),
  setRoutinePaused: vi.fn(),
  testRoutine: vi.fn(),
}));

vi.mock("$lib/routinesApi", async (importOriginal) => ({
  ...(await importOriginal<typeof import("$lib/routinesApi")>()),
  listRoutines,
  listIdentities,
  createRoutine,
  setRoutinePaused,
  testRoutine,
}));

function routine(overrides: Partial<Routine> = {}): Routine {
  return {
    id: "routine-1",
    spec: {
      name: "Inbox sweep",
      identity_id: null,
      capability: { provider: "com.example.workspace", capability: "list" },
      input: {},
      data_scope: { kind: "none" },
      trigger: { kind: "interval", seconds: 60 },
      budget: { max_runs: 10, window_seconds: 3600, max_concurrent: 1, max_children: 0, max_failures: 2 },
      approval_ttl_seconds: 300,
    },
    paused: false,
    pause_reason: null,
    history: [
      { at: "2026-01-01T10:01:00Z", run_id: "run-1", message: "Completed · 1 artifacts" },
      { at: "2026-01-01T10:00:00Z", run_id: "run-1", message: "Triggered" },
    ],
    ...overrides,
  };
}

beforeEach(() => {
  vi.clearAllMocks();
  listRoutines.mockResolvedValue([routine()]);
  listIdentities.mockResolvedValue([]);
  createRoutine.mockResolvedValue(undefined);
  setRoutinePaused.mockResolvedValue(undefined);
  testRoutine.mockResolvedValue(undefined);
});

describe("RoutinesSurface", () => {
  it("creates an event routine from the kernel topic list", async () => {
    listRoutines.mockResolvedValue([]);
    render(RoutinesSurface);
    await screen.findByText("No routines yet");
    await fireEvent.click(screen.getByRole("button", { name: "Create routine" }));
    await fireEvent.input(screen.getByLabelText("Name"), { target: { value: "New export" } });
    await fireEvent.input(screen.getByLabelText("Capability provider"), { target: { value: "com.example.workspace" } });
    await fireEvent.input(screen.getByLabelText("Capability name"), { target: { value: "list" } });
    await fireEvent.change(screen.getByLabelText("Trigger"), { target: { value: "event" } });

    const topic = screen.getByLabelText("Topic") as HTMLSelectElement;
    const topics = [...topic.options].map((option) => option.value);
    expect(topics).toContain("run-ended");
    expect(topics).not.toContain("artifact-created");
    expect(topic.value).toBe("app-data-changed");
    await fireEvent.input(screen.getByLabelText("Resource reference (optional)"), { target: { value: "folder-1" } });
    await fireEvent.click(screen.getByLabelText("created"));
    await fireEvent.submit(screen.getByRole("button", { name: "Create routine" }).closest("form")!);

    await waitFor(() => expect(createRoutine).toHaveBeenCalledTimes(1));
    expect(createRoutine.mock.calls[0][0]).toMatchObject({
      name: "New export",
      capability: { provider: "com.example.workspace", capability: "list" },
      trigger: { kind: "event", topic: "app-data-changed", resource_ref: "folder-1", change_kinds: ["created"] },
    });
    expect(await screen.findByText("Routine created.")).toBeTruthy();
  });

  it("drops the resource filter for run event topics", async () => {
    listRoutines.mockResolvedValue([]);
    render(RoutinesSurface);
    await screen.findByText("No routines yet");
    await fireEvent.click(screen.getByRole("button", { name: "Create routine" }));
    await fireEvent.input(screen.getByLabelText("Name"), { target: { value: "After runs" } });
    await fireEvent.input(screen.getByLabelText("Capability provider"), { target: { value: "p" } });
    await fireEvent.input(screen.getByLabelText("Capability name"), { target: { value: "c" } });
    await fireEvent.change(screen.getByLabelText("Trigger"), { target: { value: "event" } });
    await fireEvent.input(screen.getByLabelText("Resource reference (optional)"), { target: { value: "folder-1" } });
    await fireEvent.click(screen.getByLabelText("deleted"));
    await fireEvent.change(screen.getByLabelText("Topic"), { target: { value: "run-ended" } });

    expect(screen.queryByLabelText("Resource reference (optional)")).toBeNull();
    await fireEvent.submit(screen.getByRole("button", { name: "Create routine" }).closest("form")!);

    await waitFor(() => expect(createRoutine).toHaveBeenCalledTimes(1));
    expect(createRoutine.mock.calls[0][0].trigger).toEqual({
      kind: "event",
      topic: "run-ended",
      resource_ref: null,
      change_kinds: null,
    });
  });

  it("pauses, resumes and test-runs a routine", async () => {
    render(RoutinesSurface);
    const card = (await screen.findByText("Inbox sweep")).closest("article")!;
    await fireEvent.click(within(card).getByRole("button", { name: "Test now" }));
    await waitFor(() => expect(testRoutine).toHaveBeenCalledWith("routine-1"));
    expect(await screen.findByText("Test requested for Inbox sweep.")).toBeTruthy();

    listRoutines.mockResolvedValue([routine({ paused: true, pause_reason: "Paused by owner" })]);
    await fireEvent.click(within(card).getByRole("button", { name: "Pause" }));
    await waitFor(() => expect(setRoutinePaused).toHaveBeenCalledWith("routine-1", true));
    const paused = (await screen.findByText("Reason: Paused by owner")).closest("article")!;
    expect((within(paused).getByRole("button", { name: "Test now" }) as HTMLButtonElement).disabled).toBe(true);

    listRoutines.mockResolvedValue([routine()]);
    await fireEvent.click(await within(paused).findByRole("button", { name: "Resume" }));
    await waitFor(() => expect(setRoutinePaused).toHaveBeenCalledWith("routine-1", false));
    await waitFor(() => expect(screen.queryByText("Reason: Paused by owner")).toBeNull());
  });

  it("lists routine history newest first", async () => {
    render(RoutinesSurface);
    const card = (await screen.findByText("Inbox sweep")).closest("article")!;
    const history = within(card).getByText("History (2)").closest("details")!;
    const entries = within(history).getAllByRole("listitem").map((item) => item.textContent);

    expect(entries).toEqual([
      "2026-01-01T10:01:00Z — Completed · 1 artifacts",
      "2026-01-01T10:00:00Z — Triggered",
    ]);
  });
});
