self.addEventListener("install", event => {
  event.waitUntil(event.addRoutes({
    condition: { requestMode: "no-cors" },
    source: "race-network-and-fetch-handler"
  }));
  self.skipWaiting();
});

self.addEventListener("activate", event => event.waitUntil(clients.claim()));

// The fetch handler never responds, so no-cors requests use the network side of
// the race. It checks for a URL the tests never request only so that it isn't
// empty, as user agents can skip a service worker whose fetch handler is.
self.addEventListener("fetch", event => {
  const url = new URL(event.request.url);
  if (url.searchParams.has("sw_slow")) {
    const start = Date.now();
    while (Date.now() - start < 200) { }
  }
  if (url.searchParams.has("respond"))
    event.respondWith(new Response("unused"));
});
