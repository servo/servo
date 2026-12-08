// Imports the URL string given in the script_url parameter with import(). If
// it's allowed, the imported script tells the document that it ran. Otherwise
// the document reports the violation.
//
// In a worker, imports it once it's sent a port instead, see create_worker(),
// and replies on the port: "SCRIPT_RAN" if the script ran, or "LOAD_FAILED" if
// it failed to load, and the violation of the worker's policy, given in the
// response header, if it was blocked.
if (typeof WorkerGlobalScope !== 'undefined' &&
    self instanceof WorkerGlobalScope) {
  const import_script = ({ports: [port]}) => {
    self.addEventListener('securitypolicyviolation', e => {
      port.postMessage({directive: e.effectiveDirective,
                        blockedURI: e.blockedURI, urlHash: e.urlHash});
    });
    import('{{GET[script_url]}}').then(() => port.postMessage('SCRIPT_RAN'),
                                       () => port.postMessage('LOAD_FAILED'));
  };
  if (typeof SharedWorkerGlobalScope !== 'undefined' &&
      self instanceof SharedWorkerGlobalScope) {
    self.onconnect = e => {
      e.ports[0].onmessage = import_script;
    };
  } else {
    self.onmessage = import_script;
  }
} else {
  import('{{GET[script_url]}}');
}
