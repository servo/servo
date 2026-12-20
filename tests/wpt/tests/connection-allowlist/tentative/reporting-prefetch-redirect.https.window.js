// META: timeout=long
// META: script=/common/get-host-info.sub.js
// META: script=/common/utils.js
// META: script=/common/dispatcher/dispatcher.js
// META: script=/reporting/resources/report-disclosure-helper.js
// META: script=/speculation-rules/prefetch/resources/utils.sub.js
// META: variant=?ro=&r=allow
// META: variant=?ro=&r=block
// META: variant=?ro=-Report-Only&r=block
// META: variant=?ro=-Report-Only&r=allow

// Tests Connection-Allowlist enforcement and violation reporting for
// Speculation Rules prefetches, especially across redirects.
//
// Each variant serves `Connection-Allowlist{{GET[ro]}}: (response-origin
// "https://{{hosts[][www1]}}:*" "https://{{hosts[alt][]}}:*");
// redirects={{GET[r]}}; report-to=endpoint`.
// Per the Connection Allowlists spec:
// - With `redirects=allow`, redirects are neither matched nor reported.
// - With `redirects=block`, a redirect is blocked (unless report-only) and
//   reported with the initial URL of the request, not the redirect target.
// For requests redirected more than once under report-only `redirects=block`,
// Chromium reports a single redirect per request (whereas the spec currently
// evaluates every redirect).

const params = new URLSearchParams(location.search);
const HEADER = `Connection-Allowlist${params.get('ro')}`;
const REDIRECTS = params.get('r');
const EXPECTED_DISPOSITION = params.get('ro') ? 'report' : 'enforce';
const REPORT_ID = (() => {
  const entry = performance.getEntriesByType('navigation')[0].serverTiming.find(
      e => e.name === 'report-id');
  assert_true(Boolean(entry && entry.description),
              'Missing report-id Server-Timing entry.');
  return entry.description;
})();

const {
  HTTPS_REMOTE_ORIGIN: SAME_SITE_ALLOWED,
  OTHER_ORIGIN: SAME_SITE_NOT_ALLOWED,
  HTTPS_NOTSAMESITE_ORIGIN: CROSS_SITE_ALLOWED,
  HTTPS_OTHER_NOTSAMESITE_ORIGIN: CROSS_SITE_NOT_ALLOWED,
} = get_host_info();

function testPrefetch(hops, target, expectedCount, expectedReports, name) {
  promise_test(async t => {
    const prefetchUrl = getPrefetchUrl();
    const targetUrl =
        new URL(prefetchUrl.pathname + prefetchUrl.search, target).href;
    const initialUrl =
        hops.length > 0 ? buildSecretRedirectUrl(hops, targetUrl) : targetUrl;

    insertSpeculationRules({
      prefetch: [{source: 'list', urls: [initialUrl], eagerness: 'immediate'}],
    });
    const count = await waitUntilPrefetched(t, prefetchUrl, 3000);

    const sentinelUrl =
        `${CROSS_SITE_NOT_ALLOWED}/common/blank.html?sentinel=${token()}`;
    const reports = await collectReportsUntilSentinel(
        t, {reportID: REPORT_ID},
        () => fetch(sentinelUrl, {mode: 'no-cors'}).catch(() => {}),
        r => r.body && r.body.connection === sentinelUrl);

    assertNoSecretInReports(reports);
    const nonSentinelReports =
        reports.filter(r => r.type === 'connection-allowlist' && r.body &&
                           r.body.connection !== sentinelUrl);
    assert_array_equals(
        nonSentinelReports.map(r => redactTokens(String(r.body.connection)))
            .sort(),
        Array(expectedReports).fill(redactTokens(initialUrl)),
        'Reported connections should match the initial URL.');
    for (const report of nonSentinelReports) {
      assert_equals(report.body.disposition, EXPECTED_DISPOSITION,
                    'Reported disposition should match header mode.');
    }
    assert_equals(count, expectedCount,
                  expectedCount ? 'The prefetch should reach the target.' :
                                  'The prefetch should be blocked.');
  }, name);
}

