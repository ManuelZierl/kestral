// Uses Kestral Chat in the browser of a phone operating system: iOS Safari in
// Apple's simulator or Android Chrome in Google's emulator. The client and
// host-server are the real builds; only the model is scripted.
//
//   node scripts/qualification/mobile/journey.mjs --platform ios --host-server target/debug/host-server --output evidence
//
// Needs a running Appium server. .github/workflows/qualify-mobile.yml has the
// full setup. These are not physical phones; the evidence says so.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdir, mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";

import { longReply } from "../../../host/e2e/content.ts";
import { startFakeModel } from "../../../host/e2e/fakeModel.ts";
import { startGateway } from "../../../host/e2e/gateway.ts";
import { hostServer } from "../../../host/e2e/hostServer.ts";
import { findLayoutProblems, isReachable, SIDEWAYS } from "../../../host/e2e/layout.ts";
import { runContext, writeEvidence } from "../evidence.mjs";
import { connectPhone, until } from "./phone.mjs";

const { values: options } = parseArgs({ options: {
  platform: { type: "string" },
  "host-server": { type: "string" },
  output: { type: "string" },
  appium: { type: "string", default: "http://127.0.0.1:4723" },
  capabilities: { type: "string", default: "{}" },
} });
const { platform } = options;
const ios = platform === "ios";
const output = resolve(options.output);
await mkdir(output, { recursive: true });

const dataDir = await mkdtemp(join(tmpdir(), "kestral-mobile-"));
const model = await startFakeModel({ "Long code": longReply });
const gateway = await startGateway(fileURLToPath(new URL("../../../host/build", import.meta.url)), 0);
const origin = `http://localhost:${gateway.port}`;
const backend = hostServer(resolve(options["host-server"]), dataDir, origin);
const checks = [];
const PIN = "1234";
let phone;

async function check(name, run) {
  const started = Date.now();
  try {
    const detail = await run();
    checks.push({ name, passed: true, ...(detail === undefined ? {} : { detail }) });
    console.log(`ok - ${name} (${Date.now() - started} ms)${detail === undefined ? "" : ` ${JSON.stringify(detail)}`}`);
  } catch (error) {
    checks.push({ name, passed: false, error: String(error.message) });
    console.log(`not ok - ${name}: ${error.stack}`);
    await phone.describe(`failed-${checks.length}`);
    console.log("trace", JSON.stringify(await phone.web(() => window.trace && ({
      now: Math.round(performance.now()), taps: window.trace.taps, open: [...window.trace.open.values()],
      first: window.trace.sent.slice(0, 40), last: window.trace.sent.slice(-10),
    })).catch(String)));
  }
}

/** Call a host command with the owner session of the page. */
async function command(name, args = {}) {
  await phone.web((name, args) => {
    window.commandAnswer = undefined;
    fetch(`/api/invoke/${name}`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(args),
    }).then(async (response) => { window.commandAnswer = { ok: response.ok, body: await response.json() }; })
      .catch((error) => { window.commandAnswer = { ok: false, body: String(error) }; });
  }, name, args);
  const answer = await until(`${name} to answer`, () => phone.web(() => window.commandAnswer ?? null));
  if (answer.ok) return answer.body;
  if (answer.body?.code !== "kernel_busy") throw new Error(`${name}: ${JSON.stringify(answer.body)}`);
  await sleep(200);
  return command(name, args);
}

const labelled = (label) => `[aria-label="${label}"]`;
const reachable = (label) => phone.web(
  `(selector) => (${isReachable})(document.querySelector(selector))`, labelled(label));
const layout = async (view) => {
  await phone.capture(view.replaceAll(" ", "-"));
  assert.deepEqual(await phone.web(findLayoutProblems, SIDEWAYS), [], view);
};
const viewport = () => phone.web(() => ({
  width: innerWidth, height: innerHeight, visible: Math.round(visualViewport.height), top: Math.round(visualViewport.offsetTop),
}));
const draft = () => phone.web((selector) => document.querySelector(selector).value, labelled("chat message"));
const runs = (text) => model.prompts.filter((prompt) => prompt === text).length;

