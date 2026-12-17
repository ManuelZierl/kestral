import { afterEach, expect, it, vi } from "vitest";
import { record } from "./recording";

class Recorder {
  static isTypeSupported(type: string) { return type === "audio/webm"; }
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
