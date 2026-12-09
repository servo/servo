'use strict';

const channels = new Map();

function channel(name) {
  if (!channels.has(name)) {
    channels.set(name, new BroadcastChannel(name));
  }
  return channels.get(name);
}

function requestResult(request) {
  return new Promise((resolve, reject) => {
    request.onsuccess = () => resolve(request.result);
    request.onerror = () => reject(request.error);
  });
}

async function handle(data) {
  switch (data.op) {
    case 'ping':
      return {};
    case 'create-channel':
      channel(data.channelName);
      return {};
    case 'broadcast':
      channel(data.channelName).postMessage('from worker');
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

self.addEventListener('connect', e => {
  const port = e.ports[0];
  port.onmessage = async ({data}) => {
    let response;
    try {
      response = Object.assign({status: 'OK'}, await handle(data));
    } catch (error) {
      response = {status: `${error.name}: ${error.message}`};
    }
    port.postMessage(Object.assign(response, {reqid: data.reqid}));
  };
});
