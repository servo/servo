// META: title=Transferring ports from a dedicated worker to its creator

// https://html.spec.whatwg.org/multipage/workers.html#dom-dedicatedworkerglobalscope-postmessage-dev

function sendFromWorker(t, scenario, check) {
  const worker = new Worker('support/postMessage-ports.js');
  t.add_cleanup(() => worker.terminate());
  worker.onerror = t.unreached_func('Unexpected worker error');
  worker.onmessage = t.step_func_done(check);
  worker.postMessage(scenario);
}

for (const scenario of ['omitted', 'empty']) {
  async_test(t => {
    sendFromWorker(t, scenario, event => {
      assert_array_equals(event.ports, []);
    });
  }, `event.ports is empty for an ${scenario} transfer list`);
}

const cases = [
  ['valid', 'success'],
  ['null', 'TypeError'],
  ['object', 'DataCloneError'],
  ['array-like', 'DataCloneError'],
];

for (const [scenario, expected] of cases) {
  const title = scenario === 'valid' ?
      'Transfer both ports to the window' :
      `Transfer both ports after rejecting a list containing ${scenario}`;
  async_test(t => {
    sendFromWorker(t, scenario, event => {
      assert_equals(event.data, expected);
      assert_equals(event.ports.length, 2);
      for (const port of event.ports) {
        t.add_cleanup(() => port.close());
        assert_true(port instanceof MessagePort);
      }
    });
  }, title);
}
