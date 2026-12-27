const checkIntegrityViolationReport = async (
  reporting_endpoint,
  reporting_uuid,
  iframe_url,
  url,
  destination,
  report_only
) => {
  const reports = await pollReports(reporting_endpoint, reporting_uuid);
  const abs_iframe_url = new URL(iframe_url, window.location.href).href;
  checkReportExists(reports, 'integrity-violation', abs_iframe_url);
  const abs_blocked_url = new URL(url, window.location.href).href;
  const report = getReport(
    reports,
    'integrity-violation',
    abs_iframe_url,
    abs_blocked_url
  );
  assert_not_equals(report, null);
  assert_equals(report.body.documentURL, abs_iframe_url);
  assert_equals(report.body.blockedURL, abs_blocked_url);
  assert_equals(report.body.destination, destination);
  assert_equals(report.body.reportOnly, report_only);
};
