// Analysis for Kestral: an MCP server with one tool, `analysis.run`.
//
// Kestral starts this process in its sandbox, without network and with access
// to this package only. Each program runs in a worker thread that is thrown
// away afterwards, so nothing is left for the next one. Nothing is written to
// disk: the created files go to Kestral in the answer.
import { createHash } from "node:crypto";
import { createInterface } from "node:readline";
import { pathToFileURL } from "node:url";
import { Worker } from "node:worker_threads";

const VERSION = "0.1.0";
const MiB = 1024 * 1024;
/** Base64 of this much still fits into one answer to Kestral. */
const OUTPUT_BYTES = 5 * MiB;
const OUTPUT_FILES = 20;
const INPUT_BYTES = 6 * MiB;
const MAX_CODE = 100_000;
const MAX_RUNS = 2;
const CONFIG_META_KEY = "kestral/app-config";

export const defaults = { max_seconds: 30, max_memory_mib: 512 };
export const limits = { max_seconds: [5, 50], max_memory_mib: [128, 1024] };

const types = {
  csv: "text/csv", tsv: "text/tab-separated-values", txt: "text/plain", md: "text/markdown", json: "application/json",
  svg: "image/svg+xml", pdf: "application/pdf", zip: "application/zip", html: "text/html", xml: "application/xml",
  xlsx: "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
};
export const typeOf = name => types[/\.([a-z0-9]+)$/i.exec(name)?.[1].toLowerCase()] ?? "application/octet-stream";

export const tools = [{
  name: "analysis.run",
  description: [
    "Calculate, analyze data and create files the user can download: charts, spreadsheets, PDF, Markdown, CSV, code and ZIP. Write one JavaScript program. It runs isolated: no network, modules, imports or access to other files.",
    'Read: files (list of {name, size}), readTable(name, {sheet}) → array of row objects from CSV, TSV, XLSX, ODS or JSON, readText(name), readBytes(name), sheetNames(name).',
    'Create with save(name, data); the ending decides the format:',
    '.svg ← a Vega-Lite specification with data: {values: rows}.',
    '.xlsx ← rows, or {"Sheet name": rows}; a cell may be {formula: "SUM(B2:B9)", value: 45}.',
    '.pdf ← Markdown text, or a list of parts: Markdown, {chart: specification}, {table: rows}.',
    '.csv ← rows. .zip ← a list of saved names, or {"name.txt": text}. Any other text file ← text.',
    "console.log what you need for the answer. Look at the columns first when you do not know them. Never invent data: compute every number you state.",
  ].join("\n"),
  inputSchema: {
    type: "object", additionalProperties: false, required: ["code"],
    properties: {
      code: { type: "string", minLength: 1, maxLength: MAX_CODE, description: "The JavaScript program. Top-level await and return work." },
      files: {
        type: "array", maxItems: 8, uniqueItems: true, items: { type: "string", minLength: 1, maxLength: 256 },
        description: "Exact names of the files attached to this chat that the program reads. Leave it out when it reads none.",
      },
      chat_thread_id: { type: "string", "x-kestral-host-input": "current-chat-thread-id" },
    },
    "x-kestral-attached-files-v1": true,
    "x-kestral-file-output-v1": true,
  },
}];

export function settings(raw = defaults) {
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) throw new Error("The Analysis settings are invalid. Open them and save them again");
  const config = { ...defaults, ...raw };
  for (const [key, value] of Object.entries(config)) {
    const range = limits[key];
    if (!range || !Number.isInteger(value) || value < range[0] || value > range[1]) throw new Error(`The Analysis setting ${key} is invalid. Open the settings and save them again`);
  }
  return config;
}

