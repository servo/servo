import time

script = u'''// %s
self.addEventListener("install", () => self.skipWaiting());
self.addEventListener("message", event => event.ports[0].postMessage(self.crossOriginIsolated));
self.addEventListener("fetch", event => event.respondWith(new Response("")));
'''


def main(request, response):
    headers = [(b"Content-Type", b"text/javascript"),
               (b"Cross-Origin-Embedder-Policy", b"credentialless")]
    return headers, script % time.time()
