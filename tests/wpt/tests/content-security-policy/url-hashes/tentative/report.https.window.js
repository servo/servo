// META: title=Violation reports of scripts blocked by policies with url hashes
// META: timeout=long
// META: script=/common/get-host-info.sub.js
// META: script=/service-workers/service-worker/resources/test-helpers.sub.js
// META: script=support/util.js

const scriptUrl = new URL("support/externalScript.js", location.href).href;

// A policy with a url hash, which doesn't allow externalScript.js.
function get_policy() {
  return policy`script-src 'nonce-forinlinescript' ${url_hash("other.js")}`;
}

// The URL of the worker script which reports the violation of importing
// externalScript.js.
async function get_worker_url() {
  return `support/worker-report.js?${new URLSearchParams({
    pipe: `header(Content-Security-Policy,${await get_policy()})`,
  })}`;
}

async function assert_violation(violation) {
  assert_equals(violation.blockedURI, scriptUrl);
  await assert_url_hash_report(violation, scriptUrl);
}

// Loads support/iframe.sub.html with the policy |csp| in a header and the
// additional query parameters |params|, and resolves with the violation it
// reports.
async function load_report_frame(t, csp, params) {
  return load_frame(t, get_support_url('header', 'iframe', csp, params));
}

promise_test(async t => {
  await assert_violation(await load_report_frame(t, await get_policy(),
                                                 {script_url: scriptUrl}));
}, "violation report should contain the url hash of a script blocked in a document");

promise_test(async t => {
  const worker = new Worker(await get_worker_url());
  t.add_cleanup(() => worker.terminate());
  await assert_violation(await new Promise(resolve => {
    worker.onmessage = e => resolve(e.data);
  }));
}, "violation report should contain the url hash of a script blocked in a dedicated worker");

promise_test(async t => {
  const worker = new SharedWorker(await get_worker_url());
  await assert_violation(await new Promise(resolve => {
    worker.port.onmessage = e => resolve(e.data);
  }));
}, "violation report should contain the url hash of a script blocked in a shared worker");

promise_test(async t => {
  const SCOPE = 'support/does-not-exist.html';

  // Make sure we have a clean state.
  await service_worker_unregister(t, SCOPE);
  t.add_cleanup(() => service_worker_unregister(t, SCOPE));

  const violation = new Promise(resolve => {
    navigator.serviceWorker.addEventListener('message', e => resolve(e.data));
  });
  navigator.serviceWorker.register(await get_worker_url(), {scope: SCOPE})
      .catch(() => {
        // The result is checked through the violation message.
      });
  await assert_violation(await violation);
}, "violation report should contain the url hash of a script blocked in a service worker");

// The url hash in a report is the one a policy would need to allow the blocked
// script, i.e. the hash of the URL string it was requested with, which the
// tests below check for URL strings which differ from the URL they resolve to.
// They only check the url hash, as the blocked URI of a redirected request
// follows rules of its own.

promise_test(async t => {
  await assert_url_hash_report(await load_report_frame(t, await get_policy(),
      {script_url: "externalScript.js"}), "externalScript.js");
}, "violation report should contain the url hash of the relative URL string of a blocked script");

promise_test(async t => {
  // Only a policy without url hashes can block a script after a redirect: with
  // a url hash, 'self' would be ignored, so the request would be blocked before
  // the redirect, and a request allowed by its url hash stays allowed after
  // redirects. The redirect is same-origin, so 'self' allows the request, but
  // not the cross-origin script it redirects to.
  const { REMOTE_ORIGIN } = get_host_info();
  const target = new URL("support/externalScript.js",
                         `${REMOTE_ORIGIN}${location.pathname}`).href;
  const url_string = `/common/redirect.py?location=${target}`;
  await assert_url_hash_report(await load_report_frame(t,
      `script-src 'nonce-forinlinescript' 'self'`, {script_url: url_string}),
      url_string);
}, "violation report should contain the url hash of the URL string of a script blocked after a redirect");

// The module script which imports the blocked script is allowed by the url
// hash of its absolute URL string.
promise_test(async t => {
  const importer = get_importer_url("import", "./externalScript.js");
  const csp = `${await get_policy()} ${await url_hash(importer)}`;
  await assert_url_hash_report(await load_report_frame(t, csp,
      {script_url: importer, script_type: "module"}), "./externalScript.js");
}, "violation report should contain the url hash of the module specifier of a blocked import");

promise_test(async t => {
  // See import-maps.https.window.js.
  const specifier = "url-hashes-test-module";
  const importer = get_importer_url("import", specifier);
  const csp = `${await get_policy()} ${await url_hash(importer)}`;
  await assert_url_hash_report(await load_report_frame(t, csp, {
    script_url: importer,
    script_type: "module",
    import_map: JSON.stringify({imports: {[specifier]: "./externalScript.js"}}),
  }), specifier);
}, "violation report should contain the url hash of the bare specifier of a blocked import");
