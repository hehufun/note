const CACHE = "note-v3.0";
const ASSETS = [
  "index.html",
  "fx.css",
  "fx.js",
  "icon.svg",
  "icon-192.png",
  "icon-512.png",
  "manifest.webmanifest",
];

self.addEventListener("install", (e) => {
  e.waitUntil(
    caches
      .open(CACHE)
      .then((c) => c.addAll(ASSETS))
      .then(() => self.skipWaiting()),
  );
});

self.addEventListener("activate", (e) => {
  e.waitUntil(
    caches
      .keys()
      .then((keys) =>
        Promise.all(
          keys.filter((k) => k !== CACHE).map((k) => caches.delete(k)),
        ),
      )
      .then(() => self.clients.claim()),
  );
});

self.addEventListener("fetch", (e) => {
  const { request } = e;
  const url = new URL(request.url);

  // Never cache sync API traffic (including cross-origin backends).
  if (url.origin !== location.origin || url.pathname.startsWith("/api/sync")) {
    return;
  }

  if (request.mode === "navigate") {
    e.respondWith(
      fetch(request)
        .then((response) => {
          if (response.ok) {
            const copy = response.clone();
            caches.open(CACHE).then((c) => c.put("index.html", copy));
          }
          return response;
        })
        .catch(() =>
          caches.match("index.html").then((cached) => cached || caches.match(request)),
        ),
    );
    return;
  }

  e.respondWith(
    caches.match(request).then((cached) => {
      const fresh = fetch(request)
        .then((response) => {
          if (response.ok) {
            caches.open(CACHE).then((c) => c.put(request, response.clone()));
          }
          return response;
        })
        .catch(() => cached);
      return cached || fresh;
    }),
  );
});
