import { afterEach, expect, it, vi } from "vitest";
import { record } from "./recording";

class Recorder {
  static isTypeSupported(type: string): boolean { return type === "audio/webm"; }
  state = "inactive";
  onstop?: () => void;
  ondataavailable?: (event: {data: Blob}) => void;
  start() { this.state = "recording"; }
  stop() {
    this.state = "inactive";
    this.ondataavailable?.({ data: new Blob(["abc"]) });
    this.onstop?.();
  }
}

afterEach(() => vi.unstubAllGlobals());

it("rejects unsupported recording formats before requesting microphone access", async () => {
  const getUserMedia = vi.fn();
  vi.stubGlobal("navigator", { mediaDevices: { getUserMedia } });
  vi.stubGlobal("MediaRecorder", { isTypeSupported: () => false });
  await expect(record(new AbortController().signal, vi.fn())).rejects.toThrow("supported audio format");
  expect(getUserMedia).not.toHaveBeenCalled();
});

it("releases microphone tracks when cancelled during the permission prompt", async () => {
  const stop = vi.fn();
  const controller = new AbortController();
  vi.stubGlobal("MediaRecorder", Recorder);
  vi.stubGlobal("navigator", { mediaDevices: {
    getUserMedia: async () => ({ getTracks: () => [{ stop }] }),
  } });
  const started = vi.fn();
  const result = record(controller.signal, started);
  controller.abort();
  await expect(result).rejects.toMatchObject({ name: "AbortError" });
  expect(started).not.toHaveBeenCalled();
  expect(stop).toHaveBeenCalledOnce();
});

it("propagates microphone denial without starting capture", async () => {
  vi.stubGlobal("MediaRecorder", Recorder);
  vi.stubGlobal("navigator", { mediaDevices: {
    getUserMedia: async () => { throw new DOMException("Denied", "NotAllowedError"); },
  } });
  const started = vi.fn();
  await expect(record(new AbortController().signal, started)).rejects.toMatchObject({ name: "NotAllowedError" });
  expect(started).not.toHaveBeenCalled();
});

it("ends active capture and discards buffered data on cancellation", async () => {
  const stop = vi.fn();
  vi.stubGlobal("MediaRecorder", Recorder);
  vi.stubGlobal("navigator", { mediaDevices: {
    getUserMedia: async () => ({ getTracks: () => [{ stop }] }),
  } });
  const controller = new AbortController();
  await expect(record(controller.signal, () => controller.abort())).rejects.toMatchObject({ name: "AbortError" });
  expect(stop).toHaveBeenCalledOnce();
});

it("records WebKitGTK MP4 with Opus and a complete last fragment", async () => {
  const requested: string[] = [];
  class WebKitRecorder extends Recorder {
    static isTypeSupported(type: string): boolean { return type.startsWith("audio/mp4"); }
    constructor(_stream: unknown, options: { mimeType: string }) {
      super();
      requested.push(options.mimeType);
    }
  }
  vi.stubGlobal("MediaRecorder", WebKitRecorder);
  vi.stubGlobal("navigator", { mediaDevices: {
    getUserMedia: async () => ({ getTracks: () => [{ stop: vi.fn() }] }),
  } });
  vi.useFakeTimers();
  try {
    const stopped = vi.spyOn(WebKitRecorder.prototype, "stop");
    const result = record(new AbortController().signal, finish => finish());
    await vi.advanceTimersByTimeAsync(1_000);
    expect(stopped, "the last fragment is not complete yet").not.toHaveBeenCalled();
    await vi.advanceTimersByTimeAsync(500);
    const clip = await result;
    expect(requested).toEqual(["audio/mp4;codecs=opus"]);
    expect(clip.mime_type).toBe("audio/mp4");
  } finally {
    vi.useRealTimers();
  }
});

it("drops the fragment header WebKitGTK repeats before the last fragment", async () => {
  const box = (type: string, ...content: number[]) => [0, 0, 0, 8 + content.length, ...new TextEncoder().encode(type), ...content];
  const start = [...box("ftyp", 1), ...box("moof", 2), ...box("mdat", 3)];
  const end = [...box("moof", 5), ...box("mdat", 6)];
  class WebKitRecorder extends Recorder {
    static isTypeSupported(type: string): boolean { return type.startsWith("audio/mp4"); }
    override stop() {
      this.state = "inactive";
      this.ondataavailable?.({ data: new Blob([Uint8Array.from([...start, ...box("moof", 4), ...end])]) });
      this.onstop?.();
    }
  }
  vi.stubGlobal("MediaRecorder", WebKitRecorder);
  vi.stubGlobal("navigator", { mediaDevices: {
    getUserMedia: async () => ({ getTracks: () => [{ stop: vi.fn() }] }),
  } });
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  try {
    const result = record(new AbortController().signal, finish => finish());
    await vi.advanceTimersByTimeAsync(1_500);
    const { audio_base64 } = await result;
    expect([...atob(audio_base64)].map(char => char.charCodeAt(0))).toEqual([...start, ...end]);
  } finally {
    vi.useRealTimers();
  }
});

it("asks the shell for access after the format check and before opening the microphone", async () => {
  const order: string[] = [];
  vi.stubGlobal("MediaRecorder", Recorder);
  vi.stubGlobal("navigator", { mediaDevices: {
    getUserMedia: async () => { order.push("microphone"); return { getTracks: () => [{ stop: vi.fn() }] }; },
  } });
  await record(new AbortController().signal, stop => stop(), async () => { order.push("access"); });
  expect(order).toEqual(["access", "microphone"]);
});
