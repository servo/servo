// META: script=/common/get-host-info.sub.js
// META: script=/service-workers/service-worker/resources/test-helpers.sub.js

const { HTTPS_ORIGIN, HTTPS_NOTSAMESITE_ORIGIN } = get_host_info();

// The Service Worker's Connection-Allowlist only allows its own origin.
async function open_window(t, target_url) {
  const registration = await service_worker_unregister_and_register(
      t, 'resources/sw-open-window.js', 'resources/');
  t.add_cleanup(() => registration.unregister());
  await wait_for_state(t, registration.installing, 'activated');

  const channel = new MessageChannel();
  const result = new Promise(resolve => {
    channel.port1.onmessage = e => resolve(e.data);
  });
  registration.active.postMessage(
      {url: target_url, port: channel.port2}, [channel.port2]);
  return result;
}

promise_test(async t => {
  const target_url = `${HTTPS_NOTSAMESITE_ORIGIN}/connection-allowlist/tentative/resources/post-message.html`;
  const result = await open_window(t, target_url);
  assert_equals(result.result, 'failure');
  assert_equals(result.error, 'SecurityError');
}, "clients.openWindow() is blocked by Service Worker's Connection-Allowlist");

promise_test(async t => {
  const target_url = `${HTTPS_ORIGIN}/connection-allowlist/tentative/resources/post-message.html`;
  const result = await open_window(t, target_url);
  // Without user activation, openWindow() rejects after the
  // Connection-Allowlist check.
  assert_equals(result.result, 'failure');
  assert_equals(result.error, 'InvalidAccessError');
}, "clients.openWindow() is not blocked by Service Worker's Connection-Allowlist");
