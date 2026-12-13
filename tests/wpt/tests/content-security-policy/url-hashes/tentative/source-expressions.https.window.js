// META: title=Url hash source expressions
// META: variant=?header
// META: variant=?metatag
// META: script=/common/get-host-info.sub.js
// META: script=support/util.js

// The forms of url hash sources, which expressions are and aren't url hash
// sources, how url hash sources combine with other source expressions, and
// that they're separate from hash sources, which allow inline scripts by the
// hash of their content.

const { ORIGIN } = get_host_info();
// The path of the support directory, ending with "/".
const DIR = new URL("support/", location.href).pathname;

// The hash of this URL string has "+" and "/" in base64, so its base64 and
// base64url forms differ.
const URL_STRING_WITH_BASE64_CHARS = "externalScript.js?q=0";

// The content of the inline script of iframe_inline_script.sub.html.
const INLINE_SCRIPT = "top.postMessage('SCRIPT_RAN', '*');";

// Returns the hash source which allows an inline script with |content|.
async function hash_source(content) {
  return `'sha256-${(await hash_of(content)).toBase64()}'`;
}

for (const algorithm of ["sha384", "sha512"]) {
  url_string_test({
    name: `url hashes should allow script by its URL string with ${algorithm}`,
    csp: policy`script-src ${url_hash("externalScript.js", {algorithm})}`,
    script_url: "externalScript.js",
    expected: 'SCRIPT_RAN',
  });
}

for (const alphabet of ["base64", "base64url"]) {
  url_string_test({
    name: `url hashes should allow script by its URL string in ${alphabet}`,
    csp: policy`script-src ${url_hash(URL_STRING_WITH_BASE64_CHARS, {alphabet})}`,
    script_url: URL_STRING_WITH_BASE64_CHARS,
    expected: 'SCRIPT_RAN',
  });
}

url_string_test({
  // The url- prefix and the algorithm are case-insensitive, unlike the hash.
  name: "url hashes should allow script by its URL string in uppercase",
  csp: policy`script-src ${url_hash("externalScript.js", {uppercase: true})}`,
  script_url: "externalScript.js",
  expected: 'SCRIPT_RAN',
});

{
  // Only HTTP(S) requests can be allowed by url hashes.
  const data_url = "data:text/javascript,top.postMessage('SCRIPT_RAN', '*');";
  url_string_test({
    name: "url hashes should not allow script with a data: URL string by its URL string",
    csp: policy`script-src ${url_hash(data_url)}`,
    script_url: data_url,
    expected: 'CSP_VIOLATION',
  });
}

{
  const blob_url = URL.createObjectURL(new Blob(
      ["top.postMessage('SCRIPT_RAN', '*');"], {type: "text/javascript"}));
  url_string_test({
    // Like for data: URLs above.
    name: "url hashes should not allow script with a blob: URL string by its URL string",
    csp: policy`script-src ${url_hash(blob_url)}`,
    script_url: blob_url,
    expected: 'CSP_VIOLATION',
  });
}

// An expression which doesn't match the url-hash-source grammar isn't a url
// hash source, but an invalid source expression, which is ignored. So unlike a
// url hash source, it doesn't make 'self' be ignored.
for (const [what, expression] of [
  ["an invalid character", "'url-sha256-in$valid'"],
  ["an unknown algorithm", "'url-md5-AAAA'"],
  ["no hash", "'url-sha256-'"],
]) {
  url_string_test({
    name: `an expression with ${what} should not be a url hash`,
    csp: `script-src 'self' ${expression}`,
    script_url: "externalScript.js",
    expected: 'SCRIPT_RAN',
  });
}

url_string_test({
  // The grammar doesn't restrict the length of the hash, so this is a url
  // hash source, which matches no URL string, but makes 'self' be ignored.
  name: "an expression with a hash of the wrong length should be a url hash",
  csp: "script-src 'self' 'url-sha256-AAAA'",
  script_url: "externalScript.js",
  expected: 'CSP_VIOLATION',
});

url_string_test({
  // Url hashes are checked before 'strict-dynamic', which would block a
  // parser-inserted script.
  name: "url hashes should allow parser-inserted script despite 'strict-dynamic'",
  csp: policy`script-src 'strict-dynamic' ${url_hash(`${ORIGIN}${DIR}externalScript.js`)}`,
  script_url: `${ORIGIN}${DIR}externalScript.js`,
  expected: 'SCRIPT_RAN',
});

url_string_test({
  // Hash sources don't match URL strings, unlike in the spec PR, whose "Is
  // expression of hash type?" returns "Yes" for them with any hash type.
  name: "hashes should not allow script by its URL string",
  csp: policy`script-src ${hash_source("externalScript.js")}`,
  script_url: "externalScript.js",
  expected: 'CSP_VIOLATION',
});

url_string_test({
  // Checks INLINE_SCRIPT, as the test below would also pass with a wrong one.
  name: "hashes should allow an inline script by its content",
  frame: "iframe_inline_script",
  csp: policy`script-src ${hash_source(INLINE_SCRIPT)}`,
  expected: 'SCRIPT_RAN',
});

url_string_test({
  // Unlike the test above, with a url hash of the same content.
  name: "url hashes should not allow an inline script by its content",
  frame: "iframe_inline_script",
  csp: policy`script-src ${url_hash(INLINE_SCRIPT)}`,
  expected: 'CSP_VIOLATION',
});
