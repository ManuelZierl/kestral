import { createInterface } from "node:readline";
import { pathToFileURL } from "node:url";

export const tool = {
  name: "speech.transcribe",
  description: "Send a short microphone recording to the host's local Whisper-compatible server at 127.0.0.1:8080. Returns editable text.",
  inputSchema: {
    type: "object", additionalProperties: false, required: ["audio_base64", "mime_type", "language"],
    properties: {
      audio_base64: { type: "string", minLength: 4, maxLength: 960000 },
      mime_type: { type: "string", enum: ["audio/webm", "audio/mp4", "audio/ogg"] },
      language: { type: "string", pattern: "^(auto|[a-z]{2})$" },
    },
  },
};

export async function transcribe(input, signal, request = fetch) {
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
  const response = await request("http://127.0.0.1:8080/v1/audio/transcriptions", {
    method: "POST", redirect: "error", body, signal,
  });
  if (!response.ok) {
    await response.body?.cancel();
    throw new Error(`Local speech server returned HTTP ${response.status}`);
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
    if (method === "initialize") return send(id, { protocolVersion: params.protocolVersion, capabilities: { tools: {} }, serverInfo: { name: "dictation", version: "0.1.0" } });
    if (method === "tools/list") return send(id, { tools: [tool] });
    if (method === "ping") return send(id, {});
    if (active || method !== "tools/call" || params?.name !== tool.name) {
      return send(id, { isError: true, content: [{ type: "text", text: "Transcription unavailable" }] });
    }
    const controller = new AbortController();
    active = { id, controller };
    try {
      const data = await transcribe(params.arguments, AbortSignal.any([controller.signal, AbortSignal.timeout(60000)]));
      send(id, { structuredContent: data, content: [{ type: "text", text: data.text }] });
    } catch {
      send(id, { isError: true, content: [{ type: "text", text: "Local transcription failed. Check the speech server and audio format." }] });
    } finally { active = undefined; }
  });
}
