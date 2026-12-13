// META: title=Url hashes of the URL strings of scripts preloaded by Early Hints
// META: timeout=long
// META: script=/common/utils.js
// META: script=support/util.js

// A 103 Early Hints response can preload scripts with Link headers, before
// there's a document. The policy of the Early Hints response applies to these
// preloads, with the URI reference of the Link header as the URL string. Like
// preload.https.window.js for the preloads of a document, these tests check
// that url hashes in the policy match the URL string as written.
//
// The final response allows the script by 'self', and its document loads the
// script with a <script> element once it has loaded. Whether the url hash
// allowed the preload is then told by whether that load used it.

// The path of the support directory, ending with "/".
const DIR = new URL("support/", location.href).pathname;

// Opens support/early_hints_loader.h2.py in a new window, which sends an Early
// Hints response preloading |url_string| with the policy |csp|, like
// url_string_test(), and checks whether the preload was used, i.e. |expected|
// is "PRELOADED" or "NOT_PRELOADED".
function early_hints_url_string_test({name, csp, url_string, expected}) {
  promise_test(async t => {
    const params = new URLSearchParams({
      script_url: url_string,
      policy: with_nonce(await csp),
    });
    let win;
    const result = new Promise(resolve => {
      window.addEventListener('message', function listener(e) {
        if (e.source === win) {
          window.removeEventListener('message', listener);
          resolve(e.data);
        }
      });
    });
    win = window.open(`support/early_hints_loader.h2.py?${params}`);
    t.add_cleanup(() => win.close());
    assert_equals(await result, expected);
  }, name);
}

// Each test preloads a URL of its own, so that it isn't in the HTTP cache.
const url_strings = {
  absolute: `${location.origin}${DIR}early_hints_script.js?${token()}`,
  relative: `early_hints_script.js?${token()}`,
  single_dot: `./early_hints_script.js?${token()}`,
  relative_not_absolute: `early_hints_script.js?${token()}`,
  other: `early_hints_script.js?${token()}`,
};

early_hints_url_string_test({
  name: "url hashes should allow script preloaded by Early Hints with an absolute URL string by its URL string",
  csp: policy`script-src ${url_hash(url_strings.absolute)}`,
  url_string: url_strings.absolute,
  expected: "PRELOADED",
});

early_hints_url_string_test({
  name: "url hashes should allow script preloaded by Early Hints with a relative URL string by its URL string",
  csp: policy`script-src ${url_hash(url_strings.relative)}`,
  url_string: url_strings.relative,
  expected: "PRELOADED",
});

early_hints_url_string_test({
  name: "url hashes should allow script preloaded by Early Hints with a single-dot segment in its URL string by its URL string",
  csp: policy`script-src ${url_hash(url_strings.single_dot)}`,
  url_string: url_strings.single_dot,
  expected: "PRELOADED",
});

// The preload isn't allowed by the url hash of the URL a relative URL string
// resolves to, nor by that of another URL string. The latter also checks that
// the policy of the Early Hints response applies at all, as the final response
// allows the script either way.
const resolved_url =
    `${location.origin}${DIR}${url_strings.relative_not_absolute}`;

early_hints_url_string_test({
  name: "url hashes should not allow script preloaded by Early Hints with a relative URL string by its absolute URL",
  csp: policy`script-src ${url_hash(resolved_url)}`,
  url_string: url_strings.relative_not_absolute,
  expected: "NOT_PRELOADED",
});

early_hints_url_string_test({
  name: "url hashes should not allow script preloaded by Early Hints by another URL string",
  csp: policy`script-src ${url_hash("foo.js")}`,
  url_string: url_strings.other,
  expected: "NOT_PRELOADED",
});
