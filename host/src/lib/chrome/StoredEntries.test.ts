import { render, screen, waitFor } from "@testing-library/svelte";
import { beforeEach, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({ describe: vi.fn() }));
vi.mock("$lib/api", async (importOriginal) => ({
  ...(await importOriginal<typeof import("$lib/api")>()),
  getAppDataEntry: mocks.describe,
}));

import StoredEntries from "$lib/chrome/StoredEntries.svelte";

const appName = (id: string) => (id === "com.example.review" ? "Daily Review" : undefined);
const task = (key: string) => `app-data:com.example.review:tasks:record:${key}`;
const field = (name: string, value: string, truncated = false) => ({ name, value, truncated });
const found = (fields: ReturnType<typeof field>[], omitted = 0, content_bytes: number | null = null) =>
  ({ state: "found", fields, omitted, content_bytes });

beforeEach(() => mocks.describe.mockReset());

it("quotes the fields of one entry and says that the app stored them", async () => {
  mocks.describe.mockResolvedValue(found([field("done", "no"), field("title", "Buy milk"), field("note", "")], 2));
  render(StoredEntries, { ids: [task("a"), task("a"), "resource-1", "app-data:com.example.review:tasks"], appName });

  const entry = await screen.findByRole("region", { name: "Content of: One entry in tasks saved by Daily Review" });
  await screen.findByText("Buy milk");
  expect(entry.textContent).toContain("as the app stored it");
  expect(entry.textContent).toContain("(blank)");
  expect(entry.textContent).toContain("2 more fields are not shown.");
  expect(mocks.describe).toHaveBeenCalledExactlyOnceWith(task("a"));
});

it("shows markup as text, marks a shortened value and names unseen content", async () => {
  mocks.describe.mockResolvedValue(found([field("title", "<img src=x onerror=alert(1)>", true)], 0, 2048));
  const { container } = render(StoredEntries, { ids: ["app-data:com.example.review:scenes:document:b"], appName });

  expect((await screen.findByText(/<img src=x/)).textContent).toContain("… (shortened)");
  expect(container.querySelector("img")).toBeNull();
  expect(container.textContent).toContain("content of 2 KB, which is not shown");
});

it("says that an entry is missing, or cannot be read and tries again", async () => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  try {
    mocks.describe.mockImplementation(async (id: string) =>
      id === task("gone") ? { state: "missing" } : Promise.reject(new Error("offline")));
    const { container } = render(StoredEntries, { ids: [task("gone"), task("busy")], appName });
    await waitFor(() => expect(container.textContent).toContain("does not exist now"));
    await waitFor(() => expect(container.textContent).toContain("Kestral cannot read"));

    mocks.describe.mockResolvedValue(found([field("title", "Buy milk")]));
    await vi.advanceTimersByTimeAsync(1_000);
    await waitFor(() => expect(container.textContent).toContain("Buy milk"));
    expect(container.textContent).not.toContain("cannot read");
  } finally {
    vi.useRealTimers();
  }
});

it("reads at most three entries and counts the rest", async () => {
  mocks.describe.mockResolvedValue({ state: "missing" });
  const { container } = render(StoredEntries, { ids: ["a", "b", "c", "d", "e"].map(task), appName });
  expect(container.textContent).toContain("The content of 2 more entries is not shown.");
  await waitFor(() => expect(mocks.describe).toHaveBeenCalledTimes(3));
});
