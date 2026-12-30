import { createDecipheriv, createECDH, hkdfSync, randomBytes } from "node:crypto";
import { once } from "node:events";
import { createServer } from "node:http";
import type { AddressInfo } from "node:net";
import { join } from "node:path";
import type { CDPSession, Page } from "@playwright/test";

import { command, expect, test } from "./fixtures";
import { expectSoundLayout } from "./layout";

const packageDir = join(import.meta.dirname, "../../apps/notifications/dist");
const APP = "com.ma-zierl.notifications";
const shot = process.env.REVIEW_SHOTS;

/** The push service of a browser vendor, and the keys the browser keeps. */
async function pushService() {
  const browser = createECDH("prime256v1");
  browser.generateKeys();
  const auth = randomBytes(16);
  const received: { payload: string; expiresIn: number }[] = [];
  const answers: number[] = [];
  const server = createServer(async (request, response) => {
    const chunks: Buffer[] = [];
    for await (const chunk of request) chunks.push(chunk as Buffer);
    const answer = answers.shift() ?? 201;
    if (answer === 201) received.push({ payload: decrypt(Buffer.concat(chunks)), expiresIn: Number(request.headers.ttl) });
    response.writeHead(answer).end();
  }).listen(0, "127.0.0.1");
  await once(server, "listening");

  /** RFC 8291, so that this does not depend on the code of the app. */
  function decrypt(body: Buffer): string {
    const sender = body.subarray(21, 21 + body[20]);
    const derive = (secret: Buffer, salt: Buffer, info: Buffer, length: number) => Buffer.from(hkdfSync("sha256", secret, salt, info, length));
    const secret = derive(browser.computeSecret(sender), auth, Buffer.concat([Buffer.from("WebPush: info\0"), browser.getPublicKey(), sender]), 32);
    const salt = body.subarray(0, 16);
    const decipher = createDecipheriv("aes-128-gcm",
      derive(secret, salt, Buffer.from("Content-Encoding: aes128gcm\0"), 16), derive(secret, salt, Buffer.from("Content-Encoding: nonce\0"), 12));
    decipher.setAuthTag(body.subarray(-16));
    const text = Buffer.concat([decipher.update(body.subarray(21 + body[20], -16)), decipher.final()]);
    return text.subarray(0, text.lastIndexOf(2)).toString("utf8");
  }
  return {
    received, answers,
    subscription: { endpoint: `http://127.0.0.1:${(server.address() as AddressInfo).port}/browser`, p256dh: [...browser.getPublicKey()], auth: [...auth] },
    close: () => server.close(),
  };
}

/** Chromium for tests has no push service, so only that part is replaced. */
async function useService(page: Page, subscription: Awaited<ReturnType<typeof pushService>>["subscription"]) {
  await page.addInitScript(({ endpoint, p256dh, auth }) => {
    const key = "test-subscribed";
    const made = {
      endpoint,
      getKey: (name: string) => new Uint8Array(name === "auth" ? auth : p256dh).buffer,
      unsubscribe: async () => (localStorage.removeItem(key), true),
    };
    PushManager.prototype.getSubscription = async () => (localStorage.getItem(key) ? made : null) as unknown as PushSubscription;
    PushManager.prototype.subscribe = async (options) => {
      if (!options?.userVisibleOnly || String(options.applicationServerKey).length !== 87) throw new Error("wrong options");
      localStorage.setItem(key, "1");
      return made as unknown as PushSubscription;
    };
  }, subscription);
  await page.reload();
}

async function deliver(session: CDPSession, origin: string, data: string) {
  const registrationId = await new Promise<string>((resolve) => {
    session.on("ServiceWorker.workerRegistrationUpdated", ({ registrations }) => {
      const own = registrations.find((entry) => entry.scopeURL.startsWith(origin) && !entry.isDeleted);
      if (own) resolve(own.registrationId);
    });
    void session.send("ServiceWorker.enable");
  });
  await session.send("ServiceWorker.deliverPushMessage", { origin, registrationId, data });
}

