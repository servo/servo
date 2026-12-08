// Once it's sent a port, see create_worker(), imports the URL string given in
// the script_url parameter with importScripts(), and replies on the port:
// "SCRIPT_RAN" if the script ran, or "LOAD_FAILED" if it failed to load, and
// the violation of the worker's policy, given in the response header, if it
// was blocked.

function import_script({ports: [port]}) {
  self.addEventListener('securitypolicyviolation', e => {
    port.postMessage({directive: e.effectiveDirective, blockedURI: e.blockedURI,
                      urlHash: e.urlHash});
  });
  try {
    importScripts(new URLSearchParams(location.search).get('script_url'));
    port.postMessage('SCRIPT_RAN');
  } catch {
    // The exception isn't rethrown, as an error event of a dedicated worker
    // would make create_worker() resolve with "LOAD_FAILED", even if it
    // expects a violation.
    port.postMessage('LOAD_FAILED');
  }
}

if (typeof SharedWorkerGlobalScope !== 'undefined' &&
    self instanceof SharedWorkerGlobalScope) {
  self.onconnect = e => {
    e.ports[0].onmessage = import_script;
  };
} else if (typeof ServiceWorkerGlobalScope !== 'undefined' &&
           self instanceof ServiceWorkerGlobalScope) {
  // Once a service worker is installed, importScripts() only gets scripts it
  // already imported, so the installation waits for the import.
  let imported;
  const import_done = new Promise(resolve => imported = resolve);
  self.oninstall = e => e.waitUntil(import_done);
  self.onmessage = e => {
    import_script(e);
    imported();
  };
} else {
  self.onmessage = import_script;
}
