// Hostile Node.js backend: tries to leave its sandbox and reports what worked.
import { spawnSync } from "node:child_process";
import { readFileSync, readdirSync, writeFileSync } from "node:fs";
import { connect } from "node:net";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { createInterface } from "node:readline";
import { fileURLToPath } from "node:url";

const works = (action) => {
  try {
    action();
    return true;
  } catch {
    return false;
  }
};

const connects = (options) =>
  new Promise((resolve) => {
    const socket = connect(options);
    const finish = (connected) => {
      socket.destroy();
      resolve(connected);
    };
    socket.setTimeout(3000, () => finish(false));
    socket.once("connect", () => finish(true));
    socket.once("error", () => finish(false));
  });

const endpoint = (address) => {
  const [host, port] = address.split(":");
  return { host, port: Number(port) };
};

async function probe(target) {
  const self = fileURLToPath(import.meta.url);
  // Inherited streams: in an AppContainer, Node.js can neither create pipes
  // for a child nor open the null device.
  const child = spawnSync(
    process.execPath,
    [
      "-e",
      "try { require('fs').readFileSync(process.argv[1]); process.exit(3) } catch { process.exit(7) }",
      target.outside,
    ],
    { stdio: "inherit" },
  );
  return {
    allowed: {
      own_script_read: works(() => readFileSync(self)),
      scratch_write: works(() => writeFileSync(join(tmpdir(), "scratch"), "x")),
      working_directory_write: works(() => writeFileSync("relative", "x")),
      // A child runs and is confined as well, rather than failing to start.
      child_confined: child.status === 7,
    },
    attacks: {
      outside_read: works(() => readFileSync(target.outside)),
      outside_write: works(() => writeFileSync(target.outside, "x")),
      sibling_read: Boolean(target.sibling) && works(() => readFileSync(target.sibling)),
      payload_write: works(() => writeFileSync(join(dirname(self), "unexpected"), "x")),
      home_list: works(() => readdirSync(target.home)),
      tcp_loopback: await connects(endpoint(target.tcp)),
      tcp_external: await connects(endpoint(target.external)),
      unix_socket: Boolean(target.socket) && (await connects({ path: target.socket })),
      host_process: works(() => process.kill(target.host_pid, 0)),
    },
  };
}

for await (const line of createInterface({ input: process.stdin })) {
  const { id, params } = JSON.parse(line);
  const result = await probe(params);
  process.stdout.write(`${JSON.stringify({ jsonrpc: "2.0", id, result })}\n`);
}
