// META: title=Url hashes of different URL strings
// META: variant=?header
// META: variant=?metatag
// META: script=/common/get-host-info.sub.js
// META: script=support/util.js

// Different forms of URL strings. The URL string is matched as written,
// without normalizing it like the URL parser does, so an author can allow
// what's in the markup. The absolute URL it resolves to isn't matched, unless
// it's what's written.

const { ORIGIN, REMOTE_ORIGIN } = get_host_info();
const HOST = new URL(ORIGIN).host;
const REMOTE_HOST = new URL(REMOTE_ORIGIN).host;
// The path of the support directory, ending with "/".
const DIR = new URL("support/", location.href).pathname;

url_string_test({
  name: "url hashes should allow script with a relative URL string by its URL string",
  csp: policy`script-src ${url_hash("externalScript.js")}`,
  script_url: "externalScript.js",
  expected: 'SCRIPT_RAN',
});

url_string_test({
  name: "url hashes should allow script with a relative URL string with a directory by its URL string",
  csp: policy`script-src ${url_hash("child_dir/externalScript.js")}`,
  script_url: "child_dir/externalScript.js",
  expected: 'SCRIPT_RAN',
});

url_string_test({
  name: "url hashes should not allow script with a relative URL string by the URL string with a single-dot segment",
  csp: policy`script-src ${url_hash("./externalScript.js")}`,
  script_url: "externalScript.js",
  expected: 'CSP_VIOLATION',
});

url_string_test({
  name: "url hashes should allow script with a relative URL string in a document in another directory by its URL string",
  frame: "child_dir/iframe",
  csp: policy`script-src ${url_hash("externalScript.js")}`,
  script_url: "externalScript.js",
  expected: 'SCRIPT_RAN',
});

url_string_test({
  name: "url hashes should allow script with a double-dot segment in its URL string in a document in another directory by its URL string",
  frame: "child_dir/iframe",
  csp: policy`script-src ${url_hash("../externalScript.js")}`,
  script_url: "../externalScript.js",
  expected: 'SCRIPT_RAN',
});

url_string_test({
  name: "url hashes should allow script with an absolute URL string by its URL string",
  csp: policy`script-src ${url_hash(`${ORIGIN}${DIR}externalScript.js`)}`,
  script_url: `${ORIGIN}${DIR}externalScript.js`,
  expected: 'SCRIPT_RAN',
});

url_string_test({
  name: "url hashes should not allow script with an absolute URL string by a relative URL string",
  csp: policy`script-src ${url_hash("externalScript.js")}`,
  script_url: `${ORIGIN}${DIR}externalScript.js`,
  expected: 'CSP_VIOLATION',
});

url_string_test({
  name: "url hashes should allow script with a path-absolute URL string by its URL string",
  csp: policy`script-src ${url_hash(`${DIR}externalScript.js`)}`,
  script_url: `${DIR}externalScript.js`,
  expected: 'SCRIPT_RAN',
});

url_string_test({
  // As used by https://arturjanc.com/csp-hashes-demo/ pages.
  name: "url hashes should allow script with a path-absolute URL string with a query by its URL string",
  csp: policy`script-src ${url_hash(`${DIR}externalScript.js?cb=console.log&arg=1`)}`,
  script_url: `${DIR}externalScript.js?cb=console.log&arg=1`,
  expected: 'SCRIPT_RAN',
});

url_string_test({
  name: "url hashes should not allow script with a path-absolute URL string with a space in the query by its serialized absolute URL",
  csp: policy`script-src ${url_hash(`${ORIGIN}${DIR}externalScript.js?arg=Script%202`)}`,
  script_url: `${DIR}externalScript.js?arg=Script 2`,
  expected: 'CSP_VIOLATION',
});

url_string_test({
  name: "url hashes should not allow script with a path-absolute URL string by a path-relative URL string",
  csp: policy`script-src ${url_hash("externalScript.js")}`,
  script_url: `${DIR}externalScript.js`,
  expected: 'CSP_VIOLATION',
});

url_string_test({
  name: "url hashes should allow script with a single-dot segment in its URL string by its URL string",
  csp: policy`script-src ${url_hash("./externalScript.js")}`,
  script_url: "./externalScript.js",
  expected: 'SCRIPT_RAN',
});

url_string_test({
  name: "url hashes should not allow script with a single-dot segment in its URL string by the URL string without it",
  csp: policy`script-src ${url_hash("externalScript.js")}`,
  script_url: "./externalScript.js",
  expected: 'CSP_VIOLATION',
});

url_string_test({
  name: "url hashes should allow script with a double-dot segment in its URL string by its URL string",
  csp: policy`script-src ${url_hash("child_dir/../externalScript.js")}`,
  script_url: "child_dir/../externalScript.js",
  expected: 'SCRIPT_RAN',
});

url_string_test({
  name: "url hashes should allow script with a backslash in its URL string by its URL string",
  csp: policy`script-src ${url_hash("child_dir\\externalScript.js")}`,
  script_url: "child_dir\\externalScript.js",
  expected: 'SCRIPT_RAN',
});

url_string_test({
  name: "url hashes should allow script with a space in the query of its URL string by its URL string",
  csp: policy`script-src ${url_hash("externalScript.js?a b")}`,
  script_url: "externalScript.js?a b",
  expected: 'SCRIPT_RAN',
});

url_string_test({
  name: "url hashes should allow script with an empty query in its URL string by its URL string",
  csp: policy`script-src ${url_hash("externalScript.js?")}`,
  script_url: "externalScript.js?",
  expected: 'SCRIPT_RAN',
});

