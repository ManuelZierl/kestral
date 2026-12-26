// Drives the browser that ships with a phone's operating system through Appium.
// Taps and typing go through the system, not through the page, so the real
// on-screen keyboard, toolbars and system dialogs take part.
import { writeFile } from "node:fs/promises";
import { request as httpRequest } from "node:http";
import { setTimeout as sleep } from "node:timers/promises";

export async function until(description, probe, timeoutMs = 60_000) {
  const deadline = Date.now() + timeoutMs;
  let failure;
  do {
    try {
      const value = await probe();
      if (value) return value;
      failure = undefined;
    } catch (error) {
      failure = error;
    }
    await sleep(250);
  } while (Date.now() < deadline);
  throw new Error(`timed out waiting for ${description}${failure ? `: ${failure.message}` : ""}`);
}

const quote = (text) => `"${text.replaceAll('"', '\\"')}"`;

/** Runs in the page: the middle of a visible control, once a finger could hit it. */
function locate(label) {
  const control = [...document.querySelectorAll("button, a, textarea, input, [role=button], label")].find((node) =>
    node.checkVisibility() && !node.disabled &&
    (node.getAttribute("aria-label") ?? node.innerText).trim().split("\n")[0] === label);
  if (!control) return null;
  control.scrollIntoView({ block: "nearest", inline: "nearest" });
  const box = control.getBoundingClientRect();
  const [x, y] = [box.x + box.width / 2, box.y + box.height / 2];
  const top = document.elementFromPoint(x, y);
  const seenFrom = visualViewport.pageTop - scrollY;
  if (!control.contains(top) || y > seenFrom + visualViewport.height) return null;
  return { x: x * devicePixelRatio, y: (y - seenFrom) * devicePixelRatio };
}

const platforms = {
  ios: {
    capabilities: {
      platformName: "iOS",
      browserName: "Safari",
      "appium:automationName": "XCUITest",
      "appium:connectHardwareKeyboard": false,
      "appium:wdaLaunchTimeout": 600_000,
      "appium:simulatorStartupTimeout": 600_000,
      "appium:webviewConnectTimeout": 60_000,
    },
    control: (label, match = "==") => ({
      using: "-ios predicate string",
      value: `label ${match} ${quote(label)} AND visible == 1 AND type IN {"XCUIElementTypeButton", "XCUIElementTypeTextView", ` +
        `"XCUIElementTypeTextField", "XCUIElementTypeLink", "XCUIElementTypeSwitch", "XCUIElementTypeCell", "XCUIElementTypeIcon"}`,
    }),
  },
  android: {
    capabilities: {
      platformName: "Android",
      browserName: "Chrome",
      "appium:automationName": "UiAutomator2",
      "appium:adbExecTimeout": 120_000,
      "appium:uiautomator2ServerInstallTimeout": 180_000,
      "appium:uiautomator2ServerLaunchTimeout": 180_000,
    },
    control: (label) => ({
      using: "xpath",
      value: `//*[@text=${quote(label)} or @content-desc=${quote(label)}]`,
    }),
  },
};

// Not `fetch`, which gives up after five minutes. A first session on a busy
// machine takes longer.
function send(url, method, body) {
  return new Promise((resolve, reject) => {
    const outgoing = httpRequest(url, {
      method, headers: { "content-type": "application/json" }, timeout: 900_000,
    }, async (response) => {
      try {
        let text = "";
        for await (const chunk of response.setEncoding("utf8")) text += chunk;
        resolve({ ok: response.statusCode < 300, status: response.statusCode, value: JSON.parse(text).value });
      } catch (error) {
        reject(error);
      }
    });
    outgoing.on("timeout", () => outgoing.destroy(new Error(`${method} ${url} timed out`)));
    outgoing.on("error", reject);
    outgoing.end(body && JSON.stringify(body));
  });
}

