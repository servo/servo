// META: script=/service-workers/service-worker/resources/test-helpers.sub.js

async function run_navigation_preload_test(t, sw_policy, target_url) {
  const scope = 'resources/';
  const sw_script =
      `resources/service-worker-navigation-preload.js?pipe=header(Connection-Allowlist,${
          encodeURIComponent(sw_policy)})`;
  const registration =
      await service_worker_unregister_and_register(t, sw_script, scope);
  let iframe = null;
  t.add_cleanup(async () => {
    if (iframe) {
      iframe.remove();
    }
    await registration.unregister();
  });
  await wait_for_state(t, get_newest_worker(registration), 'activated');

  iframe = await with_iframe(target_url);
  return {
    body: iframe.contentDocument.body.textContent,
    worker: registration.active,
  };
}

promise_test(async t => {
  const result = await run_navigation_preload_test(t, '\\(response-origin\\)',
                                                   'resources/blank.html');
  assert_equals(
      result.body, 'ok:200',
      'Navigation preload should succeed when response-origin is allowlisted.');
}, 'Navigation preload succeeds with (response-origin) Connection-Allowlist.');

promise_test(async t => {
  const result =
      await run_navigation_preload_test(t, '\\(\\)', 'resources/blank.html');
  assert_equals(
      result.body, 'rejected',
      'Navigation preload should be blocked by an empty Connection-Allowlist.');
}, 'Navigation preload is blocked by empty () Connection-Allowlist.');

promise_test(async t => {
  const allowed_url = new URL('resources/blank.html', location.href).href;
  const sw_policy = `\\("${allowed_url}"\\)`;

  const result =
      await run_navigation_preload_test(t, sw_policy, 'resources/blank.html');
  assert_equals(result.body, 'ok:200',
                'Navigation preload to an allowlisted URL should succeed.');
}, 'Navigation preload succeeds for an explicitly allowlisted URL.');

promise_test(async t => {
  const allowed_url = new URL('resources/blank.html', location.href).href;
  const sw_policy = `\\("${allowed_url}"\\)`;

  const result = await run_navigation_preload_test(
      t, sw_policy, 'resources/post-message.html');
  assert_equals(
      result.body, 'rejected',
      'Navigation preload to a non-allowlisted same-origin URL should be blocked.');
}, 'Navigation preload is blocked for a non-allowlisted same-origin URL.');

promise_test(async t => {
  const allowed_url = new URL('resources/blank.html', location.href).href;
  const sw_policy = `\\("${allowed_url}"\\)`;

  const result = await run_navigation_preload_test(
      t, sw_policy, 'resources/blank.html?mode=immediate');
  assert_equals(result.body, 'immediate',
                'Iframe should receive the immediate synthetic response.');

  const preload_result = await new Promise(resolve => {
    const channel = new MessageChannel();
    channel.port1.onmessage = e => resolve(e.data);
    result.worker.postMessage('get-immediate-preload', [channel.port2]);
  });
  assert_equals(
      preload_result, 'ok:200',
      'Navigation preload should complete without aborting when respondWith() settles early.');
}, 'Navigation preload completes when respondWith() responds immediately.');
