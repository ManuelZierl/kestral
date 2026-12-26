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
    console.log("trace", await phone.web(() => (window.trace ?? []).slice(-60).join("\n")).catch(String));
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
    window.trace = [];
    const note = (text) => window.trace.push(`${Math.round(performance.now())} ${text}`);
    for (const kind of ["touchstart", "touchend", "touchcancel", "click", "blur", "focus"]) {
      addEventListener(kind, (event) => note(`${kind} ${event.target?.getAttribute?.("aria-label") ?? event.target?.tagName}`), true);
    }
    const original = window.fetch;
    window.fetch = (...args) => {
      const path = String(args[0]).split("/api/")[1];
      return original(...args).then((response) => { note(`${path} ${response.status}`); return response; },
        (error) => { note(`${path} ${error}`); throw error; });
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
  // A new Safari points at its menu with a tip that lies over the page.
  if (ios) await phone.tap("Close", 5_000).catch(() => console.log("Safari showed no tip"));
  for (let attempt = 1; ; attempt += 1) {
    if (ios) await enrollFace();
    await phone.web((code) => {
      const field = document.querySelector("input.code");
      field.value = code;
      field.dispatchEvent(new Event("input", { bubbles: true }));
      field.scrollIntoView({ block: "center" });
    }, backend.pairingCode());
    await phone.press("Pair this browser");
    await passkey("create");
    const refused = await phone.web(() => document.body.innerText.includes("No passkey was created."));
    if (!refused) break;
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
  if (process.env.KESTRAL_TAPS) {
    const watch = () => phone.web(() => {
      window.touches = [];
      const note = (text) => window.touches.push(`${Math.round(performance.now())} ${text}`);
      const name = (node) => node?.getAttribute?.("aria-label") ?? node?.closest?.("button,textarea")?.className ?? node?.tagName;
      for (const kind of ["touchstart", "touchend", "touchcancel", "pointercancel", "mousemove", "mousedown", "click", "blur", "focus"]) {
        document.addEventListener(kind, (event) => {
          const touch = event.changedTouches?.[0] ?? event;
          note(`${kind} ${name(event.target)} ${Math.round(touch.clientX ?? -1)},${Math.round(touch.clientY ?? -1)}`);
        }, true);
      }
      visualViewport.addEventListener("resize", () => note(`resize ${visualViewport.height}`));
      new MutationObserver((all) => note(`dom ${all.length} ${[...new Set(all.flatMap((one) => [...one.addedNodes]).map((node) => node.className || node.nodeName))].slice(0, 6).join("|")}`))
        .observe(document.body, { subtree: true, childList: true });
    });
    const touches = () => phone.web(() => window.touches.splice(0));
    const box = (label) => phone.web((label) => {
      const node = [...document.querySelectorAll("button")].find((one) => (one.getAttribute("aria-label") ?? one.innerText.trim()) === label);
      const { x, y, width, height } = node.getBoundingClientRect();
      return [x, y, width, height].map(Math.round).join(" ");
    }, label);
    for (let round = 1; round <= 14; round += 1) {
      try {
        await phone.web(() => { window.leaving = true; });
        await phone.open(origin);
        await until("reload", () => phone.web(() => !window.leaving && document.body.innerText.includes("Host connected")));
        await watch();
        if (round % 2) await sleep(3_000);
        await phone.press("New chat");
        await sleep(2_500);
        const opened = await phone.web(() => document.body.innerText.includes("Ask anything"));
        console.log(`round ${round} new chat ${opened} at ${await box("New chat")}`, JSON.stringify(await touches()));
        if (!opened) { await phone.press("New chat"); await phone.sees("Ask anything", 20_000); }
        await type(`Round ${round}`);
        if (round % 3 === 0) await sleep(3_000);
        console.log("send at", await box("send message"), JSON.stringify(await touches()));
        await phone.press("send message");
        await sleep(3_000);
        const sent = await phone.web((text) => document.body.innerText.includes(text), `Answer to: Round ${round}.`);
        console.log(`round ${round} sent ${sent}`, JSON.stringify(await touches()));
        if (!sent) await phone.describe(`tap-${round}`);
      } catch (error) {
        console.log(`round ${round} stopped`, error.message);
      }
    }
    throw new Error("end of the tap experiment");
  }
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
      await phone.tap("View More");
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
    if (ios) await phone.mobile("pressButton", { name: "home" });
    else adb("shell", "input", "keyevent", "KEYCODE_HOME");
    await sleep(3_000);
    await phone.describe(`${name}-home`);
    // iOS puts a new app on the next page of the home screen.
    if (ios) await phone.mobile("swipe", { direction: "left" });
    await sleep(2_000);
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
    await phone.press("Sign out");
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
