import { get } from "svelte/store";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

const api = vi.hoisted(() => ({ synthesizeChatSpeech: vi.fn(), cancelChatSpeech: vi.fn(() => Promise.resolve()) }));
vi.mock("$lib/api", () => api);

import { readAloud, readFrom, reading, setSpeechRate, stopReading, togglePause } from "./readAloud";

/** The element's events, without sound. */
class FakeAudio extends EventTarget {
  static last: FakeAudio;
  static refuse: DOMException | null = null;
  src = "";
  playbackRate = 1;
  defaultPlaybackRate = 1;
  paused = true;
  ended = false;
  constructor() {
    super();
    FakeAudio.last = this;
  }
  async play() {
    if (FakeAudio.refuse) throw FakeAudio.refuse;
    this.paused = false;
    this.dispatchEvent(new Event("playing"));
  }
  pause() {
    if (this.paused) return;
    this.paused = true;
    this.dispatchEvent(new Event("pause"));
  }
  removeAttribute() {
    this.src = "";
  }
  finish() {
    this.paused = true;
    this.dispatchEvent(new Event("ended"));
  }
}

const alive = new Set<string>();
const sentence = "The harbour is not large, and the ships wait outside until the tide comes in again. ";
const message = { id: "m1", text: sentence.repeat(12) };
const phase = () => get(reading)?.phase;

beforeEach(() => {
  vi.stubGlobal("Audio", FakeAudio);
  let count = 0;
  URL.createObjectURL = () => {
    const url = `blob:${++count}`;
    alive.add(url);
    return url;
  };
  URL.revokeObjectURL = (url) => void alive.delete(url);
  api.synthesizeChatSpeech.mockResolvedValue({ mime_type: "audio/wav", audio_base64: "UklGRg==" });
});

afterEach(() => {
  stopReading();
  FakeAudio.refuse = null;
  setSpeechRate(1);
  vi.clearAllMocks();
  alive.clear();
});

it("plays the parts in order, prepares one ahead and frees all audio at the end", async () => {
  readAloud("voice", "t1", message);
  await vi.waitFor(() => expect(phase()).toBe("playing"));
  const { count } = get(reading)!;
  expect(count).toBeGreaterThan(2);
  for (let index = 0; index < count; index++) {
    await vi.waitFor(() => expect(get(reading)).toMatchObject({ index, phase: "playing" }));
    await vi.waitFor(() => expect(api.synthesizeChatSpeech).toHaveBeenCalledTimes(Math.min(index + 2, count)));
    FakeAudio.last.finish();
  }
  await vi.waitFor(() => expect(get(reading)).toBeNull());
  await vi.waitFor(() => expect(alive.size).toBe(0));
  expect(api.cancelChatSpeech).not.toHaveBeenCalled();
});

it("stays paused when the pause came before the audio", async () => {
  let deliver!: (audio: object) => void;
  api.synthesizeChatSpeech.mockReturnValueOnce(new Promise((resolve) => (deliver = resolve)));
  readAloud("voice", "t1", message);
  togglePause();
  deliver({ mime_type: "audio/wav", audio_base64: "UklGRg==" });
  await vi.waitFor(() => expect(api.synthesizeChatSpeech).toHaveBeenCalledTimes(2));
  expect(phase()).toBe("paused");
  setSpeechRate(1.5);
  togglePause();
  await vi.waitFor(() => expect(phase()).toBe("playing"));
  expect(FakeAudio.last.playbackRate).toBe(1.5);
});

it("cancels what is still being prepared when it stops or jumps", async () => {
  api.synthesizeChatSpeech.mockReturnValue(new Promise(() => undefined));
  readAloud("voice", "t1", message);
  readFrom(2);
  expect(api.cancelChatSpeech).toHaveBeenCalledWith(api.synthesizeChatSpeech.mock.calls[0][1]);
  stopReading();
  expect(api.cancelChatSpeech).toHaveBeenCalledWith(api.synthesizeChatSpeech.mock.calls[1][1]);
  expect(get(reading)).toBeNull();
});

it("shows the provider's sentence and continues at the same part", async () => {
  api.synthesizeChatSpeech.mockRejectedValueOnce("MCP tool failed: No speech server answers.");
  readAloud("voice", "t1", message);
  await vi.waitFor(() => expect(get(reading)).toMatchObject({ phase: "failed", index: 0, error: "No speech server answers." }));
  togglePause();
  await vi.waitFor(() => expect(phase()).toBe("playing"));
});

it("waits for another tap when the browser wants one, and says when it cannot play", async () => {
  FakeAudio.refuse = new DOMException("", "NotAllowedError");
  readAloud("voice", "t1", message);
  await vi.waitFor(() => expect(phase()).toBe("paused"));
  FakeAudio.refuse = new DOMException("", "NotSupportedError");
  togglePause();
  await vi.waitFor(() => expect(get(reading)?.error).toMatch(/refused to play/));
});

it("says so when a message has nothing to read", () => {
  readAloud("voice", "t1", { id: "m1", text: "```\nlet a;\n```" });
  expect(get(reading)).toMatchObject({ phase: "failed", count: 0, withoutCode: true });
  expect(api.synthesizeChatSpeech).not.toHaveBeenCalled();
});
