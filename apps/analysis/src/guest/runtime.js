// The world of a program: what it can read, what it can save, and the few
// browser functions that the libraries expect. Everything here runs inside the
// WebAssembly machine. `host` is its only way out.
import Papa from "papaparse";

const host = globalThis.__host;
delete globalThis.__host;

/* ---- What libraries expect of a browser ---- */

const latin = bytes => {
  let text = "";
  for (let start = 0; start < bytes.length; start += 8192) text += String.fromCharCode.apply(null, bytes.subarray(start, start + 8192));
  return text;
};
const bytesOf = value => ArrayBuffer.isView(value)
  ? new Uint8Array(value.buffer, value.byteOffset, value.byteLength)
  : new Uint8Array(value);
const exact = bytes => bytes.byteLength === bytes.buffer.byteLength ? bytes.buffer : bytes.slice().buffer;

globalThis.TextEncoder = class {
  encode(text = "") {
    text = String(text);
    // The bridge ends text at a NUL character, so such text takes the slow way.
    return text.includes("\0")
      ? Uint8Array.from(unescape(encodeURIComponent(text)), char => char.charCodeAt(0))
      : new Uint8Array(host.encode(text));
  }
};
globalThis.TextDecoder = class {
  constructor(label = "utf-8") { this.encoding = String(label).toLowerCase(); }
  decode(value) {
    if (!value) return "";
    const bytes = bytesOf(value);
    if (/utf-?16/.test(this.encoding)) {
      const big = this.encoding.endsWith("be");
      const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
      let text = "";
      for (let at = 0; at + 1 < bytes.length; at += 2) text += String.fromCharCode(view.getUint16(at, !big));
      return text.replace(/^\uFEFF/, "");
    }
    if (!bytes.includes(0)) return host.decode(exact(bytes), this.encoding);
    return /utf-?8/.test(this.encoding) ? decodeURIComponent(escape(latin(bytes))) : latin(bytes);
  }
};

const signs = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
globalThis.btoa = text => {
  let result = "";
  for (let at = 0; at < text.length; at += 3) {
    const [a, b, c] = [text.charCodeAt(at), text.charCodeAt(at + 1), text.charCodeAt(at + 2)];
    result += signs[a >> 2] + signs[(a & 3) << 4 | b >> 4]
      + (at + 1 < text.length ? signs[(b & 15) << 2 | c >> 6] : "=") + (at + 2 < text.length ? signs[c & 63] : "=");
  }
  return result;
};
globalThis.atob = text => {
  let result = "";
  let bits = 0;
  let size = 0;
  for (const sign of text.replace(/[\s=]/g, "")) {
    const value = signs.indexOf(sign);
    if (value < 0) throw new Error("The text is not base64.");
    bits = (bits << 6 | value) & 0xffff;
    if ((size += 6) >= 8) result += String.fromCharCode(bits >> (size -= 8) & 255);
  }
  return result;
};

let timers = [];
let timerId = 0;
globalThis.setTimeout = (run, _delay, ...values) => (timers.push({ id: ++timerId, run, values }), timerId);
globalThis.setImmediate = (run, ...values) => setTimeout(run, 0, ...values);
globalThis.clearTimeout = globalThis.clearImmediate = globalThis.clearInterval = id => { timers = timers.filter(timer => timer.id !== id); };
globalThis.setInterval = () => { throw new Error("setInterval is not available"); };
/** Runs the oldest timer. Time does not pass for a program, so none waits. */
globalThis.__tick = () => {
  const next = timers.shift();
  if (next) next.run(...next.values);
  return next !== undefined;
};
globalThis.queueMicrotask = run => { Promise.resolve().then(run); };
globalThis.self = globalThis.window = globalThis;
globalThis.navigator = { userAgent: "" };
globalThis.location = { protocol: "", href: "" };
globalThis.structuredClone = value => JSON.parse(JSON.stringify(value));

const shown = value => {
  if (typeof value === "string") return value;
  if (value instanceof Error) return `${value.name}: ${value.message}`;
  try { return JSON.stringify(value) ?? String(value); } catch { return String(value); }
};
const print = (...values) => host.print(values.map(shown).join(" "));
globalThis.console = { log: print, info: print, warn: print, error: print, debug: print, table: print };
globalThis.print = print;

// The same program with the same files gives the same result.
let seed = 0x9e3779b9;
Math.random = () => {
  seed = (seed + 0x6d2b79f5) | 0;
  let mixed = Math.imul(seed ^ (seed >>> 15), 1 | seed);
  mixed = (mixed + Math.imul(mixed ^ (mixed >>> 7), 61 | mixed)) ^ mixed;
  return ((mixed ^ (mixed >>> 14)) >>> 0) / 4294967296;
};

