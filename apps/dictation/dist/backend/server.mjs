import { createInterface } from "node:readline";
import { pathToFileURL } from "node:url";

export const DEFAULT_ENDPOINT = "http://127.0.0.1:8080/v1/audio/transcriptions";
const LOOPBACK_HOSTS = new Set(["127.0.0.1", "[::1]"]);

// The endpoint is a launch argument the owner sets when building the package,
// so it is visible in the installed manifest. Only loopback IP literals are
// accepted: audio never leaves this host and no name resolution is involved.
export function speechEndpoint(args) {
  const index = args.indexOf("--endpoint");
  if (index === -1) return DEFAULT_ENDPOINT;
  let url;
  try { url = new URL(args[index + 1]); } catch { throw new Error("Invalid speech endpoint URL"); }
  if (!["http:", "https:"].includes(url.protocol) || !LOOPBACK_HOSTS.has(url.hostname) ||
      url.username || url.password || url.hash) {
    throw new Error("Speech endpoint must be an http(s) URL on 127.0.0.1 or [::1] without credentials or fragment");
  }
  return url.href;
}

export const tool = {
  name: "speech.transcribe",
  description: "Send a short microphone recording to a Whisper-compatible speech server on this host's loopback interface. Returns editable text.",
  inputSchema: {
    type: "object", additionalProperties: false, required: ["audio_base64", "mime_type", "language"],
    properties: {
      audio_base64: { type: "string", minLength: 4, maxLength: 960000 },
      mime_type: { type: "string", enum: ["audio/webm", "audio/mp4", "audio/ogg"] },
      language: { type: "string", pattern: "^(auto|[a-z]{2})$" },
    },
  },
};

/** A failure whose message is written for the owner and holds no audio. */
class SpeechError extends Error {}

export async function transcribe(input, signal, request = fetch, endpoint = DEFAULT_ENDPOINT) {
  const { audio_base64, mime_type, language } = input;
  if (!tool.inputSchema.properties.mime_type.enum.includes(mime_type) ||
      typeof audio_base64 !== "string" || !audio_base64 || audio_base64.length > 960000 ||
      typeof language !== "string" || !/^(auto|[a-z]{2})$/.test(language)) throw new Error("Invalid recording");
  const bytes = Buffer.from(audio_base64, "base64");
  if (bytes.toString("base64") !== audio_base64) throw new Error("Invalid audio encoding");
  const body = new FormData();
  body.append("model", "whisper-1");
  if (language !== "auto") body.append("language", language);
  body.append("file", new Blob([bytes], { type: mime_type }), `recording.${mime_type.split("/")[1]}`);
  let response;
  try {
    response = await request(endpoint, { method: "POST", redirect: "error", body, signal });
  } catch (error) {
    throw new SpeechError(signal?.aborted
      ? `The speech server at ${endpoint} did not answer in time.`
      : `No speech server answers at ${endpoint}. Start it, or rebuild the app with its address.`, { cause: error });
  }
  if (!response.ok) {
    await response.body?.cancel();
    throw new SpeechError(`The speech server at ${endpoint} returned HTTP ${response.status}. Check its address and log.`);
  }
  const chunks = [];
  let length = 0;
  for await (const chunk of response.body) {
    length += chunk.length;
    if (length > 65536) throw new Error("Speech server response too large");
    chunks.push(chunk);
  }
  const { text } = JSON.parse(Buffer.concat(chunks).toString());
  if (typeof text !== "string" || !text.trim() || Buffer.byteLength(text) > 32000) throw new Error("No usable transcript");
  return { text };
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  let endpoint;
  try { endpoint = speechEndpoint(process.argv.slice(2)); } catch (error) {
    process.stderr.write(`${error.message}\n`);
    process.exit(1);
  }
  const send = (id, result) => process.stdout.write(JSON.stringify({ jsonrpc: "2.0", id, result }) + "\n");
  const lines = createInterface({ input: process.stdin });
  let active;
  lines.on("close", () => active?.controller.abort());
  lines.on("line", async line => {
    let message;
    try { message = JSON.parse(line); } catch { return; }
    const { id, method, params } = message;
    if (method === "notifications/cancelled" && active?.id === params?.requestId) active?.controller.abort();
    if (id == null) return;
    if (method === "initialize") return send(id, { protocolVersion: params.protocolVersion, capabilities: { tools: {} }, serverInfo: { name: "dictation", version: "0.1.1" } });
    if (method === "tools/list") return send(id, { tools: [tool] });
    if (method === "ping") return send(id, {});
    if (active || method !== "tools/call" || params?.name !== tool.name) {
      return send(id, { isError: true, content: [{ type: "text", text: "Transcription unavailable" }] });
    }
    const controller = new AbortController();
    active = { id, controller };
    try {
      const data = await transcribe(params.arguments, AbortSignal.any([controller.signal, AbortSignal.timeout(60000)]), fetch, endpoint);
      send(id, { structuredContent: data, content: [{ type: "text", text: data.text }] });
    } catch (error) {
      send(id, { isError: true, content: [{ type: "text", text: error instanceof SpeechError ? error.message
        : "Local transcription failed. Check the speech server and audio format." }] });
    } finally { active = undefined; }
  });
}
