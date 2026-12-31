import { fireEvent, render, screen } from "@testing-library/svelte";
import { afterEach, describe, expect, it, vi } from "vitest";

vi.mock("$lib/api", () => ({ cancelChatAudio: vi.fn(async () => {}), transcribeChatAudio: vi.fn() }));
vi.mock("./recording", async (original) => ({
  ...(await original<typeof import("./recording")>()),
  record: vi.fn((_signal: AbortSignal, started: (stop: () => void) => void) => {
    started(() => {});
    return new Promise(() => {});
  }),
}));

import type { CapabilityUseView } from "$lib/api";
import Dictation from "./Dictation.svelte";
import { record } from "./recording";

const providers = [{ provider_app_id: "dictation", provider_display_name: "Local Dictation" }] as CapabilityUseView[];

afterEach(() => vi.useRealTimers());

describe("Dictation", () => {
  it("preselects the only provider and shows how long it has been recording", async () => {
    vi.useFakeTimers();
    render(Dictation, { providers, insert: () => {} });
    expect((screen.getByLabelText("Speech provider") as HTMLSelectElement).value).toBe("dictation");

    await fireEvent.click(screen.getByRole("button", { name: "Dictate" }));
    await vi.advanceTimersByTimeAsync(65_000);
    expect(screen.getByText(/1:05/)).toBeTruthy();
  });

  it.each([
    [new DOMException("Requested device not found", "NotFoundError"), "No microphone was found. Connect one and try again."],
    [new DOMException("Could not start audio source", "NotReadableError"),
      "The microphone could not be used. Close other programs that use it, then try again."],
    [new Error("The microphone returned an empty recording."), "The microphone returned an empty recording."],
  ])("explains %s in a plain sentence", async (error, sentence) => {
    vi.mocked(record).mockRejectedValueOnce(error);
    render(Dictation, { providers, insert: () => {} });
    await fireEvent.click(screen.getByRole("button", { name: "Dictate" }));
    expect((await screen.findByRole("alert")).textContent).toBe(sentence);
    // The browser's own words stay available on demand.
    expect(document.querySelector("details") !== null).toBe(error instanceof DOMException);
  });
});
