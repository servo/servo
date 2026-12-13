// META: title=Url hashes of the URL strings of worklet scripts
// META: variant=?header
// META: variant=?metatag
// META: timeout=long
// META: script=/common/get-host-info.sub.js
// META: script=support/util.js

// Like modules.https.window.js for module scripts in a document, these tests
// only check that the URL string is matched for each way of requesting a
// worklet script: url hashes apply at all, the URL string is matched as
// written, and not the URL relative to the document that it resolves to.
//
// A worklet's scripts are the module passed to addModule() and the modules it
// imports with static imports, as worklets don't allow import(). They're
// fetched for the document which owns the worklet, so they're checked against
// its policy. The tests use audio worklets, in worklet.sub.html.

const { ORIGIN } = get_host_info();
// The path of the support directory, ending with "/".
const DIR = new URL("support/", location.href).pathname;

const worklet_contexts = [
  {what: "worklet script"},
  {what: "script imported by a worklet script", imported_with: "import"},
];

for (const {what, ...context} of worklet_contexts) {
  url_string_test({
    name: `url hashes should allow ${what} with an absolute URL string by its URL string`,
    frame: "worklet",
    ...context,
    csp: policy`script-src ${url_hash(`${ORIGIN}${DIR}worklet_module.js`)}`,
    script_url: `${ORIGIN}${DIR}worklet_module.js`,
    expected: 'SCRIPT_RAN',
  });

  url_string_test({
    name: `url hashes should allow ${what} with a single-dot segment in its URL string by its URL string`,
    frame: "worklet",
    ...context,
    csp: policy`script-src ${url_hash("./worklet_module.js")}`,
    script_url: "./worklet_module.js",
    expected: 'SCRIPT_RAN',
  });

  url_string_test({
    name: `url hashes should not allow ${what} with a single-dot segment in its URL string by the URL string without it`,
    frame: "worklet",
    ...context,
    csp: policy`script-src ${url_hash("worklet_module.js")}`,
    script_url: "./worklet_module.js",
    expected: 'CSP_VIOLATION',
  });
}
