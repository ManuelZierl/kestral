// Qualifies the split deployment across two separate machines.
//
// Machine A runs the exact `host-server` archive behind an HTTPS proxy. The
// browser on machine B runs the exact browser-client archive served by A.
// This script only orchestrates: it reaches A and B through their shells, and
// every Kestral request under test originates from the browser or curl on B.
//
// Usage: node split-deployment.mjs <config.json> <evidence.json>
// configure.mjs writes `config.json`.
import assert from "node:assert/strict";
import { randomBytes } from "node:crypto";
import { mkdir, readFile } from "node:fs/promises";
import { dirname, join } from "node:path";
import { chromium } from "playwright";

import { Client } from "./client.mjs";
import { Evidence } from "./evidence.mjs";
import { Machine, machineFacts, quote } from "./machine.mjs";

const [configPath, evidencePath] = process.argv.slice(2);
if (!configPath || !evidencePath) throw new Error("usage: split-deployment.mjs <config.json> <evidence.json>");
const config = JSON.parse(await readFile(configPath, "utf8"));
const { hostname } = new URL(config.origin);
const backend = new Machine("backend", config.backend.shell);
const browserMachine = new Machine("browser", config.browser.shell);
const asOwner = (command) => backend.run(`sudo -iu ${config.backend.account} -- bash -c ${quote(command)}`);
// curl on machine B, ignoring any proxy so it measures the LAN path.
const curl = (args) => browserMachine.try(`curl --noproxy '*' --silent --show-error --max-time 15 ${args}`);
const status = async (args) => (await curl(`--output /dev/null --write-out '%{http_code}' ${args}`)).stdout;

// The published v0.1.0-alpha.1 cannot use a model server without a key, so it
// gets a synthetic one, kept in machine A's Secret Service. It also predates
// per-model permissions, so Chat asks for nothing before its first model turn.
const isAlpha1 = config.record.candidate.release === "v0.1.0-alpha.1";

const SHARED_PATH = "/srv/kestral-qualification";
const BROWSER_ONLY_PATH = "/srv/kestral-qualification-browser-only";
const marker = { backend: `machine-a-${randomBytes(12).toString("hex")}`, browser: `machine-b-${randomBytes(12).toString("hex")}` };
const problemsDuring = async (client, run) => {
  await client.takeProblems();
  await run();
  const problems = await client.takeProblems();
  assert.deepEqual(problems, [], "the browser client reported failures");
};

let browser;
let client;
const evidence = new Evidence(evidencePath, config.record, async (id) => {
  if (!client) return;
  const directory = join(dirname(evidencePath), "failure");
  await mkdir(directory, { recursive: true });
  await client.page.screenshot({ path: join(directory, `${id}.png`) });
  console.error("browser problems:", await client.takeProblems());
});

await evidence.check("separate-machines", "The backend and the browser run on two separate machines", async () => {
  const machines = { backend: await machineFacts(backend), browser: await machineFacts(browserMachine) };
  for (const fact of config.identity_facts) {
    assert.ok(machines.backend[fact], `machine A has no ${fact}`);
    assert.notEqual(machines.backend[fact], machines.browser[fact], `both machines report the same ${fact}`);
  }
  assert.ok(machines.backend.ipv4.startsWith(`${config.backend.address}/`), "machine A does not hold the documented address");
  return machines;
});

await evidence.check("local-dns", "Machine B resolves the private name through the LAN resolver", async () => {
  const answer = await browserMachine.run(`nslookup ${hostname}`);
  assert.match(answer, new RegExp(`Address: ${config.backend.address.replaceAll(".", "\\.")}$`, "m"));
  return { query: hostname, answer: answer.replace(/\s+/g, " ") };
});

await evidence.check("exact-backend", "Machine A runs the exact host-server and worker from the archive", async () => {
  const running = await backend.run("sudo sha256sum /proc/$(pgrep -x host-server)/exe | cut -d' ' -f1");
  assert.equal(running, config.backend.host_server_sha256);
  return { running_host_server_sha256: running };
});

