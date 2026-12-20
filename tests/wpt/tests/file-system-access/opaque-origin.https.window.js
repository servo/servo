// META: timeout=long
// META: script=/resources/testdriver.js
// META: script=/resources/testdriver-vendor.js
// META: script=/common/rendering-utils.js
// META: script=resources/picker-activation-helpers.js

'use strict';

const kSandboxWindowUrl = 'resources/opaque-origin-sandbox.html';
const kActivationWindowUrl = 'resources/picker-with-activation.html';

function add_iframe(test, src, sandbox) {
  const iframe = document.createElement('iframe');
  iframe.src = src;
  if (sandbox !== undefined) {
    iframe.sandbox = sandbox;
  }
  document.body.appendChild(iframe);
  test.add_cleanup(() => {
    iframe.remove();
  });
}

// Creates a data URI iframe that uses postMessage() to provide its parent
// with the test result. The iframe checks for the existence of
// |property_name| on the window. Data URI iframes created by a secure context
// are secure contexts themselves, so [SecureContext] interfaces are exposed.
async function verify_does_exist_in_data_uri_iframe(test, property_name) {
  const iframe_content =
    '<script>' +
    '  const is_property_name_defined = ' +
    `    (self.${property_name} !== undefined);` +
    '  parent.postMessage({is_property_name_defined}, "*")' +
    '</script>';

  const data_uri = `data:text/html,${encodeURIComponent(iframe_content)}`;
  add_iframe(test, data_uri);

  const event_watcher = new EventWatcher(test, self, 'message');
  const message_event = await event_watcher.wait_for('message')

  assert_true(message_event.data.is_property_name_defined,
              `Data URI iframes must define '${property_name}'.`);
}

// |kSandboxWindowUrl| sends two messages to this window. The first is the
// result of showDirectoryPicker(). The second is the result of
// navigator.storage.getDirectory(). For windows using sandbox='allow-scripts',
// both results must produce rejected promises.
async function verify_results_from_sandboxed_child_window(test) {
  const event_watcher = new EventWatcher(test, self, 'message');

  const first_message_event = await event_watcher.wait_for('message');
  assert_equals(
      first_message_event.data,
      'showDirectoryPicker(): REJECTED: SecurityError');

  const second_message_event = await event_watcher.wait_for('message');
  assert_equals(second_message_event.data,
    'navigator.storage.getDirectory(): REJECTED: SecurityError');
}

for (const method of kPickerMethods) {
  promise_test(async test => {
    await verify_does_exist_in_data_uri_iframe(test, method);
  }, `${method}() must be defined for data URI iframes.`);
}

promise_test(async test => {
  await verify_does_exist_in_data_uri_iframe(test, 'FileSystemDirectoryHandle');
}, 'FileSystemDirectoryHandle must be defined for data URI iframes.');

let activationDataUriPromise;
function getActivationDataUri() {
  if (!activationDataUriPromise) {
    activationDataUriPromise = (async () => {
      const response = await fetch(kActivationWindowUrl);
      assert_true(response.ok, `Failed to fetch ${kActivationWindowUrl}`);
      const rawHtml = await response.text();
      assert_true(
          rawHtml.startsWith('<!DOCTYPE html>'),
          `Expected ${kActivationWindowUrl} to start with <!DOCTYPE html>`);
      const html = rawHtml.replace(
          '<!DOCTYPE html>', `<!DOCTYPE html><base href="${response.url}">`);
      return `data:text/html,${encodeURIComponent(html)}`;
    })();
  }
  return activationDataUriPromise;
}

for (const method of kPickerMethods) {
  promise_test(
      async test => {
        const data_uri = await getActivationDataUri();
        await verifyPickerRejectsWithActivationInIframe(
            test, method, data_uri, {expectedOrigin: 'null'});
      },
      `${method}() must reject with SecurityError in a data URI iframe ` +
          'even with transient user activation.');
}

promise_test(
    async test => {
      add_iframe(test, kSandboxWindowUrl, /*sandbox=*/ 'allow-scripts');
      await verify_results_from_sandboxed_child_window(test);
    },
    'navigator.storage.getDirectory() and ' +
        'showDirectoryPicker() must reject in a sandboxed iframe.');

for (const method of kPickerMethods) {
  promise_test(
      async test => {
        await verifyPickerRejectsWithActivationInIframe(
            test, method, kActivationWindowUrl,
            {sandbox: 'allow-scripts', expectedOrigin: 'null'});
      },
      `${method}() must reject with SecurityError in a sandboxed iframe ` +
          'even with transient user activation.');
}

promise_test(
    async test => {
      const child_window_url = kSandboxWindowUrl +
          '?pipe=header(Content-Security-Policy, sandbox allow-scripts)';

      const child_window = window.open(child_window_url);
      test.add_cleanup(() => {
        child_window.close();
      });

      await verify_results_from_sandboxed_child_window(test);
    },
    'navigator.storage.getDirectory() and ' +
        'showDirectoryPicker() must reject in a sandboxed opened window.');

for (const method of kPickerMethods) {
  promise_test(
      async test => {
        const child_window_url = kActivationWindowUrl +
            '?pipe=header(Content-Security-Policy, sandbox allow-scripts)';
        await verifyPickerRejectsWithActivationInOpenedWindow(
            test, method, child_window_url, {expectedOrigin: 'null'});
      },
      `${method}() must reject with SecurityError in a sandboxed opened ` +
          'window even with transient user activation.');
}