const keyboardOpen = () => phone.web(() => {
  const sides = [screen.width, screen.height];
  const height = screen.orientation.type.startsWith("landscape") ? Math.min(...sides) : Math.max(...sides);
  return visualViewport.height < 0.6 * height;
});
/** The text starts with a capital letter, because keyboards write one by themselves. */
async function type(text) {
  await phone.press("chat message");
  await until("the on-screen keyboard", keyboardOpen);
  if (ios) {
    const field = await phone.find("chat message");
    await phone.call("POST", `/element/${field}/value`, { text });
  } else {
    // Appium's own typing would replace the keyboard that is being checked.
    adb("shell", "input", "text", text.replaceAll(" ", "%s"));
  }
  await until("the typed text", async () => (await draft()).includes(text));
}
async function send(text) {
  await type(text);
  await phone.press("send message");
}
/** Its passkey service only notices a change, and not always the first one. */
async function enrollFace() {
  for (const isEnabled of [false, true]) {
    await phone.mobile("enrollBiometric", { isEnabled });
    await sleep(3_000);
  }
}
const threadListOpen = () => phone.web(() =>
  [...document.querySelectorAll('[aria-label="delete chat"]')].some((button) => button.checkVisibility()));
async function newChat() {
  // The address stays the same, so the old page must be told from the new one.
  await phone.web(() => { window.leaving = true; });
  await phone.open(origin);
  await until("the page to load again", () => phone.web(() =>
    !window.leaving && document.body.innerText.includes("Host connected")));
  await phone.web(() => {
    // Taps and unfinished requests, for the log of a failed check.
    window.trace = { taps: [], open: new Map(), sent: [] };
    for (const kind of ["touchstart", "touchend", "touchcancel", "click"]) {
      document.addEventListener(kind, (event) => window.trace.taps.push(
        `${Math.round(performance.now())} ${kind} ${event.target.getAttribute?.("aria-label") ?? event.target.innerText?.slice(0, 20)}`), true);
    }
    const original = window.fetch;
    window.fetch = (...args) => {
      const key = {};
      const path = `${Math.round(performance.now())} ${String(args[0]).split("/api/")[1]}`;
      window.trace.open.set(key, path);
      return original(...args).then((response) => { if (/chat/.test(path)) window.trace.sent.push(`${path} ${response.status}`); return response; },
        (error) => { window.trace.sent.push(`${path} ${error}`); throw error; }).finally(() => window.trace.open.delete(key));
    };
  });
  await phone.press("New chat");
  await phone.sees("Ask anything");
}
async function hideKeyboard() {
  await phone.web(() => document.activeElement?.blur());
  await sleep(1_000);
}

async function pair() {
  await phone.open(origin);
  await phone.sees("Connect to your host");
  // A new Chrome sometimes starts in its overview of open tabs.
  if (!ios) await phone.tap("Kestral, tab", 3_000).catch(() => {});
  await layout("sign in");
  for (let attempt = 1; ; attempt += 1) {
    // A new Safari points at its menu with a tip that lies over the page.
    if (ios) await phone.tap("Close", 10_000).catch(() => console.log("Safari showed no tip"));
    if (ios) await enrollFace();
    await phone.web((code) => {
      const field = document.querySelector("input.code");
      field.value = code;
      field.dispatchEvent(new Event("input", { bubbles: true }));
      field.scrollIntoView({ block: "center" });
    }, backend.pairingCode());
    try {
      await phone.press("Pair this browser");
    } catch (error) {
      // The tip can also appear late.
      if (!ios || attempt === 5) throw error;
      continue;
    }
    await passkey("create");
    const outcome = await until("an answer to the passkey", () => phone.web(() => {
      const shown = document.body.innerText;
      return shown.includes("No passkey was created.") ? "refused" : !shown.includes("Connect to your host") && "paired";
    }));
    if (outcome === "paired") break;
    if (!ios || attempt === 5) throw new Error("the phone created no passkey");
    console.log("the simulator did not know its Face ID yet");
  }
  await phone.sees("Grant selected");
}

