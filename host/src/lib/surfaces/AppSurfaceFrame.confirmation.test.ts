import { cleanup, fireEvent, render } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { tick } from "svelte";

import type {
  ActionIntent,
  CapabilityDeclaration,
  InstalledApp,
  SurfaceActionOutcome,
  SurfaceDeclaration,
  SurfaceUiBundle,
} from "$lib/api";
import * as api from "$lib/api";
import { loadSurfaceHostContext } from "$lib/surfaces/modelProfileEditorContext";
import { errorResponse, SURFACE_BRIDGE_PROTOCOL, SURFACE_BRIDGE_VERSION } from "./surfaceBridgeProtocol";
import AppSurfaceFrame from "./AppSurfaceFrame.svelte";

// Confirmation uses its own module/DOM fixtures, separate from the startup
// suite's fake clocks and injected API failures. The real bridge is exercised.
vi.mock("$lib/stores/theme", async () => {
  const { writable } = await import("svelte/store");
  const { themes } = await import("$lib/design/colors");
  return {
    resolvedAppearance: writable({ theme: "light", colors: themes.light, appColors: {} }),
    surfaceThemeVariables: () => ({ "--color-text": themes.light.text }),
  };
});

vi.mock("$lib/api", async (importOriginal) => ({
  ...await importOriginal<typeof import("$lib/api")>(),
  openSurface: vi.fn(),
  closeSurface: vi.fn(),
  submitAction: vi.fn(),
  listGrants: vi.fn(),
  getAppConfig: vi.fn(),
  listSurfaceFileResources: vi.fn(),
  putSurfaceFilePart: vi.fn(),
  readSurfaceFile: vi.fn(),
}));

vi.mock("$lib/surfaces/modelProfileEditorContext", () => ({
  loadSurfaceHostContext: vi.fn(),
}));

const binding = { app_id: "weather", surface: "panel", instance_id: "confirmation-1" };
const intent: ActionIntent = {
  capability: { provider: "weather", capability: "get_forecast" },
  input: { city: "Berlin" },
  data_scope: { kind: "none" },
  goal: "Get the forecast",
};
const outcome: SurfaceActionOutcome = {
  run_id: "run-1",
  result: { kind: "completed", result: {}, artifacts: [] },
};
const surface: SurfaceDeclaration = {
  name: "panel",
  kind: "panel",
  title: "Weather panel",
  description: "Shows forecasts.",
  intents: [intent.capability],
};
const bundle: SurfaceUiBundle = {
  protocol_version: SURFACE_BRIDGE_VERSION,
  document_url: "http://127.0.0.1:41234/weather-panel",
};

beforeEach(() => {
  vi.mocked(api.openSurface).mockReset().mockResolvedValue({ ...binding });
  vi.mocked(api.closeSurface).mockReset().mockResolvedValue(undefined);
  vi.mocked(api.submitAction).mockReset().mockImplementation(async () => ({
    run_id: "run-1",
    result: { kind: "completed", result: {}, artifacts: [] },
  }));
  vi.mocked(api.listGrants).mockReset().mockResolvedValue([]);
  vi.mocked(api.getAppConfig).mockReset().mockResolvedValue({});
  vi.mocked(loadSurfaceHostContext).mockReset().mockResolvedValue({});
});

afterEach(async () => {
  await cleanup();
  await tick();
  vi.restoreAllMocks();
});

function app(effect: CapabilityDeclaration["effect"]): InstalledApp {
  return {
    manifest: {
      app_id: "weather",
      version: "0.1.0",
      display_name: "Weather",
      description: "Forecasts.",
      capabilities: [{
        name: "get_forecast",
        description: "Get the forecast for a city",
        input_schema: { type: "object" },
        effect,
      }],
      surfaces: [surface],
      agents: [],
      skills: [],
      assistant_profiles: [],
      automations: [],
      connectors: [],
      config_declarations: [],
      artifact_types: [],
      extension_points: [],
      extension_contributions: [],
      grant_requests: [],
      event_subscriptions: [],
    },
    content_hash: "hash",
    installed_at: "2026-07-10T00:00:00Z",
  };
}

