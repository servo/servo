let last_immediate_preload_result = null;

async function inspect_preload_response(preload_promise) {
  try {
    const response = await preload_promise;
    if (!response) {
      return 'no-preload';
    }
    const body = await response.text();
    if (!body) {
      return 'empty-body';
    }
    return `ok:${response.status}`;
  } catch (e) {
    return 'rejected';
  }
}

self.addEventListener('activate', event => {
  event.waitUntil(self.registration.navigationPreload.enable());
});

self.addEventListener('message', event => {
  if (event.data === 'get-immediate-preload') {
    event.waitUntil(
        Promise.resolve(last_immediate_preload_result).then(result => {
          event.ports[0].postMessage(result);
        }));
  }
});

self.addEventListener('fetch', event => {
  const url = new URL(event.request.url);
  if (url.searchParams.get('mode') === 'immediate') {
    last_immediate_preload_result =
        inspect_preload_response(event.preloadResponse);
    event.waitUntil(last_immediate_preload_result);
    event.respondWith(
        new Response('immediate', {headers: {'Content-Type': 'text/plain'}}));
    return;
  }

  event.respondWith(
      inspect_preload_response(event.preloadResponse)
          .then(result => new Response(
                    result, {headers: {'Content-Type': 'text/plain'}})));
});
