import { createInterface } from "node:readline";
import { pathToFileURL } from "node:url";

// The host sends the owner's saved settings and this app's own secret with every call.
const CONFIG = "kestral/app-config";
const SECRETS = "kestral/app-secrets";
export const API_KEY = "speech_api_key";
const LOOPBACK = new Set(["127.0.0.1", "[::1]", "localhost"]);
const MAX_AUDIO_BYTES = 5 * 1024 * 1024;
const MAX_VOICES_BYTES = 4 * 1024 * 1024;

export const defaults = Object.freeze({
  server: "piper", url: "http://127.0.0.1:5000", voice: "", model: "", other_computer: false,
});

export const settingsSchema = {
  type: "object", additionalProperties: false, required: Object.keys(defaults),
  properties: {
    server: { type: "string", title: "Kind of speech server", enum: ["piper", "openai-compatible"],
      description: "piper is the server that comes with Piper. openai-compatible is any server with /audio/speech." },
    url: { type: "string", title: "Server address", maxLength: 2048,
      description: "For openai-compatible including the version, for example http://127.0.0.1:8880/v1." },
    voice: { type: "string", title: "Voice", maxLength: 200,
      description: "Leave empty with piper to pick an installed voice in the language of the message. Required for openai-compatible." },
    model: { type: "string", title: "Model", maxLength: 200, description: "Only for openai-compatible servers that need one." },
    other_computer: { type: "boolean", title: "Send messages to another computer",
      description: "Needed for an address that is not this computer. The text of every message you have read aloud then leaves it. That server or provider may keep or use the text under its own terms." },
  },
};

export const tool = {
  name: "speech.synthesize",
  description: "Turn a short text into speech with the speech server chosen in the settings. Audio is returned once and not kept.",
  inputSchema: {
    type: "object", additionalProperties: false, required: ["text"],
    properties: {
      text: { type: "string", minLength: 1, maxLength: 1000 },
      sample: { type: "string", maxLength: 2000 },
    },
  },
};

/** A failure whose message is written for the owner. */
class SpeechError extends Error {}

export function settings(saved) {
  const config = { ...defaults, ...saved };
  let url;
  try { url = new URL(config.url); } catch { throw new SpeechError("The server address in the Read Aloud settings is not a URL."); }
  if (!["http:", "https:"].includes(url.protocol) || url.username || url.password || url.search || url.hash) {
    throw new SpeechError("The server address must start with http:// or https:// and hold no user name, query or fragment.");
  }
  const local = LOOPBACK.has(url.hostname);
  if (!local && !config.other_computer) {
    throw new SpeechError(`${url.hostname} is another computer. Turn on "Send messages to another computer" in the Read Aloud settings to allow that.`);
  }
  if (!local && url.protocol !== "https:") throw new SpeechError("Another computer needs an https:// address.");
  if (config.server !== "piper" && !config.voice) throw new SpeechError("Enter a voice in the Read Aloud settings.");
  // Never resolved, so a changed hosts file cannot turn it into another computer.
  if (url.hostname === "localhost") url.hostname = "127.0.0.1";
  return { ...config, base: url.href.replace(/\/+$/, "") };
}

// The most frequent short words tell these languages apart in a sentence or two.
const WORDS = {
  en: "the and of to is that for with you this are not it be from have on as at but what which",
  de: "der die das und ist nicht ein eine den dem mit auf für sich auch von zu im wird sind oder als nach bei",
  fr: "le la les et est une dans pour que qui pas des du sur avec ce sont au par plus vous",
  es: "el los las y es una en para que con por del se no como más pero son su al lo",
  it: "il lo gli e è una di per che non con del della sono anche come più nel alla si ma",
  pt: "o os as e é uma em para que com por do da não se como mais mas são ao no na",
  nl: "de het een en is van voor niet met op dat zijn die ook aan bij maar wordt naar deze",
};

export function detectLanguage(text, candidates = Object.keys(WORDS)) {
  const words = text.toLowerCase().match(/\p{L}+/gu) ?? [];
  let best, most = 0;
  for (const language of candidates.filter(candidate => WORDS[candidate])) {
    const known = new Set(WORDS[language].split(" "));
    const score = words.filter(word => known.has(word)).length;
    if (score > most) [best, most] = [language, score];
  }
  return best;
}

async function read(response, limit) {
  const chunks = [];
  let length = 0;
  for await (const chunk of response.body ?? []) {
    length += chunk.length;
    if (length > limit) {
      throw new SpeechError("The speech server sent more than expected.");
    }
    chunks.push(chunk);
  }
  return Buffer.concat(chunks);
}

