import { addPushDevice, getPushStatus, type PushStatus } from "$lib/routinesApi";
import { isRemoteTransport } from "$lib/hostTransport";

const WORKER = "notifications.js";

/** Why this browser cannot be notified while Kestral is closed, or null. */
export function pushProblem(): string | null {
  if (!isRemoteTransport()) {
    return "This window cannot be notified while it is closed. Open Kestral in a browser, for example on your phone, and turn notifications on there.";
  }
  if (!window.isSecureContext) return "Notifications need a secure address (https://) for Kestral.";
  if (!("serviceWorker" in navigator) || !("PushManager" in window) || !("Notification" in window)) {
    return "This browser cannot receive notifications here. On an iPhone or iPad, add Kestral to the Home Screen and open it from there.";
  }
  return null;
}

async function currentSubscription(): Promise<PushSubscription | null> {
  const registration = await navigator.serviceWorker?.getRegistration();
  return (await registration?.pushManager?.getSubscription()) ?? null;
}

/** How the app that sends knows this browser, or null if it is not notified. */
export async function thisDevice(): Promise<string | null> {
  const subscription = await currentSubscription();
  if (!subscription) return null;
  const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(subscription.endpoint));
  return Array.from(new Uint8Array(digest), (byte) => byte.toString(16).padStart(2, "0")).join("");
}

const base64url = (buffer: ArrayBuffer | null) =>
  btoa(String.fromCharCode(...new Uint8Array(buffer ?? new ArrayBuffer(0))))
    .replaceAll("+", "-").replaceAll("/", "_").replaceAll("=", "");

const first = (names: [RegExp, string][], text: string) => names.find(([pattern]) => pattern.test(text))?.[1];

export function deviceName(agent: string): string {
  const browser = first([[/Edg/, "Edge"], [/Firefox|FxiOS/, "Firefox"], [/OPR/, "Opera"], [/SamsungBrowser/, "Samsung Internet"], [/Chrome|CriOS/, "Chrome"], [/Safari/, "Safari"]], agent);
  const system = first([[/iPhone/, "iPhone"], [/iPad/, "iPad"], [/Android/, "Android"], [/Windows/, "Windows"], [/Mac OS/, "Mac"], [/Linux|CrOS/, "Linux"]], agent);
  return [browser ?? "Browser", system].filter(Boolean).join(" on ");
}

/** Ask the owner, subscribe this browser and hand the subscription to the app. */
export async function notifyThisBrowser(appId: string): Promise<PushStatus> {
  const answer = await Notification.requestPermission();
  if (answer !== "granted") {
    throw new Error(answer === "denied"
      ? "This browser blocks notifications from Kestral. Allow them in the browser's settings for this site."
      : "The browser did not get your permission.");
  }
  const { public_key: key } = await getPushStatus(appId);
  // A subscription belongs to one sender; an older one may be another app's.
  await (await currentSubscription())?.unsubscribe();
  await navigator.serviceWorker.register(WORKER);
  const registration = await navigator.serviceWorker.ready;
  let subscription: PushSubscription;
  try {
    subscription = await registration.pushManager.subscribe({ userVisibleOnly: true, applicationServerKey: key });
  } catch (error) {
    throw new Error(`This browser could not reach its push service. ${error instanceof Error ? error.message : ""}`.trim());
  }
  return addPushDevice(appId, deviceName(navigator.userAgent), {
    endpoint: subscription.endpoint,
    p256dh: base64url(subscription.getKey("p256dh")),
    auth: base64url(subscription.getKey("auth")),
  });
}

/** Stop here at once. The app learns it with the next notification, at the latest. */
export async function forgetThisBrowser(): Promise<void> {
  const registration = await navigator.serviceWorker?.getRegistration();
  await (await registration?.pushManager?.getSubscription())?.unsubscribe();
  await registration?.unregister();
}
