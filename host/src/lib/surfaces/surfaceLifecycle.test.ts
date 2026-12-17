import { afterEach, describe, expect, it, vi } from "vitest";

import type { ActionIntent, SurfaceBinding } from "$lib/api";
import type { SurfaceBridge } from "$lib/surfaces/hostSurfaceBridge";
import { surfaceLifecycle } from "./surfaceLifecycle";

afterEach(() => { vi.useRealTimers(); });

const intent = { capability: { provider: "org.example", capability: "save" } } as ActionIntent;

function binding(instance: string): SurfaceBinding {
  return { instance_id: instance } as SurfaceBinding;
}

function setup() {
  const close = vi.fn(async (_binding: SurfaceBinding) => {});
  const onConfirmation = vi.fn();
  const target = new EventTarget();
  const lifecycle = surfaceLifecycle({ close, onConfirmation, target: target as unknown as Window });
  return { close, onConfirmation, target, lifecycle };
}

describe("surfaceLifecycle", () => {
  it("releases every acquired resource exactly once on teardown", async () => {
    vi.useFakeTimers();
    const { close, target, lifecycle } = setup();
    const opened = binding("a");
    const attempt = lifecycle.begin();
    lifecycle.adopt(opened);
    const bridge = { handleMessage: vi.fn(), dispose: vi.fn() } as unknown as SurfaceBridge;
    lifecycle.connect(bridge);
    const onTimeout = vi.fn();
    const poll = vi.fn();
    lifecycle.armHandshake(10, onTimeout);
    lifecycle.scheduleInbox(10, poll);
    const decision = lifecycle.confirm(intent);

    target.dispatchEvent(new MessageEvent("message"));
    expect(bridge.handleMessage).toHaveBeenCalledOnce();

    lifecycle.teardown();
    lifecycle.teardown();
    vi.runAllTimers();
    target.dispatchEvent(new MessageEvent("message"));

    expect(await decision).toBe(false);
    expect(bridge.dispose).toHaveBeenCalledOnce();
    expect(bridge.handleMessage).toHaveBeenCalledOnce();
    expect(close).toHaveBeenCalledExactlyOnceWith(opened);
    expect(lifecycle.current(opened)).toBe(false);
    expect(attempt.stale()).toBe(true);
    expect(onTimeout).not.toHaveBeenCalled();
    expect(poll).not.toHaveBeenCalled();
  });

  it("discards a superseded attempt's binding without releasing the live one", () => {
    const { close, lifecycle } = setup();
    const live = binding("live");
    const stale = binding("stale");
    lifecycle.adopt(live);
    lifecycle.discard(stale);
    expect(close).toHaveBeenCalledExactlyOnceWith(stale);
    expect(lifecycle.current(live)).toBe(true);
    lifecycle.discard(live);
    expect(lifecycle.current(live)).toBe(false);
  });

  it("swallows a failed close so teardown never rejects", async () => {
    const { close, lifecycle } = setup();
    close.mockRejectedValueOnce(new Error("gone"));
    lifecycle.adopt(binding("a"));
    lifecycle.release();
    await Promise.resolve();
    lifecycle.release();
    expect(close).toHaveBeenCalledOnce();
  });

  it("holds one host confirmation at a time and resolves it from host chrome", async () => {
    const { onConfirmation, lifecycle } = setup();
    const first = lifecycle.confirm(intent);
    expect(onConfirmation).toHaveBeenLastCalledWith(intent);
    await expect(lifecycle.confirm(intent)).rejects.toThrow(
      "Another app action is already waiting for host confirmation.",
    );
    lifecycle.answer(true);
    expect(await first).toBe(true);
    expect(onConfirmation).toHaveBeenLastCalledWith(null);
    const second = lifecycle.confirm(intent);
    lifecycle.answer(false);
    expect(await second).toBe(false);
  });

  it("clears the handshake guard once the frame is ready", () => {
    vi.useFakeTimers();
    const { lifecycle } = setup();
    const onTimeout = vi.fn();
    lifecycle.armHandshake(10, onTimeout);
    lifecycle.clearHandshake();
    vi.runAllTimers();
    expect(onTimeout).not.toHaveBeenCalled();
  });
});
