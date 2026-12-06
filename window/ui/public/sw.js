// Minimal service worker for Bate Web Push notifications on paired Devices.
self.addEventListener("push", (event) => {
  let title = "Bate";
  let body = "";
  let tag = "bate";
  if (event.data) {
    try {
      const parsed = event.data.json();
      if (parsed && typeof parsed === "object" && !Array.isArray(parsed)) {
        if (typeof parsed.title === "string" && parsed.title) title = parsed.title;
        if (typeof parsed.body === "string") body = parsed.body;
        if (typeof parsed.tag === "string" && parsed.tag) tag = parsed.tag;
      } else if (typeof parsed === "string") {
        body = parsed;
      }
    } catch {
      try {
        const text = event.data.text();
        if (typeof text === "string") body = text;
      } catch {
        // Keep safe fallback notification so userVisibleOnly is always honoured.
      }
    }
  }
  event.waitUntil(
    self.registration.showNotification(title, {
      body,
      tag,
      icon: "/icon.svg",
    }),
  );
});

self.addEventListener("notificationclick", (event) => {
  event.notification.close();
  event.waitUntil(
    self.clients.matchAll({ type: "window", includeUncontrolled: true }).then((list) => {
      if (list.length > 0) {
        return list[0].focus().catch(() => self.clients.openWindow("/"));
      }
      return self.clients.openWindow("/");
    }),
  );
});

self.addEventListener("pushsubscriptionchange", (event) => {
  event.waitUntil(
    Promise.resolve()
      .then(() =>
        event.newSubscription
          ? event.newSubscription
          : self.registration.pushManager.subscribe(
              event.oldSubscription?.options || { userVisibleOnly: true },
            ),
      )
      .then((sub) => {
        if (!sub) return;
        return self.fetch("/api/push/subscribe", {
          method: "POST",
          headers: { "content-type": "application/json", "x-bate": "1" },
          credentials: "same-origin",
          body: JSON.stringify(sub.toJSON ? sub.toJSON() : sub),
        });
      })
      .catch(() => {}),
  );
});
