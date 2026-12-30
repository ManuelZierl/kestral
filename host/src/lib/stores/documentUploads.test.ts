import { beforeEach, describe, expect, it, vi } from "vitest";
import { get } from "svelte/store";
import * as api from "$lib/api";
import { HostUnreachableError } from "$lib/commandError";
import { updateDraftAttachments } from "$lib/stores/chatThreads";
import { attachDocuments, dismissDocumentUpload, documentUploads, readingThreadIds, resetDocumentUploads } from "./documentUploads";

vi.mock("$lib/api", () => ({
  addChatDocument: vi.fn(),
  cancelChatDocument: vi.fn(),
  getChatDocumentProgress: vi.fn(),
  getChatThread: vi.fn(),
  listChatDocumentApps: vi.fn(),
  putChatDocumentPart: vi.fn(),
}));
vi.mock("$lib/stores/chatThreads", () => ({ updateDraftAttachments: vi.fn() }));

const host = vi.mocked(api);
const uploads = () => get(documentUploads);

describe("documentUploads", () => {
  beforeEach(() => {
    vi.resetAllMocks();
    vi.useRealTimers();
    resetDocumentUploads();
    host.listChatDocumentApps.mockResolvedValue([{ app_id: "documents", name: "Documents", allowed: true }]);
    host.cancelChatDocument.mockResolvedValue(undefined);
    host.addChatDocument.mockResolvedValue({} as never);
  });

  it("sends a file in ordered parts and then shows it in the draft", async () => {
    const content = new Uint8Array(900 * 1024).map((_, index) => index % 251);
    await attachDocuments("thread", [new File([content], "report.pdf")]);
    const parts = host.putChatDocumentPart.mock.calls.map(([, , part]) => part);
    expect(parts.map((part) => [part.offsetBytes, part.totalBytes])).toEqual([0, 384, 768].map((start) => [start * 1024, content.length]));
    const sent = parts.map((part) => atob(part.contentBase64)).join("");
    expect(sent.length).toBe(content.length);
    expect([...sent].every((letter, index) => letter.charCodeAt(0) === content[index])).toBe(true);
    expect(updateDraftAttachments).toHaveBeenCalledWith("thread", expect.any(Function));
    expect(uploads()).toEqual([]);
  });

  it("sends nothing without an app that may read it, and says where to fix that", async () => {
    host.listChatDocumentApps.mockResolvedValueOnce([]);
    host.listChatDocumentApps.mockResolvedValueOnce([{ app_id: "documents", name: "Documents", allowed: false }]);
    await attachDocuments("thread", [new File(["a"], "a.pdf"), new File(["b"], "b.pdf")]);
    expect(uploads().map((upload) => upload.remedy)).toEqual(["apps", "permissions"]);
    expect(host.putChatDocumentPart).not.toHaveBeenCalled();
    expect(get(readingThreadIds).size).toBe(0);
  });

  it("stops at once when cancelled and tells the host", async () => {
    let finish = () => {};
    host.addChatDocument.mockReturnValue(new Promise((_, reject) => { finish = () => reject(new Error("cancelled")); }));
    const attaching = attachDocuments("thread", [new File(["a"], "a.pdf")]);
    await vi.waitFor(() => expect(host.addChatDocument).toHaveBeenCalled());
    expect(get(readingThreadIds).has("thread")).toBe(true);
    dismissDocumentUpload(uploads()[0].id);
    expect(host.cancelChatDocument).toHaveBeenCalledOnce();
    finish();
    await attaching;
    expect(uploads()).toEqual([]);
  });

  it.each([[true, []], [false, ["The connection was lost and the document could not be attached. Attach it again."]]])(
    "follows the host after a lost connection (attached: %s)",
    async (attached, errors) => {
      host.addChatDocument.mockRejectedValue(new HostUnreachableError("gone"));
      host.getChatDocumentProgress.mockResolvedValue(null);
      host.getChatThread.mockImplementation(async () => ({
        draft_attachments: attached ? [{ kind: "document", document_id: uploads()[0].id }] : [],
      }) as never);
      await attachDocuments("thread", [new File(["a"], "a.pdf")]);
      expect(uploads().map((upload) => upload.error)).toEqual(errors);
    },
  );
});
