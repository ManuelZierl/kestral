/** How loud the microphone is, from 0 (silence) to 1. */
export type LevelListener = (level: number) => void;

const EVERY_MS = 100;
// Speech close to a microphone has an RMS of about 0.05 to 0.3.
const LOUD_RMS = 0.25;

/** Level at which a person speaking is told apart from a quiet room. */
export const SOUND = 0.06;

/**
 * Report the level of a microphone that is already open, until the returned
 * function is called. Nothing is recorded or sent. A webview that cannot
 * measure reports nothing; recording does not depend on this.
 */
export function watchLevel(stream: MediaStream, heard: LevelListener): () => void {
  if (typeof AudioContext === "undefined") return () => {};
  let context: AudioContext | undefined;
  let timer: ReturnType<typeof setInterval> | undefined;
  const stop = () => {
    clearInterval(timer);
    void context?.close().catch(() => {});
    context = undefined;
  };
  try {
    const opened = new AudioContext();
    context = opened;
    const analyser = opened.createAnalyser();
    analyser.fftSize = 2048;
    const samples = new Uint8Array(analyser.fftSize);
    opened.createMediaStreamSource(stream).connect(analyser);
    if (opened.state === "suspended") void opened.resume().catch(() => {});
    timer = setInterval(() => {
      // A suspended context reads as silence, which would be a false report.
      if (opened.state !== "running") return;
      analyser.getByteTimeDomainData(samples);
      let sum = 0;
      for (const sample of samples) sum += ((sample - 128) / 128) ** 2;
      heard(Math.min(1, Math.sqrt(sum / samples.length) / LOUD_RMS));
    }, EVERY_MS);
  } catch {
    stop();
  }
  return stop;
}
