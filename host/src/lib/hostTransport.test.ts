import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("$lib/remotePasskeys", () => ({
  createPasskey: vi.fn().mockResolvedValue({ id: "registered" }),
  getPasskey: vi.fn().mockResolvedValue({ id: "authenticated" }),
}));

import { hasErrorCode } from "$lib/commandError";
import {
  armMicrophoneCapture,
  clearRemoteConnection,
  cancelRemoteConnection,
  hostUnreachable,
  remoteSessionEnded,
  invokeHost,
  invokeHostWithProgress,
  isRemoteConnectionReady,
  listenHostEvent,
  needsRemoteConnection,
  openExternalUrl,
  pairRemoteConnection,
  reconnectRemoteEvents,
  remoteConnectionAuthenticated,
  remoteUrlDefault,
  resolveHostResourceUrl,
  restoreRemoteConnection,
  signInRemoteConnection,
  signOutRemoteConnection,
} from "$lib/hostTransport";
import { HostUnreachableError, PairingCodeUsedError } from "$lib/commandError";
import { get } from "svelte/store";

class FakeEventSource {
  static instances: FakeEventSource[] = [];
  readyState = 1;
  readonly listeners = new Map<string, Array<(event: Event) => void>>();
  closed = false;

  constructor(
    readonly url: string,
    readonly options?: EventSourceInit,
  ) {
    FakeEventSource.instances.push(this);
    queueMicrotask(() => this.emit("open", new Event("open")));
  }

  addEventListener(type: string, listener: EventListenerOrEventListenerObject | null) {
    if (!listener) return;
    const callback = typeof listener === "function" ? listener : (event: Event) => listener.handleEvent(event);
    this.listeners.set(type, [...(this.listeners.get(type) ?? []), callback]);
  }

  emit(type: string, event: Event) {
    for (const listener of this.listeners.get(type) ?? []) listener(event);
  }

  emitBatch(batch: unknown) {
    this.emit("remote-events", new MessageEvent("remote-events", { data: JSON.stringify(batch) }));
  }

  close() {
    this.closed = true;
  }
}