async function lockPhone() {
  if (ios) return phone.mobile("lock");
  adb("shell", "input", "keyevent", "KEYCODE_SLEEP");
  await until("the lock screen", () => adb("shell", "dumpsys", "window").includes("isKeyguardShowing=true"));
}
async function unlockPhone() {
  if (ios) {
    // Unlocking also leaves Safari for the home screen.
    await phone.mobile("unlock");
    return phone.mobile("activateApp", { bundleId: "com.apple.mobilesafari" });
  }
  adb("shell", "input", "keyevent", "KEYCODE_WAKEUP");
  await sleep(1_000);
  adb("shell", "wm", "dismiss-keyguard");
  await sleep(2_000);
  adb("shell", "input", "text", PIN);
  adb("shell", "input", "keyevent", "KEYCODE_ENTER");
  await until("Chrome in front", () => /mCurrentFocus=.*com\.android\.chrome/.test(adb("shell", "dumpsys", "window")));
}

const adb = (...args) => execFileSync("adb", args, { encoding: "utf8" });

/** Answer the system's own passkey dialog as the owner of the phone. */
async function passkey(purpose) {
  // Nothing in Safari tells when the iOS sheet has arrived.
  await sleep(ios ? 15_000 : 4_000);
  await phone.describe(`passkey-${purpose}-1`);
  if (ios) {
    // The sheet belongs to another process, so it is looked up at its place.
    const { width, height } = await phone.native(() => phone.call("GET", "/window/rect"));
    await phone.mobile("tap", { x: Math.round(width / 2), y: Math.round(height * 0.857) });
    await sleep(3_000);
    await phone.mobile("sendBiometricMatch", { type: "faceId", match: true });
  } else {
    if (purpose === "create") await phone.tap("This device");
    await until("the screen lock", () => phone.native(async () =>
      (await phone.call("GET", "/source")).includes("Use your screen lock")), 120_000);
    await sleep(1_000);
    adb("shell", "input", "text", PIN);
    adb("shell", "input", "keyevent", "66");
  }
  await sleep(3_000);
  await phone.describe(`passkey-${purpose}-3`);
}