function frameMessage(source: Window, payload: Record<string, unknown>): MessageEvent {
  const data = {
    protocol: SURFACE_BRIDGE_PROTOCOL,
    v: SURFACE_BRIDGE_VERSION,
    instanceId: binding.instance_id,
    ...payload,
  };
  try {
    return new MessageEvent("message", { origin: "null", data, source });
  } catch {
    const event = new MessageEvent("message", { origin: "null", data });
    Object.defineProperty(event, "source", { value: source });
    return event;
  }
}

async function requestOwnAction(
  effect: CapabilityDeclaration["effect"] = "read-only",
  requested: ActionIntent = intent,
  before: Record<string, unknown>[] = [],
  schema: CapabilityDeclaration["input_schema"] = { type: "object" },
) {
  const onOutcome = vi.fn();
  const installed = app(effect);
  installed.manifest.capabilities[0].input_schema = schema;
  const view = render(AppSurfaceFrame, { props: { app: installed, surface, bundle, onOutcome } });
  const fixture = view;
  await tick();
  const iframe = await fixture.findByTitle("Weather: Weather panel") as HTMLIFrameElement;
  await tick();
  const source = iframe.contentWindow!;
  const postMessage = vi.spyOn(source, "postMessage");
  // Complete the same init/ready sequence as the real iframe before invoking.
  await fireEvent.load(iframe);
  await vi.waitFor(() => expect(postMessage.mock.calls).toContainEqual([
    expect.objectContaining({ type: "init", instanceId: binding.instance_id }), "*",
  ]));
  window.dispatchEvent(frameMessage(source, { type: "ready" }));
  await tick();
  await vi.waitFor(() => {
    expect(iframe.isConnected).toBe(true);
    expect(iframe.classList.contains("loading")).toBe(false);
  });
  for (const [requestId, op] of before.entries()) {
    window.dispatchEvent(frameMessage(source, { type: "request", requestId, op }));
    await vi.waitFor(() => expect(postMessage.mock.calls).toContainEqual([
      expect.objectContaining({ type: "response", requestId, ok: true }), "*",
    ]));
    expect(fixture.queryByRole("alertdialog")).toBeNull();
  }
  window.dispatchEvent(frameMessage(source, {
    type: "request", requestId: 11, op: { kind: "invoke", ...requested },
  }));
  await tick();
  const dialog = await fixture.findByRole("alertdialog");
  return { ...view, iframe, dialog, fixture, postMessage, onOutcome };
}

