// Minimal service worker for Bate Web Push notifications on paired Devices.
self.addEventListener("push", (event) => {
  let data = { title: "Bate", body: "Open Bate.", tag: "bate" };
  try {
    if (event.data) data = { ...data, ...event.data.json() };
  } catch {
    if (event.data) data.body = event.data.text();
  }
  event.waitUntil(
    self.registration.showNotification(data.title || "Bate", {
      body: data.body || "",
      tag: data.tag || "bate",
      icon: "/icon.svg",
    }),
  );
});

self.addEventListener("notificationclick", (event) => {
  event.notification.close();
  event.waitUntil(
    self.clients.matchAll({ type: "window", includeUncontrolled: true }).then((list) => {
      if (list.length > 0) return list[0].focus();
      return self.clients.openWindow("/");
    }),
  );
});
