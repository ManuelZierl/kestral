// Real-browser qualification of Chat dictation: the shipped shell, a virtual
// microphone, the Local Dictation app and a fake Whisper-compatible server.
//
//   node scripts/qualify-dictation.mjs --engine chromium   --binary target/debug/host-server
//   node scripts/qualify-dictation.mjs --engine webkitgtk  --binary target/debug/kestral
//   node scripts/qualify-dictation.mjs --engine webview2   --binary target\debug\kestral.exe
//
// Chromium is driven through WebDriver, the desktop webviews through their own
// remote inspectors, so the product contains no test hook. The desktop engines
// need a debug `tauri build`, for WebView2 with tauri.dictation-test.conf.json.
// Linux needs ffmpeg; WebKitGTK also needs a display and a PulseAudio server,
// whose default source is replaced during the run. .github/workflows/dictation-qualification.yml has
// the full setups.
import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { closeSync, constants, createReadStream, openSync, writeSync } from "node:fs";
import { cp, mkdtemp, rm, stat, writeFile } from "node:fs/promises";
import http from "node:http";
import { tmpdir } from "node:os";
import path from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";

import { parseHostServerListenAddress } from "./host-server-listen-address.mjs";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const ENGINES = ["chromium", "webkitgtk", "webview2"];
const FORMATS = [
  "audio/webm;codecs=opus", "audio/webm", "audio/mp4;codecs=opus", "audio/mp4;codecs=mp4a.40.2",
  "audio/mp4", "audio/ogg;codecs=opus", "audio/ogg",
];
const TRANSCRIPT = "dictated words";
const TONE = 440;

const { values: options } = parseArgs({ options: {
  engine: { type: "string" },
  binary: { type: "string" },
  driver: { type: "string" },
  browser: { type: "string" },
  evidence: { type: "string" },
} });
const { engine } = options;
if (!ENGINES.includes(engine) || !options.binary) {
  throw new Error(`--engine (${ENGINES.join(", ")}) and --binary are required`);
}
const native = engine !== "chromium";
const binary = path.resolve(options.binary);
const work = await mkdtemp(path.join(tmpdir(), "kestral-dictation-"));
const cleanup = [];
const evidence = { engine, checks: [] };

function pass(name, detail) {
  evidence.checks.push(detail === undefined ? { name } : { name, detail });
  console.log(`ok - ${name}${detail === undefined ? "" : ` ${JSON.stringify(detail)}`}`);
}

async function until(description, probe, timeout = 20_000) {
  const deadline = Date.now() + timeout;
  let failure;
  do {
    try {
      const value = await probe();
      if (value) return value;
      failure = undefined;
    } catch (error) { failure = error; }
    await sleep(100);
  } while (Date.now() < deadline);
  throw new Error(`timed out waiting for ${description}`, { cause: failure });
}

async function listen(handler) {
  const server = http.createServer(handler);
  await new Promise((resolve, reject) => {
    server.once("error", reject);
    server.listen(0, "127.0.0.1", resolve);
  });
  cleanup.push(() => { server.closeAllConnections(); server.close(); });
  return server.address().port;
}

function start(command, args, extra = {}) {
  const child = spawn(command, args, { stdio: ["ignore", "inherit", "pipe"], ...extra });
  child.log = "";
  child.stderr.on("data", chunk => { child.log += chunk; });
  child.once("error", error => { child.log += error; });
  const exited = new Promise(resolve => child.once("close", resolve));
  cleanup.push(async () => {
    child.kill();
    await Promise.race([exited, sleep(5_000)]);
  });
  return child;
}

// --- Fake Whisper-compatible server and a page posing as an app surface ----

