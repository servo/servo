// META: title=Url hashes of SVG script elements
// META: variant=?header
// META: variant=?metatag
// META: script=support/util.js

// SVG <script> elements request their script with the href attribute, or the
// deprecated xlink:href attribute, whose value is the URL string. The
// single-dot segment makes it differ from the URL relative to the document.

url_string_test({
  name: "url hashes should allow SVG script by the URL string of its href attribute",
  frame: "iframe_svg",
  csp: policy`script-src ${url_hash("./externalScript.js")}`,
  script_url: "./externalScript.js",
  expected: 'SCRIPT_RAN',
});

url_string_test({
  name: "url hashes should allow SVG script by the URL string of its xlink:href attribute",
  frame: "iframe_svg_xlink",
  csp: policy`script-src ${url_hash("./externalScript.js")}`,
  script_url: "./externalScript.js",
  expected: 'SCRIPT_RAN',
});

// With both attributes, href takes precedence over xlink:href, so the request
// is made with its URL string. The xlink:href attribute of iframe_svg_both is
// "./externalScript.js?xlink".

url_string_test({
  name: "url hashes should allow SVG script with both attributes by the URL string of its href attribute",
  frame: "iframe_svg_both",
  csp: policy`script-src ${url_hash("./externalScript.js")}`,
  script_url: "./externalScript.js",
  expected: 'SCRIPT_RAN',
});

url_string_test({
  name: "url hashes should not allow SVG script with both attributes by the URL string of its xlink:href attribute",
  frame: "iframe_svg_both",
  csp: policy`script-src ${url_hash("./externalScript.js?xlink")}`,
  script_url: "./externalScript.js",
  expected: 'CSP_VIOLATION',
});