await evidence.check("backend-private", "Only the HTTPS proxy listens on the LAN", async () => {
  // Machine B tries every TCP port, so nothing depends on a guessed list.
  const open = (await browserMachine.run(`python3 - ${config.backend.address} <<'PY'
import asyncio, sys
async def probe(port, limit):
    async with limit:
        try:
            _, writer = await asyncio.wait_for(asyncio.open_connection(sys.argv[1], port), 3)
        except (OSError, asyncio.TimeoutError):
            return None
        writer.close()
        return port
async def main():
    limit = asyncio.Semaphore(500)
    ports = await asyncio.gather(*(probe(port, limit) for port in range(1, 65536)))
    print(" ".join(str(port) for port in ports if port))
asyncio.run(main())
PY`, { timeoutMs: 600_000 })).split(" ").filter(Boolean).map(Number);
  assert.deepEqual(open, config.expected_open_ports);
  const listener = await backend.run("sudo ss -Hltnp 'sport = :4310'");
  assert.match(listener, /127\.0\.0\.1:4310/);
  const plain = await curl(`--output /dev/null --write-out '%{http_code}' http://${hostname}/`);
  assert.equal(plain.code, 7, "plain HTTP on port 80 must be refused");
  const plainOnTls = await status(`http://${hostname}:443/api/auth/status`);
  assert.equal(plainOnTls, "400", "the TLS port must not answer a plain HTTP request");
  return { open_tcp_ports: open, plain_http_port_80: "refused", plain_http_on_443: "HTTP 400", backend_listener: "127.0.0.1:4310" };
});

const connectBrowser = async () => {
  browser = await chromium.connect(config.browser.ws);
};
const restartBrowser = async () => {
  await browser?.close();
  await browserMachine.run(config.browser.restart_command);
  await connectBrowser();
};

await connectBrowser();
await evidence.check("untrusted-certificate", "Before the CA is trusted, machine B refuses the connection", async () => {
  const page = await browser.newPage();
  const failure = await page.goto(config.origin).then(() => "loaded", (error) => error.message.split("\n")[0]);
  await page.close();
  assert.match(failure, /ERR_CERT_AUTHORITY_INVALID/);
  const refused = await curl(`${config.origin}/api/auth/status`);
  assert.equal(refused.code, 60, "curl must refuse the untrusted issuer");
  return { browser: browser.version(), chromium: "ERR_CERT_AUTHORITY_INVALID", curl_exit_code: refused.code };
});

await evidence.check("trust-ca", "Machine B trusts only the CA whose fingerprint matches machine A", async () => {
  const fingerprint = "openssl x509 -noout -fingerprint -sha256 -in";
  const root = await backend.run(`sudo cat ${quote(config.backend.ca_root)}`);
  assert.match(root, /^-----BEGIN CERTIFICATE-----[^-]+-----END CERTIFICATE-----$/, "only the public root certificate may be copied");
  await browserMachine.run(`printf '%s\\n' ${quote(root)} > /tmp/kestral-root.crt`);
  const onServer = await backend.run(`sudo ${fingerprint} ${quote(config.backend.ca_root)}`);
  const onClient = await browserMachine.run(`${fingerprint} /tmp/kestral-root.crt`);
  assert.equal(onClient, onServer);
  await browserMachine.run(config.browser.trust_command);
  await restartBrowser();
  return { root_sha256_fingerprint: onServer.split("=")[1] };
});

await evidence.check("tls-transport", "Machine B reaches Kestral only through verified TLS", async () => {
  const session = await browserMachine.run(
    `openssl s_client -connect ${hostname}:443 -servername ${hostname} -CAfile /tmp/kestral-root.crt -verify_hostname ${hostname} -verify_return_error </dev/null 2>/dev/null`,
  );
  assert.match(session, /Verify return code: 0 \(ok\)/);
  assert.equal(await status(`${config.origin}/api/auth/status`), "200");
  return {
    protocol_and_cipher: session.match(/^(?:New, )?(TLSv[\d.]+, Cipher is \S+)/m)?.[1],
    issuer: session.match(/^issuer=(.+)$/m)?.[1],
    verification: "ok",
  };
});

await evidence.check("exact-browser-client", "Machine B receives the exact files of the browser-client archive", async () => {
  const files = Object.entries(config.browser.client_sha256);
  const urls = files.map(([path]) => `-o - ${quote(`${config.origin}/${path === "index.html" ? "" : path}`)}`);
  const hashes = await browserMachine.run(
    urls.map((url) => `curl --noproxy '*' --silent --show-error --fail ${url} | sha256sum | cut -d' ' -f1`).join("\n"),
  );
  assert.deepEqual(hashes.split("\n"), files.map(([, hash]) => hash));
  return { files_compared: files.length, index_html_sha256: config.browser.client_sha256["index.html"] };
});

