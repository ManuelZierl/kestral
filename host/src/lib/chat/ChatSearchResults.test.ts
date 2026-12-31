import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { ChatSearchMatch } from "$lib/api";

const searchChats = vi.hoisted(() => vi.fn());
vi.mock("$lib/api", async (original) => ({ ...(await original<object>()), searchChats }));

import { chatThreads } from "$lib/stores/chatThreads";
import { identities } from "$lib/stores/identities";
import ChatSearchResults from "./ChatSearchResults.svelte";

const at = "2026-03-04T10:00:00+00:00";
const match = (id: string, thread = "one"): ChatSearchMatch => ({
  thread_id: thread,
  role: "assistant",
  position: { created_at: at, message_id: id },
  snippet: [{ text: "The **long** `", matched: false }, { text: "Straße", matched: true }, { text: "` ends", matched: false }],
});
const thread = (id: string, title: string) => ({ id, title, created_at: at, updated_at: at, message_count: 2, identity_id: null });

beforeEach(() => {
  searchChats.mockReset();
  chatThreads.set([thread("one", "Roads"), thread("two", "Bridges")]);
  identities.set([]);
});
afterEach(cleanup);

it("waits for a pause in typing and opens a found message", async () => {
  searchChats.mockResolvedValue({ matches: [match("m1")], next: null });
  const onOpen = vi.fn();
  const { rerender } = render(ChatSearchResults, { query: "str", onOpen });
  await rerender({ query: "strasse", onOpen });
  const result = await screen.findByRole("button", { name: /Roads/ });
  expect(searchChats).toHaveBeenCalledTimes(1);
  expect(searchChats.mock.calls[0][0]).toEqual({ query: "strasse", from: null, until: null, identity: { kind: "any" }, after: null });
  expect(result.querySelector(".snippet")!.textContent!.trim()).toBe("The long Straße ends");
  expect(result.querySelector("mark")!.textContent).toBe("Straße");
  await fireEvent.click(result);
  expect(onOpen).toHaveBeenCalledWith(match("m1"));
});

it("loads more, and drops the messages of a deleted chat", async () => {
  const next = { created_at: at, message_id: "m1" };
  searchChats.mockResolvedValueOnce({ matches: [match("m1")], next }).mockResolvedValueOnce({ matches: [match("m2", "two")], next: null });
  render(ChatSearchResults, { query: "strasse", onOpen: vi.fn() });
  await fireEvent.click(await screen.findByRole("button", { name: "Show more" }));
  await screen.findByRole("button", { name: /Bridges/ });
  expect(searchChats.mock.calls[1][0].after).toEqual(next);
  expect(screen.queryByRole("button", { name: "Show more" })).toBeNull();
  chatThreads.set([thread("one", "Roads")]);
  await waitFor(() => expect(screen.queryByRole("button", { name: /Bridges/ })).toBeNull());
  expect(screen.getByRole("status").textContent).toContain("1 message found");
});

it("limits the search to days and an identity", async () => {
  searchChats.mockResolvedValue({ matches: [], next: null });
  identities.set([{ id: "identity.work", display_name: "Work" }] as never);
  render(ChatSearchResults, { query: "strasse", onOpen: vi.fn() });
  expect(await screen.findByText("No message matches.")).toBeTruthy();
  await fireEvent.change(screen.getByLabelText("Identity"), { target: { value: "identity:identity.work" } });
  await fireEvent.change(screen.getByLabelText("Time"), { target: { value: "dates" } });
  await fireEvent.input(screen.getByLabelText("From"), { target: { value: "2026-03-01" } });
  await fireEvent.input(screen.getByLabelText("To"), { target: { value: "2026-03-31" } });
  await waitFor(() => expect(searchChats).toHaveBeenLastCalledWith({
    query: "strasse",
    from: new Date(2026, 2, 1).toISOString(),
    until: new Date(2026, 3, 1).toISOString(),
    identity: { kind: "only", identity_id: "identity.work" },
    after: null,
  }));
});

it("says why a search failed and lets the reader repeat it", async () => {
  searchChats.mockRejectedValueOnce("the host is away").mockResolvedValue({ matches: [match("m1")], next: null });
  render(ChatSearchResults, { query: "strasse", onOpen: vi.fn() });
  expect((await screen.findByRole("alert")).textContent).toBe("the host is away");
  await fireEvent.click(screen.getByRole("button", { name: "Try again" }));
  expect(await screen.findByRole("button", { name: /Roads/ })).toBeTruthy();
});
