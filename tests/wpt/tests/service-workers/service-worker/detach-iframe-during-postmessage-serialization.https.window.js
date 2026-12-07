// META: title=ServiceWorker whose client iframe is removed while serializing
// META: script=resources/test-helpers.sub.js

// While ServiceWorker.postMessage() serializes its message, a getter can remove
// the iframe whose ServiceWorker object is sending. The outer postMessage()
// must return normally.

promise_test(async t => {
  const script = 'resources/empty-worker.js';
  const scope = 'resources/empty.html?detach-during-serialization';
  const registration =
      await service_worker_unregister_and_register(t, script, scope);
  t.add_cleanup(() => registration.unregister());
  await wait_for_state(t, registration.installing, 'activated');

  const iframe = await with_iframe(scope);
  const sw = iframe.contentWindow.navigator.serviceWorker.controller;
  assert_not_equals(sw, null, 'the iframe is controlled');
  sw.postMessage({
    get x() {
      iframe.remove();
      return 1;
    }
  });
  assert_equals(iframe.contentWindow, null, 'the iframe is detached');
}, 'A getter can detach the iframe during ServiceWorker.postMessage()');