const speech = { mode: "ok", clips: [], waiting: 0, aborted: 0 };
const speechPort = await listen(async (request, response) => {
  if (request.url === "/frame") {
    response.setHeader("Content-Type", "text/html");
    response.end(`<script>onmessage = async () => {
      let result;
      try { await navigator.mediaDevices.getUserMedia({ audio: true }); result = "captured"; }
      catch (error) { result = error.name; }
      parent.postMessage({ frame: result }, "*");
    }; parent.postMessage({ frame: "ready" }, "*");</script>`);
    return;
  }
  const chunks = [];
  for await (const chunk of request) chunks.push(chunk);
  const form = await new Response(Buffer.concat(chunks), {
    headers: { "Content-Type": request.headers["content-type"] },
  }).formData();
  const file = form.get("file");
  const bytes = Buffer.from(await file.arrayBuffer());
  speech.clips.push({ type: file.type, name: file.name, size: bytes.length, container: container(bytes), bytes });
  if (speech.mode === "hang") {
    speech.waiting += 1;
    response.once("close", () => { speech.aborted += 1; });
  } else if (speech.mode === "drop") {
    request.socket.destroy();
  } else if (speech.mode === "unsupported") {
    response.writeHead(415).end();
  } else {
    response.setHeader("Content-Type", "application/json");
    response.end(JSON.stringify({ text: ` ${TRANSCRIPT} ` }));
  }
});

// A label and a size prove little: WebKitGTK writes MP4 that its own decoder
// plays and FFmpeg, which many speech servers use, turns into noise.
function assertDecodes(bytes, seconds) {
  const rate = 48_000;
  const { status, stdout, stderr, error } = spawnSync("ffmpeg",
    ["-v", "error", "-i", "pipe:0", "-f", "f32le", "-ac", "1", "-ar", `${rate}`, "pipe:1"],
    { input: bytes, maxBuffer: 64 * 1024 * 1024 });
  assert.equal(status, 0, `ffmpeg: ${error ?? stderr}`);
  assert.equal(`${stderr}`, "", "the clip decodes with errors");
  const samples = Array.from({ length: stdout.length / 4 }, (_, i) => stdout.readFloatLE(i * 4));
  assert.ok(samples.length >= seconds * rate, `only ${samples.length / rate} s of ${seconds} s recorded`);
  if (engine !== "webkitgtk") return;
  const middle = samples.slice(rate, 2 * rate);
  const tone = middle.filter((sample, i) => i > 0 && middle[i - 1] < 0 && sample >= 0).length;
  assert.ok(Math.abs(tone - TONE) < 5, `expected a ${TONE} Hz tone, decoded ${tone} Hz`);
}

function container(bytes) {
  if (bytes.subarray(0, 4).toString("hex") === "1a45dfa3") return "audio/webm";
  if (bytes.subarray(4, 8).toString("latin1") === "ftyp") return "audio/mp4";
  if (bytes.subarray(0, 4).toString("latin1") === "OggS") return "audio/ogg";
  return `unknown:${bytes.subarray(0, 12).toString("hex")}`;
}

// --- Page control -----------------------------------------------------------

// `engineControl` offers `run`, `click` and `reload`; both kinds poll through `run`.
let control;
const run = (script, ...args) => control.run(script, args);
let calls = 0;
async function runAsync(body, ...args) {
  const id = calls += 1;
  await run(`window.__calls ??= {}; const [id, ...args] = arguments;
    (async () => { ${body} })().then(value => { window.__calls[id] = { value }; },
      error => { window.__calls[id] = { error: String(error?.message ?? JSON.stringify(error)) }; });`, id, ...args);
  const result = await until("a page result", async () => {
    // Installation asks through trusted chrome, so answer it like an owner.
    await approvePermissions();
    return run("return window.__calls[arguments[0]]", id);
  }, 60_000);
  if (result.error !== undefined) throw new Error(result.error);
  return result.value;
}

const LOCATE = `const node = document.evaluate(arguments[0], document, null, XPathResult.FIRST_ORDERED_NODE_TYPE, null).singleNodeValue;`;
const button = label => `//button[normalize-space()=${JSON.stringify(label)} and not(@disabled)]`;
const find = xpath => run(`${LOCATE} return node !== null;`, xpath);
const click = xpath => until(xpath, () => control.click(xpath));
const approvePermissions = async () =>
  await control.click(button("Grant selected")) || await control.click(button("Grant permission"));
