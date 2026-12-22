// Drives an unmodified packaged Kestral desktop build. No product hook is used:
// Linux goes through WebKitGTK's own WebKitWebDriver, Windows through the
// WebView2 DevTools endpoint that the runtime opens for an environment variable.
import { spawn } from "node:child_process";
import { readFile } from "node:fs/promises";
import { createServer } from "node:net";
import { setTimeout as sleep } from "node:timers/promises";

const POLL_MS = 25;
const CLOSE_MS = 20_000;

async function freePort() {
  const server = createServer();
  await new Promise((resolve, reject) => server.once("error", reject).listen(0, "127.0.0.1", resolve));
  const { port } = server.address();
  await new Promise((resolve) => server.close(resolve));
  return port;
}

async function until(probe, timeoutMs, label) {
  const deadline = performance.now() + timeoutMs;
  let last;
  while (performance.now() < deadline) {
    try {
      const value = await probe();
      if (value) return value;
    } catch (error) {
      last = error;
    }
    await sleep(POLL_MS);
  }
  throw new Error(`timed out after ${timeoutMs} ms waiting for ${label}${last ? `: ${last.message}` : ""}`);
}

function stop(child) {
  if (child.exitCode !== null || child.signalCode !== null) return Promise.resolve();
  return new Promise((resolve) => {
    child.once("exit", resolve);
    child.kill();
  });
}

async function launchLinux(binary, env) {
  const port = await freePort();
  // The driver hands its environment to the browser it starts.
  const driver = spawn("WebKitWebDriver", [`--port=${port}`], {
    env: { ...env, TAURI_WEBVIEW_AUTOMATION: "true" },
    stdio: ["ignore", "inherit", "inherit"],
  });
  const request = async (method, path, body) => {
    const response = await fetch(`http://127.0.0.1:${port}${path}`, {
      method,
      body: body === undefined ? undefined : JSON.stringify(body),
    });
    const { value } = await response.json();
    if (!response.ok) throw new Error(`WebDriver ${method} ${path}: ${value?.message ?? response.status}`);
    return value;
  };
  await until(() => request("GET", "/status").then(() => true), 10_000, "WebKitWebDriver");
  const startedAt = performance.now();
  const { sessionId } = await request("POST", "/session", {
    capabilities: { alwaysMatch: { "webkitgtk:browserOptions": { binary, args: [] } } },
  }).catch(async (error) => {
    await stop(driver);
    throw error;
  });
  const session = `/session/${sessionId}`;
  // The driver is private to this launch, so its only child is Kestral.
  const pid = Number((await readFile(`/proc/${driver.pid}/task/${driver.pid}/children`, "utf8")).split(" ")[0]);
  return {
    startedAt,
    pid,
    evaluate: (expression) =>
      request("POST", `${session}/execute/sync`, { script: `return (${expression});`, args: [] }),
    screenshot: async () => Buffer.from(await request("GET", `${session}/screenshot`), "base64"),
    async close() {
      // Closing the only window is the user's way out of the app.
      await request("DELETE", `${session}/window`).catch(() => {});
      const state = () => readFile(`/proc/${pid}/stat`, "utf8")
        .then((stat) => stat.slice(stat.lastIndexOf(")") + 2)[0], () => "gone");
      const exited = until(async () => ["gone", "Z"].includes(await state()), CLOSE_MS, "Kestral to exit");
      await exited.finally(() => stop(driver));
    },
  };
}

