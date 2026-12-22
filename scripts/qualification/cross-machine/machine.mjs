import { spawn } from "node:child_process";

/** One machine under test, reached only through its shell (normally `ssh`). */
export class Machine {
  constructor(name, shell) {
    if (!Array.isArray(shell) || shell.length === 0) throw new Error(`${name} needs a shell command`);
    this.name = name;
    this.shell = shell;
  }

  /** Runs a command line and returns `{ code, stdout, stderr }` without judging it. */
  async try(command, { timeoutMs = 120_000 } = {}) {
    const [program, ...prefix] = this.shell;
    const child = spawn(program, [...prefix, command], { stdio: ["ignore", "pipe", "pipe"], timeout: timeoutMs });
    let stdout = "";
    let stderr = "";
    child.stdout.setEncoding("utf8").on("data", (chunk) => { stdout += chunk; });
    child.stderr.setEncoding("utf8").on("data", (chunk) => { stderr += chunk; });
    const code = await new Promise((resolve, reject) => {
      child.once("error", reject);
      child.once("close", (exit, signal) => resolve(exit ?? signal));
    });
    return { code, stdout, stderr };
  }

  /** Runs a command line that must succeed and returns its trimmed stdout. */
  async run(command, options) {
    const { code, stdout, stderr } = await this.try(command, options);
    if (code !== 0) throw new Error(`${this.name}: \`${command.slice(0, 200)}\` exited with ${code}\n${stderr.slice(-2000)}`);
    return stdout.trim();
  }
}

/** Quotes one value for a POSIX shell. */
export function quote(value) {
  return `'${String(value).replaceAll("'", `'\\''`)}'`;
}

/** Identity facts that tell two machines apart from two names for one machine. */
export async function machineFacts(machine) {
  const facts = await machine.run(`
    . /etc/os-release
    printf 'os=%s\\n' "$PRETTY_NAME"
    printf 'kernel=%s\\n' "$(uname -sr)"
    printf 'architecture=%s\\n' "$(uname -m)"
    printf 'hostname=%s\\n' "$(hostname)"
    printf 'machine_id=%s\\n' "$(cat /etc/machine-id)"
    printf 'boot_id=%s\\n' "$(cat /proc/sys/kernel/random/boot_id)"
    printf 'virtualization=%s\\n' "$(systemd-detect-virt || true)"
    interface="$(ip -4 route show default | awk '{print $5; exit}')"
    printf 'interface=%s\\n' "$interface"
    printf 'mac=%s\\n' "$(cat "/sys/class/net/$interface/address")"
    printf 'ipv4=%s\\n' "$(ip -4 -o addr show dev "$interface" | awk '{print $4; exit}')"
    printf 'root_filesystem=%s\\n' "$(findmnt -no UUID /)"
  `);
  return Object.fromEntries(facts.split("\n").map((line) => {
    const separator = line.indexOf("=");
    return [line.slice(0, separator), line.slice(separator + 1)];
  }));
}
