// META: title=Service Worker: Clients.openWindow() with invalid URLs
// META: script=resources/test-helpers.sub.js

const SCOPE = 'resources/blank.html';
const SCRIPT_URL = 'resources/clients-openwindow-worker.js';

async function open_window(t, url) {
  const registration =
      await service_worker_unregister_and_register(t, SCRIPT_URL, SCOPE);
  t.add_cleanup(() => registration.unregister());
  await wait_for_state(t, registration.installing, 'activated');

  const channel = new MessageChannel();
  const result = new Promise(resolve => {
    channel.port1.onmessage = e => resolve(e.data);
  });
  registration.active.postMessage({url, port: channel.port2}, [channel.port2]);
  return result;
}

for (const url of ['http://[example].com', 'view-source://example.com',
                   'about:blank', 'about:blank?foo#bar']) {
  promise_test(async t => {
    const result = await open_window(t, url);
    assert_equals(result.result, 'failure');
    assert_equals(result.error, 'TypeError');
  }, `openWindow() rejects with a TypeError for ${url}`);
}

promise_test(async t => {
  const result = await open_window(t, 'blank.html');
  // Without user activation, a valid URL is rejected after the URL checks.
  assert_equals(result.result, 'failure');
  assert_equals(result.error, 'InvalidAccessError');
}, 'openWindow() rejects with an InvalidAccessError for a valid URL without ' +
   'user activation');
