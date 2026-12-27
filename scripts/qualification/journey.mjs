// Runs as the ordinary desktop user and records what a first and a returning
// launch of an installed Kestral build actually do.
//
//   node journey.mjs <kestral binary> <output.json> first|returning
//
// `first` needs an empty profile. It configures a provider, chats, restarts and
// chats again. `returning` opens that same profile later, for example after a
// reinstall, and then removes the disposable credential through the UI.
import { execFile } from "node:child_process";
import { randomBytes } from "node:crypto";
import { existsSync } from "node:fs";
import { mkdir, readFile, readdir, rm, writeFile } from "node:fs/promises";
import { createServer } from "node:http";
import { homedir, userInfo } from "node:os";
import { dirname, join } from "node:path";
import { promisify } from "node:util";
import { launchDesktop } from "./desktop.mjs";

const run = promisify(execFile);
const windows = process.platform === "win32";
const MODEL = "kestral-qualification";
const MESSAGE = "Qualification message one";
const BUNDLED_APPS = ["Chat", "LLM Provider", "Artifacts", "Permissions", "File Broker"];

const [binary, output, phase] = process.argv.slice(2);
if (!binary || !output || !["first", "returning"].includes(phase)) {
  throw new Error("usage: journey.mjs <kestral binary> <output.json> first|returning");
}

const appId = "com.ma-zierl.host";
const profileRoot = windows
  ? join(process.env.APPDATA, appId)
  : join(process.env.XDG_CONFIG_HOME ?? join(homedir(), ".config"), appId);
// Shared between the two phases. It holds the disposable credential, stays
// outside the profile, and never enters the evidence.
const scratch = join(dirname(output), "journey-private.json");

const checks = [];
const record = (name, observed) => {
  checks.push({ name, observed });
  console.log(`ok - ${name}: ${typeof observed === "string" ? observed : JSON.stringify(observed)}`);
};
const require = (condition, message) => {
  if (!condition) throw new Error(message);
};

/** Loopback OpenAI-compatible endpoint that only answers the right credential. */
async function startProvider(credential, port) {
  const requests = { authorized: 0, refused: 0 };
  const server = createServer(async (request, response) => {
    if (request.headers.authorization !== `Bearer ${credential}`) {
      requests.refused += 1;
      response.writeHead(401, { "content-type": "application/json" })
        .end(JSON.stringify({ error: { message: "unexpected credential" } }));
      return;
    }
    if (request.url.endsWith("/models")) {
      response.writeHead(200, { "content-type": "application/json" })
        .end(JSON.stringify({ object: "list", data: [{ id: MODEL, object: "model" }] }));
      return;
    }
    let body = "";
    for await (const chunk of request) body += chunk;
    requests.authorized += 1;
    const base = { id: `reply-${requests.authorized}`, object: "chat.completion.chunk", created: 0, model: MODEL };
    // Naming the phase keeps an earlier reply from satisfying a later check.
    const content = `Synthetic ${phase} reply ${requests.authorized} from the qualification provider.`;
    const usage = { prompt_tokens: 1, completion_tokens: 1, total_tokens: 2 };
    if (JSON.parse(body).stream) {
      response.writeHead(200, { "content-type": "text/event-stream" });
      for (const event of [
        { ...base, choices: [{ index: 0, delta: { role: "assistant", content }, finish_reason: null }] },
        { ...base, choices: [{ index: 0, delta: {}, finish_reason: "stop" }], usage },
      ]) response.write(`data: ${JSON.stringify(event)}\n\n`);
      response.end("data: [DONE]\n\n");
    } else {
      response.writeHead(200, { "content-type": "application/json" }).end(JSON.stringify({
        ...base, object: "chat.completion", usage,
        choices: [{ index: 0, message: { role: "assistant", content }, finish_reason: "stop" }],
      }));
    }
  });
  await new Promise((resolve, reject) => server.once("error", reject).listen(port, "127.0.0.1", resolve));
  return { requests, port: server.address().port, close: () => new Promise((resolve) => { server.close(resolve); server.closeAllConnections(); }) };
}

/** Names of Kestral entries in the user's OS credential store, never values. */
async function vaultEntries() {
  if (windows) {
    const { stdout } = await run("cmdkey", ["/list"]);
    return stdout.split(/\r?\n/).filter((line) => line.includes("ai-app-host")).map((line) => line.trim());
  }
  const { stdout, stderr } = await run("secret-tool", ["search", "--all", "service", "ai-app-host"])
    .catch((error) => error);
  return `${stdout}\n${stderr}`.split("\n").filter((line) => line.startsWith("attribute.username"));
}

async function filesContaining(root, needle) {
  const found = [];
  for (const entry of await readdir(root, { recursive: true, withFileTypes: true })) {
    if (!entry.isFile()) continue;
    const path = join(entry.parentPath, entry.name);
    // The running WebView may hold a cache file exclusively on Windows; this
    // runs after Kestral closed, so an unreadable file is a real failure.
    if ((await readFile(path)).includes(needle)) found.push(path);
  }
  return found;
}

const openChat = async (app) => app.click("Chat", ".nav button");
const openProviders = async (app) => {
  await app.click("Settings", ".nav button");
  await app.click("Model providers", ".settings-nav button");
};

