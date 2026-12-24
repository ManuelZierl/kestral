// Validates the everyday life of the docs/lan-access.md setup from machine B:
// firewall, impostor certificate, pairing, use, backend and server restarts,
// passkey reset. Runs after split-deployment.mjs on the same two machines.
//
// Usage: node lan-access.mjs <config.json> <evidence.json>
import assert from "node:assert/strict";

import { Deployment } from "./deployment.mjs";
import { Machine, quote } from "./machine.mjs";

const [configPath, evidencePath] = process.argv.slice(2);
if (!configPath || !evidencePath) throw new Error("usage: lan-access.mjs <config.json> <evidence.json>");
const deployment = await Deployment.load(configPath);
const { config, origin, hostname, isAlpha1, backend, browserMachine } = deployment;
const router = new Machine("router", config.router.shell);
const address = config.backend.address;
const signedOut = { list_apps: "401", events_stream: "401" };
const signedIn = { list_apps: "200", events_stream: "200" };

const evidence = deployment.evidence(evidencePath, "lan-access");

/** Waits until the restarted service answers machine B through the proxy. */
async function untilServing() {
  for (let attempt = 0; attempt < 60; attempt += 1) {
    if (await deployment.status(`${origin}/api/auth/status`) === "200") return;
    await new Promise((resolve) => setTimeout(resolve, 1_000));
  }
  throw new Error("the backend did not answer within a minute");
}

/** The task and the chats from the previous scenario prove the profile survived. */
async function assertWorkspaceKept() {
  const { client } = deployment;
  await client.view("Daily Review");
  await client.page.frameLocator("iframe").getByRole("button", { name: "Label the seed trays" }).waitFor();
}

async function chat(message) {
  const { client } = deployment;
  await client.view("Chat");
  await client.sendChat(message);
  await client.page.locator("article.assistant").getByText(`Scripted reply to: ${message}`).waitFor();
}

await evidence.check("firewall", "The documented UFW rule admits the LAN and nobody else", async () => {
  // The router plays a guest device: an address outside the allowed subnet.
  const guest = () => router.try(`curl --noproxy '*' --interface 10.99.0.1 --insecure --silent --output /dev/null --connect-timeout 5 --resolve ${hostname}:443:${address} ${origin}`);
  assert.equal((await guest()).code, 0, "without the firewall the guest device must reach the proxy, or this check proves nothing");
  await backend.run(`sudo ufw allow from 192.168.1.1 to any port 22 proto tcp && ${config.firewall_rule} && sudo ufw --force enable`);
  const blocked = await guest();
  assert.equal(blocked.code, 28, "a device outside the allowed subnet must not reach the proxy");
  assert.equal(await deployment.status(`${origin}/api/auth/status`), "200");
  const refused = {};
  for (const port of [80, 2019, 4310]) {
    const probe = await browserMachine.try(`timeout 5 bash -c 'exec 3<>/dev/tcp/${address}/${port}'`);
    assert.notEqual(probe.code, 0, `port ${port} must not be reachable from machine B`);
    refused[port] = "unreachable";
  }
  return { rule: config.firewall_rule, browser_machine: "HTTPS works", device_outside_subnet: "times out", other_ports: refused };
});

await deployment.connectBrowser();
await evidence.check("impostor", "Machine B refuses another device that answers to the same name", async () => {
  const { impostor_address: impostor, dns_file: dnsFile, dns_reload: dnsReload } = config.router;
  const pointAt = (target) => router.run(`echo ${quote(`${target} ${hostname}`)} | sudo tee ${quote(dnsFile)} >/dev/null && ${dnsReload}`);
  await pointAt(impostor);
  try {
    await deployment.restartBrowser();
    assert.match(await browserMachine.run(`nslookup ${hostname}`), new RegExp(`Address: ${impostor.replaceAll(".", "\\.")}$`, "m"));
    const page = await deployment.browser.newPage();
    const failure = await page.goto(origin).then(() => "loaded", (error) => error.message.split("\n")[0]);
    await page.close();
    assert.match(failure, /ERR_CERT_AUTHORITY_INVALID/);
    assert.equal((await deployment.curl(origin)).code, 60);
  } finally {
    await pointAt(address);
    await deployment.restartBrowser();
  }
  return { impostor_certificate: `self-signed for ${hostname}`, chromium: "ERR_CERT_AUTHORITY_INVALID", curl_exit_code: 60 };
});

const client = await deployment.openClient();
await evidence.check("check-connection", "The sign-in page explains the connection before pairing", async () => {
  await client.load();
  assert.equal(await client.page.getByLabel("Host URL").inputValue(), origin);
  if (isAlpha1) return "This release has no Check connection button; Host URL defaulted to the page origin.";
  await client.button("Check connection").click();
  const message = await client.page.getByRole("status").innerText();
  assert.match(message, /^Kestral API reachable\./);
  return message;
});