const see = text => until(`"${text}"`, () => find(`//*[contains(text(),${JSON.stringify(text)})]`));
const alertMatching = pattern => until(`alert ${pattern}`, async () => {
  const text = await run(`return document.querySelector(".dictation [role=alert]")?.textContent ?? ""`);
  return pattern.test(text) && text;
});
const draft = () => run(`return document.querySelector('[aria-label="chat message"]').value`);
const enter = (selector, text) => run(`const field = document.querySelector(arguments[0]);
  field.value = arguments[1]; field.dispatchEvent(new InputEvent("input", { bubbles: true }));`, selector, text);

async function freePort() {
  const probe = http.createServer();
  await new Promise(resolve => probe.listen(0, "127.0.0.1", resolve));
  const { port } = probe.address();
  await new Promise(resolve => probe.close(resolve));
  return port;
}

async function webDriver(command, capabilities) {
  const port = await freePort();
  const driver = start(command, [`--port=${port}`], { env: productEnvironment, stdio: ["ignore", "ignore", "pipe"] });
  let base = `http://127.0.0.1:${port}`;
  async function wd(method, route, body) {
    const response = await fetch(`${base}${route}`, {
      method,
      ...(method === "POST" ? { body: JSON.stringify(body ?? {}) } : {}),
      signal: AbortSignal.timeout(60_000),
    });
    const { value } = await response.json();
    if (!response.ok) throw new Error(`${route}: ${value.error}: ${value.message}`);
    return value;
  }
  await until(command, async () => (await fetch(`${base}/status`)).ok)
    .catch(error => { throw new Error(`${error.message}: ${driver.log}`); });
  const created = await wd("POST", "/session", { capabilities: { alwaysMatch: capabilities } });
  base += `/session/${created.sessionId}`;
  cleanup.push(() => wd("DELETE", "").catch(() => {}));
  const execute = (script, args) => wd("POST", "/execute/sync", { script, args });
  return {
    wd,
    run: execute,
    // A WebDriver click is a trusted input event, unlike `element.click()`.
    async click(xpath) {
      const element = await execute(`${LOCATE} node?.scrollIntoView({ block: "center", behavior: "instant" }); return node;`, [xpath]);
      if (!element) return false;
      await wd("POST", `/element/${Object.values(element)[0]}/click`);
      return true;
    },
    reload: () => wd("POST", "/refresh"),
    screenshot: async () => Buffer.from(await wd("GET", "/screenshot"), "base64"),
  };
}

let appGroup;

// What every thread of the app was doing. A webview that stopped answering
// cannot say so itself, and closing the app loses the evidence.
async function saveStacks(file) {
  const found = spawnSync("pgrep", ["-g", String(appGroup)], { encoding: "utf8" });
  const stacks = (found.stdout ?? "").split("\n").filter(Boolean).map(pid => {
    const { stdout, stderr, error } = spawnSync("sudo", ["-n", "gdb", "-p", pid, "-batch", "-ex", "thread apply all bt 30"],
      { encoding: "utf8", timeout: 60_000, maxBuffer: 1 << 26 });
    return `=== process ${pid}\n${error ?? ""}${stdout || stderr || ""}`;
  });
  await writeFile(file, stacks.join("\n"));
}

// The desktop app with its webview's remote inspector. WebDriver is not an
// option for WebKitGTK: it grants every capture request under automation, which
// would skip the permission handler under test.
async function desktopApp(environment, inspectorPort, connectTo) {
  const windows = process.platform === "win32";
  const app = start(binary, [], {
    env: { ...productEnvironment, ...environment },
    stdio: ["ignore", "ignore", "pipe"],
    detached: !windows, // An AppImage leaves its children behind otherwise.
  });
  if (!windows) cleanup.push(() => { try { process.kill(-app.pid); } catch { /* already gone */ } });
  appGroup = app.pid;
  const url = await until("the webview inspector", () => connectTo(`127.0.0.1:${inspectorPort}`), 60_000)
    .catch(error => { throw new Error(`${error.message}: ${app.log}`, { cause: error.cause }); });
  const socket = new WebSocket(url);
  cleanup.push(() => socket.close());
  await new Promise((resolve, reject) => { socket.onopen = resolve; socket.onerror = reject; });
  return socket;
}