async function chat(app, text, reply, { newProvider = false } = {}) {
  await openChat(app);
  await app.waitFor(`(() => {
    const composer = document.querySelector('textarea[aria-label="chat message"]');
    if (!composer || composer.disabled) return false;
    Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value").set.call(composer, ${JSON.stringify(text)});
    composer.dispatchEvent(new Event("input", { bubbles: true }));
    return true;
  })()`, "the Chat composer");
  await app.click("send message");
  await app.waitFor(`(() => {
    if (document.body.innerText.includes(${JSON.stringify(reply)})) return true;
    // Since alpha.2 Chat asks once per provider. A later question is a failure,
    // so it stays open and the reply never comes.
    if (${newProvider}) [...document.querySelectorAll(".chrome-dialog button")]
      .find((button) => button.innerText.trim() === "Grant permission")?.click();
    return false;
  })()`, JSON.stringify(reply), 60_000);
  // Credential changes are refused while the Run is still being finalized.
  await app.waitFor("!document.querySelector('.cancel-run')", "the Chat Run to finish");
}

let app;
let provider;
try {
  await mkdir(dirname(output), { recursive: true });
  record("operating-system user", windows ? process.env.USERNAME : { name: userInfo().username, uid: process.getuid() });

  if (phase === "first") {
    require(!existsSync(profileRoot), `expected no profile at ${profileRoot}`);
    const credential = `disposable-${randomBytes(18).toString("hex")}`;
    provider = await startProvider(credential, 0);
    await writeFile(scratch, JSON.stringify({ credential, port: provider.port }), { mode: 0o600 });

    app = await launchDesktop(binary);
    const first = await app.chatInputReady();
    require(first.permissionReviews > 0, "a fresh profile must offer the bundled apps' permission review");
    record("first launch reaches a usable Chat composer", first);
    await writeFile(join(dirname(output), "first-launch.png"), await app.screenshot());

    await app.click("Apps", ".nav button");
    // Since alpha.2 bundled apps are folded away below the owner's own apps.
    await app.waitFor(`(() => {
      const bundled = document.querySelector("details.bundled-apps:not([open]) summary");
      bundled?.click();
      return document.body.innerText.includes(${JSON.stringify(BUNDLED_APPS[1])});
    })()`, "the bundled apps");
    for (const name of BUNDLED_APPS) await app.waitForText(name);
    record("bundled apps are installed", BUNDLED_APPS);
    for (const page of ["Artifacts", "System", "Settings"]) {
      await app.click(page, ".nav button");
      await app.waitFor(`document.querySelector('.nav [aria-current="page"]')?.innerText.trim() === ${JSON.stringify(page)}`, page);
    }
    record("navigation", "Apps, Artifacts, System and Settings opened");

    await openProviders(app);
    await app.click("Add another provider");
    // Alpha.1 asks for the whole profile id instead of a name.
    const named = await app.waitFor(`["Name", "Profile id"].find((label) =>
      [...document.querySelectorAll("label")].some((node) => node.innerText.trim().startsWith(label)))`, "the provider form");
    await app.fill(named, named === "Name" ? "qualification" : "llm-provider/qualification");
    await app.fill("Kind", "open-ai-compatible");
    await app.fill("Base URL", `http://127.0.0.1:${provider.port}/v1`);
    await app.fill("Default model", MODEL);
    require((await vaultEntries()).length === 0, "the credential store must start without Kestral entries");
    await app.fill("API key", credential);
    await app.click("Save key");
    const entries = await until(vaultEntries);
    record("provider credential is stored by the operating system", {
      store: windows ? "Windows Credential Manager" : "Secret Service (gnome-keyring)", entries,
    });
    await app.waitFor(`(() => {
      const box = document.querySelector(".default-after-save input");
      if (box && !box.checked) box.click();
      return box?.checked;
    })()`, "Use as Chat default");
    await app.click("Save");
    await app.waitForText("Saved");
    await chat(app, MESSAGE, "Synthetic first reply 1 ", { newProvider: true });
    record("provider answers through Chat with the stored credential", { ...provider.requests });

    await app.close();
    app = undefined;
    require((await filesContaining(profileRoot, credential)).length === 0, "the profile contains the credential in plain text");
    record("credential value is absent from every profile file", profileRoot);

    app = await launchDesktop(binary);
    const restart = await app.chatInputReady();
    require(restart.permissionReviews === 0, "a restart must not ask for the same permissions again");
    await app.waitForText(MESSAGE);
    await chat(app, "Qualification message two", "Synthetic first reply 2 ");
    require(provider.requests.refused === 0, "the provider saw a wrong credential");
    record("restart keeps permissions, conversation, provider and credential", restart);
    await writeFile(join(dirname(output), "after-restart.png"), await app.screenshot());
  } else {
    const { credential, port } = JSON.parse(await readFile(scratch, "utf8"));
    provider = await startProvider(credential, port);
    app = await launchDesktop(binary);
    const returning = await app.chatInputReady();
    require(returning.permissionReviews === 0, "a retained profile must not ask for the same permissions again");
    await app.waitForText(MESSAGE);
    await chat(app, "Qualification message three", "Synthetic returning reply 1 ");
    record("retained profile opens with its conversation, provider and credential", returning);

    await openProviders(app);
    await app.click("Edit qualification");
    await app.click("Clear key");
    await app.click("Clear");
    await until(async () => (await vaultEntries()).length === 0);
    record("Clear key removes the credential from the operating-system store", "no Kestral entry remains");
    await rm(scratch);
  }

  await app.close();
  app = undefined;
  await writeFile(output, `${JSON.stringify({ phase, binary, profileRoot, checks }, null, 2)}\n`);
} catch (error) {
  if (app) {
    console.error(await app.text().catch(() => "(page text unavailable)"));
    await app.screenshot().then((image) => writeFile(join(dirname(output), "failure.png"), image)).catch(() => {});
  }
  throw error;
} finally {
  await app?.close().catch(() => {});
  await provider?.close();
}

async function until(probe) {
  for (let attempt = 0; attempt < 50; attempt += 1) {
    const value = await probe();
    if (value === true || value?.length > 0) return value;
    await new Promise((resolve) => setTimeout(resolve, 200));
  }
  throw new Error("the operating-system credential store did not reach the expected state");
}
