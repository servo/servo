// META: script=/service-workers/service-worker/resources/test-helpers.sub.js

// A service worker whose script is served with COEP: credentialless is
// cross-origin isolated. This also holds for the worker that a soft update
// installs. Navigating a client the service worker controls soft-updates it,
// and its script changes every time it's fetched.
// https://w3c.github.io/ServiceWorker/#soft-update

const scope = "resources/soft-update-scope.html";

function crossOriginIsolated(worker) {
  return new Promise(resolve => {
    const channel = new MessageChannel();
    channel.port1.onmessage = event => resolve(event.data);
    worker.postMessage("", [channel.port2]);
  });
}

promise_test(async test => {
  const registration = await service_worker_unregister_and_register(test,
    "resources/soft-update-sw.py", scope);
  test.add_cleanup(() => registration.unregister());
  const worker = registration.installing;
  await wait_for_state(test, worker, "activated");
  assert_true(await crossOriginIsolated(worker), "registered worker");

  const updateFound = new Promise(resolve =>
    registration.addEventListener("updatefound", resolve, { once: true }));
  const frame = await with_iframe(scope);
  frame.remove();
  await updateFound;

  const updatedWorker = registration.installing;
  assert_not_equals(updatedWorker, worker);
  await wait_for_state(test, updatedWorker, "activated");
  assert_true(await crossOriginIsolated(updatedWorker), "soft-updated worker");
}, "A soft update keeps a credentialless service worker cross-origin isolated");
