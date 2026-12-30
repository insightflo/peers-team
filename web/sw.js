"use strict";

const DEFAULT_TITLE = "확인할 일이 생겼어요";
const DEFAULT_URL = "/me";

function sanitizeTargetUrl(raw) {
  if (typeof raw !== "string") return DEFAULT_URL;
  const trimmed = raw.trim();
  if (!trimmed || !trimmed.startsWith("/") || trimmed.startsWith("//")) {
    return DEFAULT_URL;
  }
  return trimmed;
}

self.addEventListener("install", () => {
  self.skipWaiting();
});

self.addEventListener("activate", (event) => {
  event.waitUntil(self.clients.claim());
});

self.addEventListener("push", (event) => {
  let payload = null;
  if (event.data) {
    try {
      payload = event.data.json();
    } catch {
      payload = null;
    }
  }

  const title = DEFAULT_TITLE;
  const body =
    payload && typeof payload.body === "string" && payload.body.trim()
      ? payload.body.trim()
      : "";
  const url = sanitizeTargetUrl(
    payload && (payload.url || (payload.data && payload.data.url))
  );

  event.waitUntil(
    self.registration.showNotification(title, {
      body,
      tag: "peers-team-push",
      renotify: true,
      data: { url },
    })
  );
});

self.addEventListener("notificationclick", (event) => {
  event.notification.close();
  const rawUrl = event.notification && event.notification.data && event.notification.data.url;
  const targetUrl = sanitizeTargetUrl(rawUrl);
  const fullTargetUrl = new URL(targetUrl, self.location.origin).href;

  event.waitUntil(
    self.clients
      .matchAll({ type: "window", includeUncontrolled: true })
      .then((clientList) => {
        for (const client of clientList) {
          if (client.url === fullTargetUrl && "focus" in client) {
            return client.focus();
          }
        }
        for (const client of clientList) {
          if (
            typeof client.url === "string" &&
            client.url.startsWith(self.location.origin) &&
            "focus" in client
          ) {
            if ("navigate" in client) {
              return client.navigate(fullTargetUrl).then(() => client.focus());
            }
            return client.focus();
          }
        }
        if (self.clients.openWindow) {
          return self.clients.openWindow(fullTargetUrl);
        }
        return undefined;
      })
  );
});
