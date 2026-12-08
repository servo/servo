// META: title=Url hashes of bare module specifiers mapped by import maps
// META: variant=?header
// META: variant=?metatag
// META: script=support/util.js

// Url hashes match the string a script is requested with, which for an import
// is its module specifier as written. A bare specifier isn't a URL string,
// though, but a key which an import map maps to an address, so which string
// url hashes should match for it is still to be discussed in
// https://github.com/w3c/webappsec-csp/issues/826. The options are:
//
// 1. The specifier, e.g. "lib", as written in the import. Easy to explain, as
//    it's what's in the code, but the import map decides where an allowed
//    specifier loads from.
// 2. The address, e.g. "./vendor/lib.js", as written in the import map. The
//    same string as in a src attribute, and the policy pins the location. But
//    for a prefix mapping like "lib/": "./vendor/lib/", the address of
//    "lib/a.js" isn't written anywhere, and HTML doesn't keep the address as
//    written when it parses the import map.
// 3. The absolute URL the specifier resolves to. Well-defined and pins the
//    location, but differs from the URL string of the same script loaded by a
//    src attribute with a relative URL string.
//
// These tests expect option 1: the url hash of the specifier allows the
// imported script, wherever the import map points it, and the url hash of the
// address doesn't.

const SPECIFIER = "url-hashes-test-module";
// Resolved against the URL of the document with the import map.
const ADDRESS = "./externalScript.js";
const import_map = {imports: {[SPECIFIER]: ADDRESS}};

for (const [imported_with, how] of [["import", "a static import"],
                                    ["import()", "import()"]]) {
  url_string_test({
    name: `url hashes should allow script imported with ${how} of a bare specifier by the specifier`,
    imported_with,
    import_map,
    csp: policy`script-src ${url_hash(SPECIFIER)}`,
    script_url: SPECIFIER,
    expected: 'SCRIPT_RAN',
  });

  url_string_test({
    name: `url hashes should not allow script imported with ${how} of a bare specifier by the address it's mapped to`,
    imported_with,
    import_map,
    csp: policy`script-src ${url_hash(ADDRESS)}`,
    script_url: SPECIFIER,
    expected: 'CSP_VIOLATION',
    blocked_url: resolve_url(ADDRESS, new URL("support/", location.href)),
  });
}

// A bare specifier isn't parsed as a URL, so unlike in a URL string, a number
// sign ("#") in it doesn't start a fragment, and the url hash of the whole
// specifier allows the script.

const HASH_SPECIFIERS = [["#url-hashes-test-module", "starting with"],
                         ["url-hashes-test-module#suffix", "containing"]];
const hash_import_map = {
  imports: Object.fromEntries(HASH_SPECIFIERS.map(
      ([specifier]) => [specifier, ADDRESS])),
};

for (const [imported_with, how] of [["import", "a static import"],
                                    ["import()", "import()"]]) {
  for (const [specifier, where] of HASH_SPECIFIERS) {
    url_string_test({
      name: `url hashes should allow script imported with ${how} of a bare specifier ${where} a number sign by the whole specifier`,
      imported_with,
      import_map: hash_import_map,
      csp: policy`script-src ${url_hash(specifier)}`,
      script_url: specifier,
      expected: 'SCRIPT_RAN',
    });
  }

  url_string_test({
    name: `url hashes should not allow script imported with ${how} of a bare specifier containing a number sign by the part before it`,
    imported_with,
    import_map: hash_import_map,
    csp: policy`script-src ${url_hash("url-hashes-test-module")}`,
    script_url: "url-hashes-test-module#suffix",
    expected: 'CSP_VIOLATION',
    blocked_url: resolve_url(ADDRESS, new URL("support/", location.href)),
  });
}
