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
  const headers = new Headers({
    "Content-Type": "text/html; charset=utf-8"
  });
  if (url.searchParams.has("xfo"))
    headers.set("X-Frame-Options", url.searchParams.get("xfo"));
  if (url.searchParams.has("cspro"))
    headers.set("Content-Security-Policy-Report-Only", url.searchParams.get("cspro"));

  const body = `<!DOCTYPE html>
<script>
  window.top.postMessage({ id: ${JSON.stringify(id)}, state: "loaded" }, "*");
</script>`;

  event.respondWith(new Response(body, { status: 200, headers }));
});
