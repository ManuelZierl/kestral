const MAX_BYTES = 720_000;
const MAX_MS = 120_000;

// Most preferred first. Opus is named explicitly because WebKitGTK advertises
// plain audio/mp4, then records an empty AAC file; its Opus track works.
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

/** WebKitGTK writes the header of the last fragment twice. The first copy points
 * at the wrong bytes, which decoders turn into noise, so drop a fragment header
 * (`moof`) that is followed by another one instead of its data. */
function withoutRepeatedFragmentHeaders(mp4: Uint8Array<ArrayBuffer>): Uint8Array<ArrayBuffer> {
  const view = new DataView(mp4.buffer, mp4.byteOffset, mp4.byteLength);
  const isHeader = (at: number) => at + 8 <= mp4.length && view.getUint32(at + 4) === 0x6d6f6f66;
  const kept: number[] = [];
  for (let at = 0; at < mp4.length;) {
    const size = at + 8 <= mp4.length ? view.getUint32(at) : 0;
    // Not a plain box: leave the rest as recorded.
    const end = size >= 8 ? Math.min(at + size, mp4.length) : mp4.length;
    if (!(isHeader(at) && isHeader(end))) {
      for (let i = at; i < end; i += 1) kept.push(mp4[i]);
    }
    at = end;
  }
  return Uint8Array.from(kept);
}

export interface Clip {
  audio_base64: string;
  mime_type: string;
}

export async function record(
  signal: AbortSignal,
  started: (stop: () => void) => void,
  requestAccess?: () => Promise<void>,
): Promise<Clip> {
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
  // Providers receive the container type alone.
  const mimeType = format.split(";")[0];
  signal.throwIfAborted();
  if (requestAccess) {
    await requestAccess();
    signal.throwIfAborted();
  }
  const stream = await navigator.mediaDevices.getUserMedia({ audio: true });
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
    const blob = await new Promise<Blob>((resolve, reject) => {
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
      started(finish);
    });
    signal.throwIfAborted();
    if (!blob.size) throw new Error("The microphone returned an empty recording.");
    let bytes = new Uint8Array(await blob.arrayBuffer());
    if (format === WEBKITGTK_FORMAT) bytes = withoutRepeatedFragmentHeaders(bytes);
    let binary = "";
    for (let i = 0; i < bytes.length; i += 8192) {
      binary += String.fromCharCode(...bytes.subarray(i, i + 8192));
    }
    return { audio_base64: btoa(binary), mime_type: mimeType };
  } finally {
    clearTimeout(timer);
    clearTimeout(tail);
    signal.removeEventListener("abort", stop);
    stream.getTracks().forEach(track => track.stop());
  }
}
