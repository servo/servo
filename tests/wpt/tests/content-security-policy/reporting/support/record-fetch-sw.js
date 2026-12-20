const interceptedUrls = [];

self.addEventListener('fetch', event => {
  if (event.request.url.endsWith('/controlled-embedder.html')) {
    event.respondWith(new Response('<!doctype html>',
                                   {headers: {'Content-Type': 'text/html'}}));
    return;
  }
  interceptedUrls.push(event.request.url);
});

self.addEventListener('message', event => {
  if (event.data === 'get-urls') {
    event.ports[0].postMessage(interceptedUrls.slice());
  } else if (event.data === 'clear-urls') {
    interceptedUrls.length = 0;
    event.ports[0].postMessage('ok');
  }
});
