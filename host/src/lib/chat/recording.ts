const MAX_BYTES = 720_000;
const MAX_MS = 120_000;

export interface Clip {
  audio_base64: string;
  mime_type: string;
}

export async function record(signal: AbortSignal, started: (stop: () => void) => void): Promise<Clip> {
  if (!navigator.mediaDevices?.getUserMedia || typeof MediaRecorder === "undefined") {
    throw new Error("Microphone recording needs a supported browser and secure connection.");
  }
  const mimeType = ["audio/webm", "audio/mp4", "audio/ogg"].find(type => MediaRecorder.isTypeSupported(type));
  if (!mimeType) throw new Error("This browser cannot record a supported audio format.");
  signal.throwIfAborted();
  const stream = await navigator.mediaDevices.getUserMedia({ audio: true });
  let timer: ReturnType<typeof setTimeout> | undefined;
  let recorder: MediaRecorder | undefined;
  const stop = () => {
    if (recorder?.state === "recording") recorder.stop();
  };
  try {
    signal.throwIfAborted();
    const capture = new MediaRecorder(stream, { mimeType, audioBitsPerSecond: 32000 });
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
      started(stop);
    });
    signal.throwIfAborted();
    if (!blob.size) throw new Error("The microphone returned an empty recording.");
    const bytes = new Uint8Array(await blob.arrayBuffer());
    let binary = "";
    for (let i = 0; i < bytes.length; i += 8192) {
      binary += String.fromCharCode(...bytes.subarray(i, i + 8192));
    }
    return { audio_base64: btoa(binary), mime_type: mimeType };
  } finally {
    clearTimeout(timer);
    signal.removeEventListener("abort", stop);
    stream.getTracks().forEach(track => track.stop());
  }
}