describe("remote owner session", () => {
  beforeEach(() => {
    sessionStorage.clear();
    clearRemoteConnection();
    FakeEventSource.instances = [];
    vi.stubGlobal("EventSource", FakeEventSource);
  });
  afterEach(() => vi.unstubAllGlobals());

  it("repeats a command the busy host refused before running it", async () => {
    vi.useFakeTimers();
    try {
      sessionStorage.setItem("host.remote.url", "https://host.example");
      const busy = () => Response.json({ error: "too many host commands are already running" }, { status: 429 });
      const fetch = vi.fn()
        .mockResolvedValueOnce(busy())
        .mockResolvedValueOnce(busy())
        .mockResolvedValueOnce(Response.json(["done"]));
      vi.stubGlobal("fetch", fetch);

      const result = invokeHost("list_artifacts");
      await vi.runAllTimersAsync();

      await expect(result).resolves.toEqual(["done"]);
      expect(fetch).toHaveBeenCalledTimes(3);
      expect(fetch.mock.calls[2]).toEqual(fetch.mock.calls[0]);

      fetch.mockImplementation(async () => busy());
      const refused = expect(invokeHost("list_artifacts")).rejects.toThrow("too many host commands");
      await vi.runAllTimersAsync();
      await refused;
    } finally {
      vi.useRealTimers();
    }
  });

  it.each(["command", "pair", "logout", "restore"] as const)(
    "ignores a delayed %s from a previous connection",
    async (operation) => {
      sessionStorage.setItem("host.remote.url", "https://old.example");
      let finish!: (response: Response) => void;
      const delayed = new Promise<Response>((resolve) => { finish = resolve; });
      const fetch = vi.fn()
        .mockReturnValueOnce(delayed)
        .mockResolvedValueOnce(Response.json({ ceremony_id: "new", options: {} }))
        .mockResolvedValueOnce(Response.json({ authenticated: true }));
      vi.stubGlobal("fetch", fetch);
      const pending = {
        command: () => invokeHost("list_apps"),
        pair: () => pairRemoteConnection("https://old.example", "code"),
        logout: signOutRemoteConnection,
        restore: restoreRemoteConnection,
      }[operation]();
      await signInRemoteConnection("https://new.example");
      finish(operation === "command"
        ? Response.json({ error: "expired" }, { status: 401 })
        : Response.json({ authenticated: false, ceremony_id: "old", options: {} }));
      if (operation === "command" || operation === "pair") {
        await expect(pending).rejects.toThrow("superseded");
      } else {
        await pending;
      }
      expect(fetch).toHaveBeenCalledTimes(3);
      expect(isRemoteConnectionReady()).toBe(true);
      expect(remoteUrlDefault()).toBe("https://new.example");
    },
  );

  it.each(["desktop", "remote"] as const)("keeps the host's error code over %s transport", async (transport) => {
    const failure = { code: "mcp_sandbox_unavailable", message: "No sandbox here", retryable: false };
    if (transport === "desktop") {
      vi.stubGlobal("__TAURI_INTERNALS__", { invoke: vi.fn().mockRejectedValue(failure) });
    } else {
      sessionStorage.setItem("host.remote.url", "https://kestral.example");
      vi.stubGlobal("fetch", vi.fn().mockResolvedValue(
        Response.json({ ...failure, error: failure.message }, { status: 400 }),
      ));
    }

    const error = await invokeHost<void>("connect_mcp_server", { serverId: "x", allowUnsafeStdio: false })
      .catch((reason: unknown) => reason);

    expect(hasErrorCode(error, "mcp_sandbox_unavailable")).toBe(true);
    expect(error).toHaveProperty("message", "No sandbox here");
  });

  it("marks a backend that cannot be reached, whatever the browser calls it", async () => {
    vi.stubGlobal("fetch", vi.fn().mockRejectedValue(new TypeError("A server could not be found")));

    const error = await signInRemoteConnection("https://kestral.example").catch((reason: unknown) => reason);

    expect(hasErrorCode(error, "host_unreachable")).toBe(true);
    expect(error).toHaveProperty("message", "A server could not be found");
  });

  it("clears the host URL", () => {
    sessionStorage.setItem("host.remote.url", "https://kestral.example");

    clearRemoteConnection();

    expect(sessionStorage.getItem("host.remote.url")).toBeNull();
    expect(needsRemoteConnection()).toBe(true);
  });

  it("defaults browser host mode to the page origin", () => {
    expect(remoteUrlDefault()).toBe(window.location.origin);
  });

  it("uses a same-origin API proxy for an unconfigured browser client", async () => {
    const origin = window.location.origin;
    const fetch = vi.fn()
      .mockResolvedValueOnce(new Response(JSON.stringify({ ceremony_id: "login-1", options: {} }), { status: 200 }))
      .mockResolvedValueOnce(new Response(JSON.stringify({ authenticated: true }), { status: 200 }));
    vi.stubGlobal("fetch", fetch);

    await signInRemoteConnection(remoteUrlDefault());

    expect(fetch).toHaveBeenNthCalledWith(
      1,
      `${origin}/api/auth/login/start`,
      expect.objectContaining({ method: "POST", credentials: "include" }),
    );
    expect(isRemoteConnectionReady()).toBe(true);
  });

  it("diagnoses an HTML response from the static client rather than the API", async () => {
    const fetch = vi.fn().mockResolvedValue(
      new Response("<html>Static client, not the API</html>", {
        status: 501,
        headers: { "Content-Type": "text/html" },
      }),
    );
    vi.stubGlobal("fetch", fetch);

    await expect(signInRemoteConnection("http://localhost:1420")).rejects.toThrow(
      /Host URL did not return a Kestral API JSON response.*backend address.*\/api\//,
    );
    expect(fetch).toHaveBeenCalledWith(
      "http://localhost:1420/api/auth/login/start",
      expect.objectContaining({ method: "POST" }),
    );
    expect(isRemoteConnectionReady()).toBe(false);
  });

  it("resolves authenticated surface routes against the configured remote host", () => {
    sessionStorage.setItem("host.remote.url", "https://kestral.example/");

    expect(resolveHostResourceUrl("/api/surfaces/opaque-token")).toBe(
      "https://kestral.example/api/surfaces/opaque-token",
    );
    expect(resolveHostResourceUrl("http://127.0.0.1:41234/opaque-token")).toBe(
      "http://127.0.0.1:41234/opaque-token",
    );
  });

  it("opens remote OAuth URLs with the browser instead of a Tauri plugin", async () => {
    sessionStorage.setItem("host.remote.url", "https://kestral.example");
    const page = { opener: window as Window | null, location: { replace: vi.fn() } };
    const open = vi.fn().mockReturnValueOnce(page).mockReturnValueOnce(null);
    vi.stubGlobal("open", open);

    await openExternalUrl("https://login.example/oauth");

    expect(open).toHaveBeenCalledWith("about:blank", "_blank");
    expect(page.opener).toBeNull();
    expect(page.location.replace).toHaveBeenCalledWith("https://login.example/oauth");
    await expect(openExternalUrl("https://login.example/oauth")).rejects.toThrow("blocked");
  });

  it("rejects non-HTTP sign-in URLs", async () => {
    sessionStorage.setItem("host.remote.url", "https://kestral.example");
    const open = vi.fn();
    vi.stubGlobal("open", open);

    for (const url of ["javascript:alert(1)", "data:text/html,test", "file:///tmp/token"]) {
      await expect(openExternalUrl(url)).rejects.toThrow("HTTP or HTTPS");
    }
    expect(open).not.toHaveBeenCalled();
  });

  it("restores an HttpOnly-cookie session without a browser-readable credential", async () => {
    sessionStorage.setItem("host.remote.url", "https://kestral.example");
    const fetch = vi.fn().mockResolvedValue(
      new Response(JSON.stringify({ paired: true, authenticated: true }), { status: 200 }),
    );
    vi.stubGlobal("fetch", fetch);

    await expect(restoreRemoteConnection()).resolves.toBe(true);

    expect(isRemoteConnectionReady()).toBe(true);
    expect(fetch).toHaveBeenCalledWith("https://kestral.example/api/auth/status", {
      credentials: "include",
      headers: {},
    });
  });

  it("signs in with a passkey and sends cookie-authenticated commands", async () => {
    const fetch = vi.fn()
      .mockResolvedValueOnce(new Response(JSON.stringify({ ceremony_id: "login-1", options: {} }), { status: 200 }))
      .mockResolvedValueOnce(new Response(JSON.stringify({ authenticated: true }), { status: 200 }))
      .mockResolvedValueOnce(new Response(JSON.stringify([]), { status: 200 }));
    vi.stubGlobal("fetch", fetch);

    await signInRemoteConnection("https://kestral.example/");
    await invokeHost("list_apps");

    expect(isRemoteConnectionReady()).toBe(true);
    expect(needsRemoteConnection()).toBe(true);
    expect(fetch).toHaveBeenNthCalledWith(1, "https://kestral.example/api/auth/login/start", {
      method: "POST",
      body: "{}",
      signal: expect.any(AbortSignal),
      credentials: "include",
      headers: { "Content-Type": "application/json" },
    });
    expect(fetch).toHaveBeenNthCalledWith(3, "https://kestral.example/api/invoke/list_apps", {
      method: "POST",
      body: "{}",
      credentials: "include",
      headers: { "Content-Type": "application/json" },
    });
  });

  it("publishes authentication loss after a command returns 401", async () => {
    const fetch = vi.fn()
      .mockResolvedValueOnce(new Response(JSON.stringify({ ceremony_id: "login-1", options: {} }), { status: 200 }))
      .mockResolvedValueOnce(new Response(JSON.stringify({ authenticated: true }), { status: 200 }))
      .mockResolvedValueOnce(new Response(JSON.stringify({ error: "expired" }), { status: 401 }));
    vi.stubGlobal("fetch", fetch);
    await signInRemoteConnection("https://kestral.example");
    expect(get(remoteConnectionAuthenticated)).toBe(true);

    await expect(invokeHost("list_apps")).rejects.toThrow("expired");

    expect(get(remoteConnectionAuthenticated)).toBe(false);
  });

  it("opens one credentialed event stream instead of polling continuously", async () => {
    const fetch = vi.fn()
      .mockResolvedValueOnce(new Response(JSON.stringify({ ceremony_id: "login-1", options: {} }), { status: 200 }))
      .mockResolvedValueOnce(new Response(JSON.stringify({ authenticated: true }), { status: 200 }))
      .mockResolvedValueOnce(new Response(JSON.stringify({ instance_id: "instance-1", requests: [] }), { status: 200 }))
      .mockResolvedValueOnce(new Response(JSON.stringify({
        instance_id: "instance-1",
        oldest_sequence: 0,
        next_sequence: 0,
        events: [],
      }), { status: 200 }));
    vi.stubGlobal("fetch", fetch);
    await signInRemoteConnection("https://kestral.example");

    const unlistenFirst = await listenHostEvent("trusted-chrome:request", vi.fn());
    const unlistenSecond = await listenHostEvent("trusted-chrome:notice", vi.fn());
    await vi.waitFor(() => expect(fetch).toHaveBeenCalledTimes(4));

    expect(FakeEventSource.instances).toHaveLength(1);
    expect(FakeEventSource.instances[0].url).toBe("https://kestral.example/api/events/stream?after=0");
    expect(FakeEventSource.instances[0].options).toEqual({ withCredentials: true });

    unlistenFirst();
    expect(FakeEventSource.instances[0].closed).toBe(false);
    unlistenSecond();
    expect(FakeEventSource.instances[0].closed).toBe(true);
  });

  it("replaces an event stream that gave up or may have died unnoticed", async () => {
    vi.stubGlobal("fetch", vi.fn(async (url: string) => {
      if (url.includes("/api/approvals")) return Response.json({ instance_id: "one", requests: [] });
      if (url.includes("/api/events")) {
        return Response.json({ instance_id: "one", oldest_sequence: 0, next_sequence: 0, events: [] });
      }
      return Response.json({ ceremony_id: "login", options: {}, authenticated: true });
    }));
    await signInRemoteConnection("https://kestral.example");
    const unlisten = await listenHostEvent("trusted-chrome:request", vi.fn());
    const [first] = FakeEventSource.instances;

    vi.useFakeTimers();
    try {
      // CONNECTING: the browser is already retrying by itself.
      first.readyState = 0;
      first.emit("error", new Event("error"));
      await vi.advanceTimersByTimeAsync(60_000);
      expect(FakeEventSource.instances).toHaveLength(1);

      first.readyState = 2;
      first.emit("error", new Event("error"));
      expect(FakeEventSource.instances).toHaveLength(1);
      await vi.advanceTimersByTimeAsync(1_000);
      expect(FakeEventSource.instances).toHaveLength(2);

      reconnectRemoteEvents();
      expect(FakeEventSource.instances[1].closed).toBe(true);
      expect(FakeEventSource.instances).toHaveLength(3);

      FakeEventSource.instances[2].readyState = 2;
      FakeEventSource.instances[2].emit("error", new Event("error"));
      unlisten();
      await vi.advanceTimersByTimeAsync(60_000);
      expect(FakeEventSource.instances).toHaveLength(3);
      reconnectRemoteEvents();
      expect(FakeEventSource.instances).toHaveLength(3);
    } finally {
      vi.useRealTimers();
    }
  });

  it("restores a valid session cookie without a stored address", async () => {
    const fetch = vi.fn().mockResolvedValueOnce(Response.json({ authenticated: true }));
    vi.stubGlobal("fetch", fetch);

    expect(await restoreRemoteConnection()).toBe(true);

    expect(fetch.mock.calls[0][0]).toBe(`${window.location.origin}/api/auth/status`);
    expect(isRemoteConnectionReady()).toBe(true);
  });

  it("tells a missing answer apart from a refusal", async () => {
    const fetch = vi.fn()
      .mockResolvedValueOnce(Response.json({ ceremony_id: "login", options: {} }))
      .mockResolvedValueOnce(Response.json({ authenticated: true }))
      .mockRejectedValueOnce(new TypeError("Failed to fetch"))
      .mockResolvedValueOnce(new Response("<h1>Bad gateway</h1>", { status: 502 }))
      .mockResolvedValueOnce(Response.json({ error: "refused" }, { status: 400 }));
    vi.stubGlobal("fetch", fetch);
    await signInRemoteConnection("https://kestral.example");

    await expect(invokeHost("list_apps")).rejects.toBeInstanceOf(HostUnreachableError);
    await expect(invokeHost("list_apps")).rejects.toBeInstanceOf(HostUnreachableError);
    await expect(invokeHost("list_apps")).rejects.not.toBeInstanceOf(HostUnreachableError);
  });

  it("rejects a malformed batch before delivery and recovers from the original cursor", async () => {
    const snapshot = { instance_id: "one", oldest_sequence: 0 };
    const event = { sequence: 0, event: "example", payload: "recovered" };
    const fetch = vi.fn()
      .mockResolvedValueOnce(Response.json({ ceremony_id: "login", options: {} }))
      .mockResolvedValueOnce(Response.json({ authenticated: true }))
      .mockResolvedValueOnce(Response.json({ instance_id: "one", requests: [] }))
      .mockResolvedValueOnce(Response.json({ ...snapshot, next_sequence: 0, events: [] }))
      .mockResolvedValueOnce(Response.json({ instance_id: "one", requests: [] }))
      .mockResolvedValueOnce(Response.json({ ...snapshot, next_sequence: 1, events: [event] }));
    vi.stubGlobal("fetch", fetch);
    await signInRemoteConnection("https://kestral.example");
    const listener = vi.fn();
    const unlisten = await listenHostEvent("example", listener);
    const log = vi.spyOn(console, "error").mockImplementation(() => {});
    try {
      await vi.waitFor(() => expect(fetch).toHaveBeenCalledTimes(4));
      FakeEventSource.instances[0].emitBatch({
        ...snapshot, next_sequence: 2,
        events: [{ ...event, payload: "partial" }, { ...event, sequence: -1 }],
      });
      await vi.waitFor(() => expect(listener).toHaveBeenCalledWith("recovered"));
      expect(listener).toHaveBeenCalledTimes(1);
      expect(fetch.mock.calls.at(-1)?.[0]).toMatch(/events\?after=0$/);
    } finally {
      unlisten();
      log.mockRestore();
    }
  });

  it("uses replayed approval events only to refresh the authoritative pending set", async () => {
    let approvalPolls = 0;
    let deliveredWakeUp = false;
    const fetch = vi.fn(async (input: string | URL | Request) => {
      const url = String(input);
      if (url.endsWith("/api/auth/login/start")) {
        return new Response(JSON.stringify({ ceremony_id: "login-1", options: {} }), { status: 200 });
      }
      if (url.endsWith("/api/auth/login/finish")) {
        return new Response(JSON.stringify({ authenticated: true }), { status: 200 });
      }
      if (url.endsWith("/api/approvals")) {
        approvalPolls += 1;
        return new Response(JSON.stringify({ instance_id: "instance-1", requests: [] }), { status: 200 });
      }
      if (url.includes("/api/events")) {
        const events = !deliveredWakeUp
          ? [{ sequence: 0, event: "trusted-chrome:request", payload: 41 }]
          : [];
        deliveredWakeUp = true;
        return new Response(JSON.stringify({
          instance_id: "instance-1",
          oldest_sequence: events.length > 0 ? 0 : 1,
          next_sequence: 1,
          events,
        }), { status: 200 });
      }
      throw new Error(`unexpected fetch: ${url}`);
    });
    vi.stubGlobal("fetch", fetch);
    await signInRemoteConnection("https://kestral.example");
    const approval = vi.fn();
    const unlisten = await listenHostEvent("trusted-chrome:request", approval);

    try {
      await vi.waitFor(() => expect(approvalPolls).toBeGreaterThanOrEqual(2));
      expect(approval).not.toHaveBeenCalled();
    } finally {
      unlisten();
    }
  });

  it("retries authoritative approval recovery after a transient failure", async () => {
    let approvalPolls = 0;
    let deliveredWakeUp = false;
    const request = {
      kind: "grant-issuance",
      request_id: 77,
      expires_at: "2030-01-01T00:00:00Z",
      prompt: { app_id: "notes" },
    };
    const fetch = vi.fn(async (input: string | URL | Request) => {
      const url = String(input);
      if (url.endsWith("/api/auth/login/start")) {
        return new Response(JSON.stringify({ ceremony_id: "login-1", options: {} }), { status: 200 });
      }
      if (url.endsWith("/api/auth/login/finish")) {
        return new Response(JSON.stringify({ authenticated: true }), { status: 200 });
      }
      if (url.endsWith("/api/approvals")) {
        approvalPolls += 1;
        if (approvalPolls === 2) {
          return new Response(JSON.stringify({ error: "temporary failure" }), { status: 503 });
        }
        return new Response(JSON.stringify({
          instance_id: "instance-1",
          requests: approvalPolls >= 3 ? [request] : [],
        }), { status: 200 });
      }
      if (url.includes("/api/events")) {
        const events = !deliveredWakeUp
          ? [{ sequence: 0, event: "trusted-chrome:request", payload: 77 }]
          : [];
        deliveredWakeUp = true;
        return new Response(JSON.stringify({
          instance_id: "instance-1",
          oldest_sequence: events.length > 0 ? 0 : 1,
          next_sequence: 1,
          events,
        }), { status: 200 });
      }
      throw new Error(`unexpected fetch: ${url}`);
    });
    vi.stubGlobal("fetch", fetch);
    const error = vi.spyOn(console, "error").mockImplementation(() => {});
    await signInRemoteConnection("https://kestral.example");
    const approval = vi.fn();
    const unlisten = await listenHostEvent("trusted-chrome:request", approval);

    try {
      await vi.waitFor(() => expect(approval).toHaveBeenCalledWith(request), { timeout: 2_000 });
      expect(approvalPolls).toBeGreaterThanOrEqual(3);
    } finally {
      unlisten();
      error.mockRestore();
    }
  });

  it("does not redeliver an event seen by both recovery and SSE", async () => {
    const batch = {
      instance_id: "instance-1",
      oldest_sequence: 0,
      next_sequence: 1,
      events: [{
        sequence: 0,
        event: "trusted-chrome:notice",
        payload: { sequence: 7, message: "Saved" },
      }],
    };
    const fetch = vi.fn()
      .mockResolvedValueOnce(new Response(JSON.stringify({ ceremony_id: "login-1", options: {} }), { status: 200 }))
      .mockResolvedValueOnce(new Response(JSON.stringify({ authenticated: true }), { status: 200 }))
      .mockResolvedValueOnce(new Response(JSON.stringify({ instance_id: "instance-1", requests: [] }), { status: 200 }))
      .mockResolvedValueOnce(new Response(JSON.stringify(batch), { status: 200 }));
    vi.stubGlobal("fetch", fetch);
    await signInRemoteConnection("https://kestral.example");
    const notice = vi.fn();
    const unlisten = await listenHostEvent("trusted-chrome:notice", notice);
    await vi.waitFor(() => expect(notice).toHaveBeenCalledOnce());

    FakeEventSource.instances[0].emitBatch(batch);
    await Promise.resolve();

    expect(notice).toHaveBeenCalledOnce();
    unlisten();
  });

  it("drains request-correlated progress when a remote command fails", async () => {
    let eventDelivered = false;
    let commandFinished = false;
    let resolveInitialPoll!: () => void;
    const initialPoll = new Promise<void>((resolve) => {
      resolveInitialPoll = resolve;
    });
    const fetch = vi.fn(async (input: string | URL | Request) => {
      const url = String(input);
      if (url.endsWith("/api/auth/login/start")) {
        return new Response(JSON.stringify({ ceremony_id: "login-1", options: {} }), { status: 200 });
      }
      if (url.endsWith("/api/auth/login/finish")) {
        return new Response(JSON.stringify({ authenticated: true }), { status: 200 });
      }
      if (url.endsWith("/api/approvals")) {
        return new Response(JSON.stringify({ instance_id: "instance-1", requests: [] }), { status: 200 });
      }
      if (url.includes("/api/events?after=0") && !commandFinished) {
        resolveInitialPoll();
        return new Response(JSON.stringify({
          instance_id: "instance-1",
          oldest_sequence: 0,
          next_sequence: 0,
          events: [],
        }), { status: 200 });
      }
      if (url.includes("/api/events?after=0") && !eventDelivered) {
        eventDelivered = true;
        return new Response(JSON.stringify({
          instance_id: "instance-1",
          oldest_sequence: 0,
          next_sequence: 1,
          events: [{
            sequence: 0,
            event: "host-progress:submit_action_with_progress:00000000-0000-4000-8000-000000000001",
            payload: { kind: "status", message: "Working" },
          }],
        }), { status: 200 });
      }
      if (url.includes("/api/events")) {
        return new Response(JSON.stringify({
          instance_id: "instance-1",
          oldest_sequence: 1,
          next_sequence: 1,
          events: [],
        }), { status: 200 });
      }
      if (url.endsWith("/api/invoke/submit_action_with_progress")) {
        await initialPoll;
        commandFinished = true;
        return new Response(JSON.stringify({ error: "action failed" }), { status: 400 });
      }
      throw new Error(`unexpected fetch: ${url}`);
    });
    vi.stubGlobal("fetch", fetch);
    vi.spyOn(crypto, "randomUUID").mockReturnValue("00000000-0000-4000-8000-000000000001");
    await signInRemoteConnection("https://kestral.example");
    const onProgress = vi.fn();

    await expect(invokeHostWithProgress<unknown, unknown>(
      "submit_action_with_progress",
      { binding: {}, intent: {} },
      onProgress,
    )).rejects.toThrow("action failed");

    expect(onProgress).toHaveBeenCalledWith({ kind: "status", message: "Working" });
    expect(fetch).toHaveBeenCalledWith(
      "https://kestral.example/api/invoke/submit_action_with_progress",
      expect.objectContaining({
        body: JSON.stringify({
          binding: {},
          intent: {},
          requestId: "00000000-0000-4000-8000-000000000001",
        }),
      }),
    );
  });

  it("replays a reused approval id after the backend restarts at the same event cursor", async () => {
    let instanceId = "instance-old";
    const request = () => ({
      kind: "grant-issuance",
      request_id: 0,
      expires_at: "2030-01-01T00:00:00Z",
      prompt: { app_id: instanceId },
    });
    const fetch = vi.fn(async (input: string | URL | Request) => {
      const url = String(input);
      if (url.endsWith("/api/auth/login/start")) {
        return new Response(JSON.stringify({ ceremony_id: "login-1", options: {} }), { status: 200 });
      }
      if (url.endsWith("/api/auth/login/finish")) {
        return new Response(JSON.stringify({ authenticated: true }), { status: 200 });
      }
      if (url.endsWith("/api/approvals")) {
        return new Response(JSON.stringify({ instance_id: instanceId, requests: [request()] }), { status: 200 });
      }
      if (url.includes("/api/events")) {
        return new Response(JSON.stringify({
          instance_id: instanceId,
          oldest_sequence: 0,
          next_sequence: 1,
          events: url.includes("after=0")
            ? [{ sequence: 0, event: "trusted-chrome:request", payload: request() }]
            : [],
        }), { status: 200 });
      }
      throw new Error(`unexpected fetch: ${url}`);
    });
    vi.stubGlobal("fetch", fetch);
    await signInRemoteConnection("https://kestral.example");
    const approvals: Array<{ prompt: { app_id: string } }> = [];
    const unlisten = await listenHostEvent<unknown>(
      "trusted-chrome:request",
      (approval) => approvals.push(approval as typeof approvals[number]),
    );

    try {
      await vi.waitFor(() => expect(approvals.map((item) => item.prompt.app_id)).toEqual(["instance-old"]));
      instanceId = "instance-new";
      FakeEventSource.instances[0].emitBatch({
        instance_id: "instance-new",
        oldest_sequence: 0,
        next_sequence: 1,
        events: [],
      });
      await vi.waitFor(
        () => expect(approvals.map((item) => item.prompt.app_id)).toEqual(["instance-old", "instance-new"]),
        { timeout: 1000 },
      );
    } finally {
      unlisten();
    }
  });

  it("discards an in-flight approval poll after the remote connection is cleared", async () => {
    let finishApprovals!: (response: Response) => void;
    const approvalsResponse = new Promise<Response>((resolve) => { finishApprovals = resolve; });
    const fetch = vi.fn(async (input: string | URL | Request) => {
      const url = String(input);
      if (url.endsWith("/api/auth/login/start")) {
        return new Response(JSON.stringify({ ceremony_id: "login-1", options: {} }), { status: 200 });
      }
      if (url.endsWith("/api/auth/login/finish")) {
        return new Response(JSON.stringify({ authenticated: true }), { status: 200 });
      }
      if (url.endsWith("/api/approvals")) return approvalsResponse;
      throw new Error(`unexpected fetch: ${url}`);
    });
    vi.stubGlobal("fetch", fetch);
    await signInRemoteConnection("https://kestral.example");
    const approval = vi.fn();
    const unlisten = await listenHostEvent("trusted-chrome:request", approval);

    try {
      await vi.waitFor(() => expect(fetch).toHaveBeenCalledWith(
        "https://kestral.example/api/approvals",
        expect.anything(),
      ));
      clearRemoteConnection();
      finishApprovals(new Response(JSON.stringify({
        instance_id: "instance-old",
        requests: [{ kind: "grant-issuance", request_id: 0, expires_at: "2030-01-01T00:00:00Z", prompt: {} }],
      }), { status: 200 }));
      await Promise.resolve();
      await Promise.resolve();

      expect(approval).not.toHaveBeenCalled();
    } finally {
      unlisten();
    }
  });

  it("discards approvals when recovery endpoints straddle a backend restart", async () => {
    const fetch = vi.fn(async (input: string | URL | Request) => {
      const url = String(input);
      if (url.endsWith("/api/auth/login/start")) {
        return new Response(JSON.stringify({ ceremony_id: "login-1", options: {} }), { status: 200 });
      }
      if (url.endsWith("/api/auth/login/finish")) {
        return new Response(JSON.stringify({ authenticated: true }), { status: 200 });
      }
      if (url.endsWith("/api/approvals")) {
        return new Response(JSON.stringify({
          instance_id: "instance-old",
          requests: [{ kind: "grant-issuance", request_id: 0, expires_at: "2030-01-01T00:00:00Z", prompt: {} }],
        }), { status: 200 });
      }
      if (url.includes("/api/events")) {
        return new Response(JSON.stringify({
          instance_id: "instance-new",
          oldest_sequence: 0,
          next_sequence: 0,
          events: [],
        }), { status: 200 });
      }
      throw new Error(`unexpected fetch: ${url}`);
    });
    vi.stubGlobal("fetch", fetch);
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
    await signInRemoteConnection("https://kestral.example");
    const approval = vi.fn();
    const unlisten = await listenHostEvent("trusted-chrome:request", approval);

    try {
      await vi.waitFor(() => expect(fetch).toHaveBeenCalledWith(
        expect.stringContaining("/api/events"),
        expect.anything(),
      ));
      await Promise.resolve();
      expect(approval).not.toHaveBeenCalled();
    } finally {
      unlisten();
      warn.mockRestore();
    }
  });

  it("clears the local connection even when server logout fails", async () => {
    sessionStorage.setItem("host.remote.url", "https://kestral.example");
    const fetch = vi.fn().mockResolvedValue(
      new Response(JSON.stringify({ error: "backend unavailable" }), { status: 503 }),
    );
    vi.stubGlobal("fetch", fetch);

    await expect(signOutRemoteConnection()).rejects.toThrow("backend unavailable");

    expect(sessionStorage.getItem("host.remote.url")).toBeNull();
    expect(isRemoteConnectionReady()).toBe(false);
  });

  it("consumes a one-time host code only for passkey registration", async () => {
    const fetch = vi.fn()
      .mockResolvedValueOnce(new Response(JSON.stringify({ ceremony_id: "register-1", options: {} }), { status: 200 }))
      .mockResolvedValueOnce(new Response(JSON.stringify({ authenticated: true }), { status: 200 }));
    vi.stubGlobal("fetch", fetch);

    await pairRemoteConnection("https://kestral.example", "one-time-code");

    expect(fetch).toHaveBeenNthCalledWith(1, "https://kestral.example/api/auth/register/start", {
      method: "POST",
      body: JSON.stringify({ pairing_code: "one-time-code" }),
      signal: expect.any(AbortSignal),
      credentials: "include",
      headers: { "Content-Type": "application/json" },
    });
  });

  it("can be cancelled while the host is not answering", async () => {
    vi.stubGlobal("fetch", vi.fn((_url: string, init: RequestInit) => new Promise((_, reject) => {
      init.signal?.addEventListener("abort", () => reject(init.signal?.reason));
    })));
    const pending = signInRemoteConnection("https://kestral.example");

    cancelRemoteConnection();
    await expect(pending).rejects.toMatchObject({ name: "AbortError" });
  });

  it("signs out again when the last step answers after Cancel", async () => {
    let answer = (_: Response) => {};
    const fetch = vi.fn((url: string) => {
      if (url.endsWith("/start")) return Promise.resolve(Response.json({ ceremony_id: "c", options: {} }));
      if (url.endsWith("/finish")) return new Promise<Response>((resolve) => { answer = resolve; });
      return Promise.resolve(Response.json({ authenticated: false }));
    });
    vi.stubGlobal("fetch", fetch);
    const pending = signInRemoteConnection("https://kestral.example");
    await vi.waitFor(() => expect(fetch).toHaveBeenCalledTimes(2));

    cancelRemoteConnection();
    await expect(pending).rejects.toMatchObject({ name: "AbortError" });
    expect(isRemoteConnectionReady()).toBe(false);
    answer(Response.json({ authenticated: true }));
    await vi.waitFor(() => expect(fetch.mock.lastCall?.[0]).toBe("https://kestral.example/api/auth/logout"));
  });

  it("tells a used pairing code from one the host never took", async () => {
    const refused = Response.json({ code: "pairing_code_rejected", message: "pairing code is invalid or expired", retryable: false }, { status: 401 });
    const started = Response.json({ ceremony_id: "c", options: {} });
    const failed = Response.json({ error: "passkey registration failed" }, { status: 401 });
    vi.stubGlobal("fetch", vi.fn()
      .mockResolvedValueOnce(refused).mockResolvedValueOnce(started).mockResolvedValueOnce(failed));

    await expect(pairRemoteConnection("https://kestral.example", "a")).rejects.not.toBeInstanceOf(PairingCodeUsedError);
    await expect(pairRemoteConnection("https://kestral.example", "b")).rejects.toBeInstanceOf(PairingCodeUsedError);
  });

  it("revokes the server session when signing out", async () => {
    sessionStorage.setItem("host.remote.url", "https://kestral.example");
    const fetch = vi.fn().mockResolvedValue(
      new Response(JSON.stringify({ authenticated: false }), { status: 200 }),
    );
    vi.stubGlobal("fetch", fetch);

    await signOutRemoteConnection();

    expect(fetch).toHaveBeenCalledWith("https://kestral.example/api/auth/logout", {
      method: "POST",
      body: "{}",
      credentials: "include",
      headers: { "Content-Type": "application/json" },
    });
    expect(sessionStorage.getItem("host.remote.url")).toBeNull();
  });
});