describe("AppSurfaceFrame action confirmation", () => {
  const sha256 = "a".repeat(64);
  const takesFile = { type: "object", "x-kestral-file-input-v1": true };
  const withFile = { ...intent, input: { file: sha256 } };
  const read = { resourceId: "file-1", relativePath: null, maxBytes: 8 << 20, goal: "Preview" };

  it("names the whole file and its size, once, for a file read from a registered resource", async () => {
    vi.mocked(api.listSurfaceFileResources).mockResolvedValue([
      { resource_id: "file-1", display_name: "report.pdf", kind: "file", status: "active", operations: ["read"] },
    ]);
    vi.mocked(api.readSurfaceFile).mockResolvedValue({
      run_id: "run-0",
      result: { kind: "completed", artifacts: [], result: { sha256, total_bytes: 3 << 20, truncated: false } },
    });
    // The read itself is asked about in trusted chrome, never here.
    const { dialog } = await requestOwnAction("local-write", withFile, [
      { kind: "list-file-resources" },
      { kind: "read-file", request: read },
    ], takesFile);
    expect(api.readSurfaceFile).toHaveBeenCalledWith(binding, read);
    expect(dialog.textContent).toContain("The whole file report.pdf (3.0 MB)");
  });

  it("names a registered file the page read without listing it", async () => {
    vi.mocked(api.listSurfaceFileResources).mockResolvedValue([
      { resource_id: "file-1", display_name: "taxes.pdf", kind: "file", status: "active", operations: ["read"] },
    ]);
    vi.mocked(api.readSurfaceFile).mockResolvedValue({
      run_id: "run-0",
      result: { kind: "completed", artifacts: [], result: { sha256, total_bytes: 3 << 20, truncated: false } },
    });
    const { dialog } = await requestOwnAction("local-write", withFile, [{ kind: "read-file", request: read }], takesFile);
    expect(dialog.textContent).toContain("The whole file taxes.pdf (3.0 MB)");
  });

  it("does not vouch for the name of content the page sent", async () => {
    vi.mocked(api.putSurfaceFilePart).mockResolvedValue({ received_bytes: 5, total_bytes: 5, sha256 });
    const part = { offsetBytes: 0, totalBytes: 5, contentBase64: "aGVsbG8=" };
    const { dialog } = await requestOwnAction("local-write", withFile, [{ kind: "put-file-part", part }], takesFile);
    expect(dialog.textContent).toContain("One whole file from the app's page (5 bytes)");
    await fireEvent.click(dialog.querySelector(".attestation-approve")!);
    expect(api.submitAction).toHaveBeenCalledOnce();
  });

  it("says that a file is sent even if this page did not hand it over", async () => {
    const { dialog } = await requestOwnAction("local-write", withFile, [], takesFile);
    expect(dialog.textContent).toContain("A file this page did not just hand over");
  });

  it("mentions no file for an action that takes none", async () => {
    const { dialog } = await requestOwnAction("read-only", withFile);
    expect(dialog.textContent).not.toContain("backend");
  });

  it.each(["read-only", "local-write"] as const)(
    "forwards an approved %s outcome once, without a self-echo event",
    async (effect) => {
      const { iframe, dialog, fixture, postMessage, onOutcome } = await requestOwnAction(effect);
      expect(iframe.contains(dialog)).toBe(false);
      expect(api.submitAction).not.toHaveBeenCalled();
      expect(onOutcome).not.toHaveBeenCalled();
      expect(postMessage.mock.calls.some(([message]) =>
        message.type === "response" && message.requestId === 11,
      )).toBe(false);

      await fireEvent.click(fixture.getByRole("button", { name: "Continue" }));
      await vi.waitFor(() => expect(postMessage.mock.calls).toContainEqual([
        expect.objectContaining({
          protocol: SURFACE_BRIDGE_PROTOCOL,
          v: SURFACE_BRIDGE_VERSION,
          type: "response",
          instanceId: binding.instance_id,
          requestId: 11,
          ok: true,
          result: outcome,
        }),
        "*",
      ]));
      expect(api.submitAction).toHaveBeenCalledOnce();
      expect(api.submitAction).toHaveBeenCalledWith(binding, intent, expect.any(Function));
      expect(onOutcome).toHaveBeenCalledOnce();
      expect(onOutcome).toHaveBeenCalledWith(outcome);
      expect(postMessage.mock.calls.filter(([message]) =>
        message.type === "response" && message.requestId === 11,
      )).toHaveLength(1);
      expect(postMessage.mock.calls.some(([message]) => message.type === "event")).toBe(false);
      expect(fixture.queryByRole("alertdialog")).toBeNull();
    },
  );

  it.each(["Cancel", "Escape"])("does not execute after %s", async (decision) => {
    const { dialog, fixture, postMessage, onOutcome } = await requestOwnAction();
    if (decision === "Cancel") {
      await fireEvent.click(fixture.getByRole("button", { name: "Cancel" }));
    } else {
      await fireEvent.keyDown(dialog, { key: "Escape" });
    }
    await vi.waitFor(() => expect(postMessage.mock.calls).toContainEqual([
      { ...errorResponse(11, "Action cancelled before execution."), instanceId: binding.instance_id }, "*",
    ]));
    expect(api.submitAction).not.toHaveBeenCalled();
    expect(onOutcome).not.toHaveBeenCalled();
    expect(fixture.queryByRole("alertdialog")).toBeNull();
  });

  it("cancels a pending confirmation when the surface unmounts", async () => {
    const { unmount, fixture, onOutcome } = await requestOwnAction();
    await unmount();
    await tick();
    await vi.waitFor(() => expect(api.closeSurface).toHaveBeenCalledWith(binding));
    expect(api.submitAction).not.toHaveBeenCalled();
    expect(onOutcome).not.toHaveBeenCalled();
    expect(fixture.queryByRole("alertdialog")).toBeNull();
  });
});
