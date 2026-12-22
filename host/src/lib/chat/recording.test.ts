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

it("names Opus for MP4 but hands providers the plain container type", async () => {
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
  const clip = await record(new AbortController().signal, stop => stop());
  expect(requested).toEqual(["audio/mp4;codecs=opus"]);
  expect(clip.mime_type).toBe("audio/mp4");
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
