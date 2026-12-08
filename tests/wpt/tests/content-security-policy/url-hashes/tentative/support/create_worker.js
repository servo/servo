// Creates a |worker_type| ("dedicated", "shared" or "service") worker from
// |script_url|, as a module worker if |type| is "module", and resolves with the
// first message it posts, "SCRIPT_RAN" from a script which ran. A shared worker
// gets the name |name|, which should be unique, so that an instance from
// another test isn't reused. A service worker is unregistered once it posted.
//
// If |reply| is true, sends the worker a port instead, and resolves with the
// first message the worker replies on it: "SCRIPT_RAN", "LOAD_FAILED", or a
// violation the worker reports itself, see import_scripts_worker.js. If
// |expected| is "CSP_VIOLATION", "LOAD_FAILED" is skipped, as the violation
// may be reported after it, like in load_frame().
//
// If the worker's script fails to load, e.g. because the policy of the
// document blocks it, resolves with "LOAD_FAILED". The document may report the
// violation after that, see load_frame().
function create_worker(worker_type, script_url,
                       {type = 'classic', name, reply = false, expected} = {}) {
  return new Promise(resolve => {
    const load_failed = () => resolve('LOAD_FAILED');
    // Sends |target| a port, and calls |on_reply| with the first reply on it
    // which isn't skipped.
    const send_port = (target, on_reply = resolve) => {
      const channel = new MessageChannel();
      channel.port1.onmessage = e => {
        if (expected == "CSP_VIOLATION" && e.data == "LOAD_FAILED") {
          return;
        }
        channel.port1.close();
        on_reply(e.data);
      };
      target.postMessage(null, [channel.port2]);
    };
    switch (worker_type) {
      case 'dedicated': {
        const worker = new Worker(script_url, {type});
        if (reply) {
          send_port(worker);
        } else {
          worker.onmessage = e => resolve(e.data);
        }
        worker.onerror = load_failed;
        break;
      }
      case 'shared': {
        const worker = new SharedWorker(script_url, {name, type});
        if (reply) {
          send_port(worker.port);
        } else {
          worker.port.onmessage = e => resolve(e.data);
        }
        worker.onerror = load_failed;
        break;
      }
      case 'service': {
        const registration =
            navigator.serviceWorker.register(script_url, {type});
        const done = async message => {
          await (await registration).unregister();
          resolve(message);
        };
        if (reply) {
          // The service worker is still installing, see
          // import_scripts_worker.js.
          registration.then(r => send_port(r.installing, done))
              .catch(load_failed);
        } else {
          // A service worker which doesn't control a document yet posts to all
          // window clients, see workerScript.js.
          navigator.serviceWorker.addEventListener(
              'message', e => done(e.data), {once: true});
          registration.catch(load_failed);
        }
        break;
      }
    }
  });
}
