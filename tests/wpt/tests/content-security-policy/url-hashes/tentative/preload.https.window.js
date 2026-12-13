// META: title=Url hashes of the URL strings of preloaded scripts
// META: variant=?header
// META: variant=?metatag
// META: script=/common/utils.js
// META: script=support/util.js

// Classic scripts preloaded by a <link rel=preload> and module scripts
// preloaded by a <link rel=modulepreload>, before a <script> element requests
// them. The preload is checked against the policy too, with the URL string of
// the <link>'s href attribute. Each test expects it to be allowed, and fails
// with "PRELOAD_FAILED" if it's blocked, even if the script would be allowed
// itself.
//
// The <script> element is only created once the script is preloaded, as
// otherwise the speculative parser could request it before the preload.
//
// A relative URL string is allowed by its url hash both when matching the
// URL relative to the document and when matching the URL string as written. A
// URL string with a single-dot segment is only allowed when matching the URL
// string as written.

const preloads = [
  {what: "script preloaded by <link rel=preload>", link_rel: "preload"},
  {
    what: "module script preloaded by <link rel=modulepreload>",
    link_rel: "modulepreload",
    script_type: "module",
  },
];

for (const {what, ...preload} of preloads) {
  url_string_test({
    name: `url hashes should allow ${what} with a relative URL string by its URL string`,
    ...preload,
    csp: policy`script-src ${url_hash("externalScript.js")}`,
    script_url: "externalScript.js",
    expected: 'SCRIPT_RAN',
  });

  url_string_test({
    name: `url hashes should allow ${what} with a single-dot segment in its URL string by its URL string`,
    ...preload,
    csp: policy`script-src ${url_hash("./externalScript.js")}`,
    script_url: "./externalScript.js",
    expected: 'SCRIPT_RAN',
  });
}

// The <script> element which uses a preload is checked against the policy
// again, with its own URL string, which may differ from the <link>'s if both
// resolve to the same URL. A module script preloaded by a
// <link rel=modulepreload> isn't fetched again, but taken from the module map,
// so this only applies to classic scripts.
url_string_test({
  name: "url hashes should allow script preloaded with another URL string by its URL string",
  link_rel: "preload",
  link_url: "./externalScript.js",
  csp: policy`script-src ${url_hash("./externalScript.js")} ${url_hash("externalScript.js")}`,
  script_url: "externalScript.js",
  expected: 'SCRIPT_RAN',
});

url_string_test({
  name: "url hashes should not allow script preloaded with another URL string by the URL string of the preload",
  link_rel: "preload",
  link_url: "./externalScript.js",
  csp: policy`script-src ${url_hash("./externalScript.js")}`,
  script_url: "externalScript.js",
  expected: 'CSP_VIOLATION',
});

// A Link header of the response of a document preloads a script before the
// document is parsed. The URI reference of the Link header is the URL string,
// and only a policy in a header applies to the preload, not one in a meta tag,
// so these tests only run in the ?header variant.
function link_header_test({name, csp, url_string, expected}) {
  if (test_type != "header") {
    return;
  }
  promise_test(async t => {
    const params = new URLSearchParams({
      script_url: url_string,
      pipe: `header(Content-Security-Policy,${with_nonce(await csp)})|` +
            `header(Link,<${url_string}>; rel=preload; as=script)`,
    });
    const result =
      await load_frame(t, `support/link_header_preload.html?${params}`);
    assert_equals(result, expected);
  }, name);
}

// Each test preloads a URL of its own, so that it isn't in the HTTP cache.
const link_header_url_strings = {
  relative: `link_header_script.js?${token()}`,
  single_dot: `./link_header_script.js?${token()}`,
  other: `link_header_script.js?${token()}`,
};

link_header_test({
  name: "url hashes should allow script preloaded by a Link header with a relative URL string by its URL string",
  csp: policy`script-src ${url_hash(link_header_url_strings.relative)}`,
  url_string: link_header_url_strings.relative,
  expected: "PRELOADED",
});

link_header_test({
  name: "url hashes should allow script preloaded by a Link header with a single-dot segment in its URL string by its URL string",
  csp: policy`script-src ${url_hash(link_header_url_strings.single_dot)}`,
  url_string: link_header_url_strings.single_dot,
  expected: "PRELOADED",
});

link_header_test({
  name: "url hashes should not allow script preloaded by a Link header by another URL string",
  csp: policy`script-src ${url_hash("foo.js")}`,
  url_string: link_header_url_strings.other,
  expected: "NOT_PRELOADED",
});
