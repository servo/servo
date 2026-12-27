// META: title=FetchLater: a redirect blocked by CSP should report the document's URL
// META: script=/common/get-host-info.sub.js

'use strict';

const {HTTPS_NOTSAMESITE_ORIGIN} = get_host_info();

async_test(t => {
  document.addEventListener('securitypolicyviolation', t.step_func_done(event => {
    assert_equals(event.effectiveDirective, 'connect-src');
    assert_equals(event.documentURI, location.href);
  }));
  const blockedURL = `${HTTPS_NOTSAMESITE_ORIGIN}/common/blank.html`;
  fetchLater(`/common/redirect.py?location=${encodeURIComponent(blockedURL)}`, {activateAfter: 0});
}, 'A fetchLater() request whose redirect connect-src blocks should report the document\'s URL as documentURI');
