// META: script=/common/get-host-info.sub.js
// META: script=resources/picker-activation-helpers.js

'use strict';

const kHttpsOrigin = get_host_info().HTTPS_ORIGIN;

// An HTTPS document that reports whether it is a secure context and which of
// the picker methods are exposed on its global.
const kExposureHelperUrl = kHttpsOrigin +
    new URL('resources/picker-exposure.html', location.href).pathname + '?' +
    new URLSearchParams(kPickerMethods.map(method => ['method', method]));

// Resolves with the next message event whose source is `expectedSource`.
function waitForMessageFrom(expectedSource) {
  return new Promise(resolve => {
    const onMessage = event => {
      if (event.source !== expectedSource) {
        return;
      }
      window.removeEventListener('message', onMessage);
      resolve(event);
    };
    window.addEventListener('message', onMessage);
  });
}

let iframeExposed;

promise_setup(async () => {
  assert_false(
      self.isSecureContext, 'Expected test to run in a non-secure context');

  const iframe = document.createElement('iframe');
  document.body.appendChild(iframe);
  add_completion_callback(() => iframe.remove());

  const iframeMessage = waitForMessageFrom(iframe.contentWindow);
  iframe.src = kExposureHelperUrl;

  const iframeEvent = await iframeMessage;
  assert_equals(
      iframeEvent.origin, kHttpsOrigin,
      'Expected message from the HTTPS iframe origin');
  assert_false(
      iframeEvent.data.isSecureContext,
      'Expected HTTPS iframe in an HTTP document to be non-secure');
  iframeExposed = iframeEvent.data.exposed;
});

// These use promise_test() so that they run after promise_setup() resolves.
for (const method of kPickerMethods) {
  promise_test(async () => {
    assert_false(
        method in self,
        `${method} must not be exposed in a non-secure context`);
  }, `${method}() is not exposed in a non-secure context.`);

  promise_test(async () => {
    assert_false(
        iframeExposed[method],
        `${method} must not be exposed in an HTTPS iframe embedded in an ` +
            'HTTP document');
  }, `${method}() is not exposed in an HTTPS iframe in a non-secure context.`);
}
