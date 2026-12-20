// Tells the test about a CSP violation in the document, with its directive and
// blocked URL, so that the test can check that it's the script it's about
// which was blocked. An external script, so that the policy of the document
// needs no nonce or hash for it.
window.addEventListener('securitypolicyviolation', e => {
  top.postMessage(`CSP_VIOLATION ${e.effectiveDirective} ${e.blockedURI}`,
                  '*');
});
