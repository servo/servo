// META: title=Url hashes of URL strings resolved against a base URL
// META: variant=?header
// META: variant=?metatag
// META: script=/common/get-host-info.sub.js
// META: script=support/util.js

// URL strings resolved against a base URL other than the document URL. The
// URL string is matched as written, wherever it resolves, so an author can
// allow what's in the markup, whatever the base URL is, and not the absolute
// URL it resolves to.
//
// So an injected <base> can make an allowed relative URL string load a
// different script, also from another origin, unless base-uri prevents it, as
// it ignores a <base> whose URL it doesn't allow. Whether url hashes should
// also protect documents which don't use it, e.g. by matching URL strings
// which aren't absolute URLs only for same-origin scripts, is discussed in
// https://github.com/w3c/webappsec-csp/issues/826.

const { ORIGIN, REMOTE_ORIGIN } = get_host_info();
// The path of the support directory, ending with "/".
const DIR = new URL("support/", location.href).pathname;

url_string_test({
  name: "url hashes should allow script relative to a same-origin base URL by its URL string",
  base_url: "child_dir/",
  csp: policy`script-src ${url_hash("externalScript.js")}`,
  script_url: "externalScript.js",
  expected: 'SCRIPT_RAN',
});

url_string_test({
  name: "url hashes should not allow script relative to a same-origin base URL by its URL relative to the document",
  base_url: "child_dir/",
  csp: policy`script-src ${url_hash("child_dir/externalScript.js")}`,
  script_url: "externalScript.js",
  expected: 'CSP_VIOLATION',
});

url_string_test({
  // Only the URL string is matched, not the absolute URL it resolves to.
  name: "url hashes should not allow script relative to a same-origin base URL by its absolute URL",
  base_url: "child_dir/",
  csp: policy`script-src ${url_hash(`${ORIGIN}${DIR}child_dir/externalScript.js`)}`,
  script_url: "externalScript.js",
  expected: 'CSP_VIOLATION',
});

url_string_test({
  // Like single-page applications using <base href="/"> on pages with deeper
  // paths.
  name: "url hashes should allow script relative to a base URL of a parent directory by its URL string",
  base_url: `${DIR}../`,
  csp: policy`script-src ${url_hash("support/externalScript.js")}`,
  script_url: "support/externalScript.js",
  expected: 'SCRIPT_RAN',
});

url_string_test({
  // Without base-uri, an injected cross-origin <base> makes an allowed
  // relative URL string load a script from another origin.
  name: "url hashes should allow script relative to an injected cross-origin base URL without base-uri by its URL string",
  base_url: `${REMOTE_ORIGIN}${DIR}`,
  csp: policy`script-src ${url_hash("externalScript.js")}`,
  script_url: "externalScript.js",
  expected: 'SCRIPT_RAN',
});

url_string_test({
  // The same applies to a document's own cross-origin <base>, which base-uri
  // can allow.
  name: "url hashes should allow script relative to the document's own cross-origin base URL allowed by base-uri by its URL string",
  base_url: `${REMOTE_ORIGIN}${DIR}`,
  csp: policy`script-src ${url_hash("externalScript.js")}; base-uri ${REMOTE_ORIGIN}`,
  script_url: "externalScript.js",
  expected: 'SCRIPT_RAN',
});

url_string_test({
  name: "url hashes should not allow script relative to a cross-origin base URL by its absolute URL",
  base_url: `${REMOTE_ORIGIN}${DIR}`,
  csp: policy`script-src ${url_hash(`${REMOTE_ORIGIN}${DIR}externalScript.js`)}`,
  script_url: "externalScript.js",
  expected: 'CSP_VIOLATION',
});

url_string_test({
  // base-uri 'self' keeps an injected cross-origin <base> from taking effect,
  // so the URL string resolves against the document URL. The base-uri
  // violation isn't the result of the test.
  name: "url hashes should allow script despite a cross-origin base URL blocked by base-uri by its URL string",
  base_url: `${REMOTE_ORIGIN}${DIR}`,
  ignored_violation_directive: "base-uri",
  csp: policy`script-src ${url_hash("externalScript.js")}; base-uri 'self'`,
  script_url: "externalScript.js",
  expected: 'SCRIPT_RAN',
});

url_string_test({
  // But base-uri 'self' doesn't block an injected same-origin <base>, which
  // makes an allowed relative URL string load a different same-origin script.
  // base-uri 'none' prevents it, as do path-absolute or absolute URL strings,
  // which a same-origin <base> can't change.
  name: "url hashes should allow script relative to an injected same-origin base URL not blocked by base-uri 'self' by its URL string",
  base_url: "child_dir/",
  csp: policy`script-src ${url_hash("externalScript.js")}; base-uri 'self'`,
  script_url: "externalScript.js",
  expected: 'SCRIPT_RAN',
});

url_string_test({
  // Nor does a path in base-uri, which matches as a prefix, so base-uri can't
  // allow only the document's own base URL: an injected <base> in a
  // subdirectory of it is allowed too.
  name: "url hashes should allow script relative to an injected base URL in a subdirectory of a base URL allowed by base-uri by its URL string",
  base_url: "child_dir/",
  csp: policy`script-src ${url_hash("externalScript.js")}; base-uri ${ORIGIN}${DIR}`,
  script_url: "externalScript.js",
  expected: 'SCRIPT_RAN',
});

url_string_test({
  // Likewise, base-uri 'none' keeps an injected same-origin <base> from taking
  // effect.
  name: "url hashes should allow script despite a same-origin base URL blocked by base-uri 'none' by its URL string",
  base_url: "child_dir/",
  ignored_violation_directive: "base-uri",
  csp: policy`script-src ${url_hash("externalScript.js")}; base-uri 'none'`,
  script_url: "externalScript.js",
  expected: 'SCRIPT_RAN',
});