// Each entry is [hops, target, expectedCount, expectedReports, description].
const CASES = {
  'Connection-Allowlist:allow': [
    [
      [SAME_SITE_ALLOWED], SAME_SITE_NOT_ALLOWED, 1, 0,
      'Same-site prefetch redirected to a URL not in the allowlist.'
    ],
    [
      [SAME_SITE_ALLOWED], CROSS_SITE_NOT_ALLOWED, 1, 0,
      'Same-site prefetch redirected to a cross-site URL not in the allowlist.'
    ],
    [
      [CROSS_SITE_ALLOWED], SAME_SITE_NOT_ALLOWED, 1, 0,
      'Cross-site prefetch redirected to a same-site URL not in the allowlist.'
    ],
    [
      [SAME_SITE_ALLOWED, CROSS_SITE_ALLOWED], SAME_SITE_NOT_ALLOWED, 1, 0,
      'Same-site prefetch redirected via a cross-site URL to a same-site URL ' +
          'not in the allowlist.'
    ],
    [
      [SAME_SITE_NOT_ALLOWED], SAME_SITE_ALLOWED, 0, 1,
      'Same-site prefetch to a URL not in the allowlist is blocked before ' +
          'redirecting.'
    ],
  ],
  'Connection-Allowlist:block': [
    [
      [CROSS_SITE_ALLOWED], CROSS_SITE_ALLOWED, 0, 1,
      'Cross-site prefetch redirected to a URL in the allowlist.'
    ],
    [
      [SAME_SITE_ALLOWED], SAME_SITE_ALLOWED, 0, 1,
      'Same-site prefetch redirected to a URL in the allowlist.'
    ],
    [
      [SAME_SITE_NOT_ALLOWED], SAME_SITE_ALLOWED, 0, 1,
      'Same-site prefetch to a URL not in the allowlist is blocked before ' +
          'redirecting.'
    ],
  ],
  'Connection-Allowlist-Report-Only:block': [
    [
      [SAME_SITE_ALLOWED], SAME_SITE_ALLOWED, 1, 1,
      'Same-site prefetch redirected to a URL in the allowlist reports the ' +
          'redirect with the initial URL.'
    ],
    [
      [CROSS_SITE_ALLOWED], SAME_SITE_NOT_ALLOWED, 1, 1,
      'Cross-site prefetch redirected to a same-site URL not in the ' +
          'allowlist reports only the redirect with the initial URL.'
    ],
    [
      [SAME_SITE_ALLOWED], CROSS_SITE_NOT_ALLOWED, 1, 1,
      'Same-site prefetch redirected to a cross-site URL not in the ' +
          'allowlist reports only the redirect with the initial URL.'
    ],
    [
      [SAME_SITE_ALLOWED, SAME_SITE_ALLOWED], SAME_SITE_ALLOWED, 1, 1,
      'Same-site prefetch redirected twice reports the redirect once with the ' +
          'initial URL.'
    ],
    [
      [CROSS_SITE_ALLOWED, CROSS_SITE_ALLOWED], CROSS_SITE_ALLOWED, 1, 1,
      'Cross-site prefetch redirected twice reports the redirect once with ' +
          'the initial URL.'
    ],
    [
      [CROSS_SITE_ALLOWED, SAME_SITE_ALLOWED], SAME_SITE_ALLOWED, 1, 1,
      'Cross-site prefetch redirected twice via a same-site URL reports the ' +
          'redirect once with the initial URL.'
    ],
    [
      [SAME_SITE_NOT_ALLOWED], SAME_SITE_ALLOWED, 1, 2,
      'Same-site prefetch to a URL not in the allowlist, redirected, reports ' +
          'both the initial request and the redirect with the initial URL.'
    ],
    [
      [], SAME_SITE_NOT_ALLOWED, 1, 1,
      'Same-site prefetch to a URL not in the allowlist is reported once.'
    ],
  ],
  'Connection-Allowlist-Report-Only:allow': [
    [
      [SAME_SITE_NOT_ALLOWED], SAME_SITE_NOT_ALLOWED, 1, 1,
      'Same-site prefetch to a URL not in the allowlist, redirected, reports ' +
          'only the initial request.'
    ],
    [
      [SAME_SITE_ALLOWED], SAME_SITE_NOT_ALLOWED, 1, 0,
      'Same-site prefetch to a URL in the allowlist, redirected to a URL not ' +
          'in the allowlist, reports nothing.'
    ],
    [
      [CROSS_SITE_ALLOWED], SAME_SITE_NOT_ALLOWED, 1, 0,
      'Cross-site prefetch to a URL in the allowlist, redirected to a ' +
          'same-site URL not in the allowlist, reports nothing.'
    ],
    [
      [CROSS_SITE_NOT_ALLOWED], CROSS_SITE_NOT_ALLOWED, 1, 1,
      'Cross-site prefetch to a URL not in the allowlist, redirected, ' +
          'reports only the initial request.'
    ],
  ],
};

for (const tc of CASES[`${HEADER}:${REDIRECTS}`]) {
  testPrefetch(...tc);
}
