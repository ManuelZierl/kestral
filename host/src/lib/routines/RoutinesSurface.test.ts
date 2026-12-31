import { fireEvent, render, screen, waitFor, within } from "@testing-library/svelte";
import { beforeEach, describe, expect, it, vi } from "vitest";
import RoutinesSurface from "./RoutinesSurface.svelte";
import type { Routine } from "$lib/routinesApi";
import { get } from "svelte/store";
import { listApps, type InstalledApp } from "$lib/api";
import { apps } from "$lib/stores/apps";
import { grants } from "$lib/stores/grants";
import { approvalsAnswered } from "$lib/stores/routineReview";

const { listRoutines, listIdentities, createRoutine, setRoutinePaused, testRoutine, updateRoutine, deleteRoutine, listenHostStateScope } = vi.hoisted(() => ({
  listenHostStateScope: vi.fn(),
  updateRoutine: vi.fn(),
  deleteRoutine: vi.fn(),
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
  updateRoutine,
  deleteRoutine,
  listRoutineApprovals: vi.fn(async () => []),
  previewRoutine: vi.fn(async () => ({ data_scope: null, next_at: null })),
}));
vi.mock("$lib/hostTransport", async (importOriginal) => ({
  ...(await importOriginal<typeof import("$lib/hostTransport")>()),
  listenHostStateScope,
}));
vi.mock("$lib/api", async (importOriginal) => ({
  ...(await importOriginal<typeof import("$lib/api")>()),
  listApps: vi.fn(async () => [workspace()]),
  listFileResources: vi.fn(async () => [
    { resource_id: "resource-1", display_name: "Journal", kind: "directory", status: "active" },
  ]),
  listConnectorConfigs: vi.fn(async () => []),
}));

function workspace(): InstalledApp {
  const capability = (name: string) => ({ name, description: `Does ${name}`, effect: "read-only", input_schema: { type: "object", properties: {} } });
  return {
    manifest: { app_id: "com.example.workspace", display_name: "Workspace", capabilities: [capability("list"), capability("tidy_up")] },
  } as unknown as InstalledApp;
}

async function chooseAction(name: string): Promise<void> {
  await fireEvent.input(screen.getByLabelText("Name"), { target: { value: name } });
  await fireEvent.change(screen.getByLabelText("App"), { target: { value: "com.example.workspace" } });
  await fireEvent.change(screen.getByLabelText("Action"), { target: { value: "list" } });
}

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
  listenHostStateScope.mockResolvedValue(() => {});
  listRoutines.mockResolvedValue([routine()]);
  listIdentities.mockResolvedValue([]);
  createRoutine.mockResolvedValue(undefined);
  setRoutinePaused.mockResolvedValue(undefined);
  testRoutine.mockResolvedValue(undefined);
  updateRoutine.mockResolvedValue(undefined);
  deleteRoutine.mockResolvedValue(undefined);
  apps.set([workspace()]);
  grants.set([]);
});

