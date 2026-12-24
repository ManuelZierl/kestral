import { fireEvent, render, screen } from "@testing-library/svelte";
import { afterEach, describe, expect, it, vi } from "vitest";

vi.mock("$lib/api", () => ({ cancelChatAudio: vi.fn(async () => {}), transcribeChatAudio: vi.fn() }));
vi.mock("./recording", () => ({
  record: vi.fn((_signal: AbortSignal, started: (stop: () => void) => void) => {
    started(() => {});
    return new Promise(() => {});
  }),
}));

import type { CapabilityUseView } from "$lib/api";
import Dictation from "./Dictation.svelte";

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
});
