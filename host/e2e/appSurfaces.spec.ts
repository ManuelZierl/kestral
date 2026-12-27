import { expect, test } from "@playwright/test";
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

import { SURFACE_BRIDGE_PROTOCOL, SURFACE_BRIDGE_VERSION } from "../src/lib/surfaces/surfaceBridgeProtocol";

// The app pages that are module scripts. `appSurfaces.test.ts` opens every
// other one in jsdom, which cannot run these.
const repository = fileURLToPath(new URL("../..", import.meta.url));
const sdk = readFileSync(join(repository, "host/surface-runtime/surface-client.js"), "utf8");
const pages = readdirSync(join(repository, "apps")).flatMap((app) => {
  const directory = join(repository, "apps", app, "dist/ui");
  if (!existsSync(directory)) return [];
  return readdirSync(directory)
    .filter((file) => file.endsWith(".html"))
    .map((file) => ({ app, file, html: readFileSync(join(directory, file), "utf8") }))
    .filter(({ html }) => html.includes('<script type="module"'));
});

test("there is a module page to open", () => {
  expect(pages).not.toEqual([]);
});

for (const { app, file, html } of pages) {
  test(`${app}/${file} opens in the sandboxed frame`, async ({ page }) => {
    const errors: string[] = [];
    page.on("pageerror", (error) => errors.push(error.message));
    // As the host serves it: the SDK first, no origin, no network.
    await page.route("https://surface.test/app", (route) => route.fulfill({
      contentType: "text/html",
      headers: {
        "content-security-policy":
          "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data:; font-src data:",
      },
      body: html.replace(/<head[^>]*>/i, (tag) => `${tag}<script>${sdk}</script>`),
    }));
    await page.route("https://surface.test/", (route) => route.fulfill({
      contentType: "text/html",
      body: `<!doctype html><script>
        addEventListener("message", ({ data, source }) => {
          if (data.type === "ready") document.title = "ready";
          if (data.type === "request") {
            source.postMessage({ ...data, type: "response", ok: false, error: "no host in this test" }, "*");
          }
        });
        const start = (frame) => frame.contentWindow.postMessage({
          protocol: "${SURFACE_BRIDGE_PROTOCOL}", v: ${SURFACE_BRIDGE_VERSION}, type: "init", instanceId: "app", appId: "com.example.app",
          surface: "surface", capabilities: [], configSchema: null, config: {}, extensionContext: {},
          hostContext: {}, theme: "light", variables: {},
        }, "*");
      </script><iframe src="/app" sandbox="allow-scripts allow-forms allow-downloads" onload="start(this)"
        style="width: 90vw; height: 90vh"></iframe>`,
    }));
    await page.goto("https://surface.test/");
    await expect(page).toHaveTitle("ready");
    await expect(page.frameLocator("iframe").locator("body")).toContainText(/\S/);
    expect(errors).toEqual([]);
  });
}
