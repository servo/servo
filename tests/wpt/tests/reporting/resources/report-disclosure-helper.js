// Shared helpers for testing that Reporting API violation reports do not
// disclose cross-origin redirect targets or other server-side secrets.

const REPORT_COLLECTOR_URL = '/reporting/resources/report.py';
const REDIRECT_SECRET_PATH = '/reporting/resources/redirect-secret.py';
// Must match `REDIRECT_TARGET_SECRET` in `redirect-secret.py`.
const REDIRECT_TARGET_SECRET = 'redirect-target-secret';

// Returns a URL on `hops[0]` that redirects through `hops[1..]` to `targetUrl`,
// with `redirect-secret.py` appending `secret=redirect-target-secret` on the
// final redirect.
function buildSecretRedirectUrl(hops, targetUrl) {
  const params = new URLSearchParams({target: targetUrl});
  if (hops.length > 1) {
    params.set('hops', hops.slice(1).join(','));
  }
  return new URL(`${REDIRECT_SECRET_PATH}?${params}`, hops[0]).href;
}

// Replaces UUIDv4 tokens in `str` so assertion messages and test baselines are
// deterministic.
function redactTokens(str) {
  return str.replace(
      /[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/g,
      '{token}');
}

// Triggers a sentinel violation via `triggerSentinel()` and polls `report.py`
// (identified by either `reportID` or `endpoint`) until a report matching
// `isSentinel` arrives, returning all collected reports. Fails if the scaled
// `timeoutMs` deadline expires or the report collector returns a non-200 HTTP
// status.
async function collectReportsUntilSentinel(
    t, {reportID, endpoint}, triggerSentinel, isSentinel, timeoutMs = 10000) {
  assert_true(Boolean(reportID) !== Boolean(endpoint),
              'Exactly one of reportID or endpoint must be specified.');
  const query = reportID ? `reportID=${encodeURIComponent(reportID)}` :
                           `endpoint=${encodeURIComponent(endpoint)}`;
  await triggerSentinel();
  let timedOut = false;
  const timerId = t.step_timeout(() => {
    timedOut = true;
  }, timeoutMs);
  const reports = [];
  try {
    while (!timedOut) {
      const res =
          await fetch(`${REPORT_COLLECTOR_URL}?${query}`, {cache: 'no-store'});
      assert_equals(res.status, 200,
                    `Report collector returned HTTP ${res.status}.`);
      reports.push(...await res.json());
      if (reports.some(isSentinel)) {
        return reports;
      }
      await new Promise(resolve => t.step_timeout(resolve, 100));
    }
    assert_unreached(
        `Timed out after ${timeoutMs}ms (scaled) waiting for sentinel report.`);
  } finally {
    clearTimeout(timerId);
  }
}

// Asserts that `secret` does not appear anywhere in any collected report.
function assertNoSecretInReports(reports, secret = REDIRECT_TARGET_SECRET) {
  for (const report of reports) {
    const body = JSON.stringify(report.body);
    const detail = body.includes(secret) ?
        body :
        JSON.stringify({type: report.type, url: report.url, body: report.body});
    assert_false(
        JSON.stringify(report).includes(secret),
        `A report must not contain the secret: ` + redactTokens(detail));
  }
}
