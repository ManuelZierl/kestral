// One program run, in a worker thread of its own.
//
// The program and all libraries that touch its data run in QuickJS, a
// JavaScript engine compiled to WebAssembly. It has no file system, network,
// process or modules. The functions of `host` below are its only connection:
// they hand over the input files of this run and take results as bytes.
import { readFileSync } from "node:fs";
import { parentPort, workerData } from "node:worker_threads";
import { newQuickJSWASMModuleFromVariant, newVariant } from "quickjs-emscripten-core";
import variant from "@jitl/quickjs-wasmfile-release-sync";

const STACK = 2 * 1024 * 1024;
const MAX_PRINTED = 12_000;
const { code, files, limits } = workerData;
const asset = name => readFileSync(new URL(name, import.meta.url));

/** Names that every system can store, without a path. */
function checkName(name) {
  const plain = typeof name === "string" && name.length <= 120 && name.trim() === name && name !== ""
    && !/[\u0000-\u001f\u007f/\\:*?"<>|\u202a-\u202e\u2066-\u2069]/.test(name) && !/^\.|\.$/.test(name)
    && !/^(con|prn|aux|nul|com\d|lpt\d)(\.|$)/i.test(name);
  if (!plain) throw new Error(`Not a file name: ${JSON.stringify(name).slice(0, 200)}. Use a plain name such as "sales.xlsx", without folders.`);
}

async function run() {
  const quickjs = await newQuickJSWASMModuleFromVariant(newVariant(variant, { wasmBinary: asset("quickjs.wasm") }));
  const runtime = quickjs.newRuntime();
  runtime.setMemoryLimit(limits.memoryBytes);
  runtime.setMaxStackSize(STACK);
  const deadline = performance.now() + limits.seconds * 1000;
  runtime.setInterruptHandler(() => performance.now() > deadline);
  const vm = runtime.newContext();

  const outputs = new Map();
  let printed = "";
  let cut = false;
  const bytesOf = handle => {
    const lifetime = vm.getArrayBuffer(handle);
    try { return Uint8Array.from(lifetime.value); } finally { lifetime.dispose(); }
  };
  const give = bytes => vm.newArrayBuffer(bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength));
  const font = name => give(asset(`fonts/${name.replace(/[^\w.-]/g, "")}`));
  const calls = {
    inputs: () => vm.newString(JSON.stringify(files.map(({ name, bytes }) => ({ name, size: bytes.byteLength })))),
    read: index => give(files[vm.getNumber(index)].bytes),
    write: (name, data) => {
      name = vm.getString(name);
      checkName(name);
      const bytes = bytesOf(data);
      const others = [...outputs].reduce((sum, [other, { byteLength }]) => other === name ? sum : sum + byteLength, 0);
      if (others + bytes.byteLength > limits.outputBytes) {
        throw new Error(`The files of one run can hold ${limits.outputBytes / 1048576} MiB together. Save less, or compress it as .xlsx or .zip.`);
      }
      if (!outputs.has(name) && outputs.size >= limits.outputFiles) throw new Error(`One run can save ${limits.outputFiles} files. Put more into one .zip file.`);
      outputs.set(name, bytes);
    },
    print: text => {
      const room = MAX_PRINTED - printed.length;
      const line = `${vm.getString(text)}\n`;
      cut ||= line.length > room;
      printed += line.slice(0, Math.max(0, room));
    },
    encode: text => give(new TextEncoder().encode(vm.getString(text))),
    decode: (data, label) => vm.newString(new TextDecoder(vm.getString(label)).decode(bytesOf(data))),
    source: name => vm.newString(asset(`guest/${vm.getString(name).replace(/\W/g, "")}.js`).toString("utf8")),
  };
  const host = vm.newObject();
  for (const [name, call] of Object.entries(calls)) vm.newFunction(name, call).consume(made => vm.setProp(host, name, made));
  vm.setProp(vm.global, "__host", host);
  host.dispose();
  vm.newFunction("__font", name => font(vm.getString(name))).consume(made => vm.setProp(vm.global, "__font", made));

  const tooLong = `The program ran longer than ${limits.seconds} seconds and was stopped.`;
  const failure = handle => {
    const error = vm.dump(handle);
    handle.dispose();
    if (performance.now() > deadline) return tooLong;
    if (!error || typeof error !== "object") return String(error ?? "The program failed.");
    if (/out of memory/i.test(error.message ?? "")) return `The program needed more than ${limits.memoryBytes / 1048576} MiB of memory and was stopped.`;
    const line = /program\.js:(\d+)/.exec(error.stack ?? "")?.[1];
    return `${error.name ?? "Error"}: ${error.message ?? ""}${line ? ` (line ${line})` : ""}`;
  };
  const evaluate = (source, name) => {
    const result = vm.evalCode(source, name);
    if (result.error) throw new Error(failure(result.error));
    return result.value;
  };
  evaluate(asset("guest/runtime.js").toString("utf8"), "runtime.js").dispose();

  // The program starts on the first line, so that reported lines match.
  const settled = evaluate(`__finish((async () => {${code}\n})())`, "program.js");
  try {
    for (;;) {
      const jobs = runtime.executePendingJobs();
      if (jobs.error) throw new Error(failure(jobs.error));
      const state = vm.getPromiseState(settled);
      if (state.type === "fulfilled") { state.value.dispose(); break; }
      if (state.type === "rejected") throw new Error(failure(state.error));
      const more = evaluate("__tick()", "runtime.js");
      const ran = vm.dump(more);
      more.dispose();
      // An interrupted job can vanish without an error, as if nothing was left to do.
      if (performance.now() > deadline) throw new Error(tooLong);
      if (!ran && !runtime.hasPendingJob()) throw new Error("The program waits for something that never happens.");
    }
  } catch (error) {
    throw Object.assign(new Error(error.message), { printed, cut });
  }
  return { printed: cut ? `${printed}[output cut]` : printed, files: [...outputs].map(([name, bytes]) => ({ name, bytes })) };
}

try {
  parentPort.postMessage({ done: await run() });
} catch (error) {
  parentPort.postMessage({ failed: error.message, printed: error.printed ?? "" });
}
