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

it("hands WebKitGTK recordings to providers as Ogg", async () => {
  const box = (type: string, ...body: number[]) => [0, 0, 0, 8 + body.length, ...new TextEncoder().encode(type), ...body];
  const mp4 = [
    ...box("moof", ...box("traf", ...box("tfhd", 0, 0, 0, 0x10, 0, 0, 0, 1, 0, 0, 0, 2), ...box("trun", 0, 0, 0, 0, 0, 0, 0, 1))),
    ...box("mdat", 0xfc, 7),
  ];
  class WebKitRecorder extends Recorder {
    static isTypeSupported(type: string): boolean { return type.startsWith("audio/mp4"); }
    override stop() {
      this.state = "inactive";
      this.ondataavailable?.({ data: new Blob([Uint8Array.from(mp4)]) });
      this.onstop?.();
    }
  }
  vi.stubGlobal("MediaRecorder", WebKitRecorder);
  vi.stubGlobal("navigator", { mediaDevices: {
    getUserMedia: async () => ({ getTracks: () => [{ stop: vi.fn() }] }),
  } });
  const clip = await record(new AbortController().signal, finish => finish());
  expect(clip.mime_type).toBe("audio/ogg");
  expect(atob(clip.audio_base64)).toMatch(/^OggS[^]*OpusHead[^]*OpusTags/);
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
