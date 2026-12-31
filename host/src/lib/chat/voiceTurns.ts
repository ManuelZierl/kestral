import { SOUND } from "./microphoneLevel";

/** A pause this long ends what the owner is saying. */
export const TURN_END_MS = 1_300;

export interface TurnDetector {
  /** Feed one level, measured at `now` in ms. */
  hear(level: number, now: number): void;
  /** Loud moments within the last `ms`. */
  loudWithin(ms: number, now: number): number;
  /** Time since the last loud moment. */
  quietFor(now: number): number;
}

/**
 * Tells speech from the room by loudness alone. The room's own level is learned
 * from its quietest moments, so a fan does not count as speech.
 */
export function turnDetector(startedAt: number): TurnDetector {
  let room = Infinity;
  let loud: number[] = [];
  let lastLoud = startedAt;
  return {
    hear(level, now) {
      // A microphone that was off reads as exactly nothing, which is no room.
      if (level === 0) return;
      // Down at once, up within a few seconds: speech has gaps, noise has none.
      room = level < room ? level : room + (level - room) * 0.03;
      if (level < Math.max(SOUND, room * 2.5)) return;
      lastLoud = now;
      loud = [...loud.filter(at => now - at < 5_000), now];
    },
    loudWithin: (ms, now) => loud.filter(at => now - at < ms).length,
    quietFor: now => now - lastLoud,
  };
}
