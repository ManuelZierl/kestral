// Kestral app-data migration command (protocol version 1). Data format 1 is
// the first public format, so no transition exists yet: an identity request
// validates the staged state, and any other request is refused without
// touching the candidate directory.

import { createInterface } from "node:readline";
import { pathToFileURL } from "node:url";

import { openStore, STATE_FORMAT_VERSION } from "./store.mjs";

export function migrate(params, dataDir) {
  if (params?.protocol_version !== 1) throw new Error(`unsupported migration protocol ${JSON.stringify(params?.protocol_version)}`);
  const { from_format_version: from, to_format_version: to } = params;
  if (from !== STATE_FORMAT_VERSION || to !== STATE_FORMAT_VERSION) {
    throw new Error(`no migration from data format ${from} to ${to}; this package supports format ${STATE_FORMAT_VERSION} only`);
  }
  // Opening validates the staged state (and discards an interrupted temp write).
  openStore(dataDir);
  return { protocol_version: 1, format_version: STATE_FORMAT_VERSION };
}

function main() {
  const lines = createInterface({ input: process.stdin });
  lines.once("line", (line) => {
    let request;
    try {
      request = JSON.parse(line);
    } catch {
      process.exit(2);
    }
    let reply;
    try {
      if (request.method !== "kestral/app-data/migrate") throw new Error(`unknown method '${request.method}'`);
      reply = { jsonrpc: "2.0", id: request.id, result: migrate(request.params, process.env.APP_HOST_DATA_DIR) };
    } catch (error) {
      reply = { jsonrpc: "2.0", id: request.id ?? null, error: { code: -32000, message: error.message } };
    }
    process.stdout.write(`${JSON.stringify(reply)}\n`, () => process.exit(0));
  });
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  main();
}