function inspectorControl(send) {
  const execute = async (script, args) => {
    const { result, wasThrown, exceptionDetails } = await send("Runtime.evaluate", {
      expression: `(function () { ${script}\n }).apply(null, ${JSON.stringify(args)})`,
      returnByValue: true, userGesture: true,
    });
    if (wasThrown || exceptionDetails) throw new Error(exceptionDetails?.exception?.description ?? result.description);
    return result.value;
  };
  return {
    run: execute,
    click: xpath => execute(`${LOCATE} node?.click(); return node !== null;`, [xpath]),
    reload: () => send("Page.reload", {}),
  };
}

// Matches replies to requests; `wrap` addresses a request to the page.
function requests(socket, wrap) {
  const pending = new Map();
  let count = 0;
  return {
    async send(method, params) {
      const id = count += 1;
      const reply = new Promise(resolve => pending.set(id, resolve));
      socket.send(JSON.stringify(wrap({ id, method, params })));
      const { result, error } = await Promise.race([reply, sleep(10_000, { error: { message: "no inspector reply" } })]);
      if (error) throw new Error(`${method}: ${error.message}`);
      return result;
    },
    receive(message) {
      pending.get(message.id)?.(message);
      pending.delete(message.id);
    },
  };
}

async function webKitInspector() {
  const port = await freePort();
  const socket = await desktopApp({ WEBKIT_INSPECTOR_HTTP_SERVER: `127.0.0.1:${port}` }, port, async address => {
    const route = (await (await fetch(`http://${address}/`)).text()).match(/\/socket\/\d+\/\d+\/WebPage/)?.[0];
    return route && `ws://${address}${route}`;
  });
  let target;
  let outer = 0;
  const page = requests(socket, request => ({
    id: outer += 1, method: "Target.sendMessageToTarget",
    params: { targetId: target, message: JSON.stringify(request) },
  }));
  socket.onmessage = ({ data }) => {
    const { method, params } = JSON.parse(data);
    if (method === "Target.targetCreated" && params.targetInfo.type === "page" && !params.targetInfo.isProvisional) target = params.targetInfo.targetId;
    if (method === "Target.didCommitProvisionalTarget") target = params.newTargetId;
    if (method === "Target.dispatchMessageFromTarget") page.receive(JSON.parse(params.message));
  };
  await until("the page target", () => target);
  return inspectorControl(page.send);
}

// WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS had no effect on the app, which passes
// its own arguments to WebView2. A test build adds the inspector port and the
// fake device instead (tauri.dictation-test.conf.json). The device replaces the
// microphone only: `--use-fake-ui-for-media-stream` would also replace the
// permission decision under test.
const WEBVIEW2_INSPECTOR_PORT = 9333;
async function webView2Inspector() {
  const socket = await desktopApp({
    WEBVIEW2_USER_DATA_FOLDER: path.join(work, "webview"),
  }, WEBVIEW2_INSPECTOR_PORT, async address => {
    const pages = await (await fetch(`http://${address}/json`)).json();
    return pages.find(page => page.type === "page" && page.url.startsWith("http://tauri.localhost"))?.webSocketDebuggerUrl;
  });
  const page = requests(socket, request => request);
  socket.onmessage = ({ data }) => page.receive(JSON.parse(data));
  return inspectorControl(page.send);
}

// Retries a busy host the way the app itself does.
const hostCall = (command, args) => runAsync(`
  const [command, input, native] = args;
  const call = async () => {
    if (native) return window.__TAURI_INTERNALS__.invoke(command, input);
    const response = await fetch("/api/invoke/" + command, { method: "POST", credentials: "include",
      headers: { "Content-Type": "application/json" }, body: JSON.stringify(input) });
    const body = await response.json();
    if (!response.ok) throw body;
    return body;
  };
  for (let attempt = 0; ; attempt += 1) {
    try { return await call(); } catch (failure) {
      if (!failure?.retryable || attempt === 50) throw new Error(JSON.stringify(failure));
      await new Promise((resolve) => setTimeout(resolve, 200));
    }
  }`, command, args, native);

