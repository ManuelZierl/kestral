// Resource ownership for one mounted app-surface frame: the start attempt, the
// kernel surface binding, the bridge and its window listener, the handshake
// and inbox timers, and the host-owned confirmation an own-provider action
// waits on. Everything a frame acquires is registered here, so one idempotent
// `teardown` releases all of it: a hung frame, a retry, and unmount can never
// strand a binding, a listener, a timer, or an unanswered confirmation.
//
// Trust boundary: this controller only tracks *whether* a confirmation is
// pending and resolves it from host chrome. Deciding which actions need one
// (`needsHostGestureAttestation`) and refusing to execute without it stay in
// `AppSurfaceFrame.svelte`, next to the bridge `invoke` they guard.

import type { ActionIntent, SurfaceBinding } from "$lib/api";
import type { SurfaceBridge } from "$lib/surfaces/hostSurfaceBridge";
import { frameAttempts } from "$lib/surfaces/frameAttempts";

export interface SurfaceLifecycleDeps {
  /// Release a kernel binding. Failures are swallowed: teardown cannot repair
  /// a failed start, but it must not produce an unhandled rejection.
  close: (binding: SurfaceBinding) => Promise<unknown>;
  /// The action waiting for host confirmation, or null when none is.
  onConfirmation: (intent: ActionIntent | null) => void;
  /// The window whose `message` events feed the bridge.
  target?: Pick<Window, "addEventListener" | "removeEventListener">;
}

export function surfaceLifecycle({ close, onConfirmation, target = window }: SurfaceLifecycleDeps) {
  const attempts = frameAttempts();
  let binding: SurfaceBinding | null = null;
  let bridge: SurfaceBridge | null = null;
  let listener: ((event: MessageEvent) => void) | null = null;
  let handshakeTimer: ReturnType<typeof setTimeout> | null = null;
  let inboxTimer: ReturnType<typeof setTimeout> | null = null;
  let confirmation: ((approved: boolean) => void) | null = null;

  function closeQuietly(opened: SurfaceBinding): void {
    void close(opened).catch(() => {});
  }

  function release(): void {
    if (!binding) return;
    const current = binding;
    binding = null;
    closeQuietly(current);
  }

  function answer(approved: boolean): void {
    const resolve = confirmation;
    confirmation = null;
    onConfirmation(null);
    resolve?.(approved);
  }

  function clearHandshake(): void {
    if (handshakeTimer !== null) clearTimeout(handshakeTimer);
    handshakeTimer = null;
  }

  return {
    /// Start a new attempt, superseding (and cancelling the retry of) any
    /// earlier one. See `frameAttempts`.
    begin: attempts.begin,

    /// True while `opened` is the live binding. Every continuation that acts
    /// for a binding checks this after each await.
    current(opened: SurfaceBinding): boolean {
      return binding === opened;
    },
    /// Commit an attempt's freshly opened binding as the live one.
    adopt(opened: SurfaceBinding): void {
      binding = opened;
    },
    /// Close a binding a superseded attempt opened, without touching a newer
    /// attempt's binding.
    discard(opened: SurfaceBinding): void {
      closeQuietly(opened);
      if (binding === opened) binding = null;
    },
    /// Close the live binding, if any.
    release,

    /// Route this window's messages to `next` until teardown.
    connect(next: SurfaceBridge): void {
      bridge = next;
      listener = (event: MessageEvent) => bridge?.handleMessage(event);
      target.addEventListener("message", listener);
    },

    armHandshake(timeoutMs: number, onTimeout: () => void): void {
      handshakeTimer = setTimeout(onTimeout, timeoutMs);
    },
    clearHandshake,

    scheduleInbox(delayMs: number, poll: () => void): void {
      inboxTimer = setTimeout(poll, delayMs);
    },

    /// Wait for the user's host-chrome decision on `intent`. Only one action
    /// may wait at a time; teardown answers a waiting one with a denial.
    confirm(intent: ActionIntent): Promise<boolean> {
      if (confirmation !== null) {
        return Promise.reject(new Error("Another app action is already waiting for host confirmation."));
      }
      return new Promise<boolean>((resolve) => {
        confirmation = resolve;
        onConfirmation(intent);
      });
    },
    answer,

    // Idempotent: safe to run from the hang guard, a retry, and unmount.
    teardown(): void {
      attempts.invalidate();
      bridge?.dispose();
      if (inboxTimer !== null) clearTimeout(inboxTimer);
      inboxTimer = null;
      if (listener) {
        target.removeEventListener("message", listener);
        listener = null;
      }
      answer(false);
      clearHandshake();
      bridge = null;
      release();
    },
  };
}
