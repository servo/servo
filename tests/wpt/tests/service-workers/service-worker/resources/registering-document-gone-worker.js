'use strict';

function requestResult(request) {
  return new Promise((resolve, reject) => {
    request.onsuccess = () => resolve(request.result);
    request.onerror = () => reject(request.error);
  });
}

async function handle(data) {
  switch (data.op) {
    case 'broadcast':
      new BroadcastChannel(data.channelName).postMessage('from worker');
      return {};
    case 'persisted':
      return {data: typeof await navigator.storage.persisted()};
    case 'indexeddb': {
      const database = await requestResult(indexedDB.open(data.name));
      database.close();
      await requestResult(indexedDB.deleteDatabase(data.name));
      return {};
    }
    case 'caches':
      await caches.open(data.name);
      await caches.delete(data.name);
      return {};
  }
  throw new Error(`Unknown op ${data.op}`);
}

self.addEventListener('message', event => {
  const port = event.ports[0];
  event.waitUntil((async () => {
    let response;
    try {
      response = Object.assign({status: 'OK'}, await handle(event.data));
    } catch (error) {
      response = {status: `${error.name}: ${error.message}`};
    }
    port.postMessage(response);
  })());
});