/** Run a program and resolve with its output and files, or reject with a reason. */
export function analyze({ code, files = [] }, { config = defaults, signal, engine = new URL("./engine.mjs", import.meta.url) } = {}) {
  return new Promise((resolve, reject) => {
    if (signal?.aborted) return reject(new Error("The run was cancelled."));
    const worker = new Worker(engine, {
      workerData: {
        code, files,
        limits: { seconds: config.max_seconds, memoryBytes: config.max_memory_mib * MiB, outputBytes: OUTPUT_BYTES, outputFiles: OUTPUT_FILES },
      },
      env: {}, stdin: false, stdout: true, stderr: true,
      resourceLimits: { maxOldGenerationSizeMb: 256 },
    });
    const end = (finish, value) => {
      clearTimeout(timer);
      signal?.removeEventListener("abort", cancel);
      worker.removeAllListeners();
      worker.on("error", () => {});
      worker.terminate();
      finish(value);
    };
    const cancel = () => end(reject, new Error("The run was cancelled."));
    // The engine stops itself in time. This catches what it cannot interrupt.
    const timer = setTimeout(() => end(reject, new Error(`The program ran longer than ${config.max_seconds} seconds and was stopped.`)), config.max_seconds * 1000 + 2000);
    signal?.addEventListener("abort", cancel, { once: true });
    worker.once("message", ({ done, failed, printed }) => done
      ? end(resolve, done)
      : end(reject, new Error(printed ? `${failed}\nOutput before that:\n${printed}` : failed)));
    worker.once("error", error => end(reject, new Error(error.code === "ERR_WORKER_OUT_OF_MEMORY" ? "The program needed too much memory and was stopped." : `The engine failed: ${error.message}`)));
    worker.once("exit", () => end(reject, new Error("The engine stopped unexpectedly.")));
  });
}

/** The files Kestral added to this call. They must be exactly the named ones. */
export function inputFiles(names = [], handed = []) {
  if (!Array.isArray(handed) || handed.length !== names.length) throw new Error("Kestral did not hand over the named files.");
  let total = 0;
  return handed.map((file, index) => {
    const bytes = Buffer.from(file.content_base64, "base64");
    total += bytes.length;
    if (file.name !== names[index] || bytes.length !== file.size_bytes) throw new Error("Kestral did not hand over the named files.");
    if (total > INPUT_BYTES) throw new Error("The files of one run can hold 6 MiB together.");
    return { name: file.name, bytes: new Uint8Array(bytes), sha256: createHash("sha256").update(bytes).digest("hex") };
  });
}

async function run({ code, files: names, _kestral: extra }, context) {
  if (typeof code !== "string" || !code.trim()) throw new Error("There is no program to run.");
  if (code.length > MAX_CODE) throw new Error("The program is too long.");
  const files = inputFiles(names, extra?.files);
  const started = performance.now();
  const { printed, files: created } = await analyze({ code, files }, context);
  return {
    output: printed.trimEnd(),
    files: created.map(({ name, bytes }) => ({
      name, mime_type: typeOf(name), content_base64: Buffer.from(bytes.buffer, bytes.byteOffset, bytes.byteLength).toString("base64"),
    })),
    // Kept with the files, so that a run can be understood and repeated.
    record: {
      code, inputs: files.map(({ name, sha256 }) => ({ name, sha256 })), engine: `Analysis ${VERSION}`,
      seconds: Math.round((performance.now() - started) / 100) / 10,
    },
  };
}

function serve() {
  const running = new Map();
  const send = message => process.stdout.write(`${JSON.stringify({ jsonrpc: "2.0", ...message })}\n`);
  createInterface({ input: process.stdin }).on("line", async line => {
    let message;
    try { message = JSON.parse(line); } catch { return; }
    const { id, method, params = {} } = message;
    if (method === "notifications/cancelled") return running.get(params.requestId)?.abort();
    if (id === undefined) return;
    if (method === "initialize") {
      return send({ id, result: { protocolVersion: params.protocolVersion, capabilities: { tools: {} }, serverInfo: { name: "analysis", version: VERSION } } });
    }
    if (method === "ping") return send({ id, result: {} });
    if (method === "tools/list") return send({ id, result: { tools } });
    if (method !== "tools/call" || params.name !== "analysis.run") return send({ id, error: { code: -32601, message: "Unknown method" } });
    const controller = new AbortController();
    try {
      if (running.size >= MAX_RUNS) throw new Error("Two programs are already running. Try again when one is done.");
      running.set(id, controller);
      const result = await run(params.arguments ?? {}, { config: settings(params._meta?.[CONFIG_META_KEY]), signal: controller.signal });
      send({ id, result: { structuredContent: result, content: [{ type: "text", text: result.output || "Done." }] } });
    } catch (error) {
      send({ id, result: { isError: true, content: [{ type: "text", text: error.message }] } });
    } finally {
      running.delete(id);
    }
  }).on("close", () => process.exit(0));
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) serve();