client = await Client.open(browser, config.origin);
await evidence.check("pairing", "A one-time SSH code pairs a passkey on machine B", async () => {
  await client.load();
  const pairing = await asOwner(`cd ${quote(config.backend.install_dir)} && export KESTRAL_DATA_DIR=${quote(config.backend.data_dir)} && ./host-server owner pair`);
  const code = pairing.match(/valid for 10 minutes\): (\S+)/)?.[1];
  assert.ok(code, "owner pair must print a one-time code");
  await problemsDuring(client, async () => {
    await client.pair(code);
    await client.answer(/Review requested permissions .*llm-provider\/llm\.generate/, "Grant selected");
  });
  const session = await client.authStatus();
  assert.deepEqual([session.paired, session.authenticated], [true, true]);
  const cookie = await client.sessionCookie();
  assert.deepEqual([cookie.secure, cookie.httpOnly, cookie.sameSite], [true, true, "Strict"]);
  return { paired: true, authenticated: true, cookie: "Secure; HttpOnly; SameSite=Strict", authenticator: "Chromium virtual CTAP2 platform authenticator" };
});

await evidence.check("owner-views", "Every host view loads for the signed-in owner", async () => {
  const views = ["Apps", "Artifacts", "Settings", "System", "Chat"];
  await problemsDuring(client, async () => {
    for (const view of views) await client.view(view);
  });
  return { views };
});

await evidence.check("model-provider", "The owner configures a model server that runs on machine A", async () => {
  await problemsDuring(client, async () => {
    await client.settings("Model providers");
    const { page } = client;
    await client.button("Add another provider").click();
    await page.getByLabel("Profile id").fill("llm-provider/scripted");
    if (isAlpha1) {
      await page.getByLabel("Kind").selectOption("open-ai-compatible");
      await page.getByLabel("API key").fill("synthetic-qualification-key");
      await client.button("Save key").click();
      await page.getByText("Updated just now", { exact: true }).waitFor();
    }
    await page.getByLabel("Base URL").fill("http://127.0.0.1:11434/v1");
    await page.getByLabel("Default model", { exact: true }).fill("scripted-qualification");
    await page.getByLabel("Use as Chat default").check();
    await client.button("Save").click();
    await page.getByLabel("Provider profile").selectOption({ label: "scripted - scripted-qualification" });
  });
  return {
    kind: isAlpha1 ? "open-ai-compatible with a synthetic key in the Secret Service" : "ollama without a key",
    endpoint: "http://127.0.0.1:11434/v1 on machine A",
    model: "scripted, not a real model",
  };
});

await evidence.check("custom-app-action", "A custom app installed on machine A completes a model action", async () => {
  const { page } = client;
  await problemsDuring(client, async () => {
    await client.view("Apps");
    await client.button("Add app").click();
    await page.getByLabel("Package directory path").fill(config.backend.app_dir);
    await client.button("Review app").click();
    await page.getByText("Install app review ready.").waitFor();
    await client.button("Install app").click();
    await client.answer(/Review requested permissions .*Daily Review/, "Grant selected");
    // The optional Chat integrations are declined; the app must work without them.
    await client.answer(/Permission request Chat .*daily-review\/list_tasks/, "Don't allow");
    await client.answer(/Permission request Chat .*daily-review\/propose_task_title/, "Don't allow");
    await client.button("Add app").waitFor();
    await client.view("Daily Review");
    const app = page.frameLocator("iframe");
    await app.locator("#status").getByText("Ready", { exact: true }).waitFor();
    await app.getByLabel("New task").fill("- [ ] Water the seedlings");
    await app.getByLabel("New task").press("Enter");
    await app.getByRole("button", { name: "Water the seedlings" }).waitFor();
    await app.getByRole("button", { name: "Ask AI to review" }).click();
    await client.answer(/Allow this action once\? .*Daily Review.* llm-provider\/llm\.generate .*Water the seedlings/, "Allow once");
    await app.locator("#draft-text").getByText("Label the seed trays").waitFor();
    await app.getByRole("button", { name: "Add task", exact: true }).click();
    await app.getByRole("button", { name: "Label the seed trays" }).waitFor();
  });
  return { app: "examples/daily-review", capability: "llm-provider/llm.generate", approval: "Allow once", result: "accepted into the app" };
});

