import { cancelChatSpeech, synthesizeChatSpeech } from "$lib/api";
import { speakable, type Speakable } from "$lib/chat/speakable";
import { get, writable } from "svelte/store";

export const SPEECH_RATES = [0.75, 1, 1.25, 1.5, 1.75, 2];
const RATE_KEY = "kestral.speech-rate";
// iOS lets a page play sound later only on an element that a tap started.
const SILENCE =
  "UklGRnQAAABXQVZFZm10IBAAAAABAAEAQB8AAEAfAAABAAgAZGF0YVAAAACAgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgA==";

export interface Reading {
  threadId: string;
  messageId: string;
  /** The part that is heard now, from 0. */
  index: number;
  count: number;
  phase: "loading" | "playing" | "paused" | "failed";
  error: string | null;
  without: Speakable["without"];
}

/** The one message that is read aloud. */
export const reading = writable<Reading | null>(null);
export const speechRate = writable(savedRate());

interface Session {
  provider: string;
  parts: string[];
  sample: string;
  audio: HTMLAudioElement;
  /** Audio of the current part and the next, by part. */
  prepared: Map<number, { requestId: string; url: Promise<string>; done: boolean }>;
  /** The part the player holds; the silent start is none. */
  loaded: number | null;
}
let session: Session | null = null;

function savedRate(): number {
  try {
    const rate = Number(localStorage.getItem(RATE_KEY));
    return SPEECH_RATES.includes(rate) ? rate : 1;
  } catch {
    return 1;
  }
}

/** Call it directly from a click. */
export function readAloud(provider: string, threadId: string, message: { id: string; text: string }) {
  stopReading();
  const { parts, sample, without } = speakable(message.text);
  const audio = new Audio();
  const current: Session = { provider, parts, sample, audio, prepared: new Map(), loaded: null };
  session = current;
  reading.set({
    threadId, messageId: message.id, index: 0, count: parts.length, without,
    phase: parts.length ? "loading" : "failed",
    error: parts.length ? null : "This message has no text to read aloud.",
  });
  if (!parts.length) return;

  const heard = () => session === current && current.loaded === get(reading)?.index;
  audio.addEventListener("ended", () => {
    if (!heard()) return;
    const next = current.loaded! + 1;
    if (next < parts.length) void play(current, next);
    else stopReading();
  });
  // The system pauses too, for a call or when headphones are unplugged.
  audio.addEventListener("pause", () => {
    if (heard() && !audio.ended) change({ phase: "paused" });
  });
  audio.addEventListener("playing", () => {
    if (heard()) change({ phase: "playing" });
  });
  audio.src = objectUrl("audio/wav", SILENCE);
  void audio.play().catch(() => undefined);
  if ("mediaSession" in navigator) {
    navigator.mediaSession.setActionHandler("play", togglePause);
    navigator.mediaSession.setActionHandler("pause", togglePause);
    navigator.mediaSession.setActionHandler("stop", stopReading);
  }
  void play(current, 0);
}

export function stopReading() {
  const ended = session;
  session = null;
  reading.set(null);
  if (!ended) return;
  ended.audio.pause();
  URL.revokeObjectURL(ended.audio.src);
  for (const index of ended.prepared.keys()) forget(ended, index);
  ended.audio.removeAttribute("src");
}

export function togglePause() {
  const now = get(reading);
  if (!session || !now) return;
  if (now.phase === "failed") void play(session, now.index);
  else if (now.phase === "paused") {
    if (session.loaded === now.index) void start(session);
    else change({ phase: "loading" });
  } else {
    // A part that is still being prepared then waits for the owner.
    change({ phase: "paused" });
    session.audio.pause();
  }
}

export function readFrom(index: number) {
  if (session && index >= 0 && index < session.parts.length) void play(session, index);
}

export function setSpeechRate(rate: number) {
  speechRate.set(rate);
  try {
    localStorage.setItem(RATE_KEY, String(rate));
  } catch {
    // It then holds until the page is closed.
  }
  if (session) session.audio.playbackRate = rate;
}

function change(update: Partial<Reading>) {
  reading.update((now) => (now ? { ...now, ...update } : now));
}

async function play(current: Session, index: number) {
  current.audio.pause();
  current.loaded = null;
  for (const known of [...current.prepared.keys()]) {
    if (known !== index && known !== index + 1) forget(current, known);
  }
  change({ index, phase: "loading", error: null });
  const isWanted = () => session === current && get(reading)?.index === index;
  try {
    const url = await prepare(current, index);
    if (!isWanted()) return;
    URL.revokeObjectURL(current.audio.src);
    current.audio.src = url;
    current.loaded = index;
    if (get(reading)?.phase === "loading") await start(current);
    if (isWanted() && index + 1 < current.parts.length) prepare(current, index + 1).catch(() => undefined);
  } catch (error) {
    if (!isWanted()) return;
    forget(current, index);
    change({ phase: "failed", error: explain(error) });
  }
}

async function start(current: Session) {
  // A new source resets the rate to the default one.
  current.audio.defaultPlaybackRate = get(speechRate);
  current.audio.playbackRate = get(speechRate);
  try {
    await current.audio.play();
  } catch (error) {
    if (session !== current) return;
    const name = error instanceof DOMException ? error.name : "";
    // The browser wants another tap, or the owner paused meanwhile.
    if (name === "NotAllowedError" || name === "AbortError") change({ phase: "paused" });
    else {
      current.loaded = null;
      change({ phase: "failed", error: "This browser refused to play the audio. Behind your own web server, its content policy must allow media-src blob:." });
    }
  }
}

function prepare(current: Session, index: number): Promise<string> {
  const known = current.prepared.get(index);
  if (known) return known.url;
  const requestId = crypto.randomUUID();
  const entry = { requestId, done: false, url: Promise.resolve("") };
  entry.url = synthesizeChatSpeech(current.provider, requestId, { text: current.parts[index], sample: current.sample })
    .then(({ mime_type, audio_base64 }) => objectUrl(mime_type, audio_base64))
    .finally(() => { entry.done = true; });
  current.prepared.set(index, entry);
  entry.url.catch(() => {
    if (current.prepared.get(index) === entry) current.prepared.delete(index);
  });
  return entry.url;
}

function forget(current: Session, index: number) {
  const entry = current.prepared.get(index);
  current.prepared.delete(index);
  if (!entry) return;
  if (!entry.done) void cancelChatSpeech(entry.requestId).catch(() => undefined);
  void entry.url.then((url) => URL.revokeObjectURL(url), () => undefined);
}

function objectUrl(type: string, base64: string): string {
  return URL.createObjectURL(new Blob([Uint8Array.from(atob(base64), (letter) => letter.charCodeAt(0))], { type }));
}

/** The provider's own sentence, without the layers that carried it. */
function explain(error: unknown): string {
  return String(error).replace(/^Error: /, "").replace(/^.*?MCP tool failed: /, "");
}
