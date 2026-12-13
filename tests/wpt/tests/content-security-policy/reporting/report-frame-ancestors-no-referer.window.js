// META: timeout=long
// META: script=/common/utils.js
// META: script=/common/get-host-info.sub.js

const meta = document.createElement('meta');
meta.name = 'referrer';
meta.content = 'unsafe-url';
document.head.appendChild(meta);

async function runTest(t, iframeOrigin, reportUriBase) {
  // Use an intermediate iframe so the embedding document has a non-empty
  // document.referrer (equal to this page's URL).
  const embedder = document.createElement('iframe');
  embedder.src = '/common/blank.html';
  const embedderLoaded = new Promise(resolve => {
    embedder.onload = resolve;
  });
  document.body.appendChild(embedder);
  t.add_cleanup(() => embedder.remove());
  await embedderLoaded;

  assert_not_equals(embedder.contentDocument.referrer, '',
                    'Embedder document should have a non-empty referrer.');
  const embedderMeta = embedder.contentDocument.createElement('meta');
  embedderMeta.name = 'referrer';
  embedderMeta.content = 'unsafe-url';
  embedder.contentDocument.head.appendChild(embedderMeta);

  const reportId = token();
  const searchParams = new URLSearchParams();
  searchParams.set('reportID', reportId);
  if (reportUriBase) {
    searchParams.set('reportUriBase', reportUriBase);
  }

  const iframe = embedder.contentDocument.createElement('iframe');
  iframe.src = iframeOrigin +
      '/content-security-policy/reporting/support/not-embeddable-frame.py?' +
      searchParams.toString();
  embedder.contentDocument.body.appendChild(iframe);

  const response = await fetch(
      `/reporting/resources/report.py?op=retrieve_report&timeout=5&reportID=${
          reportId}`);
  const reports = await response.json();
  assert_equals(reports.length, 1, 'Expected one CSP violation report.');
  assert_equals(reports[0]['csp-report']['effective-directive'],
                'frame-ancestors');
  assert_equals(
      reports[0]['csp-report']['referrer'], '',
      'frame-ancestors violation report body must have an empty referrer.');
  assert_equals(
      reports[0]['csp-report']['status-code'], 0,
      'frame-ancestors violation report body must have status-code 0.');
  assert_equals(
      reports[0]['csp-report']['source-file'], undefined,
      'frame-ancestors violation report body must not include source-file.');
  assert_equals(
      reports[0]['metadata']['referer'], null,
      'frame-ancestors violation report must not include a Referer header.');
}

const {HTTP_ORIGIN, HTTP_REMOTE_ORIGIN} = get_host_info();

promise_test(
    t => runTest(t, HTTP_ORIGIN, ''),
    'Same-origin frame-ancestors violation report has no Referer header or referrer field');

promise_test(
    t => runTest(t, HTTP_REMOTE_ORIGIN, HTTP_ORIGIN),
    'Cross-origin frame-ancestors violation report to embedder origin has no Referer header or referrer field');

promise_test(
    t => runTest(t, HTTP_REMOTE_ORIGIN, HTTP_REMOTE_ORIGIN),
    'Cross-origin frame-ancestors violation report to embedded origin has no Referer header or referrer field');
