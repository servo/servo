// META: script=/common/utils.js
// META: script=/resources/testdriver.js
// META: script=/resources/testdriver-vendor.js

function connect(t, client, name) {
  const script = new URL('support/shared-worker-with-child.js', location.href);
  const worker = new client.SharedWorker(script, name);
  t.add_cleanup(() => worker.port.close());
  return worker;
}

async function readCount(worker, type) {
  const reply = new Promise((resolve, reject) => {
    worker.port.onmessage = event => resolve(event.data);
    worker.onerror = reject;
  });
  worker.port.postMessage(type);
  const result = await reply;
  assert_false('error' in result, result.error);
  assert_equals(result.type, type, 'Child script type');
  return result.count;
}

for (const type of ['classic', 'module']) {
  promise_test(async t => {
    const name = token();
    const url = new URL('/common/blank.html', location.href).href;
    const first = await test_driver.bless('Open the first shared worker client',
                                          () => window.open(url));
    assert_not_equals(first, null, 'First window opened');
    t.add_cleanup(() => first.close());
    await t.step_wait(() => first.location.href === url &&
                            first.document.readyState === 'complete');

    const firstClient = connect(t, first, name);
    assert_equals(await readCount(firstClient, type), 1,
                  'The first client starts the child');
    const secondClient = connect(t, window, name);
    assert_equals(await readCount(secondClient, type), 2,
                  'Both clients reach the same child');

    const pageHidden = new Promise(resolve => {
      first.addEventListener('pagehide', resolve, {once: true});
    });
    first.close();
    await pageHidden;
    await t.step_wait(() => first.closed);
    assert_equals(await readCount(secondClient, type), 3,
                  'The surviving client still reaches the original child');
  }, `A shared worker keeps its ${type} dedicated worker when the first window closes`);
}