await evidence.check("pair-second-browser", "A one-time code pairs one more browser and then expires", async () => {
  const code = await deployment.pairingCode();
  await deployment.withoutProblems(() => client.pair(code));
  assert.deepEqual(await deployment.replay(await client.sessionCookie()), signedIn);
  const reused = await deployment.curl(
    `--write-out '%{http_code}' --output /dev/null --header ${quote(`Origin: ${origin}`)} --json ${quote(JSON.stringify({ pairing_code: code }))} ${origin}/api/auth/register/start`,
  );
  assert.equal(reused.stdout, "401");
  return { paired: true, used_code_again: "HTTP 401" };
});

await evidence.check("normal-use", "The paired browser uses Chat, the custom app and live updates", async () => {
  await deployment.withoutProblems(async () => {
    await assertWorkspaceKept();
    await chat("Everyday use over the LAN");
  });
  return { custom_app: "Daily Review with its earlier tasks", chat: "scripted reply received" };
});

await evidence.check("backend-restart", "A backend restart ends sessions but keeps the passkey and the workspace", async () => {
  const former = await client.sessionCookie();
  await backend.run("sudo systemctl restart kestral");
  await untilServing();
  assert.deepEqual(await deployment.replay(former), signedOut);
  await client.signInButton().waitFor({ timeout: 60_000 });
  await client.takeProblems();
  let afterSignIn = "works without a reload";
  await deployment.withoutProblems(async () => {
    await client.signIn();
    if (isAlpha1) {
      // This release keeps the expired session's error until the page reloads.
      const stale = client.page.getByRole("alert").getByText("owner session is missing or expired");
      const shown = await stale.waitFor({ timeout: 5_000 }).then(() => true, () => false);
      afterSignIn = `stale "owner session is missing or expired" error ${shown ? "shown" : "not shown"}; page reloaded`;
      await client.page.reload();
    }
    await deployment.declineChatIntegrations();
    await assertWorkspaceKept();
    await chat("After the backend restart");
  });
  return { former_session: signedOut, browser: "returned to the sign-in page by itself", passkey: "still valid", after_sign_in: afterSignIn, workspace: "kept" };
});

await evidence.check("server-reboot", "After a server reboot everything returns without an SSH session", async () => {
  const bootId = () => backend.run("cat /proc/sys/kernel/random/boot_id");
  const before = await bootId();
  await backend.try(config.backend.reboot_command);
  await untilServing();
  assert.notEqual(await bootId(), before, "machine A did not reboot");
  await client.page.reload();
  await client.signIn();
  await deployment.declineChatIntegrations();
  await assertWorkspaceKept();
  return { backend_and_proxy: "started at boot", certificate: "still trusted", passkey: "still valid", workspace: "kept" };
});

await evidence.check("passkey-reset", "Owner reset revokes every passkey and session but keeps the workspace", async () => {
  const former = await client.sessionCookie();
  const reset = `sudo -iu ${config.backend.account} -- bash -c ${quote(deployment.ownerCommand("reset --confirm"))}`;
  const live = await backend.try(reset);
  assert.notEqual(live.code, 0, "reset must refuse to run beside a live backend");
  assert.match(live.stderr, /stop the backend before resetting owner authentication/);

  await backend.run("sudo systemctl stop kestral");
  const otherOrigin = await backend.try(`sudo -iu ${config.backend.account} -- timeout 10 env HOST_REMOTE_ORIGIN=https://other.home.arpa HOST_RESOURCE_DIR=${config.backend.install_dir} KESTRAL_DATA_DIR=${config.backend.data_dir} ${config.backend.install_dir}/host-server`);
  assert.ok(![0, 124].includes(otherOrigin.code), "a changed origin must not start with the old passkeys");
  await backend.run(reset);
  await backend.run("sudo systemctl start kestral");
  await untilServing();

  assert.deepEqual(await deployment.replay(former), signedOut);
  await client.page.reload();
  await client.signInButton().click();
  const refusal = client.page.getByRole("alert");
  await refusal.waitFor();
  const refused = await refusal.innerText();
  assert.match(refused, /no owner passkey is registered/);
  await client.pair(await deployment.pairingCode());
  await deployment.declineChatIntegrations();
  await assertWorkspaceKept();
  return {
    reset_beside_live_backend: "refused",
    changed_origin_before_reset: otherOrigin.stderr.trim().split("\n").at(-1),
    former_session: signedOut,
    former_passkey: refused,
    pair_again: "works",
    workspace: "kept",
  };
});

await deployment.close();
await evidence.finish("passed", { commands_refused_for_load: client.refusedForLoad });
console.log(`LAN access validation passed for ${config.record.candidate.label}`);