// --- Virtual microphone for WebKitGTK ---------------------------------------

// A pipe source fed in real time. PulseAudio's own tone and null-sink sources
// deliver up to two seconds at once, which no microphone does and which makes
// short recordings come out empty.
async function virtualMicrophone() {
  const pactl = (...args) => {
    const { status, stdout, stderr, error } = spawnSync("pactl", args, { encoding: "utf8" });
    assert.equal(status, 0, `pactl ${args.join(" ")}: ${error ?? stderr}`);
    return stdout.trim();
  };
  const rate = 48_000;
  const fifo = path.join(work, "microphone");
  const previous = pactl("get-default-source");
  const module = pactl("load-module", "module-pipe-source", "source_name=kestral_test_microphone",
    `file=${fifo}`, `rate=${rate}`, "channels=1", "format=s16le");
  cleanup.push(() => pactl("unload-module", module));
  pactl("set-default-source", "kestral_test_microphone");
  cleanup.push(() => pactl("set-default-source", previous));
  // PulseAudio stops reading while nothing records, so a full pipe must not block.
  const pipe = openSync(fifo, constants.O_RDWR | constants.O_NONBLOCK);
  let written = 0;
  const started = performance.now();
  const timer = setInterval(() => {
    const due = Math.floor((performance.now() - started) * rate / 1000) - written;
    const block = Buffer.alloc(due * 2);
    for (let i = 0; i < due; i += 1) block.writeInt16LE(Math.round(9_000 * Math.sin(2 * Math.PI * TONE * (written + i) / rate)), i * 2);
    written += due;
    try { writeSync(pipe, block); } catch (error) { if (error.code !== "EAGAIN") throw error; }
  }, 20);
  cleanup.push(() => { clearInterval(timer); closeSync(pipe); });
}

// --- Start the engine -------------------------------------------------------

// The backend server is not sandboxed by its fake environment: it is the real
// product with a throwaway profile.
const productEnvironment = {
  ...process.env,
  KESTRAL_DATA_DIR: path.join(work, "data"),
  KESTRAL_ALLOW_UNSAFE_NATIVE_BACKENDS: "1",
};
const network = { interrupt: false };

async function startBrowserHost() {
  const types = { ".html": "text/html", ".js": "text/javascript", ".css": "text/css", ".svg": "image/svg+xml", ".png": "image/png", ".webmanifest": "application/manifest+json" };
  const build = path.join(root, "host", "build");
  let backend;
  const port = await listen(async (request, response) => {
    if (request.url.startsWith("/api/")) {
      if (network.interrupt && request.url.endsWith("/transcribe_chat_audio")) return request.socket.destroy();
      const upstream = http.request(new URL(request.url, backend), { method: request.method, headers: request.headers }, reply => {
        response.writeHead(reply.statusCode, reply.headers);
        reply.pipe(response);
      });
      upstream.on("error", () => response.destroy());
      response.on("close", () => upstream.destroy());
      return request.pipe(upstream);
    }
    const name = new URL(request.url, "http://localhost").pathname;
    let file = path.join(build, path.normalize(name));
    if (!file.startsWith(build) || !(await stat(file).catch(() => null))?.isFile()) file = path.join(build, "index.html");
    response.setHeader("Content-Type", types[path.extname(file)] ?? "application/octet-stream");
    // The documented reverse-proxy header (docs/deployment-modes.md).
    response.setHeader("Permissions-Policy", "camera=(), microphone=(self), geolocation=(), payment=()");
    createReadStream(file).pipe(response);
  });
  const origin = `http://localhost:${port}`;
  const env = { ...productEnvironment, HOST_REMOTE_BIND: "127.0.0.1:0", HOST_REMOTE_ORIGIN: origin };
  const pairing = spawnSync(binary, ["owner", "pair"], { env, encoding: "utf8" });
  const code = pairing.stdout?.match(/valid for 10 minutes\): ([A-Za-z0-9_-]+)/)?.[1];
  assert.ok(code, `owner pairing failed: ${pairing.error ?? pairing.stderr}`);
  const child = start(binary, [], { env });
  backend = await until("host-server", () => parseHostServerListenAddress(child.log));
  return { origin, code };
}

