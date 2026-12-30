import { cleanup, fireEvent, render, screen } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { getChatImageInput, type ChatThread, type ChatImageInput } from "$lib/api";
import { removeAttachmentFromThread } from "$lib/stores/chatThreads";
import { imageUploads } from "$lib/stores/imageUploads";
import ComposerImages from "./ComposerImages.svelte";

vi.mock("$lib/api", () => ({ getChatImageInput: vi.fn(), cancelChatImageUpload: vi.fn(async () => undefined) }));
vi.mock("$lib/stores/chatThreads", () => ({ removeAttachmentFromThread: vi.fn(async () => undefined) }));
vi.mock("$lib/chat/images", () => ({ attachedImage: async () => "data:image/png;base64,AA==" }));

const image = { kind: "image", sha256: "a", name: "cat.png", mime_type: "image/png", byte_length: 1, width: 1, height: 1 };
const thread = (attachments: unknown[]) => ({ id: "thread", messages: [], draft_attachments: attachments }) as unknown as ChatThread;
const answer = (image_input: ChatImageInput["image_input"]) =>
  vi.mocked(getChatImageInput).mockResolvedValue({ model: "tiny", image_input });

describe("ComposerImages", () => {
  beforeEach(() => imageUploads.set([]));
  afterEach(cleanup);

  it("warns before sending when the model cannot read images", async () => {
    answer("unsupported");
    render(ComposerImages, { thread: thread([image]), modelKey: "a", blocked: false });
    expect((await screen.findByRole("alert")).textContent).toContain("tiny cannot read images");
  });

  it("asks again when another model is chosen", async () => {
    answer("unsupported");
    const view = render(ComposerImages, { thread: thread([image]), modelKey: "a", blocked: false });
    await screen.findByRole("alert");
    answer("supported");
    await view.rerender({ modelKey: "b" });
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("removes an image and dismisses a failed upload", async () => {
    answer("supported");
    imageUploads.set([
      { id: "u", threadId: "thread", name: "bad.png", dataUrl: null, progress: 0, error: "too large" },
      { id: "o", threadId: "other", name: "elsewhere.png", dataUrl: null, progress: 0, error: null },
    ]);
    render(ComposerImages, { thread: thread([image]), modelKey: "a", blocked: false });
    expect(screen.queryByText(/elsewhere/)).toBeNull();
    await fireEvent.click(screen.getByRole("button", { name: "Remove cat.png" }));
    expect(removeAttachmentFromThread).toHaveBeenCalledWith("thread", "a");
    await fireEvent.click(screen.getByRole("button", { name: "Dismiss bad.png" }));
    expect(screen.queryByText(/too large/)).toBeNull();
  });
});
