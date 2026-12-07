self.addEventListener("install", event => {
  event.waitUntil(event.addRoutes({
    condition: { requestMode: "no-cors" },
    source: "race-network-and-fetch-handler"
  }));
});

// The fetch handler never responds, so no-cors requests go to the network side
// of the race. It checks for a URL the test never requests only so that it isn't
// empty, as user agents can skip a service worker whose fetch handler is.
self.addEventListener("fetch", event => {
  if (event.request.url.endsWith("?respond"))
    event.respondWith(new Response("unused"));
});
