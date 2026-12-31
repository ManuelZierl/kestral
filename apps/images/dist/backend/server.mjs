import { createHash } from "node:crypto";
import { readFileSync, renameSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { pathToFileURL } from "node:url";

// The host sends the owner's saved settings and this app's own secret with every call.
const CONFIG = "kestral/app-config";
const SECRETS = "kestral/app-secrets";
export const API_KEY = "image_api_key";
const LOOPBACK = new Set(["127.0.0.1", "[::1]", "localhost"]);
const MiB = 1024 * 1024;
/** As base64 it still fits into one answer to Kestral. */
const IMAGE_BYTES = 5 * MiB;
const INPUT_BYTES = 6 * MiB;
const MAX_INPUTS = 4;
const MAX_PROMPT = 4000;
const TIME_LIMIT = 9 * 60_000;
// Kestral waits for a minute after each sign of life.
const PROGRESS_EVERY = 15_000;

export const defaults = Object.freeze({
  url: "http://127.0.0.1:1234/v1", model: "", other_computer: false,
  size: "1024", quality: "server default", price_per_image: 0, images_per_month: 50,
});

export const settingsSchema = {
  type: "object", additionalProperties: false, required: Object.keys(defaults),
  properties: {
    url: { type: "string", title: "Server address", maxLength: 2048,
      description: "A server with /images/generations and /images/edits, including the version, for example http://127.0.0.1:1234/v1 for stable-diffusion.cpp." },
    model: { type: "string", title: "Model", maxLength: 200,
      description: "Required for another computer, where it also decides the price. This app never picks one for you." },
    other_computer: { type: "boolean", title: "Send prompts and images to another computer",
      description: "Needed for an address that is not this computer. Every prompt, and every image you have edited, then leaves it. The provider may charge you, and may keep or use them under its own terms." },
    size: { type: "string", title: "Shorter side in pixels", enum: ["512", "768", "1024"], description: "Choose what the model was made for. Wide and tall images are half as long again." },
    quality: { type: "string", title: "Quality", enum: ["server default", "low", "medium", "high"], description: "Only for servers that offer it. It can change the price." },
    price_per_image: { type: "number", title: "Price per image", minimum: 0, maximum: 1000,
      description: "What your provider charges for one image, in its currency. It is shown with each image and never sent." },
    images_per_month: { type: "integer", title: "Most images per month", minimum: 1, maximum: 100000,
      description: "Counted for another computer only. This app refuses to send more until the next month." },
  },
};

const prompt = { type: "string", title: "Description", minLength: 1, maxLength: MAX_PROMPT, "x-kestral-input": "multiline" };
export const tools = [{
  name: "images.generate",
  description: "Create one picture from a description, with the image server chosen in the settings. Describe subject, style, light and composition in full sentences, and put text that must appear in quotes. The result names the picture and does not contain it.",
  inputSchema: {
    type: "object", additionalProperties: false, required: ["prompt"],
    properties: {
      prompt,
      shape: { type: "string", title: "Shape", enum: ["square", "wide", "tall"], description: "Square when not set." },
    },
    "x-kestral-file-output-v1": true,
  },
}, {
  name: "images.edit",
  description: "Change a picture attached to this chat, or combine up to four, as described. Say what changes and what stays. A picture created earlier has to be attached first, with the Attach button below it.",
  inputSchema: {
    type: "object", additionalProperties: false, required: ["prompt", "files"],
    properties: {
      prompt,
      files: { type: "array", minItems: 1, maxItems: MAX_INPUTS, uniqueItems: true, items: { type: "string", minLength: 1, maxLength: 256 },
        description: "Exact names of the pictures attached to this chat. Only these are sent to the image server." },
      chat_thread_id: { type: "string", "x-kestral-host-input": "current-chat-thread-id" },
    },
    "x-kestral-attached-files-v1": true,
    "x-kestral-file-output-v1": true,
  },
}];

/** A failure whose message is written for the owner. */
class ImageError extends Error {}

export function settings(saved) {
  const config = { ...defaults, ...saved };
  let url;
  try { url = new URL(config.url); } catch { throw new ImageError("The server address in the Images settings is not a URL."); }
  if (!["http:", "https:"].includes(url.protocol) || url.username || url.password || url.search || url.hash) {
    throw new ImageError("The server address must start with http:// or https:// and hold no user name, query or fragment.");
  }
  const local = LOOPBACK.has(url.hostname);
  if (!local && !config.other_computer) {
    throw new ImageError(`${url.hostname} is another computer. Turn on "Send prompts and images to another computer" in the Images settings to allow that.`);
  }
  if (!local && url.protocol !== "https:") throw new ImageError("Another computer needs an https:// address.");
  if (!local && !config.model.trim()) throw new ImageError("Enter a model in the Images settings. It decides what the provider charges.");
  // Never resolved, so a changed hosts file cannot turn it into another computer.
  if (url.hostname === "localhost") url.hostname = "127.0.0.1";
  return { ...config, local, host: url.host, base: url.href.replace(/\/+$/, "") };
}

export function imageType(bytes) {
  const text = (from, to) => bytes.subarray(from, to).toString("latin1");
  if (text(0, 8) === "\x89PNG\r\n\x1a\n") return { mime_type: "image/png", ending: "png" };
  if (text(0, 3) === "\xff\xd8\xff") return { mime_type: "image/jpeg", ending: "jpg" };
  if (text(0, 4) === "RIFF" && text(8, 12) === "WEBP") return { mime_type: "image/webp", ending: "webp" };
}

/** The start of the description, as a file name. */
export function fileName(text, ending) {
  const words = text.replace(/[^\p{L}\p{N}\s-]/gu, " ").trim().split(/\s+/u);
  let name = "";
  for (const word of words) {
    if (name && name.length + word.length > 40) break;
    name = `${name} ${word}`.trim();
  }
  return `${name.slice(0, 60) || "image"}.${ending}`;
}

/** How many images this month's calls asked another computer for. */
export function openCount(directory, now = () => new Date()) {
  const file = join(directory, "sent.json");
  const month = () => now().toISOString().slice(0, 7);
  const read = () => {
    let text;
    try { text = readFileSync(file, "utf8"); } catch (error) {
      if (error.code === "ENOENT") return 0;
      throw error;
    }
    const saved = JSON.parse(text);
    return saved.month === month() ? saved.images : 0;
  };
  const write = images => {
    writeFileSync(`${file}.tmp`, JSON.stringify({ month: month(), images }));
    renameSync(`${file}.tmp`, file);
    return images;
  };
  return { read, add: change => write(Math.max(0, read() + change)) };
}

async function read(response, limit) {
  const chunks = [];
  let length = 0;
  for await (const chunk of response.body ?? []) {
    length += chunk.length;
    if (length > limit) throw new ImageError(`The image is larger than ${IMAGE_BYTES / MiB} MiB. Choose a smaller size in the Images settings.`);
    chunks.push(chunk);
  }
  return Buffer.concat(chunks);
}

/** What the server says about a refusal, such as its rules for content. */
async function reason(response) {
  try {
    const { error } = JSON.parse((await read(response, 64 * 1024)).toString());
    const text = typeof error === "string" ? error : error.message;
    return typeof text === "string" ? ` It says: ${text.replace(/\s+/g, " ").slice(0, 300)}` : "";
  } catch { return ""; }
}

async function image(config, answer, signal, request) {
  const [item] = Array.isArray(answer?.data) ? answer.data : [];
  if (typeof item?.b64_json === "string") return Buffer.from(item.b64_json, "base64");
  if (typeof item?.url !== "string" || config.local || !item.url.startsWith("https://")) throw new ImageError("The image server did not return an image.");
  // Some providers answer with a link. It gets neither the key nor a second chance.
  const response = await request(item.url, { redirect: "error", signal });
  if (!response.ok) throw new ImageError(`The image was created, but its link returned HTTP ${response.status}.`);
  return read(response, IMAGE_BYTES);
}

export async function create(input, { files, signal, config = settings(), key, count, request = fetch } = {}) {
  const { prompt: text, shape = "square" } = input;
  if (typeof text !== "string" || !text.trim() || text.length > MAX_PROMPT) throw new ImageError(`The description must have 1 to ${MAX_PROMPT} characters.`);
  const fields = { prompt: text, n: 1, ...(config.model && { model: config.model.trim() }), ...(config.quality !== defaults.quality && { quality: config.quality }) };
  const options = { method: "POST", redirect: "error", signal, headers: key ? { authorization: `Bearer ${key}` } : {} };
  const inputs = [];
  if (files) {
    const form = new FormData();
    for (const [name, value] of Object.entries(fields)) form.append(name, String(value));
    let total = 0;
    for (const { name, content_base64 } of files) {
      const bytes = Buffer.from(content_base64, "base64");
      const type = imageType(bytes);
      if (!type) throw new ImageError(`${name} is not a PNG, JPEG or WebP picture.`);
      total += bytes.length;
      if (total > INPUT_BYTES) throw new ImageError(`The pictures can hold ${INPUT_BYTES / MiB} MiB together.`);
      form.append("image[]", new Blob([bytes], { type: type.mime_type }), name);
      inputs.push({ name, sha256: createHash("sha256").update(bytes).digest("hex") });
    }
    if (!inputs.length) throw new ImageError("Name at least one attached picture.");
    options.body = form;
  } else {
    const side = Number(config.size);
    const size = { square: [side, side], wide: [side * 1.5, side], tall: [side, side * 1.5] }[shape];
    if (!size) throw new ImageError("The shape must be square, wide or tall.");
    options.headers["content-type"] = "application/json";
    options.body = JSON.stringify({ ...fields, size: size.join("x") });
  }

  if (!config.local && count.read() >= config.images_per_month) {
    throw new ImageError(`The limit of ${config.images_per_month} images this month is reached. Raise it in the Images settings to create more.`);
  }
  signal?.throwIfAborted();
  // Counted before it is sent. Only an answer that rules out a charge undoes that.
  if (!config.local) count.add(1);
  const uncount = () => { if (!config.local) count.add(-1); };
  let response;
  try {
    response = await request(`${config.base}/images/${files ? "edits" : "generations"}`, options);
  } catch (error) {
    if (signal?.aborted) throw error;
    // Nobody answered, or the connection broke while the image was made.
    if (["ECONNREFUSED", "ENOTFOUND"].includes(error.cause?.code)) uncount();
    throw new ImageError(`No image server answers at ${config.base}. Start it, or change the address in the Images settings.`, { cause: error });
  }
  if (!response.ok) {
    if (response.status < 500) uncount();
    const detail = await reason(response);
    throw new ImageError(response.status === 401 || response.status === 403
      ? `The image server refused access. Check the API key in the Images settings.${detail}`
      : `The image server returned HTTP ${response.status}.${detail}`);
  }
  let answer;
  const raw = await read(response, IMAGE_BYTES * 1.4);
  try { answer = JSON.parse(raw.toString()); } catch { throw new ImageError(`${config.base} did not answer like an image server.`); }
  const bytes = await image(config, answer, signal, request);
  const type = imageType(bytes);
  if (!type) throw new ImageError("The image server did not return a PNG, JPEG or WebP picture.");
  if (bytes.length > IMAGE_BYTES) throw new ImageError(`The image is larger than ${IMAGE_BYTES / MiB} MiB. Choose a smaller size in the Images settings.`);

  const cost = config.price_per_image ? { estimated_price: config.price_per_image } : {};
  return {
    files: [{ name: fileName(text, type.ending), mime_type: type.mime_type, content_base64: bytes.toString("base64") }],
    ...cost,
    ...(!config.local && { images_this_month: count.read(), monthly_limit: config.images_per_month }),
    // Kept with the picture, so that the owner knows how it was made.
    record: {
      description: text, server: config.host, ...(config.model && { model: config.model.trim() }), ...cost,
      ...(answer.usage && typeof answer.usage === "object" && { usage_reported_by_the_server: answer.usage }),
      ...(inputs.length && { made_from: inputs }),
    },
  };
}

export function serve(input = process.stdin, output = process.stdout) {
  const calls = new Map();
  const send = message => output.write(`${JSON.stringify({ jsonrpc: "2.0", ...message })}\n`);
  const lines = createInterface({ input });
  lines.on("close", () => { for (const controller of calls.values()) controller.abort(); });
  lines.on("line", async line => {
    let message;
    try { message = JSON.parse(line); } catch { return; }
    const { id, method, params } = message;
    if (method === "notifications/cancelled") calls.get(params?.requestId)?.abort();
    if (id == null) return;
    if (method === "initialize") return send({ id, result: { protocolVersion: params.protocolVersion, capabilities: { tools: {} }, serverInfo: { name: "images", version: "0.1.0" } } });
    if (method === "tools/list") return send({ id, result: { tools } });
    if (method === "ping") return send({ id, result: {} });
    if (method !== "tools/call") return send({ id, error: { code: -32601, message: "Unknown method" } });
    const controller = new AbortController();
    calls.set(id, controller);
    const signal = AbortSignal.any([controller.signal, AbortSignal.timeout(TIME_LIMIT)]);
    const progressToken = params._meta?.progressToken;
    let progress = 0;
    const alive = progressToken === undefined ? undefined : setInterval(() =>
      send({ method: "notifications/progress", params: { progressToken, progress: ++progress } }), PROGRESS_EVERY);
    try {
      const { _kestral: extra, ...call } = params.arguments ?? {};
      const edit = params.name === "images.edit";
      if (!edit && params.name !== "images.generate") throw new ImageError("Unknown tool.");
      const result = await create(call, {
        files: edit ? extra?.files ?? [] : undefined, signal,
        config: settings(params._meta?.[CONFIG]), key: params._meta?.[SECRETS]?.[API_KEY],
        count: openCount(process.env.APP_HOST_DATA_DIR),
      });
      send({ id, result: { structuredContent: result, content: [{ type: "text", text: "Image" }] } });
    } catch (error) {
      const text = error instanceof ImageError ? error.message
        : controller.signal.aborted ? "Cancelled. The image server may finish the image, and a provider may charge for it."
        : signal.aborted ? "The image server did not finish within nine minutes."
        : "Creating the image failed. Check the image server.";
      send({ id, result: { isError: true, content: [{ type: "text", text }] } });
    } finally {
      clearInterval(alive);
      calls.delete(id);
    }
  });
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) serve();
