// Writes the scenario configuration for two machines created by vm-lan.sh and
// provisioned by qualify.sh. Everything here is recorded or compared later.
//
// Usage: node configure.mjs <work directory> <candidate directory>
import { readdir, readFile } from "node:fs/promises";
import { join, relative, sep } from "node:path";
import { fileURLToPath } from "node:url";

import { sha256 } from "./evidence.mjs";

const [work, candidateDirectory] = process.argv.slice(2);
const fileHash = async (...path) => sha256(await readFile(join(...path)));

async function clientHashes(directory) {
  const entries = await readdir(directory, { recursive: true, withFileTypes: true });
  const files = entries.filter((entry) => entry.isFile()).map((entry) => join(entry.parentPath, entry.name)).sort();
  return Object.fromEntries(await Promise.all(files.map(async (file) => [
    relative(directory, file).split(sep).join("/"),
    await fileHash(file),
  ])));
}

const candidate = JSON.parse(await readFile(join(candidateDirectory, "candidate.json"), "utf8"));
const archives = (await readdir(candidateDirectory)).filter((name) => /\.(?:tar\.gz|zip)$/.test(name)).sort();
const environment = process.env;
const guide = await readFile(fileURLToPath(new URL("../../../docs/lan-access.md", import.meta.url)), "utf8");
const ssh = (host) => ["ssh", "-F", join(work, "ssh_config"), host];

const config = {
  origin: "https://kestral.home.arpa",
  identity_facts: ["machine_id", "boot_id", "hostname", "mac", "ipv4"],
  // Port 22 is the owner's administrative SSH access; 443 is the HTTPS proxy.
  expected_open_ports: [22, 443],
  // The one rule the guide gives, run exactly as written.
  firewall_rule: guide.match(/^sudo ufw allow .+$/m)[0],
  router: {
    shell: ["bash", "-c"],
    impostor_address: "192.168.1.66",
    dns_file: join(work, "hosts", "kestral"),
    dns_reload: `sudo kill -HUP "$(cat ${join(work, "dnsmasq.pid")})" && sleep 1`,
  },
  backend: {
    shell: ssh("backend"),
    address: "192.168.1.20",
    account: "kestral",
    install_dir: "/opt/kestral",
    data_dir: "/home/kestral/.local/share/kestral-alpha",
    app_dir: "/srv/qualification-app",
    ca_root: "/var/lib/caddy/.local/share/caddy/pki/authorities/local/root.crt",
    reboot_command: "sudo systemctl reboot",
    host_server_sha256: await fileHash(work, "server", "host-server"),
  },
  browser: {
    shell: ssh("browser"),
    ws: "ws://127.0.0.1:9333/qualification",
    trust_command: [
      "sudo cp /tmp/kestral-root.crt /usr/local/share/ca-certificates/kestral-root.crt",
      "sudo update-ca-certificates >/dev/null",
      "mkdir -p ~/.pki/nssdb",
      "certutil -d sql:$HOME/.pki/nssdb -N --empty-password",
      "certutil -d sql:$HOME/.pki/nssdb -A -t C,, -n kestral-lan-ca -i /tmp/kestral-root.crt",
    ].join(" && "),
    restart_command: "sudo systemctl restart qualification-browser && timeout 30 bash -c 'until (exec 3<>/dev/tcp/127.0.0.1/9333) 2>/dev/null; do sleep 0.2; done'",
    client_sha256: await clientHashes(join(work, "client")),
  },
  record: {
    run: {
      url: environment.GITHUB_RUN_ID ? `${environment.GITHUB_SERVER_URL}/${environment.GITHUB_REPOSITORY}/actions/runs/${environment.GITHUB_RUN_ID}` : null,
      attempt: Number(environment.GITHUB_RUN_ATTEMPT ?? 1),
      harness_commit: environment.QUALIFICATION_COMMIT ?? null,
      runner_image: [environment.ImageOS, environment.ImageVersion].filter(Boolean).join(" ") || null,
    },
    candidate: {
      ...candidate,
      artifacts: await Promise.all(archives.map(async (name) => ({ name, sha256: await fileHash(candidateDirectory, name) }))),
    },
    topology: {
      kind: "two KVM virtual machines on one GitHub-hosted runner",
      machine_a: "backend: host-server on 127.0.0.1:4310 behind Caddy on 192.168.1.20:443",
      machine_b: "browser: Chromium with a virtual passkey authenticator on 192.168.1.50",
      network: "private bridge 192.168.1.0/24 without a physical port; the runner acts as the router with DHCP reservations and local DNS",
      image: "https://cloud-images.ubuntu.com/noble/current/noble-server-cloudimg-amd64.img",
      image_sha256: await fileHash(work, "noble-server-cloudimg-amd64.img"),
    },
    transport: "HTTPS with a certificate from Caddy's local CA (`tls internal`), trusted explicitly on machine B",
    not_covered: [
      "a physical second device, a physical network or a consumer router",
      "a hardware or platform passkey authenticator; Chromium's virtual one was used",
      "browsers other than Chromium",
      "a real language model; the scripted model only returns fixed replies",
    ],
  },
};
process.stdout.write(`${JSON.stringify(config, null, 2)}\n`);
