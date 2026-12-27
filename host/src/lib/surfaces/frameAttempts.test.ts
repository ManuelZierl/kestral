import { afterEach, expect, it, vi } from "vitest";
import { frameAttempts } from "./frameAttempts";

afterEach(() => { vi.useRealTimers(); });

it("drops scheduled and late retries after a newer open or teardown", () => {
  vi.useFakeTimers();
  const attempts = frameAttempts();
  const start = vi.fn();
  const first = attempts.begin();
  first.retry(10, start);
  const second = attempts.begin();
  first.retry(10, start);
  vi.runAllTimers();
  expect(start).not.toHaveBeenCalled();
  second.retry(10, start);
  attempts.invalidate();
  vi.runAllTimers();
  expect(second.stale()).toBe(true);
  expect(start).not.toHaveBeenCalled();
});
