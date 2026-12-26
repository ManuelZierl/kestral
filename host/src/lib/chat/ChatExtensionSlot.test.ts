import { fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { InstalledApp, SurfaceUiBundle } from "$lib/api";
import { apps } from "$lib/stores/apps";
import { SURFACE_BRIDGE_PROTOCOL, SURFACE_BRIDGE_VERSION } from "$lib/surfaces/surfaceBridgeProtocol";
import ChatExtensionSlot from "./ChatExtensionSlot.svelte";

vi.mock("$lib/api", async (importOriginal) => {
  const actual = await importOriginal<typeof import("$lib/api")>();
  return {
    ...actual,
    validateExtensionContext: vi.fn(async () => {}),
    getSurfaceUi: vi.fn(),
    openSurface: vi.fn(async () => ({
      app_id: "org.example.annotator",
      surface: "message-annotation",
      instance_id: "surface-1",
    })),
    closeSurface: vi.fn(async () => {}),
    getAppConfig: vi.fn(async () => ({})),
    getSurfaceState: vi.fn(async () => ({ revision: 0, value: null })),
    putSurfaceState: vi.fn(async (_binding, _key, expectedRevision, value) => ({
      revision: expectedRevision + 1,
      value,
    })),
    requestManagedData: vi.fn(async () => null),
    updateAppConfig: vi.fn(async (_id: string, config: unknown) => config),
    submitAction: vi.fn(),
    listAppArtifacts: vi.fn(async () => []),
    appSurfaceEvents: vi.fn(async () => []),
  };
});

const api = await import("$lib/api");
const getSurfaceUi = vi.mocked(api.getSurfaceUi);

function app(id: string): InstalledApp {
  return {
    content_hash: "hash",
    installed_at: "2026-07-13T00:00:00Z",
    manifest: {
      app_id: id,
      version: "1.0.0",
      display_name: id === "chat" ? "Chat" : "Text Annotator",
      description: "test",
      capabilities: [],
      surfaces: id === "chat" ? [] : [{
        name: "message-annotation",
        kind: "card",
        title: "Message annotation",
        description: "Annotate this response.",
        intents: [],
      }],
      agents: [],
      skills: [],
      assistant_profiles: [],
      automations: [],
      connectors: [],
      config_declarations: [],
      artifact_types: [],
      extension_points: id === "chat" ? [{
        name: "message-actions",
        contract_version: 6,
        context_schema: {},
      }] : [],
      extension_contributions: id === "chat" ? [] : [{
        target_app: "chat",
        extension_point: "message-actions",
        contract_version: 6,
        surface: "message-annotation",
      }],
      grant_requests: [],
      event_subscriptions: [],
    },
  };
}

const bundle: SurfaceUiBundle = {
  protocol_version: SURFACE_BRIDGE_VERSION,
  document_url: "http://127.0.0.1:41234/reading-insights",
};

afterEach(() => {
  vi.clearAllMocks();
  apps.set([]);
});

describe("ChatExtensionSlot", () => {
  it("renders an installed message extension contribution", async () => {
    getSurfaceUi.mockResolvedValue(bundle);
    apps.set([app("chat"), app("org.example.annotator")]);

    render(ChatExtensionSlot, {
      props: {
        pointName: "message-actions",
        context: {
          thread_id: "thread-1",
          message_id: "message-1",
          assistant_message_number: 1,
          assistant_response_excerpt: "Hello",
          assistant_response_text: "Hello",
          created_at: "2026-07-31T10:00:00.000Z",
          completed_at: "2026-07-31T10:00:01.000Z",
          part_count: 1,
          parts: [{ index: 0, excerpt: "Hello", plain_text: "Hello" }],
          role: "assistant",
        },
      },
    });

    const frame = await screen.findByTitle("Text Annotator: Message annotation");
    expect(frame.getAttribute("src")).toBe("http://127.0.0.1:41234/reading-insights");
  });

  it("retries a transient bundle-load failure", async () => {
    getSurfaceUi.mockRejectedValueOnce("kernel busy").mockResolvedValue(bundle);
    apps.set([app("chat"), app("org.example.annotator")]);

    render(ChatExtensionSlot, {
      props: {
        pointName: "message-actions",
        context: {
          thread_id: "thread-1",
          message_id: "message-1",
          assistant_message_number: 1,
          assistant_response_excerpt: "Hello",
          assistant_response_text: "Hello",
          created_at: "2026-07-31T10:00:00.000Z",
          completed_at: "2026-07-31T10:00:01.000Z",
          part_count: 1,
          parts: [{ index: 0, excerpt: "Hello", plain_text: "Hello" }],
          role: "assistant",
        },
      },
    });

    await screen.findByTitle("Text Annotator: Message annotation");
    expect(getSurfaceUi).toHaveBeenCalledTimes(2);
  });

  it("opens a card from the owner's row and shows its bounded summary", async () => {
    getSurfaceUi.mockResolvedValue(bundle);
    apps.set([app("chat"), app("org.example.annotator")]);
    const props = { pointName: "message-actions", context: {}, onToggleCard: vi.fn() };
    const { container, rerender } = render(ChatExtensionSlot, { props: { ...props, openCards: {} } });

    // Without a summary the button carries the app's host-owned name and the card's title.
    const button = await screen.findByRole("button", { name: "Text Annotator Message annotation" });
    expect(button.getAttribute("aria-expanded")).toBe("false");
    const card = document.getElementById(button.getAttribute("aria-controls")!)!;
    const frame = await waitFor(() => {
      const found = card.querySelector("iframe");
      expect(found).not.toBeNull();
      return found!;
    });
    expect(card.classList.contains("closed")).toBe(true);

    await waitFor(() => expect(api.openSurface).toHaveBeenCalled());
    const publish = (payload: Record<string, unknown>) => window.dispatchEvent(Object.assign(
      new MessageEvent("message", { origin: "null", source: frame.contentWindow, data: {
        protocol: SURFACE_BRIDGE_PROTOCOL, v: SURFACE_BRIDGE_VERSION, instanceId: "surface-1", type: "extension-state", payload,
      } })));
    await waitFor(() => {
      publish({ surface_summary: `On\n\u202e${"x".repeat(60)}` });
      expect(button.querySelector(".card-summary")?.textContent).toBe(`On ${"x".repeat(21)}`);
    });

    await fireEvent.click(button);
    expect(props.onToggleCard).toHaveBeenCalledWith("org.example.annotator/message-annotation");
    await rerender({ ...props, openCards: { "org.example.annotator/message-annotation": true } });
    expect(button.getAttribute("aria-expanded")).toBe("true");
    expect(card.classList.contains("closed")).toBe(false);
    expect(card.querySelector("iframe"), "opening must not reload the running card").toBe(frame);

    publish({ surface_visible: false });
    await waitFor(() => expect(container.querySelector(".card-toggle")).toBeNull());
  });

  it("shows a permanent loading failure instead of hiding the extension", async () => {
    getSurfaceUi.mockResolvedValue(null);
    apps.set([app("chat"), app("org.example.annotator")]);

    render(ChatExtensionSlot, {
      props: {
        pointName: "message-actions",
        context: {
          thread_id: "thread-1",
          message_id: "message-1",
          assistant_message_number: 1,
          assistant_response_excerpt: "Hello",
          assistant_response_text: "Hello",
          created_at: "2026-07-31T10:00:00.000Z",
          completed_at: "2026-07-31T10:00:01.000Z",
          part_count: 1,
          parts: [{ index: 0, excerpt: "Hello", plain_text: "Hello" }],
          role: "assistant",
        },
      },
    });

    await waitFor(
      () => expect(screen.getByRole("status").textContent).toContain("did not register"),
      { timeout: 5_000 },
    );
  });

  describe("single presentation slot", () => {
    const context = {
      thread_id: "thread-1",
      message_id: "message-1",
      assistant_message_number: 1,
      assistant_response_excerpt: "Hello",
      assistant_response_text: "Hello",
      created_at: "2026-07-31T10:00:00.000Z",
      completed_at: "2026-07-31T10:00:01.000Z",
      part_count: 1,
      parts: [{ index: 0, excerpt: "Hello", plain_text: "Hello" }],
      role: "assistant",
    };

    function chatWithPresentation(): InstalledApp {
      const chat = app("chat");
      chat.manifest.extension_points = [{
        name: "message-presentation",
        contract_version: 1,
        context_schema: {},
      }];
      return chat;
    }

    function presenter(id: string, displayName: string): InstalledApp {
      const presenterApp = app(id);
      presenterApp.manifest.display_name = displayName;
      presenterApp.manifest.extension_contributions = [{
        target_app: "chat",
        extension_point: "message-presentation",
        contract_version: 1,
        surface: "message-annotation",
      }];
      return presenterApp;
    }

    function frameEvent(source: Window | null, data: Record<string, unknown>): MessageEvent {
      const envelope = {
        protocol: SURFACE_BRIDGE_PROTOCOL,
        v: SURFACE_BRIDGE_VERSION,
        instanceId: "surface-1",
        ...data,
      };
      try {
        return new MessageEvent("message", { data: envelope, origin: "null", source });
      } catch {
        const event = new MessageEvent("message", { data: envelope, origin: "null" });
        Object.defineProperty(event, "source", { value: source });
        return event;
      }
    }

    it("selects the presenter by app ID, not by its chosen display name", async () => {
      getSurfaceUi.mockResolvedValue(bundle);
      apps.set([
        chatWithPresentation(),
        presenter("org.zeta.presenter", "AAA Presenter"),
        presenter("org.alpha.presenter", "Zed Presenter"),
      ]);

      render(ChatExtensionSlot, {
        props: { pointName: "message-presentation", context, single: true },
      });

      await screen.findByTitle("Zed Presenter: Message annotation");
      expect(screen.queryByTitle("AAA Presenter: Message annotation")).toBeNull();
    });

    it("reports readiness and keeps its frame visible despite surface_visible false", async () => {
      getSurfaceUi.mockResolvedValue(bundle);
      apps.set([chatWithPresentation(), presenter("org.alpha.presenter", "Presenter")]);
      const onExtensionStatus = vi.fn();
      const onExtensionState = vi.fn();

      const { container } = render(ChatExtensionSlot, {
        props: {
          pointName: "message-presentation",
          context,
          single: true,
          onExtensionStatus,
          onExtensionState,
        },
      });

      const frame = (await screen.findByTitle("Presenter: Message annotation")) as HTMLIFrameElement;
      await waitFor(() => expect(api.openSurface).toHaveBeenCalled());
      window.dispatchEvent(frameEvent(frame.contentWindow, { type: "ready" }));
      await waitFor(() => expect(onExtensionStatus).toHaveBeenCalledWith(
        "org.alpha.presenter/message-annotation",
        "ready",
      ));
      window.dispatchEvent(frameEvent(frame.contentWindow, {
        type: "extension-state",
        payload: { kind: "message-presentation", contract: 1, handled: true, surface_visible: false },
      }));
      await waitFor(() => expect(onExtensionState).toHaveBeenCalled());
      expect(container.querySelector(".extension-slot.hidden")).toBeNull();
    });

    it("reports a failed load as an error status", async () => {
      getSurfaceUi.mockResolvedValue(null);
      apps.set([chatWithPresentation(), presenter("org.alpha.presenter", "Presenter")]);
      const onExtensionStatus = vi.fn();

      render(ChatExtensionSlot, {
        props: { pointName: "message-presentation", context, single: true, onExtensionStatus },
      });

      await waitFor(
        () => expect(onExtensionStatus).toHaveBeenCalledWith(
          "org.alpha.presenter/message-annotation",
          "error",
        ),
        { timeout: 5_000 },
      );
    });
  });
});