/* ---- Libraries, read when a program first needs one ---- */

const loaded = {};
globalThis.__library = {};
const library = name => (loaded[name] ??= ((0, eval)(host.source(name)), globalThis.__library[name]));

/* ---- Files ---- */

const inputs = JSON.parse(host.inputs());
const outputs = new Map();
globalThis.files = Object.freeze(inputs.map(({ name, size }) => Object.freeze({ name, size })));

const inputNamed = name => {
  if (typeof name === "object" && name) name = name.name;
  const index = inputs.findIndex(input => input.name === name);
  if (index < 0) {
    const names = inputs.map(input => JSON.stringify(input.name)).join(", ");
    throw new Error(`There is no input file named ${JSON.stringify(name)}. ${names ? `Input files: ${names}` : "This run has no input files; name them in \"files\"."}`);
  }
  return index;
};
const extension = name => /\.([a-z0-9]+)$/i.exec(name)?.[1].toLowerCase() ?? "";

const readBytes = name => new Uint8Array(host.read(inputNamed(name)));
const readText = name => {
  const bytes = readBytes(name);
  if (bytes[0] === 0xff && bytes[1] === 0xfe) return new TextDecoder("utf-16le").decode(bytes);
  if (bytes[0] === 0xfe && bytes[1] === 0xff) return new TextDecoder("utf-16be").decode(bytes);
  const text = new TextDecoder().decode(bytes).replace(/^\uFEFF/, "");
  // Older spreadsheets save Western European text without saying so.
  return text.includes("\uFFFD") ? new TextDecoder("windows-1252").decode(bytes) : text;
};

const PLAIN = /^-?(?:0|[1-9]\d*)(?:\.\d+)?(?:e[+-]?\d+)?$/i;
const GROUPED = /^-?[1-9]\d{0,2}(?:,\d{3})+(?:\.\d+)?$/;
const COMMA = /^-?(?:0|[1-9]\d{0,2}(?:\.\d{3})+|[1-9]\d*)(?:,\d+)?$/;

/**
 * Read a text column as numbers only when every value is one, so that postal
 * codes, long identifiers and dates stay as they are. A decimal comma needs a
 * value that shows it: "1.234" alone could be either.
 */
export function numbers(values) {
  const texts = values.map(value => (value ?? "").trim());
  const some = texts.filter(Boolean);
  if (!some.length) return null;
  const read = text => text === "" ? null : Number(text);
  const digits = text => text.replace(/\D/g, "").length;
  if (some.some(text => digits(text) > 15)) return null;
  if (some.every(text => PLAIN.test(text))) return texts.map(read);
  if (some.every(text => PLAIN.test(text) || GROUPED.test(text))) return texts.map(text => read(text.replaceAll(",", "")));
  if (some.every(text => COMMA.test(text)) && some.some(text => text.includes(","))) {
    return texts.map(text => read(text.replaceAll(".", "").replace(",", ".")));
  }
  return null;
}

function separated(text, delimiter) {
  const { data, errors } = Papa.parse(text, { delimiter, skipEmptyLines: "greedy" });
  if (!data.length) return [];
  if (errors.some(error => error.type === "Quotes")) print(`Warning: ${errors[0].message} (row ${errors[0].row + 1})`);
  const seen = new Map();
  const header = data[0].map((name, index) => {
    name = name.trim() || `column_${index + 1}`;
    const count = (seen.get(name) ?? 0) + 1;
    seen.set(name, count);
    return count > 1 ? `${name}_${count}` : name;
  });
  const rows = data.slice(1);
  const width = Math.max(...rows.map(row => row.length), 0);
  if (width > header.length) throw new Error(`The table has ${header.length} column names, but a row has ${width} values.`);
  const columns = header.map((_, index) => {
    const values = rows.map(row => row[index]);
    return numbers(values) ?? values.map(value => value ?? "");
  });
  return rows.map((_, row) => Object.fromEntries(header.map((name, index) => [name, columns[index][row]])));
}

