// Posts the result of a test to it when the policy of the support document is
// violated: the directive and the blocked URL, so that the test can check that
// it's the script it's about which was blocked, together with the URL of the
// <script> element being tested, the one with the id "test-script", or else of
// the script_url parameter, and the urlHash, for tests of violation reports.
// Scripts which run post "SCRIPT_RAN" themselves.

// Returns the URL the <script> element |script| requests like the blocked URL
// of a violation: without its fragment, only the scheme if it isn't an HTTP(S)
// URL, and "inline" for an inline script. An SVG <script> requests its href
// attribute, or its xlink:href attribute without one.
function test_script_url(script) {
  if (script instanceof HTMLScriptElement && !script.hasAttribute('src')) {
    return 'inline';
  }
  const url = script instanceof HTMLScriptElement ? new URL(script.src) :
      new URL(script.getAttribute('href') ??
                  script.getAttributeNS('http://www.w3.org/1999/xlink', 'href'),
              document.baseURI);
  if (url.protocol != 'http:' && url.protocol != 'https:') {
    return url.protocol.slice(0, -1);
  }
  url.hash = '';
  return url.href;
}

const params = new URLSearchParams(location.search);

// Returns the URL the script_url parameter resolves to, without its fragment,
// for documents which request it without a <script> element, e.g. as a
// worker's script.
function script_param_url() {
  const url = new URL(params.get('script_url'), document.baseURI);
  url.hash = '';
  return url.href;
}

// Violations of the directive given in the ignored_violation_directive
// parameter, e.g. base-uri for a <base> it blocks, aren't the result of the
// test.
const ignoredDirective = params.get('ignored_violation_directive');

window.addEventListener('securitypolicyviolation', e => {
  if (e.effectiveDirective == ignoredDirective) {
    return;
  }
  const script = document.getElementById('test-script');
  // In preload.sub.html, the <script> element is only created once the
  // preload is done, so a violation before is of the preload. It would look
  // like one of the <script>, so it isn't posted, and preload.sub.html posts
  // "PRELOAD_FAILED" instead.
  if (!script && params.has('link_rel')) {
    return;
  }
  top.postMessage({
    directive: e.effectiveDirective,
    blockedURI: e.blockedURI,
    urlHash: e.urlHash,
    scriptURL: script ? test_script_url(script) : script_param_url(),
  }, '*');
});

// Insert a <base> with the URL given in the base_url parameter, if any.
if (params.has('base_url')) {
  const element = document.createElement('base');
  element.href = params.get('base_url');
  document.head.appendChild(element);
}

// Insert the import map given in the import_map parameter, if any, before the
// <script> element being tested.
if (params.has('import_map')) {
  const importMap = document.createElement('script');
  importMap.type = 'importmap';
  importMap.nonce = 'forinlinescript';
  importMap.textContent = params.get('import_map');
  document.head.appendChild(importMap);
}
