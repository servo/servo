# Serves RP documents for Connection-Allowlist + FedCM WPTs with
# query-parameterized headers:
#   report_id=<uuid>       -> Reporting-Endpoints: endpoint=".../report.py?reportID=<uuid>"
#   allowlist=<sf-value>   -> Connection-Allowlist: <value>
#   report_only=<sf-value> -> Connection-Allowlist-Report-Only: <value>


def main(request, response):
    headers = [(b"Content-Type", b"text/html; charset=utf-8")]

    report_id = request.GET.first(b"report_id", None)
    if report_id is not None:
        endpoint_header = (
            b'endpoint="/reporting/resources/report.py?reportID=' + report_id +
            b'"')
        headers.append((b"Reporting-Endpoints", endpoint_header))

    allowlist = request.GET.first(b"allowlist", None)
    if allowlist is not None:
        headers.append((b"Connection-Allowlist", allowlist))

    report_only = request.GET.first(b"report_only", None)
    if report_only is not None:
        headers.append((b"Connection-Allowlist-Report-Only", report_only))

    body = """<!DOCTYPE html>
<meta charset="utf-8">
<script src="/resources/testdriver.js"></script>
<script src="/resources/testdriver-vendor.js"></script>
<body>
<script type="module">
import {
  fedcm_expect_dialog,
  fedcm_get_dialog_type_promise,
} from '/fedcm/support/fedcm-helper.sub.js';

const contextTarget = window.top;
if (contextTarget && contextTarget !== window) {
  window.test_driver.set_test_context(contextTarget);
}

window.runFedCmAndSelectFirstAccount = async (rawOptions) => {
  const options = JSON.parse(JSON.stringify(rawOptions));
  const credentialPromise = navigator.credentials.get(options);
  try {
    const type = await fedcm_expect_dialog(
        credentialPromise,
        fedcm_get_dialog_type_promise(null));
    if (type !== 'AccountChooser') {
      return {status: 'unexpected_dialog', dialogType: type};
    }
    await window.test_driver.select_fedcm_account(0);
    const cred = await credentialPromise;
    return {status: 'resolved', token: cred.token};
  } catch (err) {
    return {status: 'rejected', name: err.name};
  }
};

window.runFedCmExpectImmediateFailure = async (rawOptions) => {
  const options = JSON.parse(JSON.stringify(rawOptions));
  try {
    const cred = await navigator.credentials.get(options);
    return {status: 'resolved', token: cred.token};
  } catch (err) {
    return {status: 'rejected', name: err.name};
  }
};

window.triggerSentinelNavigation = (sentinelUrl) => {
  return new Promise((resolve) => {
    const child = document.createElement('iframe');
    child.onload = () => resolve();
    child.onerror = () => resolve();
    child.src = sentinelUrl;
    document.body.appendChild(child);
  });
};

window.rpFrameReady = true;
</script>
</body>
"""
    return headers, body
