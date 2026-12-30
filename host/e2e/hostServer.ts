import { spawn, spawnSync, type ChildProcess } from "node:child_process";
import { once } from "node:events";
import { fileURLToPath } from "node:url";

import { parseHostServerListenAddress } from "../../scripts/host-server-listen-address.mjs";

const providerWorker = (path: string) => fileURLToPath(new URL(`../provider-worker/${path}`, import.meta.url));

// The real backend binary on a loopback port with its own data directory.
export function hostServer(executable: string, dataDir: string, origin: string) {
  const env = {
    ...process.env,
    HOST_REMOTE_BIND: "127.0.0.1:0",
    HOST_REMOTE_ORIGIN: origin,
    KESTRAL_DATA_DIR: dataDir,
    // Tests install apps from this repository; a release build runs their
    // backends only with this.
    KESTRAL_ALLOW_UNSAFE_NATIVE_BACKENDS: "1",
    // Only a debug build looks for the packaged worker in the checkout.
    KESTRAL_PROVIDER_NODE: providerWorker(`runtime/${process.platform === "win32" ? "node.exe" : "node"}`),
    KESTRAL_PROVIDER_WORKER: providerWorker("dist/worker.mjs"),
  };
  let child: ChildProcess | undefined;
  return {
    pairingCode() {
      const pairing = spawnSync(executable, ["owner", "pair"], { cwd: dataDir, env, encoding: "utf8" });
      const code = pairing.stdout?.match(/valid for 10 minutes\): ([A-Za-z0-9_-]+)/)?.[1];
      if (!code) throw new Error(`Owner pairing failed: ${pairing.error ?? pairing.stderr}`);
      return code;
    },
    start() {
      const started = spawn(executable, [], { cwd: dataDir, env, stdio: ["ignore", "ignore", "pipe"] });
      child = started;
      return new Promise<string>((resolve, reject) => {
        let output = "";
        started.once("error", reject);
        started.once("exit", (code) => reject(new Error(`host-server exited (${code})\n${output}`)));
        started.stderr.on("data", (chunk) => {
          output += chunk;
          const address = parseHostServerListenAddress(output);
          if (address) resolve(address);
        });
      });
    },
    async stop() {
      if (!child || child.exitCode !== null || child.signalCode !== null) return;
      const exited = once(child, "exit");
      child.kill("SIGKILL");
      await exited;
    },
  };
}