async function ask(config, path, options, signal, request) {
  let response;
  try {
    response = await request(config.base + path, { ...options, redirect: "error", signal });
  } catch (error) {
    if (signal?.aborted) throw error;
    throw new SpeechError(`No speech server answers at ${config.base}. Start it, or change the address in the Read Aloud settings.`, { cause: error });
  }
  if (!response.ok) {
    await response.body?.cancel();
    throw new SpeechError(response.status === 401 || response.status === 403
      ? "The speech server refused the API key. Check it in the Read Aloud settings."
      : `The speech server returned HTTP ${response.status}. Check the Read Aloud settings and the server's log.`);
  }
  return response;
}

/** The installed Piper voice for the language of the text, or the server's own default. */
async function piperVoice(config, text, signal, request) {
  const response = await ask(config, "/voices", {}, signal, request);
  let voices;
  try { voices = JSON.parse((await read(response, MAX_VOICES_BYTES)).toString()); } catch (error) {
    if (error instanceof SpeechError) throw error;
    throw new SpeechError(`${config.base} is not a Piper server.`);
  }
  const languages = new Map();
  for (const [name, voice] of Object.entries(voices ?? {})) {
    const language = String(voice?.language?.family ?? voice?.language?.code ?? name).slice(0, 2).toLowerCase();
    if (!languages.has(language)) languages.set(language, name);
  }
  return languages.get(detectLanguage(text, [...languages.keys()]));
}

const headerTypes = [["RIFF", "audio/wav"], ["OggS", "audio/ogg"], ["fLaC", "audio/flac"], ["ID3", "audio/mpeg"]];

function audioType(audio) {
  const known = headerTypes.find(([magic]) => audio.subarray(0, magic.length).toString("latin1") === magic);
  if (known) return known[1];
  if (audio[0] === 0xff && (audio[1] & 0xe0) === 0xe0) return "audio/mpeg";
  throw new SpeechError("The speech server did not return audio.");
}

export async function synthesize(input, { signal, config = settings(), key, request = fetch } = {}) {
  const { text, sample } = input ?? {};
  if (typeof text !== "string" || !text.trim() || text.length > 1000) throw new SpeechError("Invalid text.");
  const headers = { "content-type": "application/json", ...(key ? { authorization: `Bearer ${key}` } : {}) };
  const post = (path, body) => ask(config, path, { method: "POST", headers, body: JSON.stringify(body) }, signal, request);
  let response;
  if (config.server === "piper") {
    const voice = config.voice || await piperVoice(config, sample || text, signal, request);
    response = await post("/synthesize", { text, ...(voice ? { voice } : {}) });
  } else {
    response = await post("/audio/speech", {
      input: text, voice: config.voice, response_format: "mp3", ...(config.model ? { model: config.model } : {}),
    });
  }
  const audio = await read(response, MAX_AUDIO_BYTES);
  return { mime_type: audioType(audio), audio_base64: audio.toString("base64") };
}

export function serve(input = process.stdin, output = process.stdout) {
  const calls = new Map();
  const send = (id, result) => output.write(JSON.stringify({ jsonrpc: "2.0", id, result }) + "\n");
  const lines = createInterface({ input });
  lines.on("close", () => { for (const controller of calls.values()) controller.abort(); });
  lines.on("line", async line => {
    let message;
    try { message = JSON.parse(line); } catch { return; }
    const { id, method, params } = message;
    if (method === "notifications/cancelled") calls.get(params?.requestId)?.abort();
    if (id == null) return;
    if (method === "initialize") return send(id, { protocolVersion: params.protocolVersion, capabilities: { tools: {} }, serverInfo: { name: "read-aloud", version: "0.1.0" } });
    if (method === "tools/list") return send(id, { tools: [tool] });
    if (method === "ping") return send(id, {});
    const controller = new AbortController();
    calls.set(id, controller);
    const signal = AbortSignal.any([controller.signal, AbortSignal.timeout(60000)]);
    try {
      if (method !== "tools/call" || params?.name !== tool.name) throw new SpeechError("Unknown tool.");
      const result = await synthesize(params.arguments, {
        signal, config: settings(params._meta?.[CONFIG]), key: params._meta?.[SECRETS]?.[API_KEY],
      });
      send(id, { structuredContent: result, content: [{ type: "text", text: "Speech" }] });
    } catch (error) {
      const text = error instanceof SpeechError ? error.message
        : signal.aborted ? "The speech server did not answer in time." : "Reading aloud failed. Check the speech server.";
      send(id, { isError: true, content: [{ type: "text", text }] });
    } finally {
      calls.delete(id);
    }
  });
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) serve();