test("a browser is told how routines went and leads to the run", async ({ page, context, kestral }) => {
  test.setTimeout(100_000);
    page.setDefaultTimeout(12_000);
  const push = await pushService();
  try {
    await context.grantPermissions(["notifications"]);
    // Its own session, because it signs out at the end.
    await page.goto(kestral.origin);
    await kestral.signIn(page);
    await useService(page, push.subscription);
    await page.goto(`${kestral.origin}/#/apps/routines`);
    await page.getByRole("button", { name: "Notifications" }).click();
    await expect(page.getByText("No installed app can send notifications")).toBeVisible();

    const inspected = await command<{ staged_id: string; package_digest: string }>(page, "inspect_package", { packageDir });
    const installing = command(page, "install_app", { stagedId: inspected.staged_id, packageDigest: inspected.package_digest });
    if (shot) {
      await expect(page.getByRole("button", { name: "Grant selected" })).toBeVisible();
      await page.screenshot({ path: `${shot}/notify-install.png` });
    }
    await page.getByRole("button", { name: "Grant selected" }).click();
    await installing;
    await page.reload();
    await page.getByRole("button", { name: "Notifications" }).click();
    const panel = page.getByRole("region", { name: "Notifications" });
    await panel.getByRole("button", { name: "Send a test" }).click();
    await expect(panel.getByRole("alert")).toContainText("No browser is registered");
    await panel.getByRole("button", { name: "Notify this browser" }).click();
    await expect(panel.getByText("(this browser)")).toBeVisible();
    await panel.getByRole("button", { name: "Send a test" }).click();
    await expect(panel.getByRole("status")).toContainText("Accepted for");
    expect(JSON.parse(push.received[0].payload)).toMatchObject({ title: "Kestral", link: "#/apps/routines" });
    await expectSoundLayout(page, "the notification panel");
    if (shot) await page.screenshot({ path: `${shot}/notify-panel.png`, fullPage: true });

    const capability = { provider: "llm-provider", capability: "llm.generate" };
    const data_scope = { kind: "resources", resource_ids: ["llm-profile:llm-provider/scripted"] };
    await page.getByRole("button", { name: "Create routine" }).click();
    await page.getByRole("checkbox", { name: "finishes" }).check();
    await expectSoundLayout(page, "the routine form");
    if (shot) {
      await page.getByRole("group", { name: "Notify me when it" }).scrollIntoViewIfNeeded();
      await page.screenshot({ path: `${shot}/notify-form.png` });
    }
    const routine = (name: string, show_name: boolean) => command(page, "create_routine", {
      request: {
        name, identity_id: null, capability, input: { messages: [{ role: "user", content: "a secret question" }], profile: "llm-provider/scripted" }, data_scope, trigger: { kind: "interval", seconds: 86400 },
        budget: { max_runs: 10, window_seconds: 3600, max_concurrent: 1, max_children: 0, max_failures: 5 },
        approval_ttl_seconds: 3600, notify: { events: ["completed", "failed", "approval-needed"], show_name },
      },
    });
    const allow = async (condition: string) => {
      const granting = command(page, "issue_editor_grant", {
        request: {
          holder: "routines", scope: { kind: "exact-capability", ...capability }, data_scope, condition,
          duration: { kind: "non-expiring" }, reason: "test", allow_all_provider_scope: false,
        },
      });
      await page.getByRole("button", { name: "Grant permission" }).click();
      await granting;
    };
    await allow("requires-approval");
    await routine("A private name", false);
    await page.reload();
    const card = page.getByRole("article").filter({ hasText: "A private name" });
    await card.getByRole("button", { name: "Test now" }).click();
    await expect.poll(() => push.received.length, { timeout: 15_000 }).toBe(2);
    const asked = JSON.parse(push.received[1].payload);
    expect(asked).toMatchObject({ title: "Kestral", body: "A routine needs your approval.", link: expect.stringMatching(/^#\/run\//) });
    expect(push.received[1].payload).not.toMatch(/private|secret question/);
    expect(push.received[1].expiresIn).toBeLessThanOrEqual(3600);

    // The browser shows it, and a tap leads to the question in Kestral.
    await page.goto(`${kestral.origin}/#/settings`);
    const session = await context.newCDPSession(page);
    const worker = context.serviceWorkers()[0];
    // `self` is the service worker here, which the types of a page do not know.
    // Asking for the list while Chromium still shows one makes it forget that one.
    await worker.evaluate(() => {
      const scope = self as unknown as { registration: ServiceWorkerRegistration; displayed: Promise<void> };
      const show = scope.registration.showNotification.bind(scope.registration);
      scope.displayed = new Promise((resolve, reject) => {
        scope.registration.showNotification = (...options) => show(...options).then(resolve, reject);
      });
    });
    await deliver(session, kestral.origin, push.received[1].payload);
    await worker.evaluate(() => (self as unknown as { displayed: Promise<void> }).displayed);
    const shown = () => worker.evaluate(async () => {
      const { registration } = self as unknown as { registration: ServiceWorkerRegistration };
      return (await registration.getNotifications()).map(({ title, body, tag }) => ({ title, body, tag }));
    });
    expect(await shown()).toEqual([{ title: "Kestral", body: "A routine needs your approval.", tag: asked.id }]);
    await worker.evaluate(async () => {
      const scope = self as unknown as { registration: ServiceWorkerRegistration; NotificationEvent: new (type: string, init: object) => Event };
      const [notification] = await scope.registration.getNotifications();
      self.dispatchEvent(new scope.NotificationEvent("notificationclick", { notification }));
    });
    const dialog = page.getByRole("alertdialog");
    await expect(dialog).toContainText("A private name");
    if (shot) await page.screenshot({ path: `${shot}/notify-approval.png` });
    await dialog.getByRole("button", { name: "Allow once" }).click();
    await expect.poll(() => push.received.length, { timeout: 15_000 }).toBe(3);
    const done = JSON.parse(push.received[2].payload);
    expect(done).toMatchObject({ body: "A routine finished.", link: asked.link });

    // Opened without a page, the same link leads to the finished run.
    const late = await context.newPage();
    await late.goto(`${kestral.origin}/${done.link}`);
    await expect(late.getByRole("heading", { name: "System" })).toBeVisible();
    await expect(late).toHaveURL(/#\/system$/);
    if (shot) await late.screenshot({ path: `${shot}/notify-run.png` });
    await late.close();

    // A service that is down for a moment is tried again and nothing is claimed.
    push.answers.push(503);
    await page.goto(`${kestral.origin}/#/apps/routines`);
    await card.getByRole("button", { name: "Test now" }).click();
    await card.getByText(/^Notifications \(/).click();
    await expect(card.getByText(/tries again at .*refused with status 503/)).toBeVisible({ timeout: 15_000 });
    if (shot) await card.screenshot({ path: `${shot}/notify-card.png` });

    // Signing out stops this browser at once.
    page.once("dialog", (question) => void question.accept());
    await page.getByRole("button", { name: "Sign out" }).click();
    await expect(page.getByRole("heading", { name: "Connect to your host" })).toBeVisible();
    expect(await page.evaluate(async () => (await navigator.serviceWorker.getRegistrations()).length)).toBe(0);
  } finally {
    push.close();
  }
});
