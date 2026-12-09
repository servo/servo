'use strict';

// Helpers for tests of a service worker whose registering document is gone.
//
// Needs /common/utils.js and resources/test-helpers.sub.js.

const REGISTERING_DOCUMENT_GONE_WORKER =
    '/service-workers/service-worker/resources/registering-document-gone-worker.js';

/**
 * Registers a service worker from a frame, waits until it is active, and
 * removes the frame. Returns a function that sends a request to the worker
 * from this document.
 */
async function serviceWorkerWithoutRegisteringDocument(t) {
  const scope =
      `/service-workers/service-worker/resources/registering-document-gone/${token()}`;
  t.add_cleanup(async () => {
    const registration = await navigator.serviceWorker.getRegistration(scope);
    if (registration) {
      await registration.unregister();
    }
  });

  const frame = await with_iframe('resources/blank.html');
  const registration = await frame.contentWindow.navigator.serviceWorker.register(
      REGISTERING_DOCUMENT_GONE_WORKER, {scope});
  await wait_for_state(t, registration.installing, 'activated');
  frame.remove();
  // Wait to ensure the registering document is gone before the worker is used.
  await new Promise(resolve => t.step_timeout(resolve, 1000));

  const ownRegistration = await navigator.serviceWorker.getRegistration(scope);
  assert_true(!!ownRegistration && !!ownRegistration.active, 'the worker is active');
  return request => {
    const channel = new MessageChannel();
    const response = new Promise(resolve => {
      channel.port1.onmessage = event => resolve(event.data);
    });
    ownRegistration.active.postMessage(request, [channel.port2]);
    return response;
  };
}
