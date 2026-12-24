// Moves lines between Kestral and the engine. It never parses them, so numbers
// and text arrive unchanged. The engine imports nothing: these calls are all it
// can do.
import { readFileSync } from "node:fs";

const module = new WebAssembly.Module(readFileSync(new URL("engine.wasm", import.meta.url)));
const { memory, reserve, handle, ready, output } = new WebAssembly.Instance(module, {}).exports;
const bytes = (start, length) => new Uint8Array(memory.buffer, start >>> 0, length);
const send = (length) => process.stdout.write(Buffer.from(bytes(output(), length)));

function receive(line) {
  bytes(reserve(line.length), line.length).set(line);
  const length = handle();
  const stop = length < 0;
  send(stop ? -length - 1 : length);
  return stop;
}

async function serve() {
  let partial = [];
  // Not readline: it also splits at U+2028, which is valid inside JSON text.
  for await (const chunk of process.stdin) {
    let start = 0;
    for (let end; (end = chunk.indexOf(10, start)) >= 0; start = end + 1) {
      const line = Buffer.concat([...partial, chunk.subarray(start, end)]);
      partial = [];
      if (receive(line)) return;
    }
    partial.push(chunk.subarray(start));
  }
}

send(ready());
await serve();
