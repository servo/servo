self.addEventListener('message', event => {
  event.waitUntil(async function() {
    const {url, port} = event.data;
    try {
      await self.clients.openWindow(url);
      port.postMessage({result: 'success'});
    } catch (e) {
      port.postMessage({result: 'failure', error: e.name});
    }
  }());
});
