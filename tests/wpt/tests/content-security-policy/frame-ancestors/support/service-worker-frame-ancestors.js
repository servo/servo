self.addEventListener("install", event => {
  event.waitUntil(self.skipWaiting());
});

self.addEventListener("activate", event => {
  event.waitUntil(self.clients.claim());
});

self.addEventListener("fetch", event => {
  const url = new URL(event.request.url);
  if (!url.pathname.endsWith("/sw-scope/frame.html"))
    return;

  const id = url.searchParams.get("id") || "";
  const policy = url.searchParams.get("policy") || "'none'";
  const headers = new Headers({
    "Content-Type": "text/html; charset=utf-8",
    "Content-Security-Policy": `frame-ancestors ${policy}`
  });

  const body = `<!DOCTYPE html>
<script>
  window.top.postMessage({ id: ${JSON.stringify(id)}, state: "loaded" }, "*");
</script>`;

  event.respondWith(new Response(body, { status: 200, headers }));
});
