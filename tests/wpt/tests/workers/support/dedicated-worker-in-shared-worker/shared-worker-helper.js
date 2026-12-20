const children = new Map();
const instanceId = Math.random().toString(36).slice(2);

function defaultChildUrl() {
  return new URL('child-worker-helper.js', self.location.href).href;
}

onconnect = ({ports: [clientPort]}) => {
  clientPort.onmessage = event => {
    const msg = event.data;
    const transferredPorts = event.ports || [];
    const hasReplyPort =
        Boolean(msg && msg.useReplyPort && transferredPorts[0]);
    const replyPort = hasReplyPort ? transferredPorts[0] : clientPort;
    const extraPorts =
        hasReplyPort ? transferredPorts.slice(1) : transferredPorts;
    let extraPortsTransferred = false;
    let replied = false;
    const reply = data => {
      if (hasReplyPort) {
        if (replied) {
          return;
        }
        replied = true;
        replyPort.postMessage(data);
        replyPort.close();
      } else {
        replyPort.postMessage(data);
      }
    };

    try {
      if (!msg || typeof msg !== 'object') {
        reply({error: 'invalid command'});
        return;
      }

      if (msg.cmd === 'close-self') {
        reply({closing: true});
        self.close();
        return;
      }
      if (msg.cmd === 'get-instance-id') {
        reply({instanceId, hasDefaultChild: children.has('default')});
        return;
      }
      if (msg.cmd === 'request-lock') {
        const mode = msg.mode || 'shared';
        let lockReplied = false;
        const replyOnce = data => {
          if (lockReplied) {
            return;
          }
          lockReplied = true;
          reply(data);
        };
        navigator.locks
            .request(msg.lockName, {mode},
                     () => {
                       const ts = Date.now();
                       if (msg.holdForever) {
                         replyOnce({acquired: true, time: ts});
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
        return;
      }

      if (typeof Worker === 'undefined') {
        reply({error: 'Worker is unavailable in SharedWorkerGlobalScope'});
        return;
      }

      const key = msg.key || 'default';

      switch (msg.cmd) {
        case 'spawn': {
          let entry = children.get(key);
          if (!entry || msg.recreate) {
            if (entry) {
              entry.worker.terminate();
              children.delete(key);
            }
            const url = msg.blobCode ?
                URL.createObjectURL(
                    new Blob([msg.blobCode], {type: 'text/javascript'})) :
                (msg.url || defaultChildUrl());
            let worker;
            try {
              worker = new Worker(url, {type: msg.type || 'classic'});
            } finally {
              if (msg.blobCode)
                URL.revokeObjectURL(url);
            }
            const newEntry = {
              worker,
              url,
              pendingError: null,
              activeSendCount: 0,
            };
            worker.addEventListener('error', e => {
              e.preventDefault();
              if (newEntry.activeSendCount === 0 &&
                  newEntry.pendingError === null) {
                newEntry.pendingError = e.message || 'child error';
              }
            });
            entry = newEntry;
            children.set(key, entry);
          }
          if (msg.earlyMessages) {
            for (const v of msg.earlyMessages) {
              entry.worker.postMessage({cmd: 'early', value: v});
            }
          }
          if (extraPorts.length > 0) {
            entry.worker.postMessage({cmd: 'attach-port'}, extraPorts);
            extraPortsTransferred = true;
          }
          if (msg.terminateImmediately) {
            entry.worker.terminate();
            children.delete(key);
            reply({terminatedImmediately: true});
            return;
          }
          reply({spawned: true, url: entry.url, instanceId});
          return;
        }

        case 'send': {
          const entry = children.get(key);
          if (!entry) {
            reply({error: `no child for key ${key}`});
            return;
          }
          if (entry.pendingError !== null) {
            const error = entry.pendingError;
            entry.pendingError = null;
            reply({error});
            return;
          }
          const {worker} = entry;
          const channel = msg.raw ? null : new MessageChannel();
          const replyTarget = channel ? channel.port1 : worker;
          const transfer =
              channel ? [channel.port2, ...extraPorts] : extraPorts;
          const controller = new AbortController();
          let settled = false;
          entry.activeSendCount++;
          const finish = data => {
            if (settled) {
              return;
            }
            settled = true;
            entry.activeSendCount--;
            controller.abort();
            if (channel) {
              channel.port1.close();
            }
            reply(data);
          };
          replyTarget.addEventListener('message', e => finish(e.data),
                                       {signal: controller.signal});
          replyTarget.addEventListener(
              'messageerror',
              () => finish({error: 'child reply deserialization error'}),
              {signal: controller.signal});
          if (channel) {
            channel.port1.start();
          }
          worker.addEventListener('error', e => {
            e.preventDefault();
            finish({error: e.message || 'child error'});
          }, {signal: controller.signal});
          try {
            worker.postMessage(msg.payload, transfer);
            extraPortsTransferred = true;
          } catch (e) {
            if (channel) {
              channel.port2.close();
            }
            finish({error: String(e)});
          }
          return;
        }

        case 'terminate': {
          const entry = children.get(key);
          if (entry) {
            entry.worker.terminate();
            children.delete(key);
          }
          reply({terminated: Boolean(entry)});
          return;
        }

        default:
          reply({error: `unknown cmd: ${msg.cmd}`});
      }
    } catch (e) {
      reply({error: String(e)});
    } finally {
      if (!extraPortsTransferred) {
        for (const port of extraPorts) {
          port.close();
        }
      }
    }
  };
};
