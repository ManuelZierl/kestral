import { afterEach, expect, it, vi } from "vitest";

const confirm = vi.fn();
vi.mock("@tauri-apps/plugin-dialog", () => ({ confirm }));
const { confirmAction } = await import("./confirmAction");

afterEach(() => {
  vi.unstubAllGlobals();
  confirm.mockReset();
});

it("asks through the browser", async () => {
  const ask = vi.fn(() => false);
  vi.stubGlobal("confirm", ask);
  expect(await confirmAction("Delete it?")).toBe(false);
  expect(ask).toHaveBeenCalledWith("Delete it?");
});

it("asks through the native dialog in the desktop app, where window.confirm never asks", async () => {
  vi.stubGlobal("__TAURI_INTERNALS__", {});
  vi.stubGlobal("confirm", () => Promise.reject(new Error("not registered")));
  confirm.mockResolvedValue(false);
  expect(await confirmAction("Delete it?")).toBe(false);
  confirm.mockResolvedValue(true);
  expect(await confirmAction("Delete it?")).toBe(true);
});
