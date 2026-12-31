import { SOUND } from "./microphoneLevel";

/** A pause this long ends what the owner is saying. */
export const TURN_END_MS = 1_300;
/** One level stands for at most this much sound, however long the device paused. */
const LEVEL_MS = 200;
/** Speech is this much louder than the room. */
const ABOVE_ROOM = 2.5;
/** A microphone that was just switched on reads as nothing for less than this. */
const SWITCH_ON_MS = 1_000;

export interface TurnDetector {
  /** Feed one level, measured at `now` in ms. */
  hear(level: number, now: number): void;
  /** How many of the last `ms` were loud. A busy device measures less often, so this is time and not a count. */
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
  let loud: { at: number; ms: number }[] = [];
  let measured = startedAt;
  let nothingMs = 0;
  let lastLoud = startedAt;
  return {
    hear(level, now) {
      const ms = Math.min(LEVEL_MS, now - measured);
      measured = now;
      // Noise suppression makes a quiet room read as exactly nothing, too.
      if (level === 0) {
        nothingMs += ms;
        if (nothingMs > SWITCH_ON_MS) room = Math.min(room, SOUND / ABOVE_ROOM);
        return;
      }
      nothingMs = 0;
      // Down at once, up within a few seconds: speech has gaps, noise has none.
      room = level < room ? level : room + (level - room) * 0.03;
      if (level < Math.max(SOUND, room * ABOVE_ROOM)) return;
      lastLoud = now;
      loud = [...loud.filter(({ at }) => now - at < 5_000), { at: now, ms }];
    },
    loudWithin: (within, now) => loud.reduce((sum, { at, ms }) => (now - at < within ? sum + ms : sum), 0),
    quietFor: now => now - lastLoud,
  };
}
