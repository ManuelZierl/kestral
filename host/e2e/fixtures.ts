import { test as base, expect, type Browser, type Page } from "@playwright/test";
import { existsSync } from "node:fs";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import { startFakeModel } from "./fakeModel";
import { startGateway } from "./gateway";
import { hostServer } from "./hostServer";
import { longReply } from "./content";

const hostRoot = fileURLToPath(new URL("..", import.meta.url));
const executable = resolve(
  process.env.KESTRAL_E2E_HOST_SERVER ??
    join(hostRoot, "..", "target", "release", process.platform === "win32" ? "host-server.exe" : "host-server"),
);

type Cookies = Awaited<ReturnType<ReturnType<Browser["contexts"]>[number]["cookies"]>>;

interface Kestral {
  origin: string;
  cookies: Cookies;
  model: Awaited<ReturnType<typeof startFakeModel>>;
  gateway: Awaited<ReturnType<typeof startGateway>>;
  /** Stop the backend as a crash would, then start it on the same data. */
  restartBackend: () => Promise<void>;
  /** Sign in on the connection page with the paired passkey. */
  signIn: (page: Page) => Promise<void>;
}

interface Passkey {
  credentialId: string;
  isResidentCredential: boolean;
  privateKey: string;
  signCount: number;
}

/**
 * Give the page a platform passkey, so pairing and sign-in use the real
 * ceremonies. Returns a way to read what it holds.
 */
export async function addPasskeyDevice(page: Page, passkeys: Passkey[] = []): Promise<() => Promise<Passkey[]>> {
  const session = await page.context().newCDPSession(page);
  await session.send("WebAuthn.enable");
  const { authenticatorId } = await session.send("WebAuthn.addVirtualAuthenticator", {
    options: {
      protocol: "ctap2",
      transport: "internal",
      hasResidentKey: true,
      hasUserVerification: true,
      isUserVerified: true,
      automaticPresenceSimulation: true,
    },
  });
  for (const credential of passkeys) {
    await session.send("WebAuthn.addCredential", { authenticatorId, credential });
  }
  return async () => (await session.send("WebAuthn.getCredentials", { authenticatorId })).credentials;
}

/** A thread with a reply that is hard to lay out, present in every test. */
export const seededMessage = "long code please";

export const composer = (page: Page) => page.getByRole("textbox", { name: "chat message" });

export async function send(page: Page, text: string): Promise<void> {
  await composer(page).fill(text);
  await expect(page.getByRole("button", { name: "send message" })).toBeEnabled();
  await composer(page).press("Enter");
}

/** Call a host command with the owner session of a page. */
export function command<T>(page: Page, name: string, args: Record<string, unknown> = {}): Promise<T> {
  return page.evaluate(async ([name, args]) => {
    for (let attempt = 0; ; attempt += 1) {
      const response = await fetch(`/api/invoke/${name}`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(args),
      });
      const body = await response.json();
      if (response.ok) return body;
      // The page itself may be using the kernel; the app retries this answer too.
      if (body?.code !== "kernel_busy" || attempt === 25) throw new Error(`${name}: ${JSON.stringify(body)}`);
      await new Promise((resolve) => setTimeout(resolve, 200));
    }
  }, [name, args] as const);
}

/**
 * Install an app package and grant what it asks for. An app whose backend does
 * not start is installed without asking, so that has to be told apart.
 */
export async function installApp(page: Page, packageDir: string, reviewed: () => Promise<void> = async () => {}): Promise<void> {
  const inspected = await command<{ staged_id: string; package_digest: string }>(page, "inspect_package", { packageDir });
  const installing = command<{ status: string; status_detail: string | null; display_name: string }[]>(page, "install_app", {
    stagedId: inspected.staged_id,
    packageDigest: inspected.package_digest,
  });
  const grant = page.getByRole("button", { name: "Grant selected" });
  const finishedUnasked = installing.then((apps) => {
    const failed = apps.filter(({ status }) => status === "failed").map((app) => `${app.display_name}: ${app.status_detail}`);
    throw new Error(`The app asked for no permission. ${failed.join("; ")}`);
  });
  await Promise.race([grant.waitFor(), finishedUnasked]);
  finishedUnasked.catch(() => undefined);
  await reviewed();
  await grant.click();
  await installing;
}

export const test = base.extend<{ chat: Page }, { kestral: Kestral }>({
  kestral: [async ({ browser }, use) => {
    if (!existsSync(executable)) {
      throw new Error(`No host-server at ${executable}. Build it or set KESTRAL_E2E_HOST_SERVER.`);
    }
    const dataDir = await mkdtemp(join(tmpdir(), "kestral-e2e-"));
    const model = await startFakeModel({ "long code": longReply });
    const gateway = await startGateway(join(hostRoot, "build"), 0);
    const origin = `http://localhost:${gateway.port}`;
    const backend = hostServer(executable, dataDir, origin);
    try {
      const pairingCode = backend.pairingCode();
      gateway.connect(await backend.start());
      const context = await browser.newContext({ baseURL: origin, viewport: { width: 360, height: 740 } });
      const page = await context.newPage();
      const storedPasskeys = await addPasskeyDevice(page);
      await page.goto("/");
      await page.getByLabel("Pairing code").fill(pairingCode);
      await page.getByRole("button", { name: "Pair this browser" }).click();
      // Chat asks for its default permissions through trusted chrome.
      await page.getByRole("button", { name: "Grant selected" }).click();
      await expect(composer(page)).toBeVisible();
      await command(page, "upsert_connector_config", {
        connector: {
          id: "llm-provider/scripted",
          // A local server without a key, the setup a new owner tries first.
          kind: "open-ai-compatible",
          base_url: model.url,
          default_model: "scripted",
          default_variant: null,
          default_text_verbosity: null,
          secret_refs: {},
        },
        acknowledgeDataEgress: false,
      });
      await command(page, "update_host_config", { patch: { host: { default_llm_profile: "scripted" } } });
      // The first send asks for the model permission. Later tests start past it.
      await send(page, seededMessage);
      await page.getByRole("button", { name: "Grant permission" }).click();
      await expect(page.getByText("Here is a long answer.", { exact: true })).toBeVisible();
      await expect(page.getByRole("button", { name: "Cancel" })).toBeHidden();
      let passkeys = await storedPasskeys();
      const cookies = await context.cookies(`${origin}/api`);
      await context.close();
      await use({
        origin,
        cookies,
        model,
        gateway,
        async restartBackend() {
          await backend.stop();
          gateway.connect(await backend.start());
        },
        async signIn(page) {
          const storedPasskeys = await addPasskeyDevice(page, passkeys);
          await page.getByRole("button", { name: "Sign in with passkey" }).click();
          await expect(composer(page)).toBeVisible();
          // The host refuses a passkey whose use counter goes backwards.
          passkeys = await storedPasskeys();
        },
      });
    } finally {
      await backend.stop();
      await gateway.close();
      await model.close();
      await rm(dataDir, { recursive: true, force: true });
    }
  }, { scope: "worker" }],

  /** Chat on an empty thread, signed in through the session cookie alone. */
  chat: async ({ page, context, kestral }, use) => {
    kestral.gateway.restore();
    await context.addCookies(kestral.cookies);
    await page.goto(kestral.origin);
    await page.getByRole("button", { name: "New chat" }).click();
    // The empty view also shows while the chat is still being opened.
    await composer(page).fill("ready");
    await expect(page.getByRole("button", { name: "send message" })).toBeEnabled();
    await composer(page).fill("");
    await use(page);
    kestral.gateway.restore();
    kestral.model.finish();
  },
});
export { expect };
