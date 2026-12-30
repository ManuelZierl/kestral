import { describe, expect, it, vi } from "vitest";
import { getChatAttachment } from "$lib/api";
import { attachedImage, byteLength, fittedSize, forgetImages, rememberImage } from "./images";

vi.mock("$lib/api", () => ({ getChatAttachment: vi.fn() }));

describe("chat images", () => {
  it("scales only images that are too large and keeps their shape", () => {
    expect(fittedSize(800, 600)).toEqual({ width: 800, height: 600 });
    expect(fittedSize(4096, 1024)).toEqual({ width: 2048, height: 512 });
    expect(fittedSize(1, 9000)).toEqual({ width: 1, height: 2048 });
  });

  it("knows the size of the encoded file", () => {
    for (const text of ["a", "ab", "abc", "abcd"]) {
      expect(byteLength(`data:image/png;base64,${btoa(text)}`)).toBe(text.length);
    }
  });

  it("does not load an image it has just uploaded, and asks again after a failure", async () => {
    const get = vi.mocked(getChatAttachment);
    await rememberImage(`data:image/png;base64,${btoa("abc")}`);
    // SHA-256 of "abc".
    const sha = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
    expect(await attachedImage("thread", sha)).toContain("data:image/png");
    expect(get).not.toHaveBeenCalled();

    forgetImages();
    get.mockRejectedValueOnce(new Error("offline"));
    await expect(attachedImage("thread", sha)).rejects.toThrow("offline");
    get.mockResolvedValueOnce({ mime_type: "image/png", content_base64: "YWJj" });
    expect(await attachedImage("thread", sha)).toBe("data:image/png;base64,YWJj");
  });
});
