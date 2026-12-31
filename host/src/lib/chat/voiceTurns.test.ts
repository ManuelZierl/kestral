import { expect, it } from "vitest";
import { TURN_END_MS, turnDetector } from "./voiceTurns";

/** Feeds one level every 100 ms and returns the detector with its time. */
function hear(levels: number[]) {
  const detector = turnDetector(0);
  let now = 0;
  for (const level of levels) detector.hear(level, (now += 100));
  return { detector, now };
}
const times = (count: number, level: number) => Array.from({ length: count }, () => level);

it("hears speech above a quiet room and its end", () => {
  const { detector, now } = hear([...times(10, 0.01), 0.3, 0.2, 0.4]);
  expect(detector.loudWithin(500, now)).toBe(300);
  expect(detector.quietFor(now)).toBe(0);
  detector.hear(0.01, now + TURN_END_MS);
  expect(detector.quietFor(now + TURN_END_MS)).toBe(TURN_END_MS);
});

it("does not take a steady fan for speech, but hears a voice above it", () => {
  const { detector, now } = hear(times(20, 0.15));
  expect(detector.loudWithin(2_000, now)).toBe(0);
  detector.hear(0.6, now + 100);
  expect(detector.loudWithin(200, now + 100)).toBe(100);
});

it("gets used to a noise that starts during the conversation", () => {
  const { detector, now } = hear([...times(10, 0.02), ...times(60, 0.2)]);
  expect(detector.quietFor(now)).toBeGreaterThan(1_000);
});

it("keeps hearing a long answer, because speech has gaps", () => {
  const { detector, now } = hear(Array.from({ length: 300 }, (_, i) => (i % 6 === 5 ? 0.02 : 0.3)));
  expect(detector.quietFor(now)).toBeLessThan(200);
});

it("learns nothing from a microphone that was just switched on", () => {
  const { detector, now } = hear([...times(10, 0.15), ...times(10, 0), ...times(5, 0.15)]);
  expect(detector.loudWithin(5_000, now)).toBe(0);
});

it("measures the same speech on a busy device, but does not guess what it missed", () => {
  const detector = turnDetector(0);
  detector.hear(0.01, 200);
  for (const now of [400, 600, 800]) detector.hear(0.3, now);
  expect(detector.loudWithin(600, 800)).toBe(600);
  detector.hear(0.3, 5_800);
  expect(detector.loudWithin(600, 5_800)).toBe(200);
});

it("hears the first words in a room that noise suppression makes silent", () => {
  // Levels that Chrome measured.
  const { detector, now } = hear([...times(20, 0), 0.4, 1, 0.28, 0.35, 1]);
  expect(detector.loudWithin(500, now)).toBe(500);
});