async function startEngine() {
  if (engine === "webkitgtk") {
    await virtualMicrophone();
    return webKitInspector();
  }
  if (engine === "webview2") return webView2Inspector();
  return webDriver(options.driver ?? "chromedriver", { "goog:chromeOptions": {
    args: ["--headless=new", "--window-size=1100,760", "--use-fake-device-for-media-stream", ...(process.getuid?.() === 0 ? ["--no-sandbox"] : [])],
    ...(options.browser ? { binary: options.browser } : {}),
  } });
}

const setPermission = state => control.wd("POST", "/permissions", { descriptor: { name: "microphone" }, state });

// Every stream the shell opens, so a check can prove capture really ended. The
// prototype is patched because WebKit may collect the `mediaDevices` wrapper.
const watchTracks = () => run(`
  const media = MediaDevices.prototype, open = media.getUserMedia;
  window.__tracks = []; window.__opens = 0;
  media.getUserMedia = async function (constraints) {
    window.__opens += 1;
    const stream = await open.call(this, constraints);
    window.__tracks.push(...stream.getTracks());
    return stream;
  };`);
const microphoneReleased = () => until("released microphone", async () => {
  const states = await run("return window.__tracks?.map(track => track.readyState)");
  if (states?.length && states.every(state => state === "ended")) return true;
  throw new Error(`track states: ${JSON.stringify(states)}`);
});

// The first chat is created last, so no startup permission can still come up.
const ready = () => until("the shell", async () =>
  !await approvePermissions() && await find(`//*[@aria-label="App navigation"]`) &&
  (await hostCall("list_chat_threads", {})).length > 0, 60_000);

// --- Checks -----------------------------------------------------------------

async function openChat() {
  await click(`//nav[@aria-label="Primary"]//button[@title="Chat"]`);
  if (!await find(`//*[@aria-label="chat message"]`)) await click(button("New chat"));
  await see("Dictate");
}

async function writeDraft() {
  await enter('[aria-label="chat message"]', "start end");
  await run(`document.querySelector('[aria-label="chat message"]').setSelectionRange(5, 5);`);
}

async function recordClip(milliseconds = 2_500) {
  await click(button("Dictate"));
  await see("up to 2 minutes");
  await sleep(milliseconds);
  await click(button("Stop"));
  await see("Recording ready");
  await microphoneReleased();
}

const openWithoutPress = () => runAsync(`return navigator.mediaDevices.getUserMedia({ audio: true }).then(
  stream => { stream.getTracks().forEach(track => track.stop()); return "captured"; }, error => error.name);`);

async function sandboxedFrameIsRefused() {
  const result = await runAsync(`
    const [url, native] = args;
    const frame = document.createElement("iframe");
    frame.sandbox = "allow-scripts allow-forms allow-downloads"; // AppSurfaceFrame.svelte
    frame.allow = "";
    const reply = () => new Promise((resolve, reject) => {
      addEventListener("message", event => { if (event.data?.frame) resolve(event.data.frame); }, { once: true });
      setTimeout(() => reject(new Error("no answer from the frame")), 15000);
    });
    const loaded = reply();
    frame.src = url;
    document.body.append(frame);
    await loaded;
    // Even while the shell's own one-time permission is armed.
    if (native) await window.__TAURI_INTERNALS__.invoke("arm_microphone_capture");
    const answer = reply();
    frame.contentWindow.postMessage("capture", "*");
    try { return await answer; } finally { frame.remove(); }`, `http://127.0.0.1:${speechPort}/frame`, native);
  assert.match(result, /^(NotAllowed|Security)Error$/);
  pass("a sandboxed app frame cannot open the microphone", result);
}

