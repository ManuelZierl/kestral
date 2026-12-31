import { get } from "svelte/store";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

const heard = vi.hoisted(() => ({ level: 0, every: 100 }));
vi.mock("./microphoneLevel", () => ({
  SOUND: 0.06,
  watchLevel: (_stream: unknown, listener: (level: number) => void) => {
    const timer = setInterval(() => listener(heard.level), heard.every);
    return () => clearInterval(timer);
  },
}));
vi.mock("$lib/stores/readAloud", async () => {
  const { writable } = await import("svelte/store");
  const reading = writable<{ phase: string } | null>(null);
  return {
    reading,
    stopReading: () => reading.set(null),
    togglePause: () => reading.update((now) => now && { phase: now.phase === "paused" ? "playing" : "paused" }),
  };
});

import { reading } from "$lib/stores/readAloud";
import type { Microphone } from "./recording";
import { converse, SILENCE_LIMIT_MS, type VoiceControl, type VoiceSteps } from "./voiceConversation";

class Recorder {
  state = "inactive";
  onstop?: () => void;
  ondataavailable?: (event: { data: Blob }) => void;
  start() { this.state = "recording"; }
  stop() {
    this.state = "inactive";
    this.ondataavailable?.({ data: new Blob(["abc"]) });
    this.onstop?.();
  }
}

const track = { enabled: true, stop: vi.fn() };
const microphone = {
  stream: { getAudioTracks: () => [track], getTracks: () => [track] },
  format: "audio/webm",
} as unknown as Microphone;
const setReading = (phase: string | null) => (reading as unknown as { set(value: unknown): void }).set(phase && { phase });

async function sound(level: number, ms: number) {
  heard.level = level;
  await vi.advanceTimersByTimeAsync(ms);
}

async function begin(steps: Partial<VoiceSteps> = {}) {
  const session = new AbortController();
  const control: VoiceControl = {};
  const phases: string[] = [];
  const notes: string[] = [];
  const all = {
    transcribe: vi.fn(async () => "hello"),
    answer: vi.fn(async (_text: string) => true),
    phase: (phase: string) => phases.push(phase),
    note: (note: string) => notes.push(note),
    ...steps,
  };
  const ended = converse(microphone, all, control, session.signal);
  ended.catch(() => undefined);
  await sound(0.01, 300);
  return { ...all, ended, session, control, phases, notes };
}

beforeEach(() => {
  vi.useFakeTimers();
  vi.stubGlobal("MediaRecorder", Recorder);
  heard.level = 0.01;
  heard.every = 100;
  track.enabled = true;
  setReading(null);
});
afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

it("sends an utterance after a pause and listens again", async () => {
  const talk = await begin();
  await sound(0.01, 12_000);
  expect(talk.transcribe).not.toHaveBeenCalled();
  await sound(0.3, 1_000);
  expect(talk.phases.at(-1)).toBe("hearing");
  await sound(0.01, 1_500);
  expect(talk.answer).toHaveBeenCalledExactlyOnceWith("hello");
  expect(talk.phases).toEqual(["listening", "hearing", "transcribing", "answering", "listening"]);
  talk.session.abort();
  await expect(talk.ended).rejects.toMatchObject({ name: "AbortError" });
});

it("hears nothing while the reply is being made", async () => {
  let reply = (_done: boolean) => {};
  const talk = await begin({ answer: () => new Promise((resolve) => { reply = resolve; }) });
  await sound(0.3, 1_000);
  await sound(0.01, 1_500);
  expect(track.enabled).toBe(false);
  await sound(0.3, 5_000);
  expect(talk.transcribe).toHaveBeenCalledOnce();
  reply(true);
  await vi.advanceTimersByTimeAsync(0);
  expect(track.enabled).toBe(true);
});

it("sends at once when asked to", async () => {
  const talk = await begin();
  await sound(0.3, 1_000);
  talk.control.sendNow?.();
  await vi.advanceTimersByTimeAsync(0);
  expect(talk.transcribe).toHaveBeenCalledOnce();
});

it("stops the reply for someone who goes on speaking", async () => {
  const talk = await begin();
  setReading("playing");
  await sound(0.3, 400);
  expect(get(reading)?.phase).toBe("paused");
  await sound(0.3, 1_000);
  expect(get(reading)).toBeNull();
  await sound(0.01, 1_500);
  expect(talk.answer).toHaveBeenCalledOnce();
});

it("can be interrupted on a device that measures only every 200 ms", async () => {
  heard.every = 200;
  const talk = await begin();
  setReading("playing");
  await sound(0.3, 1_500);
  expect(get(reading)).toBeNull();
  expect(talk.phases.at(-1)).toBe("hearing");
});

it("continues the reply after a cough, and gives up after two", async () => {
  const talk = await begin();
  setReading("playing");
  for (let i = 0; i < 2; i++) {
    await sound(0.3, 400);
    expect(get(reading)?.phase).toBe("paused");
    await sound(0.01, 3_000);
    expect(get(reading)?.phase).toBe("playing");
  }
  expect(talk.notes.at(-1)).toMatch(/press Stop to speak/);
  await sound(0.3, 3_000);
  expect(get(reading)?.phase).toBe("playing");
  expect(talk.transcribe).not.toHaveBeenCalled();
});

it("ends after a minute of silence, but not while a long reply is read", async () => {
  const talk = await begin();
  const end = vi.fn();
  void talk.ended.then(end);
  setReading("playing");
  await sound(0.01, SILENCE_LIMIT_MS * 2);
  expect(end).not.toHaveBeenCalled();
  setReading(null);
  await sound(0.01, SILENCE_LIMIT_MS + 10_000);
  expect(end).toHaveBeenCalledWith("Ended after a minute without speech.");
});

it("asks again after one failed transcription and ends after two", async () => {
  const talk = await begin({ transcribe: async () => { throw new Error("down"); } });
  await sound(0.3, 1_000);
  await sound(0.01, 1_500);
  expect(talk.notes).toEqual(["That could not be understood. Please say it again."]);
  await sound(0.3, 1_000);
  await sound(0.01, 1_500);
  await expect(talk.ended).rejects.toThrow("down");
});

it("ends when a reply is missing", async () => {
  const talk = await begin({ answer: async () => false });
  await sound(0.3, 1_000);
  await sound(0.01, 1_500);
  await expect(talk.ended).resolves.toMatch(/no complete reply/);
});
