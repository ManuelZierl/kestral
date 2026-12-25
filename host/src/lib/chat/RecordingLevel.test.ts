import { cleanup, render, screen } from "@testing-library/svelte";
import { tick } from "svelte";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import RecordingLevel from "./RecordingLevel.svelte";

let amplitude = 0;
let state = "running";
const close = vi.fn(async () => {});

class Context {
  get state() { return state; }
  close = close;
  resume = async () => {};
  createMediaStreamSource() { return { connect: vi.fn() }; }
  createAnalyser() {
    return { fftSize: 0, getByteTimeDomainData: (samples: Uint8Array) =>
      samples.forEach((_, index) => (samples[index] = 128 + (index % 2 ? amplitude : -amplitude))) };
  }
}

const stream = {} as MediaStream;
const bar = () => document.querySelector<HTMLElement>(".bar span");
const words = () => screen.getByRole("status").textContent?.trim();
async function after(ms: number) {
  await vi.advanceTimersByTimeAsync(ms);
  await tick();
}

beforeEach(() => {
  vi.useFakeTimers();
  vi.stubGlobal("AudioContext", Context);
  amplitude = 0;
  state = "running";
  close.mockClear();
});
afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

it("shows the level as a bar and its meaning in words", async () => {
  const view = render(RecordingLevel, { stream });
  amplitude = 16;
  await after(200);
  expect(bar()?.style.inlineSize).toBe("50%");
  expect(bar()?.parentElement?.getAttribute("aria-hidden")).toBe("true");
  expect(words()).toBe("Microphone hears sound");

  // A pause between sentences changes the bar, not the words.
  amplitude = 0;
  await after(2_000);
  expect(bar()?.style.inlineSize).toBe("0%");
  expect(words()).toBe("Microphone hears sound");
  await after(2_500);
  expect(words()).toBe("No sound. Check your microphone.");

  view.unmount();
  expect(close).toHaveBeenCalledOnce();
});

it("claims nothing when the level cannot be measured", async () => {
  state = "suspended";
  render(RecordingLevel, { stream });
  await after(10_000);
  expect(bar()).toBeNull();
  expect(words()).toBe("");
  cleanup();

  vi.stubGlobal("AudioContext", undefined);
  render(RecordingLevel, { stream });
  await after(10_000);
  expect(words()).toBe("");
});
