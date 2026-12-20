// META: global=dedicatedworker
// META: script=/common/get-host-info.sub.js
// META: script=/common/custom-cors-response.js
// META: script=resources/entry-invariants.js
// META: script=resources/tao-response.js

// https://www.w3.org/TR/resource-timing/#sec-timing-allow-origin

const {ORIGIN, REMOTE_ORIGIN} = get_host_info();

async function fetchResource(url) {
  const response = await fetch(url, {cache: 'no-store'});
  assert_true(response.ok);
  await response.text();
}

const cases = [
  ['no header', custom_cors_response({}, REMOTE_ORIGIN), false],
  ['a wildcard', remote_tao_response('*'), true],
  ['the worker origin', remote_tao_response(ORIGIN), true],
  ['a different origin', remote_tao_response(REMOTE_ORIGIN), false],
];

for (const [description, url, allowed] of cases) {
  attribute_test(fetchResource, url, entry => {
    assert_greater_than(entry.startTime, 0, 'startTime');
    assert_greater_than(entry.fetchStart, 0, 'fetchStart');
    assert_greater_than(entry.responseEnd, 0, 'responseEnd');
    if (allowed) {
      invariants.assert_tao_pass_no_redirect_http(entry);
    } else {
      invariants.assert_tao_failure_resource(entry);
    }
  }, `Timing-Allow-Origin with ${description} on a worker fetch`);
}
