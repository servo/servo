// META: title=MessagePort transferred by script run while serializing its own message

// While MessagePort.postMessage() serializes its message, a getter can transfer
// the sending port somewhere else. The outer postMessage() must not throw, and
// the port carried by the inner postMessage() must stay entangled with the
// original peer.

promise_test(async t => {
  const a = new MessageChannel();
  const b = new MessageChannel();
  t.add_cleanup(() => {
    a.port2.close();
    b.port1.close();
    b.port2.close();
  });

  const carried = new Promise(resolve => {
    b.port2.onmessage = t.step_func(e => resolve(e));
  });

  a.port1.postMessage({
    get x() {
      b.port1.postMessage('carry', [a.port1]);
      return 1;
    }
  });

  const e = await carried;
  assert_equals(e.data, 'carry');
  assert_equals(e.ports.length, 1, 'the transferred port arrives');

  // The carried port is still entangled with a.port2. Messages that a.port2
  // receives before 'ping' are ignored, because the spec and implementations
  // disagree about the fate of the outer message.
  const ping = new Promise(resolve => {
    a.port2.onmessage = t.step_func(e => {
      if (e.data === 'ping')
        resolve();
    });
  });
  e.ports[0].postMessage('ping');
  await ping;
}, 'A getter can transfer the sending port during postMessage()');

test(
    t => {
      const a = new MessageChannel();
      t.add_cleanup(() => a.port2.close());
      let clone;
      a.port1.postMessage({
        get x() {
          clone = structuredClone(a.port1, {transfer: [a.port1]});
          return 1;
        }
      });
      assert_true(clone instanceof MessagePort);
      clone.close();
    },
    'A getter can transfer the sending port with structuredClone() ' +
        'during postMessage()');
