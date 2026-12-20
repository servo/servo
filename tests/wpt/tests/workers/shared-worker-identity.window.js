// META: title=SharedWorker identity across connections and documents
// META: script=/common/utils.js

// https://html.spec.whatwg.org/multipage/workers.html#dom-sharedworker

function connect(t, worker) {
  t.add_cleanup(() => worker.port.close());
  return new Promise((resolve, reject) => {
    worker.onerror = reject;
    worker.port.onmessage = event => resolve(event.data);
  });
}

promise_test(async t => {
  const url = 'support/shared-name.js?' + token();
  const first = await connect(t, new SharedWorker(url));
  assert_equals(first.name, '');
  assert_equals(first.counter, 1);

  const named = await connect(t, new SharedWorker(url, 'null'));
  assert_equals(named.name, 'null');
  assert_equals(named.counter, 1);

  let count = 1;
  for (const name of ['', undefined, null]) {
    const reply = await connect(t, new SharedWorker(url, name));
    assert_equals(reply.name, '', `Name for ${name}`);
    assert_equals(reply.counter, ++count, `Connection for ${name}`);
  }

  const other = await connect(t, new SharedWorker(url + '&other'));
  assert_equals(other.counter, 1, 'A different URL starts another worker');
}, 'Omitted, empty, undefined and null names share an unnamed worker');

promise_test(async t => {
  const url = 'support/shared-name.js?' + token();
  const first = connect(t, new SharedWorker(url, 'first'));
  const second = connect(t, new SharedWorker(url, 'first'));
  const replies = await Promise.all([first, second]);
  assert_array_equals(replies.map(reply => reply.counter).sort(), [1, 2]);

  const other = await connect(t, new SharedWorker(url, 'second'));
  assert_equals(other.name, 'second');
  assert_equals(other.counter, 1);
  const later = await connect(t, new SharedWorker(url, 'first'));
  assert_equals(later.counter, 3);
}, 'Concurrent and later connections share a worker with the same name');

promise_test(async t => {
  const frame = document.createElement('iframe');
  t.add_cleanup(() => frame.remove());
  const loaded = new EventWatcher(t, frame, 'load').wait_for('load');
  frame.src = '/common/blank.html';
  document.body.append(frame);
  await loaded;

  const url = new URL('support/shared-name.js?' + token(), location.href);
  const parent = connect(t, new SharedWorker(url));
  const child = connect(t, new frame.contentWindow.SharedWorker(url));
  const replies = await Promise.all([parent, child]);
  assert_array_equals(replies.map(reply => reply.counter).sort(), [1, 2]);
}, 'A document and its iframe share an unnamed worker with the same URL');