async function launchWindows(binary, env) {
  const port = await freePort();
  const startedAt = performance.now();
  const app = spawn(binary, [], {
    env: { ...env, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${port}` },
    stdio: "ignore",
  });
  const exited = new Promise((resolve, reject) => {
    app.once("error", reject);
    app.once("exit", resolve);
  });
  exited.catch(() => {});
  const page = await until(async () => {
    if (app.exitCode !== null) throw new Error(`Kestral exited with ${app.exitCode}`);
    const targets = await fetch(`http://127.0.0.1:${port}/json/list`).then((response) => response.json());
    return targets.find((target) => target.type === "page" && target.url.includes("tauri.localhost"));
  }, 60_000, "the WebView2 page").catch(async (error) => {
    await stop(app);
    throw error;
  });
  const socket = new WebSocket(page.webSocketDebuggerUrl);
  await new Promise((resolve, reject) => {
    socket.onopen = resolve;
    socket.onerror = () => reject(new Error("WebView2 DevTools connection failed"));
  });
  let nextId = 0;
  const pending = new Map();
  socket.onmessage = ({ data }) => {
    const message = JSON.parse(data);
    const call = pending.get(message.id);
    if (!call) return;
    pending.delete(message.id);
    if (message.error) call.reject(new Error(message.error.message));
    else call.resolve(message.result);
  };
  socket.onclose = () => {
    for (const call of pending.values()) call.reject(new Error("WebView2 DevTools connection closed"));
    pending.clear();
  };
  const send = (method, params = {}) => new Promise((resolve, reject) => {
    nextId += 1;
    pending.set(nextId, { resolve, reject });
    socket.send(JSON.stringify({ id: nextId, method, params }));
  });
  return {
    startedAt,
    pid: app.pid,
    async evaluate(expression) {
      const { result, exceptionDetails } = await send("Runtime.evaluate", { expression, returnByValue: true });
      if (exceptionDetails) throw new Error(exceptionDetails.exception?.description ?? exceptionDetails.text);
      return result.value;
    },
    screenshot: async () => Buffer.from((await send("Page.captureScreenshot")).data, "base64"),
    async close() {
      socket.close();
      // Without /F this posts WM_CLOSE, the same request as the title-bar button.
      spawn("taskkill", ["/PID", String(app.pid)], { stdio: "ignore" });
      const clean = await Promise.race([exited.then(() => true), sleep(CLOSE_MS, false)]);
      if (!clean) {
        await stop(app);
        throw new Error("Kestral did not exit after its window was closed");
      }
    },
  };
}

const FIND = `(selector, label) => [...document.querySelectorAll(selector)].find((node) =>
  node.offsetParent !== null && !node.disabled &&
  (node.getAttribute("aria-label") ?? node.innerText).trim() === label)`;

/** Start Kestral and return helpers that act on its visible controls. */
export async function launchDesktop(binary, env = process.env) {
  const app = await (process.platform === "win32" ? launchWindows : launchLinux)(binary, env);
  const ui = {
    ...app,
    waitFor: (expression, label, timeoutMs = 30_000) =>
      until(() => app.evaluate(expression), timeoutMs, label),
    text: () => app.evaluate("document.body.innerText"),
    waitForText: (text, timeoutMs) =>
      ui.waitFor(`document.body.innerText.includes(${JSON.stringify(text)})`, JSON.stringify(text), timeoutMs),
    click: (label, selector = "button") => ui.waitFor(`(() => {
      const node = (${FIND})(${JSON.stringify(selector)}, ${JSON.stringify(label)});
      node?.click();
      return !!node;
    })()`, `the ${label} control`),
    // Fields are found by the text of the <label> that wraps them.
    fill: (label, value) => ui.waitFor(`(() => {
      const wrapper = [...document.querySelectorAll("label")].find((node) =>
        node.offsetParent !== null && node.innerText.trim().startsWith(${JSON.stringify(label)}));
      const field = wrapper?.querySelector("input, select, textarea");
      if (!field || field.disabled) return false;
      Object.getOwnPropertyDescriptor(Object.getPrototypeOf(field), "value").set.call(field, ${JSON.stringify(value)});
      field.dispatchEvent(new Event(field.tagName === "SELECT" ? "change" : "input", { bubbles: true }));
      return true;
    })()`, `the ${label} field`),
    /**
     * Wait until the Chat composer accepts text: a typed probe must enable
     * Send. A first launch parks on the bundled apps' permission review, which
     * is approved as soon as it is offered so no reading time is counted.
     */
    async chatInputReady(timeoutMs = 60_000) {
      let permissionReviews = 0;
      await until(async () => {
        const state = await app.evaluate(`(() => {
          const approve = (${FIND})(".chrome-dialog button", "Grant selected");
          if (approve) { approve.click(); return "approved"; }
          const composer = document.querySelector('textarea[aria-label="chat message"]');
          if (document.querySelector(".chrome-dialog") || !composer ||
              composer.disabled || composer.offsetParent === null) return "waiting";
          const type = (value) => {
            Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value").set.call(composer, value);
            composer.dispatchEvent(new Event("input", { bubbles: true }));
          };
          // Text typed before the conversation exists is dropped, so type again.
          const send = document.querySelector('button[aria-label="send message"]');
          if (!send || send.disabled) { type("ready?"); return "waiting"; }
          type("");
          return "ready";
        })()`);
        if (state === "approved") permissionReviews += 1;
        return state === "ready";
      }, timeoutMs, "Chat to accept input");
      return { ms: performance.now() - app.startedAt, permissionReviews };
    },
  };
  return ui;
}
