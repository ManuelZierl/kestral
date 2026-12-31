import { opusMp4ToOgg } from "./opusInMp4";

const MAX_BYTES = 720_000;
const MAX_MS = 120_000;

// Most preferred first. Opus is named explicitly because WebKitGTK advertises
// plain audio/mp4, then records an empty AAC file; its Opus packets are intact.
// Safari releases without WebM record AAC through the plain audio/mp4 entry.
const WEBKITGTK_FORMAT = "audio/mp4;codecs=opus";
const FORMATS = [
  "audio/webm;codecs=opus",
  "audio/webm",
  WEBKITGTK_FORMAT,
  "audio/mp4",
  "audio/ogg;codecs=opus",
  "audio/ogg",
];

// WebKitGTK writes one-second fragments and often drops the unfinished last one,
// and with it the final words. Recording on a little completes that fragment.
const WEBKITGTK_TAIL_MS = 1_200;

export interface Clip {
  audio_base64: string;
  mime_type: string;
}

/** The open microphone, and how this browser can record it. */
export interface Microphone {
  stream: MediaStream;
  format: string;
}

export function closeMicrophone({ stream }: Microphone) {
  stream.getTracks().forEach(track => track.stop());
}

export async function openMicrophone(signal: AbortSignal, requestAccess?: () => Promise<void>): Promise<Microphone> {
  if (!navigator.mediaDevices?.getUserMedia || typeof MediaRecorder === "undefined") {
    throw new Error("Microphone recording needs a supported browser and secure connection.");
  }
  const format = FORMATS.find(type => MediaRecorder.isTypeSupported(type));
  if (!format) {
    // WebKitGTK offers nothing without this optional GStreamer package.
    const hint = /X11; .*Linux/.test(navigator.userAgent)
      ? " On Linux, install the GStreamer \"bad\" plugins (gstreamer1.0-plugins-bad) and restart." : "";
    throw new Error(`This browser or webview cannot record a supported audio format (WebM, MP4 or Ogg).${hint}`);
  }
  signal.throwIfAborted();
  if (requestAccess) {
    await requestAccess();
    signal.throwIfAborted();
  }
  const microphone = { stream: await navigator.mediaDevices.getUserMedia({ audio: true }), format };
  if (signal.aborted) closeMicrophone(microphone);
  signal.throwIfAborted();
  return microphone;
}

export async function record(
  signal: AbortSignal,
  started: (stop: () => void, stream: MediaStream) => void,
  requestAccess?: () => Promise<void>,
): Promise<Clip> {
  const microphone = await openMicrophone(signal, requestAccess);
  try {
    return await recordClip(microphone, signal, started);
  } finally {
    closeMicrophone(microphone);
  }
}

/** Record until `started`'s stop is called or the limit is reached. The microphone stays open. */
export async function recordClip(
  { stream, format }: Microphone,
  signal: AbortSignal,
  started: (stop: () => void, stream: MediaStream) => void,
): Promise<Clip> {
  // Providers receive the container type alone.
  let mimeType = format.split(";")[0];
  let timer: ReturnType<typeof setTimeout> | undefined;
  let tail: ReturnType<typeof setTimeout> | undefined;
  let recorder: MediaRecorder | undefined;
  const stop = () => {
    if (recorder?.state === "recording") recorder.stop();
  };
  const finish = () => {
    if (format === WEBKITGTK_FORMAT) tail ??= setTimeout(stop, WEBKITGTK_TAIL_MS);
    else stop();
  };
  try {
    signal.throwIfAborted();
    const capture = new MediaRecorder(stream, { mimeType: format, audioBitsPerSecond: 32000 });
    recorder = capture;
    let blob = await new Promise<Blob>((resolve, reject) => {
      const chunks: Blob[] = [];
      let bytes = 0;
      capture.ondataavailable = ({ data }) => {
        bytes += data.size;
        if (bytes > MAX_BYTES) {
          stop();
          reject(new Error("Recording exceeded 720 KB. Try a shorter clip."));
        } else chunks.push(data);
      };
      capture.onerror = () => reject(new Error("Microphone recording failed."));
      capture.onstop = () => resolve(new Blob(chunks, { type: mimeType }));
      signal.addEventListener("abort", stop, { once: true });
      capture.start(1000);
      timer = setTimeout(stop, MAX_MS);
      started(finish, stream);
    });
    signal.throwIfAborted();
    if (!blob.size) throw new Error("The microphone returned an empty recording.");
    if (format === WEBKITGTK_FORMAT) {
      blob = opusMp4ToOgg(new Uint8Array(await blob.arrayBuffer())) ?? blob;
      mimeType = blob.type;
    }
    const bytes = new Uint8Array(await blob.arrayBuffer());
    let binary = "";
    for (let i = 0; i < bytes.length; i += 8192) {
      binary += String.fromCharCode(...bytes.subarray(i, i + 8192));
    }
    return { audio_base64: btoa(binary), mime_type: mimeType };
  } finally {
    clearTimeout(timer);
    clearTimeout(tail);
    signal.removeEventListener("abort", stop);
  }
}

/** Why recording failed, in a sentence for the owner. */
export function recordingFailure(error: unknown): string {
  const name = error instanceof DOMException || error instanceof Error ? error.name : "";
  if (name === "NotAllowedError") {
    return "Microphone permission denied. Check your browser or system settings.";
  }
  // WebKitGTK reports a missing device as an unsatisfiable constraint.
  if (name === "NotFoundError" || name === "OverconstrainedError") {
    return "No microphone was found. Connect one and try again.";
  }
  // Kestral's own sentences are plain errors; everything else is the browser's.
  if (name === "Error" || name === "") return String(error).replace(/^Error: /, "");
  return "The microphone could not be used. Close other programs that use it, then try again.";
}