// What the engine claims, and what a two-second clip really contains.
async function formatMatrix() {
  const matrix = await runAsync(`
    const [formats, native] = args;
    if (native) await window.__TAURI_INTERNALS__.invoke("arm_microphone_capture");
    const stream = await navigator.mediaDevices.getUserMedia({ audio: true });
    const context = new AudioContext();
    const matrix = {};
    for (const type of formats) {
      if (!MediaRecorder.isTypeSupported(type)) { matrix[type] = { offered: false }; continue; }
      const row = matrix[type] = { offered: true };
      try {
        const recorder = new MediaRecorder(stream, { mimeType: type, audioBitsPerSecond: 32000 });
        const chunks = [];
        recorder.ondataavailable = event => chunks.push(event.data);
        const stopped = new Promise((resolve, reject) => { recorder.onstop = resolve; recorder.onerror = event => reject(event.error); });
        recorder.start(1000);
        await new Promise(resolve => setTimeout(resolve, 2000));
        recorder.stop();
        await stopped;
        const blob = new Blob(chunks);
        row.bytes = blob.size;
        if (!blob.size) continue;
        // Recording needs fewer codecs than playback, so an engine may record
        // what it cannot decode itself.
        const audio = await Promise.race([context.decodeAudioData(await blob.arrayBuffer()),
          new Promise((_, reject) => setTimeout(() => reject(new Error("not decodable here")), 5000))]);
        row.seconds = Number(audio.duration.toFixed(1));
        row.silent = !audio.getChannelData(0).some(sample => Math.abs(sample) > 0.01);
      } catch (error) { row.error = String(error); }
    }
    stream.getTracks().forEach(track => track.stop());
    return matrix;`, FORMATS, native);
  evidence.formats = matrix;
  console.log(JSON.stringify(matrix, null, 2));
  assert.ok(Object.values(matrix).every(row => !row.silent), "a recorded clip holds only silence");
}

async function dictates() {
  await writeDraft();
  await recordClip();
  assert.equal(speech.clips.length, 0, "audio must not leave before Transcribe");
  await click(button("Transcribe"));
  await click(button("Allow once"));
  await until("transcript", async () => await draft() === `start ${TRANSCRIPT} end`);
  const [{ bytes, ...clip }] = speech.clips.splice(0);
  assert.equal(clip.container, clip.type, "the clip must be the container it is labelled as");
  // ffmpeg is not part of the Windows setup.
  if (process.platform !== "win32") assertDecodes(bytes, 2.4);
  assert.ok(clip.size > 1_000, `clip holds only ${clip.size} bytes`);
  assert.equal(await run(`return document.querySelectorAll("article.entry").length`), 0);
  pass("records, transcribes after approval and inserts at the cursor without sending", clip);
}

async function failsSafely(name, mode, act) {
  await writeDraft();
  speech.mode = mode;
  await recordClip(1_500);
  await click(button("Transcribe"));
  const alert = await act();
  assert.equal(await draft(), "start end", "the draft must survive");
  speech.mode = "ok";
  speech.clips.length = 0;
  if (await find(button("Cancel"))) await click(button("Cancel"));
  await see("Dictate");
  pass(name, alert || undefined);
}

async function reload() {
  await run("window.__stale = true;");
  await control.reload();
  await until("a fresh page", () => run("return !window.__stale"));
  await ready();
  await openChat();
  await watchTracks();
}