describe("RoutinesSurface", () => {
  it("creates an event routine from the kernel topic list", async () => {
    listRoutines.mockResolvedValue([]);
    render(RoutinesSurface);
    await screen.findByText("No routines yet");
    await fireEvent.click(screen.getByRole("button", { name: "Create routine" }));
    await chooseAction("New export");
    await fireEvent.change(screen.getByLabelText("Repeat"), { target: { value: "event" } });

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
    await chooseAction("After runs");
    await fireEvent.change(screen.getByLabelText("Repeat"), { target: { value: "event" } });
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

    // Local times, not the stored UTC text.
    expect(entries).toEqual([
      expect.stringMatching(/ — Completed · 1 artifacts$/),
      expect.stringMatching(/ — Triggered$/),
    ]);
    expect(entries.join()).not.toContain("2026-01-01T");
  });

  it("leads with the schedule and offers what a new routine needs", async () => {
    render(RoutinesSurface);
    const card = (await screen.findByText("Inbox sweep")).closest("article")!;
    expect(within(card).getByText("Every minute")).toBeTruthy();
    expect(within(card).getByText(/may not use this yet/)).toBeTruthy();

    await fireEvent.click(screen.getByRole("button", { name: "Create routine" }));
    await chooseAction("Nightly");
    expect(screen.getByText(/Without permission every run is refused/)).toBeTruthy();
    await fireEvent.change(screen.getByLabelText("Repeat"), { target: { value: "daily" } });
    await fireEvent.submit(screen.getByRole("button", { name: "Create routine" }).closest("form")!);
    await waitFor(() => expect(createRoutine).toHaveBeenCalledTimes(1));
    const created = createRoutine.mock.calls[0][0];
    expect(created.trigger.kind).toBe("cron");
    expect(created.budget.max_children).toBeGreaterThan(0);

    // The next form starts clean.
    await fireEvent.click(screen.getByRole("button", { name: "Create routine" }));
    expect((screen.getByLabelText("Name") as HTMLInputElement).value).toBe("");
  });

  it("fills in a file action without ids, JSON or base64", async () => {
    const optional = { type: ["string", "null"] };
    apps.set([{
      manifest: {
        app_id: "com.ma-zierl.host.file-broker",
        display_name: "File Broker",
        capabilities: [{
          name: "file.create-or-replace",
          description: "Create or replace a file",
          effect: "local-write",
          input_schema: {
            type: "object",
            properties: { resource_id: { type: "string" }, relative_path: optional, content_base64: { type: "string" }, expected_sha256: optional },
            required: ["resource_id", "content_base64"],
            additionalProperties: false,
          },
        }],
      },
    } as unknown as InstalledApp]);
    vi.mocked(listApps).mockResolvedValue(get(apps));
    listRoutines.mockResolvedValue([]);
    render(RoutinesSurface);
    await screen.findByText("No routines yet");
    await fireEvent.click(screen.getByRole("button", { name: "Create routine" }));
    await fireEvent.input(screen.getByLabelText("Name"), { target: { value: "Daily note" } });
    await fireEvent.change(screen.getByLabelText("App"), { target: { value: "com.ma-zierl.host.file-broker" } });
    await fireEvent.change(screen.getByLabelText("Action"), { target: { value: "file.create-or-replace" } });

    expect(screen.queryByLabelText("Inputs (JSON)")).toBeNull();
    await screen.findByRole("option", { name: "Journal (directory)" });
    await fireEvent.change(screen.getByLabelText("File or folder *"), { target: { value: "resource-1" } });
    await fireEvent.input(screen.getByLabelText("Relative path"), { target: { value: "today.md" } });
    await fireEvent.input(screen.getByLabelText("Text to write *"), { target: { value: "Grüße" } });
    await fireEvent.submit(screen.getByRole("button", { name: "Create routine" }).closest("form")!);

    await waitFor(() => expect(createRoutine).toHaveBeenCalledTimes(1));
    expect(createRoutine.mock.calls[0][0].input).toEqual({
      resource_id: "resource-1",
      relative_path: "today.md",
      content_base64: "R3LDvMOfZQ==",
    });
  });

  it("asks for notifications and shows what became of them", async () => {
    const run = { id: "failed:run-1", event: "failed" as const, run_id: "run-1", app: "com.example.workspace", at: "2026-01-01T10:00:00Z", expires_at: "2026-01-02T10:00:00Z" };
    const spec = { ...routine().spec, notify: { events: ["failed" as const], show_name: false } };
    listRoutines.mockResolvedValue([routine({ spec, notices: [{ ...run, state: { kind: "not-sent", reason: "No browser is registered." } }] })]);
    render(RoutinesSurface);
    expect(await screen.findByText("Notifies you when it fails or pauses.")).toBeTruthy();
    expect(screen.getByText("The last notification was not sent. No browser is registered.")).toBeTruthy();

    await fireEvent.click(screen.getByRole("button", { name: "Edit" }));
    const form = screen.getByRole("button", { name: "Save changes" }).closest("form")!;
    await fireEvent.click(within(form).getByLabelText("needs approval"));
    await fireEvent.click(within(form).getByLabelText("Show the routine's name"));
    await fireEvent.submit(form);
    await waitFor(() => expect(updateRoutine.mock.calls[0]?.[1].notify).toEqual({ events: ["failed", "approval-needed"], show_name: true }));

    // Without any event the request names no notifications at all.
    await fireEvent.click(await screen.findByRole("button", { name: "Edit" }));
    await fireEvent.click(screen.getByLabelText("fails or pauses"));
    await fireEvent.submit(screen.getByRole("button", { name: "Save changes" }).closest("form")!);
    await waitFor(() => expect(updateRoutine).toHaveBeenCalledTimes(2));
    expect(updateRoutine.mock.calls[1][1]).not.toHaveProperty("notify");
  });

  it("edits and deletes a routine", async () => {
    vi.stubGlobal("confirm", () => true);
    render(RoutinesSurface);
    const card = (await screen.findByText("Inbox sweep")).closest("article")!;
    await fireEvent.click(within(card).getByRole("button", { name: "Edit" }));
    await fireEvent.input(screen.getByLabelText("Name"), { target: { value: "Renamed" } });
    await fireEvent.submit(screen.getByRole("button", { name: "Save changes" }).closest("form")!);
    await waitFor(() => expect(updateRoutine).toHaveBeenCalledWith("routine-1", expect.objectContaining({
      name: "Renamed",
      trigger: { kind: "interval", seconds: 60 },
    })));
    await fireEvent.click(within(card).getByRole("button", { name: "Delete" }));
    await waitFor(() => expect(deleteRoutine).toHaveBeenCalledWith("routine-1"));
    vi.unstubAllGlobals();
  });

  it("reloads as soon as an approval is answered in trusted chrome", async () => {
    render(RoutinesSurface);
    await screen.findByText("Inbox sweep");
    const before = listRoutines.mock.calls.length;
    approvalsAnswered.update((count) => count + 1);
    await waitFor(() => expect(listRoutines.mock.calls.length).toBe(before + 1));
  });

  it("shows a pause made in another browser without waiting for the next poll", async () => {
    const stop = vi.fn();
    listenHostStateScope.mockResolvedValue(stop);
    const view = render(RoutinesSurface);
    await screen.findByRole("button", { name: /^Pause/ });

    listRoutines.mockResolvedValue([routine({ paused: true, pause_reason: "Paused by owner" })]);
    const [scope, changed] = listenHostStateScope.mock.calls[0];
    expect(scope).toBe("routines");
    changed();
    await screen.findByRole("button", { name: /^Resume/ }, { timeout: 1000 });

    view.unmount();
    await waitFor(() => expect(stop).toHaveBeenCalledOnce());
  });
});
