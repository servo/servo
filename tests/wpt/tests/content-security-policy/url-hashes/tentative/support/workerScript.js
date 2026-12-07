// Tells the document which created this worker, or which created the module
// worker which imported this script statically, that it ran. A service worker
// doesn't control the document yet, so it tells all window clients.
if (typeof SharedWorkerGlobalScope !== 'undefined' &&
    self instanceof SharedWorkerGlobalScope) {
  self.onconnect = e => e.ports[0].postMessage('SCRIPT_RAN');
} else if (typeof ServiceWorkerGlobalScope !== 'undefined' &&
           self instanceof ServiceWorkerGlobalScope) {
  self.clients.matchAll({includeUncontrolled: true, type: 'window'})
      .then(clients => clients.forEach(c => c.postMessage('SCRIPT_RAN')));
} else {
  self.postMessage('SCRIPT_RAN');
}
