import { get } from "svelte/store";
import { reading, stopReading, togglePause } from "$lib/stores/readAloud";
import { watchLevel } from "./microphoneLevel";
import { recordClip, type Clip, type Microphone } from "./recording";
import { TURN_END_MS, turnDetector, type TurnDetector } from "./voiceTurns";

/** Nobody spoke for this long: the microphone closes. */
export const SILENCE_LIMIT_MS = 60_000;
/** Silence is recorded in pieces this long, and each piece is dropped. */
const PIECE_MS = 5_000;
/** This much sound counts as speech. */
const SPEECH_MS = 250;
/** A reply is only interrupted by a longer sound, because it can hear itself. */
const INTERRUPTION_MS = 350;
/** After a reply is paused, its last sound may still come from the speaker. */
const ECHO_MS = 400;
/** How long someone who interrupts has to go on speaking. */
const CONFIRM_MS = 1_500;
const MAX_FALSE_INTERRUPTIONS = 2;

export type VoicePhase = "listening" | "hearing" | "transcribing" | "answering";

export interface VoiceSteps {
  transcribe: (clip: Clip) => Promise<string>;
  /** Sends the words as an ordinary message. False when no reply can be continued. */
  answer: (text: string) => Promise<boolean>;
  phase: (phase: VoicePhase) => void;
  note: (note: string) => void;
}

/** What the owner can do to the turn that is being recorded. */
export interface VoiceControl {
  sendNow?: () => void;
}

interface Conversation {
  microphone: Microphone;
  steps: VoiceSteps;
  control: VoiceControl;
  signal: AbortSignal;
  detector: TurnDetector;
  falseInterruptions: number;
}

/**
 * Takes turns until the signal ends it: record one utterance, send it, listen
 * again while the reply is read aloud. Returns why it ended by itself.
 */
export async function converse(
  microphone: Microphone,
  steps: VoiceSteps,
  control: VoiceControl,
  signal: AbortSignal,
): Promise<string> {
  const talk: Conversation = {
    microphone, steps, control, signal, detector: turnDetector(Date.now()), falseInterruptions: 0,
  };
  let failures = 0;
  while (true) {
    steps.phase("listening");
    listen(microphone, true);
    const clip = await nextTurn(talk);
    if (!clip) return "Ended after a minute without speech.";
    // Nothing is heard while Kestral works on a turn, so talk in the room or
    // an answer to an approval prompt never becomes a message.
    listen(microphone, false);
    steps.phase("transcribing");
    let text: string;
    try {
      text = await steps.transcribe(clip);
      signal.throwIfAborted();
      failures = 0;
      steps.note("");
    } catch (error) {
      signal.throwIfAborted();
      if (++failures > 1) throw error;
      steps.note("That could not be understood. Please say it again.");
      continue;
    }
    steps.phase("answering");
    const answered = await steps.answer(text);
    signal.throwIfAborted();
    if (!answered) return "Ended because there is no complete reply. See the chat.";
  }
}

function listen({ stream }: Microphone, on: boolean) {
  for (const track of stream.getAudioTracks()) track.enabled = on;
}

/** The next thing the owner says, or null after a long silence. */
async function nextTurn(talk: Conversation): Promise<Clip | null> {
  let quietSince = Date.now();
  while (true) {
    const heard = await recordPiece(talk);
    if (heard.clip) return heard.clip;
    if (heard.active) quietSince = Date.now();
    else if (Date.now() - quietSince >= SILENCE_LIMIT_MS) return null;
  }
}

/** Record until an utterance ends. A piece without speech is dropped and says whether a reply was heard. */
async function recordPiece(talk: Conversation): Promise<{ clip?: Clip; active: boolean }> {
  const { microphone, steps, control, signal, detector } = talk;
  const piece = new AbortController();
  const end = () => piece.abort();
  signal.addEventListener("abort", end, { once: true });
  let unwatch: (() => void) | undefined;
  let speaking = false;
  let active = false;
  try {
    const clip = await recordClip(microphone, piece.signal, (finish) => {
      const started = Date.now();
      let pausedAt: number | null = null;
      const speak = () => {
        speaking = true;
        steps.phase("hearing");
        control.sendNow = finish;
      };
      unwatch = watchLevel(microphone.stream, (level) => {
        const now = Date.now();
        detector.hear(level, now);
        if (speaking) {
          if (detector.quietFor(now) >= TURN_END_MS) finish();
          return;
        }
        const phase = get(reading)?.phase;
        if (pausedAt !== null) {
          if (phase !== "paused") pausedAt = null; // The owner used the controls.
          else if (now - pausedAt > ECHO_MS && detector.loudWithin(now - pausedAt - ECHO_MS, now) >= SPEECH_MS) {
            stopReading();
            speak();
          } else if (now - pausedAt > CONFIRM_MS) {
            pausedAt = null;
            if (++talk.falseInterruptions === MAX_FALSE_INTERRUPTIONS) {
              steps.note("The reply kept interrupting itself, so press Stop to speak. Headphones avoid this.");
            }
            togglePause();
          }
          return;
        }
        if (phase === "playing" || phase === "loading") {
          active = true;
          if (phase === "playing" && talk.falseInterruptions < MAX_FALSE_INTERRUPTIONS
            && detector.loudWithin(600, now) >= INTERRUPTION_MS) {
            pausedAt = now;
            togglePause();
          } else if (now - started >= PIECE_MS && detector.quietFor(now) > 600) piece.abort();
          return;
        }
        if (detector.loudWithin(500, now) >= SPEECH_MS) speak();
        else if (now - started >= PIECE_MS && detector.quietFor(now) > 500) piece.abort();
      });
    });
    return speaking ? { clip, active } : { active };
  } catch (error) {
    signal.throwIfAborted();
    if (piece.signal.aborted) return { active };
    throw error;
  } finally {
    control.sendNow = undefined;
    unwatch?.();
    signal.removeEventListener("abort", end);
  }
}
