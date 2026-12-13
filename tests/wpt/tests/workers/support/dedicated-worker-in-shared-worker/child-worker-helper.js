let count = 0;
let grandchild = null;

async function handleBaseChildCommand(msg, ports, reply) {
  switch (msg && msg.cmd) {
    case 'ping':
      reply({ok: true, count: ++count, value: msg.value, time: Date.now()});
      return true;

    case 'request-lock': {
      const mode = msg.mode || 'shared';
      let replied = false;
      const replyOnce = data => {
        if (replied) {
          return;
        }
        replied = true;
        reply(data);
      };
      navigator.locks
          .request(msg.lockName, {mode},
                   () => {
                     const ts = Date.now();
                     if (msg.holdForever) {
                       if (msg.busyLoop) {
                         setTimeout(() => {
                           replyOnce({acquired: true, time: ts});
                           while (true) {
                           }
                         }, 0);
                       } else {
                         replyOnce({acquired: true, time: ts});
                       }
                       return new Promise(() => {});
                     }
                     return ts;
                   })
          .then(
              ts => {
                replyOnce({acquired: true, time: ts});
              },
              e => {
                replyOnce({error: String(e)});
              });
      return true;
    }

    case 'close-self':
      reply({closing: true});
      self.close();
      return true;

    case 'spawn-grandchild': {
      if (grandchild) {
        grandchild.worker.terminate();
        grandchild = null;
      }
      const url = msg.url || self.location.href;
      const worker = new Worker(url, {type: msg.type || 'classic'});
      const entry = {worker, pendingError: null, activeSendCount: 0};
      worker.addEventListener('error', e => {
        e.preventDefault();
        if (entry.activeSendCount === 0 && entry.pendingError === null) {
          entry.pendingError = e.message || 'grandchild error';
        }
      });
      grandchild = entry;
      reply({spawned: true, url});
      return true;
    }

    case 'grandchild-send': {
      if (!grandchild) {
        reply({error: 'no grandchild'});
        return true;
      }
      const entry = grandchild;
      if (entry.pendingError !== null) {
        const error = entry.pendingError;
        entry.pendingError = null;
        reply({error});
        return true;
      }
      const target = entry.worker;
      const {port1, port2} = new MessageChannel();
      let settled = false;
      entry.activeSendCount++;
      const cleanup = () => {
        entry.activeSendCount--;
        port1.onmessage = null;
        port1.onmessageerror = null;
        port1.close();
        target.removeEventListener('error', onError);
      };
      const onError = e => {
        if (settled) {
          return;
        }
        settled = true;
        e.preventDefault();
        cleanup();
        reply({error: e.message || 'grandchild error'});
      };
      port1.onmessage = e => {
        if (settled) {
          return;
        }
        settled = true;
        cleanup();
        reply(e.data);
      };
      port1.onmessageerror = () => {
        if (settled) {
          return;
        }
        settled = true;
        cleanup();
        reply({error: 'grandchild reply deserialization error'});
      };
      target.addEventListener('error', onError);
      try {
        target.postMessage(msg.payload, [port2]);
      } catch (e) {
        settled = true;
        cleanup();
        port2.close();
        reply({error: String(e)});
      }
      return true;
    }

    default:
      return false;
  }
}

self.onmessage = async event => {
  const msg = event.data;
  const ports = event.ports || [];
  const replyPort = ports[0] || null;
  let replied = false;
  const reply = data => {
    if (replied) {
      return;
    }
    replied = true;
    if (replyPort) {
      replyPort.postMessage(data);
      replyPort.close();
    } else {
      self.postMessage(data);
    }
  };

  try {
    if (await handleBaseChildCommand(msg, ports, reply)) {
      return;
    }
    reply({error: `unknown cmd: ${msg && msg.cmd}`});
  } catch (e) {
    reply({error: String(e)});
  }
};