export async function connectPhone({ platform, server, capabilities, output }) {
  const { control, capabilities: base } = platforms[platform];
  const request = async (method, path, body) => {
    const { ok, status, value } = await send(`${server}${path}`, method, method === "POST" ? body ?? {} : undefined);
    if (!ok) throw new Error(`${method} ${path.replace(/^\/session\/[^/]+/, "")}: ${value?.message ?? status}`);
    return value;
  };
  const created = await request("POST", "/session", {
    capabilities: { alwaysMatch: { ...base, "appium:newCommandTimeout": 600, ...capabilities }, firstMatch: [{}] },
  });
  const session = `/session/${created.sessionId}`;
  const call = (method, path, body) => request(method, `${session}${path}`, body);
  let context;
  const enter = async (name) => {
    if (context === name) return;
    await call("POST", "/context", { name });
    context = name;
  };

  const phone = {
    platform,
    capabilities: created.capabilities,
    call,
    /** Run a function in the page and return its result. */
    async web(run, ...args) {
      if (!context || context === "NATIVE_APP") {
        await until("a web page", async () => {
          const contexts = await call("GET", "/contexts");
          const pages = contexts.map((entry) => entry.id ?? entry).filter((name) => name !== "NATIVE_APP");
          if (pages.length) await enter(pages.at(-1));
          return pages.length;
        });
      }
      return call("POST", "/execute/sync", { script: `return (${run}).apply(null, arguments);`, args });
    },
    /** Run something outside the page. */
    async native(run) {
      await enter("NATIVE_APP");
      return run();
    },
    mobile: (name, args = {}) => phone.native(() =>
      call("POST", "/execute/sync", { script: `mobile: ${name}`, args: [args] })),
    find: (label, match) => phone.native(async () => Object.values(await call("POST", "/element", control(label, match)))[0]),
    async tap(label, timeoutMs, match) {
      await until(`the ${label} control`, async () => {
        await call("POST", `/element/${await phone.find(label, match)}/click`);
        return true;
      }, timeoutMs);
    },
    /** Touch a control of the page. */
    async press(label, timeoutMs) {
      if (platform === "ios") {
        await until(`the ${label} control`, () => phone.web(locate, label), timeoutMs);
        // A row reads its whole content out, so its label only starts with the title.
        return phone.tap(label, 5_000).catch(() => phone.tap(label, timeoutMs, "BEGINSWITH"));
      }
      // Chrome does not always describe its page to UiAutomator, so measure it.
      let last;
      const point = await until(`the ${label} control`, async () => {
        const next = await phone.web(locate, label);
        // It must have stopped moving.
        const settled = next && last && next.x === last.x && next.y === last.y;
        last = next;
        return settled && next;
      }, timeoutMs);
      // The page starts below Chrome's toolbar, or at the top of an installed app.
      await phone.native(async () => {
        const edge = async (using, value) => {
          const found = Object.values(await call("POST", "/element", { using, value }))[0];
          return call("GET", `/element/${found}/rect`);
        };
        const top = await edge("id", "com.android.chrome:id/control_container").then((bar) => bar.y + bar.height)
          .catch(() => edge("accessibility id", "Web View").then((view) => view.y));
        await call("POST", "/execute/sync", { script: "mobile: clickGesture", args: [{
          x: Math.round(point.x), y: Math.round(top + point.y),
        }] });
      });
    },
    async sees(text, timeoutMs) {
      await until(JSON.stringify(text), () =>
        phone.web((text) => document.body.innerText.includes(text), text), timeoutMs);
    },
    async misses(text, timeoutMs) {
      await until(`${JSON.stringify(text)} to go`, () =>
        phone.web((text) => !document.body.innerText.includes(text), text), timeoutMs);
    },
    open: async (url) => {
      await phone.web(() => true);
      await call("POST", "/url", { url });
    },
    /** What the whole screen shows, including the keyboard and system dialogs. */
    async capture(name) {
      await phone.native(async () => {
        await writeFile(`${output}/${name}.png`, Buffer.from(await call("GET", "/screenshot"), "base64"));
      });
    },
    async describe(name) {
      await phone.capture(name);
      await phone.native(async () => writeFile(`${output}/${name}.xml`, await call("GET", "/source"))).catch(console.error);
      const page = await phone.web(() => `${location.href}\n${document.body.innerText}`).catch(String);
      await writeFile(`${output}/${name}.txt`, page);
    },
    /** Continue in the page of the app that was started from the home screen. */
    async enterInstalledApp() {
      const installed = () => call("POST", "/execute/sync", {
        script: "return matchMedia('(display-mode: standalone)').matches || navigator.standalone === true;", args: [] });
      await until("the installed app", async () => {
        for (const entry of await call("GET", "/contexts")) {
          const name = entry.id ?? entry;
          if (name === "NATIVE_APP") continue;
          context = undefined;
          await enter(name);
          if (platform === "ios") {
            if (await installed()) return true;
            continue;
          }
          for (const handle of await call("GET", "/window/handles")) {
            await call("POST", "/window", { handle });
            if (await installed()) return true;
          }
        }
        return false;
      }, 60_000);
    },
    close: () => request("DELETE", session),
  };
  return phone;
}