describe("microphone access", () => {
  it("asks the desktop host only inside the desktop shell", async () => {
    const invoke = vi.fn().mockResolvedValue(null);
    await armMicrophoneCapture();
    expect(invoke).not.toHaveBeenCalled();
    Object.assign(window, { __TAURI_INTERNALS__: { invoke } });
    try {
      await armMicrophoneCapture();
      expect(invoke.mock.calls.map(([command]) => command)).toEqual(["arm_microphone_capture"]);
    } finally {
      Reflect.deleteProperty(window, "__TAURI_INTERNALS__");
    }
  });
});

describe("a host that stops answering", () => {
  beforeEach(() => {
    sessionStorage.clear();
    clearRemoteConnection();
    vi.stubGlobal("EventSource", FakeEventSource);
  });
  afterEach(() => {
    vi.useRealTimers();
    vi.unstubAllGlobals();
  });

  async function signedIn(fetch: ReturnType<typeof vi.fn>) {
    sessionStorage.setItem("host.remote.url", "https://host.example");
    fetch.mockResolvedValueOnce(Response.json({ authenticated: true, draft_scope: "s" }));
    vi.stubGlobal("fetch", fetch);
    await restoreRemoteConnection();
  }

  it("is reported with the first failed request and says when the session ended", async () => {
    vi.useFakeTimers();
    const fetch = vi.fn();
    await signedIn(fetch);
    fetch.mockRejectedValueOnce(new TypeError("Failed to fetch"));

    await expect(invokeHost("list_apps")).rejects.toThrow("Can't reach your Kestral host");
    expect(get(hostUnreachable)).toBe(true);

    fetch.mockResolvedValueOnce(Response.json({ authenticated: false }));
    await vi.advanceTimersByTimeAsync(2_000);
    expect(get(hostUnreachable)).toBe(false);
    expect(get(remoteConnectionAuthenticated)).toBe(false);
    expect(get(remoteSessionEnded)).toBe(true);
  });

  it("does not tell a browser that was never signed in that its session ended", async () => {
    sessionStorage.clear();
    vi.stubGlobal("fetch", vi.fn().mockResolvedValueOnce(Response.json({ authenticated: false })));

    expect(await restoreRemoteConnection()).toBe(false);
    expect(get(remoteSessionEnded)).toBe(false);
  });

  it("asks a busy host again without bothering the owner", async () => {
    const fetch = vi.fn();
    await signedIn(fetch);
    fetch
      .mockResolvedValueOnce(Response.json({ code: "kernel_busy", message: "busy", retryable: true }, { status: 409 }))
      .mockResolvedValueOnce(Response.json(["app"]));

    await expect(invokeHost("list_apps")).resolves.toEqual(["app"]);
  });

  it("repeats an action only while the busy host has not started it", async () => {
    const fetch = vi.fn();
    await signedIn(fetch);
    fetch
      .mockResolvedValueOnce(Response.json({ code: "kernel_busy", message: "busy", retryable: true }, { status: 409 }))
      .mockResolvedValueOnce(Response.json({ code: "command_failed", message: "busy", retryable: false }, { status: 409 }));

    await expect(invokeHost<unknown>("drain_event_inbox", { bindingId: "b", limit: 1 })).rejects.toThrow("busy");
    expect(fetch).toHaveBeenCalledTimes(3); // The session check, the refusal and the one real attempt.
  });

  it("picks the session up again when the page was reloaded while the host was down", async () => {
    vi.useFakeTimers();
    sessionStorage.setItem("host.remote.url", "https://host.example");
    vi.stubGlobal("fetch", vi.fn()
      .mockResolvedValueOnce(new Response("<html>Bad Gateway</html>", { status: 502 }))
      .mockRejectedValueOnce(new TypeError("Failed to fetch"))
      .mockResolvedValueOnce(Response.json({ authenticated: true, draft_scope: "s" })));

    expect(await restoreRemoteConnection()).toBe(false);
    expect(get(hostUnreachable)).toBe(true);
    await vi.advanceTimersByTimeAsync(2_000);
    expect(get(hostUnreachable)).toBe(true);
    await vi.advanceTimersByTimeAsync(2_000);
    expect(get(hostUnreachable)).toBe(false);
    expect(get(remoteConnectionAuthenticated)).toBe(true);
  });

  it("says that the backend did not answer when a proxy reports it during sign-in", async () => {
    vi.stubGlobal("fetch", vi.fn().mockResolvedValue(new Response("<html>Bad Gateway</html>", { status: 502 })));

    await expect(signInRemoteConnection("https://host.example")).rejects.toThrow(
      "The Kestral backend did not answer (HTTP 502)",
    );
  });
});