const book = name => library("sheet").read(readBytes(name));
const sheetNames = name => book(name).names;
function readTable(name, options = {}) {
  const kind = extension(typeof name === "object" && name ? name.name : name);
  const sheet = typeof options === "string" ? options : options.sheet;
  if (["xlsx", "xls", "xlsm", "ods"].includes(kind)) return book(name).rows(sheet);
  if (kind === "json") {
    const value = JSON.parse(readText(name));
    if (Array.isArray(value)) return value;
    const list = Object.values(value ?? {}).find(Array.isArray);
    if (!list) throw new Error(`${name} has no list of rows. Use JSON.parse(readText(name)).`);
    return list;
  }
  return separated(readText(name), kind === "tsv" ? "\t" : "");
}

/* ---- Results ---- */

const isRows = value => Array.isArray(value) && value.length > 0 && value.every(row => row && typeof row === "object");
const isChart = value => value && typeof value === "object" && !Array.isArray(value)
  && ["mark", "encoding", "layer", "hconcat", "vconcat", "concat", "facet", "repeat"].some(key => key in value);

function toCsv(rows) {
  if (!isRows(rows)) throw new Error("A CSV file needs text or a list of rows.");
  const plain = value => value instanceof Date ? value.toISOString() : value !== null && typeof value === "object" ? JSON.stringify(value) : value;
  const columns = Array.isArray(rows[0]) ? undefined : [...new Set(rows.flatMap(Object.keys))];
  return Papa.unparse(columns
    ? { fields: columns, data: rows.map(row => columns.map(name => plain(row[name]))) }
    : rows.map(row => row.map(plain)), { newline: "\n" });
}

const chart = spec => {
  if (typeof spec === "string") return spec;
  if (!isChart(spec)) throw new Error('A chart needs a Vega-Lite specification, for example {data: {values: rows}, mark: "bar", encoding: {x: {field: "month", type: "ordinal"}, y: {field: "sales", type: "quantitative"}}}');
  return library("chart").svg(spec);
};

async function content(name, data, options) {
  if (data instanceof Promise) data = await data;
  if (data === undefined || data === null) throw new Error(`save(${JSON.stringify(name)}) was given nothing to save.`);
  if (data instanceof ArrayBuffer || ArrayBuffer.isView(data)) return bytesOf(data);
  const kind = extension(name);
  if (kind === "xlsx") return library("sheet").write(data, options);
  if (kind === "pdf") {
    return library("pdf").write(data, { chart, base64: bytes => btoa(latin(bytes)), readBytes: file => outputs.get(file) ?? readBytes(file) }, options);
  }
  if (kind === "zip") {
    const parts = {};
    const list = Array.isArray(data) ? data.map(file => [file, undefined]) : Object.entries(data);
    for (const [file, value] of list) {
      if (typeof file !== "string" || !file) throw new Error('A ZIP file needs a list of saved file names or an object such as {"notes.md": "text"}.');
      const part = value === undefined ? outputs.get(file) ?? readBytes(file) : await content(file, value, options);
      parts[archiveName(file)] = part;
    }
    return library("sheet").zip(parts);
  }
  if (kind === "svg") return new TextEncoder().encode(await chart(data));
  if (kind === "csv" && typeof data !== "string") return new TextEncoder().encode(toCsv(data));
  if (["png", "jpg", "jpeg", "gif", "webp", "docx", "pptx", "xls"].includes(kind)) {
    throw new Error(`Analysis cannot create .${kind} files. Charts are saved as .svg, tables as .xlsx or .csv, documents as .pdf or .md.`);
  }
  return new TextEncoder().encode(typeof data === "string" ? data : JSON.stringify(data, null, 2));
}

/** Paths in an archive never leave the folder it is opened in. */
function archiveName(name) {
  const parts = name.replaceAll("\\", "/").split("/").filter(part => part && part !== ".");
  if (!parts.length || parts.includes("..") || /^[a-z]:$/i.test(parts[0])) throw new Error(`Not a file name: ${JSON.stringify(name)}`);
  return parts.join("/");
}

// One file after the other, so that a ZIP file finds what was saved before it,
// also in a program that forgets `await`.
const saves = [];
function save(name, data, options = {}) {
  const before = saves.at(-1);
  const work = (async () => {
    await before;
    if (typeof name !== "string") throw new Error("save(name, data) needs a file name, such as \"sales.xlsx\".");
    const bytes = await content(name, data, options ?? {});
    host.write(name, exact(bytes));
    outputs.set(name, bytes);
    return name;
  })();
  saves.push(work);
  work.catch(() => {});
  return work;
}

Object.assign(globalThis, { readBytes, readText, readTable, sheetNames, chart, save });

globalThis.__finish = async result => {
  result = await result;
  for (let index = 0; index < saves.length; index++) await saves[index];
  if (result !== undefined) print(result);
};