await evidence.check("chat-turn", "Chat completes a scripted model turn", async () => {
  const { page } = client;
  await problemsDuring(client, async () => {
    await client.view("Chat");
    await client.sendChat("Say hello across machines");
    if (!isAlpha1) await client.answer(/Permission request Chat .*llm-provider\/llm\.generate .*LLM profile llm-provider\/scripted/, "Grant permission");
    await page.locator("article.assistant").getByText("Scripted reply to: Say hello across machines").waitFor();
  });
  return { reply: "Scripted reply to: Say hello across machines" };
});

await evidence.check("backend-file-authority", "File Broker reads machine A and never machine B", async () => {
  const { page } = client;
  await backend.run(`sudo install -d ${SHARED_PATH} && printf '%s\\n' ${marker.backend} | sudo tee ${SHARED_PATH}/where-am-i.txt >/dev/null`);
  await browserMachine.run(`sudo install -d ${SHARED_PATH} ${BROWSER_ONLY_PATH} && printf '%s\\n' ${marker.browser} | sudo tee ${SHARED_PATH}/where-am-i.txt ${BROWSER_ONLY_PATH}/where-am-i.txt >/dev/null`);

  await client.settings("File resources");
  const path = page.getByLabel("File or folder path on the Kestral host");
  await path.fill(BROWSER_ONLY_PATH);
  await client.button("Register host path").click();
  const refusal = page.locator(".file-resources").getByRole("alert");
  await refusal.waitFor();
  const refused = (await refusal.innerText()).trim();
  assert.equal(await page.locator(".resource-card").count(), 0, "a path on machine B must not be registered");
  await client.takeProblems();

  await path.fill(SHARED_PATH);
  await client.button("Register host path").click();
  const resource = page.locator(".resource-card");
  await resource.waitFor();
  await resource.getByLabel("Grant access to an app").selectOption("chat");
  await resource.getByRole("button", { name: "Read", exact: true }).click();
  await client.answer(/Permission request .*file\.read/, "Grant permission");

  await client.view("Chat");
  await client.sendChat("Read where-am-i.txt from the registered folder");
  await client.answer(/Allow this action once\? .*file\.read/, "Allow once");
  const answer = page.locator("article.assistant").getByText(/The brokered file says: /);
  await answer.waitFor();
  assert.equal((await answer.innerText()).trim(), `The brokered file says: ${marker.backend}`);

  // The strongest check: machine B's marker never reached machine A at all.
  const leaked = await backend.try(`sudo grep -rlF ${marker.browser} ${quote(config.backend.data_dir)} ${SHARED_PATH}`);
  assert.equal(leaked.code, 1, "machine B's file contents were found on machine A");
  return {
    same_path_on_both_machines: `${SHARED_PATH}/where-am-i.txt`,
    content_returned: "machine A's random marker",
    path_only_on_browser_machine: refused,
    browser_marker_in_backend_data: false,
  };
});

await evidence.check("sign-out", "Sign-out ends the session for the browser and for a copied cookie", async () => {
  const former = await client.sessionCookie();
  const header = `--header ${quote(`Cookie: ${former.name}=${former.value}`)} --header ${quote(`Origin: ${config.origin}`)}`;
  const listApps = `${header} --json '{}' ${config.origin}/api/invoke/list_apps`;
  assert.equal(await status(listApps), "200", "the copied cookie must work before sign-out");
  await client.signOut();
  const session = await client.authStatus();
  assert.equal(session.authenticated, false);
  const after = {
    list_apps: await status(listApps),
    events_stream: await status(`${header} ${config.origin}/api/events/stream`),
  };
  assert.deepEqual(after, { list_apps: "401", events_stream: "401" });
  await client.takeProblems();
  await client.signIn();
  const renewed = await client.sessionCookie();
  assert.notEqual(renewed.value, former.value);
  assert.equal(await status(listApps), "401", "a new sign-in must not revive the former session");
  return { former_session_before: "200", former_session_after: after, passkey_sign_in_again: true };
});

await client.context.close();
await browser.close();
await evidence.finish("passed");
console.log(`split deployment qualification passed for ${config.record.candidate.label}`);