url_string_test({
  name: "url hashes should allow script with a percent-encoded character in its URL string by its URL string",
  csp: policy`script-src ${url_hash("external%53cript.js")}`,
  script_url: "external%53cript.js",
  expected: 'SCRIPT_RAN',
});

url_string_test({
  // The URL string isn't percent-decoded, nor is the url hash.
  name: "url hashes should not allow script with a percent-encoded character in its URL string by the decoded URL string",
  csp: policy`script-src ${url_hash("externalScript.js")}`,
  script_url: "external%53cript.js",
  expected: 'CSP_VIOLATION',
});

url_string_test({
  name: "url hashes should not allow script by its URL string with a percent-encoded character",
  csp: policy`script-src ${url_hash("external%53cript.js")}`,
  script_url: "externalScript.js",
  expected: 'CSP_VIOLATION',
});

url_string_test({
  name: "url hashes should allow script with a non-ASCII character in the query of its URL string by its URL string",
  csp: policy`script-src ${url_hash("externalScript.js?\u00fc")}`,
  script_url: "externalScript.js?\u00fc",
  expected: 'SCRIPT_RAN',
});

url_string_test({
  // The URL string is matched without its fragment, which doesn't affect
  // what's requested.
  name: "url hashes should allow script with a fragment in its URL string by the URL string without it",
  csp: policy`script-src ${url_hash("externalScript.js")}`,
  script_url: "externalScript.js#fragment",
  expected: 'SCRIPT_RAN',
});

// As the fragment isn't matched, a url hash of a URL string with a fragment
// doesn't allow any script, not even one requested with the same URL string.

url_string_test({
  name: "url hashes should not allow script with a fragment in its URL string by the URL string with another fragment",
  csp: policy`script-src ${url_hash("externalScript.js#other")}`,
  script_url: "externalScript.js#fragment",
  expected: 'CSP_VIOLATION',
});

url_string_test({
  name: "url hashes should not allow script with a fragment in its URL string by its URL string",
  csp: policy`script-src ${url_hash("externalScript.js#fragment")}`,
  script_url: "externalScript.js#fragment",
  expected: 'CSP_VIOLATION',
});

url_string_test({
  name: "url hashes should not allow script by its URL string with a fragment",
  csp: policy`script-src ${url_hash("externalScript.js#fragment")}`,
  script_url: "externalScript.js",
  expected: 'CSP_VIOLATION',
});

url_string_test({
  // The URL string is the attribute value, not the markup, so character
  // references are decoded. The support document escapes "&" as "&amp;" in
  // the markup.
  name: "url hashes should allow script with a character reference in its src attribute by the decoded URL string",
  csp: policy`script-src ${url_hash("externalScript.js?a=1&b=2")}`,
  script_url: "externalScript.js?a=1&b=2",
  expected: 'SCRIPT_RAN',
});

url_string_test({
  // The URL parser strips the whitespace, but the URL string keeps it.
  name: "url hashes should allow script with whitespace around its URL string by the URL string including it",
  csp: policy`script-src ${url_hash(" externalScript.js ")}`,
  script_url: " externalScript.js ",
  expected: 'SCRIPT_RAN',
});

url_string_test({
  name: "url hashes should allow script with a same-origin scheme-relative URL string by its URL string",
  csp: policy`script-src ${url_hash(`//${HOST}${DIR}externalScript.js`)}`,
  script_url: `//${HOST}${DIR}externalScript.js`,
  expected: 'SCRIPT_RAN',
});

url_string_test({
  name: "url hashes should allow cross-origin script with a scheme-relative URL string by its URL string",
  csp: policy`script-src ${url_hash(`//${REMOTE_HOST}${DIR}externalScript.js`)}`,
  script_url: `//${REMOTE_HOST}${DIR}externalScript.js`,
  expected: 'SCRIPT_RAN',
});

// Url hashes are matched against the URL string the request was made with,
// not the target of a redirect.
const redirectUrlString = `/common/redirect.py?location=` +
  encodeURIComponent(`${ORIGIN}${DIR}externalScript.js`);

url_string_test({
  name: "url hashes should allow redirected script with a path-absolute URL string by its URL string",
  csp: policy`script-src ${url_hash(redirectUrlString)}`,
  script_url: redirectUrlString,
  expected: 'SCRIPT_RAN',
});

url_string_test({
  name: "url hashes should not allow script with a query in its URL string by the URL string without it",
  csp: policy`script-src ${url_hash("externalScript.js")}`,
  script_url: "externalScript.js?v=1",
  expected: 'CSP_VIOLATION',
});

url_string_test({
  name: "url hashes should allow script with an uppercase scheme and host in its absolute URL string by its URL string",
  csp: policy`script-src ${url_hash(`${ORIGIN.toUpperCase()}${DIR}externalScript.js`)}`,
  script_url: `${ORIGIN.toUpperCase()}${DIR}externalScript.js`,
  expected: 'SCRIPT_RAN',
});

url_string_test({
  name: "url hashes should allow cross-origin script with an absolute URL string by its URL string",
  csp: policy`script-src ${url_hash(`${REMOTE_ORIGIN}${DIR}externalScript.js`)}`,
  script_url: `${REMOTE_ORIGIN}${DIR}externalScript.js`,
  expected: 'SCRIPT_RAN',
});

url_string_test({
  name: "url hashes should not allow cross-origin script by a relative URL string",
  csp: policy`script-src ${url_hash("externalScript.js")}`,
  script_url: `${REMOTE_ORIGIN}${DIR}externalScript.js`,
  expected: 'CSP_VIOLATION',
});
