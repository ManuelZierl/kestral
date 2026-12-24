// @ts-expect-error jsdom ships no type declarations and is only used here.
import { JSDOM } from "jsdom";
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { describe, expect, it } from "vitest";

import sdk from "../../../surface-runtime/surface-client.js?raw";
import { SURFACE_BRIDGE_PROTOCOL, SURFACE_BRIDGE_VERSION } from "./surfaceBridgeProtocol";

// Every custom surface of the in-tree example apps: each `.html` they author.
// Read from disk because Vite refuses imports from outside the host package.
const examples = resolve(process.cwd(), "../examples");
const pages = readdirSync(examples).flatMap((app) =>
  ["", "src/ui"].flatMap((folder) => {
    const directory = join(examples, app, folder);
    if (!existsSync(directory)) return [];
    return readdirSync(directory)
      .filter((file) => file.endsWith(".html"))
      .map((file) => ({ app, file, html: readFileSync(join(directory, file), "utf8") }));
  }),
);

/** Loads a page as the host does (SDK first) and waits for its `ready`. */
async function open(html: string): Promise<{ ready: boolean; errors: string[] }> {
  const errors: string[] = [];
  let ready = false;
  const { window } = new JSDOM(html.replace(/<html[^>]*>|^/i, (tag) => `${tag}<script>${sdk}</script>`), {
    runScripts: "dangerously",
    beforeParse(frame: any) {
      // The sandboxed frame talks to its parent only through messages.
      frame.addEventListener("error", (event: ErrorEvent) => errors.push(event.message));
      frame.postMessage = (message: { type?: string; op?: unknown }) => {
        if (message.type === "ready") ready = true;
      };
    },
  });
  window.dispatchEvent(new window.MessageEvent("message", {
    source: window,
    data: {
      protocol: SURFACE_BRIDGE_PROTOCOL,
      v: SURFACE_BRIDGE_VERSION,
      type: "init",
      instanceId: "example",
      appId: "com.example.app",
      surface: "surface",
      capabilities: [],
      configSchema: null,
      config: {},
      extensionContext: {},
      hostContext: {},
      theme: "light",
      variables: {},
    },
  }));
  await new Promise((resolve) => setTimeout(resolve, 0));
  window.close();
  return { ready, errors };
}

describe("example app surfaces", () => {
  it("finds the surfaces of every example app that has one", () => {
    const apps = new Set(pages.map((page) => page.app));
    expect([...apps].sort()).toEqual(["daily-review", "documents", "hindsight-memory"]);
  });

  it.each(pages)("$app/$file completes the host handshake", async ({ html }) => {
    expect(await open(html)).toEqual({ ready: true, errors: [] });
  });
});