let failure;
try {
  gateway.connect(await backend.start());
  if (!ios) execFileSync("adb", ["reverse", `tcp:${gateway.port}`, `tcp:${gateway.port}`], { stdio: "inherit" });
  phone = await connectPhone({
    platform, output, server: options.appium, capabilities: JSON.parse(options.capabilities),
  });
  console.log(JSON.stringify(phone.capabilities));
  // Passkeys need a phone with a screen lock.
  if (!ios) console.log(adb("shell", "locksettings", "set-pin", PIN));

  await check("pair with a passkey", pair);
  if (!checks[0].passed) throw new Error("Nothing else can be checked without pairing");
  await check("grant Chat its permissions", async () => {
    await layout("first permissions");
    await phone.press("Grant selected");
    await until("the message field", () => phone.web((selector) => !!document.querySelector(selector), labelled("chat message")));
  });
  await command("upsert_connector_config", {
    connector: {
      id: "llm-provider/scripted", kind: "ollama", base_url: model.url, default_model: "scripted",
      default_variant: null, default_text_verbosity: null, secret_refs: {},
    },
    acknowledgeDataEgress: false,
  });
  await command("update_host_config", { patch: { host: { default_llm_profile: "scripted" } } });

  await check("the message field stays above the on-screen keyboard", async () => {
    const before = await viewport();
    await type("Long code please");
    const during = await viewport();
    await phone.capture("keyboard");
    assert.ok(during.visible < before.visible - 100, `no keyboard: ${JSON.stringify({ before, during })}`);
    await until("both controls", async () => await reachable("chat message") && await reachable("send message"));
    return { before, during };
  });
  await check("approve the model permission", async () => {
    await phone.press("send message");
    await phone.sees("Permission request");
    await layout("model permission");
    assert.ok(await phone.web(() => ["Don't allow", "Grant permission"].every((label) => {
      const button = [...document.querySelectorAll("button")].find((button) => button.innerText.trim() === label);
      const box = button.getBoundingClientRect();
      return box.top >= 0 && box.bottom <= visualViewport.height;
    })));
    await phone.press("Grant permission");
  });
  await check("a long reply fits the screen", async () => {
    await phone.sees("Here is a long answer.");
    await hideKeyboard();
    await layout("long reply");
    assert.ok(await reachable("chat message"));
  });
  await check("open a new chat and an existing one", async () => {
    await phone.press("All chats");
    await until("the thread list", threadListOpen);
    await layout("thread list");
    await phone.press("New chat");
    await phone.misses("Here is a long answer.");
    await phone.press("Long code please");
    await phone.sees("Here is a long answer.");
  });
  // Later checks open the page again, as an owner who comes back would.
  await check("cancel a reply", async () => {
    await newChat();
    await send("Slow answer to cancel");
    await phone.sees("Answer to: Slow answer to cancel.");
    await phone.press("Cancel");
    await until("Cancel to go", () => phone.web(() =>
      ![...document.querySelectorAll("button")].some((button) => button.offsetParent && button.innerText.trim() === "Cancel")));
    assert.equal(runs("Slow answer to cancel"), 1);
  });
  await check("a reply survives a locked phone", async () => {
    await newChat();
    await send("Slow answer behind the lock screen");
    await phone.sees("Answer to: Slow answer behind the lock screen.");
    await lockPhone();
    await sleep(5_000);
    model.say(" Written while locked.");
    await sleep(55_000);
    await unlockPhone();
    await sleep(2_000);
    await phone.capture("unlocked");
    await phone.sees("Answer to: Slow answer behind the lock screen. Written while locked.");
    model.finish();
    await phone.misses("Cancel");
    assert.equal(runs("Slow answer behind the lock screen"), 1);
  });
  await check("a reply survives switching apps and a lost connection", async () => {
    await newChat();
    await send("Slow answer across a cut");
    await phone.sees("Answer to: Slow answer across a cut.");
    gateway.cut();
    if (!ios) adb("shell", "cmd", "connectivity", "airplane-mode", "enable");
    model.say(" Written while offline.");
    await phone.mobile("backgroundApp", { seconds: 20 });
    gateway.restore();
    if (!ios) adb("shell", "cmd", "connectivity", "airplane-mode", "disable");
    await phone.sees("Answer to: Slow answer across a cut. Written while offline.", 60_000);
    model.finish();
    await phone.misses("Cancel");
    assert.equal(runs("Slow answer across a cut"), 1);
    // While the phone looks for its network, Chrome opens a saved copy of the page.
    await until("the network", () => phone.web(() => navigator.onLine));
  });
  await check("unsent text returns after a lost connection", async () => {
    await newChat();
    await type("Typed in a tunnel");
    gateway.cut();
    // The warning moves the button, so wait for it like a person would.
    await phone.sees("Can't reach your Kestral host.");
    await phone.press("send message");
    await sleep(2_000);
    gateway.restore();
    await phone.sees("Kestral did not receive your last message.");
    assert.equal(await draft(), "Typed in a tunnel");
    assert.equal(runs("Typed in a tunnel"), 0);
    await phone.press("send message");
    await phone.sees("Answer to: Typed in a tunnel.");
    assert.equal(runs("Typed in a tunnel"), 1);
  });
  await check("the message field stays reachable in landscape", async () => {
    await newChat();
    await phone.native(() => phone.call("POST", "/orientation", { orientation: "LANDSCAPE" }));
    try {
      await sleep(2_000);
      await type("Typed sideways");
      const size = { ...await viewport(), pageTop: await phone.web(() => visualViewport.pageTop), scrollY: await phone.web(() => scrollY) };
      const boxes = await phone.web(() => Object.fromEntries([".frame", ".shell", ".composer", ".composer textarea", ".send-btn"]
        .map((selector) => [selector, document.querySelector(selector)?.getBoundingClientRect().toJSON()])));
      console.log("landscape", JSON.stringify({ size, boxes }));
      await layout("landscape keyboard");
      await until("both controls", async () => await reachable("chat message") && await reachable("send message"));
      return size;
    } finally {
      await hideKeyboard();
      await phone.native(() => phone.call("POST", "/orientation", { orientation: "PORTRAIT" }));
      await sleep(2_000);
    }
  });
  await check("install to the home screen", async () => {
    if (ios) {
      await phone.describe("safari");
      await phone.tap("More").catch(console.error);
      await sleep(2_000);
      await phone.describe("safari-more");
      await phone.tap("Share");
      await sleep(3_000);
      await phone.describe("safari-share");
      // iOS 26.2 calls this entry "More", like the one that lists more apps.
      await phone.tap("View More", 10_000).catch(() => phone.native(async () => {
        const [entry] = Object.values(await phone.call("POST", "/element", {
          using: "-ios predicate string", value: 'name == "actionGroupCell" AND label == "More"',
        }));
        await phone.call("POST", `/element/${entry}/click`);
      }));
      await sleep(2_000);
      await phone.describe("safari-view-more");
      await phone.tap("Add to Home Screen");
      await sleep(3_000);
      await phone.describe("safari-add");
      await phone.tap("Add");
    } else {
      await phone.describe("chrome");
      await phone.tap("Customize and control Google Chrome");
      await sleep(2_000);
      await phone.describe("chrome-menu");
      // Chrome renamed this entry.
      await phone.tap("Install app", 10_000).catch(() => phone.tap("Add to Home screen"));
      await sleep(3_000);
      await phone.describe("chrome-add");
      await phone.tap("Install");
      await phone.tap("Add to home screen");
      await sleep(10_000);
    }
    await phone.describe("installed");
  });
  const openInstalled = async (name) => {
    if (ios) {
      // A new app is on the next page, and a busy phone can miss the swipe.
      await until("Kestral on the home screen", async () => {
        await phone.mobile("pressButton", { name: "home" });
        await sleep(3_000);
        await phone.mobile("swipe", { direction: "left" });
        await sleep(2_000);
        await phone.capture(`${name}-home`);
        return phone.find("Kestral");
      });
    } else {
      adb("shell", "input", "keyevent", "KEYCODE_HOME");
      await sleep(3_000);
      await phone.capture(`${name}-home`);
    }
    await phone.tap("Kestral");
    await sleep(5_000);
    await phone.enterInstalledApp();
    await phone.describe(`${name}-opened`);
  };
  await check("open Kestral from the home screen", async () => {
    await openInstalled("app");
    const shown = () => phone.web(() => document.body.innerText);
    await until("Kestral", async () => /Connect to your host|Ask anything/.test(await shown()));
    // Safari gives an installed app its own cookies, Chrome shares them.
    const separateLogin = (await shown()).includes("Connect to your host");
    if (separateLogin) {
      await phone.press("Sign in with passkey");
      await passkey("get");
    }
    await phone.sees("Ask anything");
    await phone.capture("app");
    return { separateLogin };
  });
  await check("use Chat in the installed app", async () => {
    await phone.press("New chat");
    await send("Hello from the home screen");
    await phone.sees("Answer to: Hello from the home screen.");
    await layout("app reply");
  });
  await check("the closed app opens signed in", async () => {
    if (ios) console.log("closed:", await phone.mobile("terminateApp", { bundleId: "com.apple.webapp" }));
    else adb("shell", "am", "force-stop", "com.android.chrome");
    await openInstalled("app-again");
    await phone.sees("All chats");
  });
  await check("signing out leaves no conversation behind", async () => {
    await phone.press("Sign out", { leaves: true });
    await phone.tap("OK");
    await phone.sees("Connect to your host");
    await phone.web(() => history.back());
    await sleep(3_000);
    await phone.sees("Connect to your host");
    await phone.misses("Hello from the home screen");
  });
  await phone.describe("end");
} catch (error) {
  failure = error;
  await phone?.describe("stopped").catch(console.error);
} finally {
  await writeEvidence(join(output, `${platform}.json`), "mobile-chat", {
    run: runContext(),
    device: phone?.capabilities,
    physical_device: false,
    checks,
  });
  await phone?.close().catch(console.error);
  await backend.stop();
  await gateway.close();
  await model.close();
  await rm(dataDir, { recursive: true, force: true });
}
if (failure) throw failure;
if (checks.some((entry) => !entry.passed)) process.exitCode = 1;
