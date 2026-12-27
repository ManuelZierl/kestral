import { afterEach, expect, it, vi } from "vitest";
import { commentOperation } from "./commentOperation";
import { latestRead, latestRequest } from "./latestRead";

afterEach(() => { vi.useRealTimers(); });

it("coalesces overlapping reads and discards results after invalidation", async () => {
  const published: number[] = [];
  let count = 0;
  const reader = latestRead(async (current) => {
    const value = ++count;
    await Promise.resolve();
    if (current()) published.push(value);
  });
  const first = reader.load();
  await Promise.resolve();
  reader.load();
  reader.load();
  await first;
  expect(published).toEqual([2]);
  const last = reader.load();
  await Promise.resolve();
  reader.invalidate();
  await last;
  expect(published).toEqual([2]);
});

it("lets only the newest concurrent request publish, without queueing it", async () => {
  const request = latestRequest();
  const published: string[] = [];
  async function load(value: string, settle: Promise<void>) {
    const current = request.begin();
    await settle;
    if (current()) published.push(value);
  }
  let releaseOld!: () => void;
  const old = load("old", new Promise((resolve) => { releaseOld = resolve; }));
  await load("new", Promise.resolve());
  expect(published).toEqual(["new"]);
  releaseOld();
  await old;
  expect(published).toEqual(["new"]);
  const current = request.begin();
  request.invalidate();
  expect(current()).toBe(false);
});

it("ignores an abandoned comment reply and releases only the current writer on timeout", () => {
  vi.useFakeTimers();
  const fail = vi.fn();
  const write = commentOperation(fail);
  write.begin("first", "id", "A", () => true);
  write.begin("second", "id", "B", () => true);
  write.removed("first");
  expect(write.matches("first", "id")).toBe(false);
  expect(write.matches("second", "id")).toBe(true);
  vi.runAllTimers();
  expect(fail).toHaveBeenCalledExactlyOnceWith("B did not respond. Your comment was not saved.");
  expect(write.matches("second", "id")).toBe(false);
});
