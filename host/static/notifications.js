// Shows notifications about routines while Kestral is closed. The page
// registers this only after the owner turned them on. It stores and caches
// nothing, answers no requests and cannot approve anything: a notification only
// opens Kestral, where the owner has to be signed in.
self.addEventListener("push", (event) => {
  let notice = {};
  try {
    notice = event.data.json();
  } catch {
    // Browsers withdraw the permission if a message shows nothing.
  }
  const { title = "Kestral", body = "Something happened in Kestral.", id, link } = notice;
  event.waitUntil(self.registration.showNotification(title, {
    body, tag: id, data: { link }, icon: "kestral-192.png", badge: "kestral-192.png",
  }));
});

self.addEventListener("notificationclick", (event) => {
  event.notification.close();
  const { link } = event.notification.data ?? {};
  const hash = typeof link === "string" && link.startsWith("#/") ? link : "#/apps/routines";
  event.waitUntil((async () => {
    const pages = await self.clients.matchAll({ type: "window", includeUncontrolled: true });
    const page = pages.find((client) => client.url.startsWith(self.registration.scope));
    if (!page) return self.clients.openWindow(self.registration.scope + hash);
    page.postMessage({ kestralLink: hash });
    await page.focus();
  })());
});