try {
  const packageDirectory = path.join(work, "dictation");
  await cp(path.join(root, "apps", "dictation"), packageDirectory, { recursive: true });
  const built = spawnSync(process.execPath, [path.join(packageDirectory, "build.mjs"), "--endpoint", `http://127.0.0.1:${speechPort}/v1/audio/transcriptions`], { encoding: "utf8" });
  assert.equal(built.status, 0, built.stderr);

  const remote = native ? undefined : await startBrowserHost();
  control = await startEngine();
  if (remote) {
    await control.wd("POST", "/webauthn/authenticator", {
      protocol: "ctap2", transport: "internal", hasResidentKey: true, hasUserVerification: true,
      isUserConsenting: true, isUserVerified: true,
    });
    await control.wd("POST", "/url", { url: remote.origin });
    await see("Pairing code");
    await enter("input[autocomplete=one-time-code]", remote.code);
    await click(button("Pair this browser"));
  }
  await ready();
  evidence.userAgent = await run("return navigator.userAgent");
  await see("Host connected");
  const inspection = await hostCall("inspect_package", { packageDir: path.join(packageDirectory, "dist") });
  await hostCall("install_app", { stagedId: inspection.staged_id, packageDigest: inspection.package_digest });
  await reload();

  if (native) {
    // Without a Dictate press the shell document itself gets nothing.
    assert.equal(await openWithoutPress(), "NotAllowedError");
    pass("the shell cannot open the microphone without a Dictate press");
    await reload(); // WebKitGTK remembers a refusal for the loaded page.
  } else {
    await setPermission("denied");
    await writeDraft();
    await click(button("Dictate"));
    pass("denied permission is reported", await alertMatching(/permission denied/));
    assert.equal(await draft(), "start end");
    await setPermission("granted");
  }
  await sandboxedFrameIsRefused();

  await run(`window.__opens = 0; window.__supported = MediaRecorder.isTypeSupported; MediaRecorder.isTypeSupported = () => false;`);
  await click(button("Dictate"));
  pass("no supported format is refused before the microphone opens", await alertMatching(/cannot record a supported/));
  assert.equal(await run("return window.__opens"), 0);
  await run(`MediaRecorder.isTypeSupported = window.__supported;`);

  await dictates();

  await writeDraft();
  await click(button("Dictate"));
  await see("up to 2 minutes");
  await sleep(500);
  await click(button("Cancel"));
  await see("Dictate");
  await microphoneReleased();
  assert.equal(await draft(), "start end");
  assert.equal(speech.clips.length, 0);
  pass("cancelling a recording releases the microphone and sends nothing");

  await failsSafely("a refused approval keeps the draft", "ok", async () => {
    await click(button("Don't allow"));
    return alertMatching(/refused or cancelled/);
  });
  await failsSafely("an interrupted speech server keeps the draft", "drop", async () => {
    await click(button("Allow once"));
    return alertMatching(/No speech server answers/);
  });
  await failsSafely("a speech server that rejects the format keeps the draft", "unsupported", async () => {
    await click(button("Allow once"));
    return alertMatching(/returned HTTP 415/);
  });
  await failsSafely("cancelling a transcription aborts the request", "hang", async () => {
    await click(button("Allow once"));
    await until("a waiting request", () => speech.waiting === 1);
    await click(button("Cancel"));
    await until("an aborted request", () => speech.aborted === 1);
  });
  if (!native) {
    network.interrupt = true;
    await failsSafely("a lost connection to the host keeps the draft", "ok", () => alertMatching(/./));
    network.interrupt = false;
  }
  await dictates();
  if (native) {
    // WebKitGTK remembers an allowed request until the page reloads, with no
    // way to forget it. WebView2 must ask the host every time.
    const later = await openWithoutPress();
    assert.equal(later, engine === "webkitgtk" ? "captured" : "NotAllowedError");
    pass("an earlier press on the same page", later);
  }

  await formatMatrix();
  console.log(`dictation qualified on ${engine}: ${evidence.userAgent}`);
} catch (error) {
  evidence.error = String(error);
  if (control) {
    evidence.page = await run("return document.body.innerText").catch(String);
    if (engine === "webkitgtk" && options.evidence && /no inspector reply/.test(evidence.page)) await saveStacks(`${options.evidence}.stacks.txt`);
    console.error(evidence.page);
    const screenshot = await control.screenshot?.().catch(() => undefined);
    if (screenshot && options.evidence) await writeFile(`${options.evidence}.png`, screenshot);
  }
  throw error;
} finally {
  if (options.evidence) await writeFile(options.evidence, `${JSON.stringify(evidence, null, 2)}\n`);
  for (const step of cleanup.reverse()) await step();
  // A webview can outlive the app briefly on Windows; never mask the result.
  await rm(work, { recursive: true, force: true, maxRetries: 5, retryDelay: 500 }).catch(error => console.error(`cleanup: ${error.message}`));
}
