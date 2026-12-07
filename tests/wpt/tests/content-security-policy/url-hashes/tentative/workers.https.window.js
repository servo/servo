// META: title=Url hashes of the URL strings of worker scripts
// META: variant=?header
// META: variant=?metatag
// META: timeout=long
// META: script=/common/get-host-info.sub.js
// META: script=support/util.js
// META: script=support/create_worker.js

// Which URL strings a url hash matches is tested for <script> elements in
// url-strings.https.window.js. These tests only check that the URL string is
// matched for each way of requesting a script for a worker, in classic and
// module workers: url hashes apply at all, the URL string is matched as
// written, and not the URL relative to the document (or for imports, to the
// worker) that it resolves to.

const { ORIGIN } = get_host_info();
// The path of the support directory, ending with "/".
const DIR = new URL("support/", location.href).pathname;

for (const worker_type of ["dedicated", "shared", "service"]) {
  url_string_worker_test({
    name: `url hashes should allow ${worker_type} worker with an absolute URL string by its URL string`,
    worker_type,
    csp: policy`script-src ${url_hash(`${ORIGIN}${DIR}workerScript.js`)}`,
    script_url: `${ORIGIN}${DIR}workerScript.js`,
    expected: 'SCRIPT_RAN',
  });

  url_string_worker_test({
    name: `url hashes should allow ${worker_type} worker with a single-dot segment in its URL string by its URL string`,
    worker_type,
    csp: policy`script-src ${url_hash("./workerScript.js")}`,
    script_url: "./workerScript.js",
    expected: 'SCRIPT_RAN',
  });

  url_string_worker_test({
    name: `url hashes should not allow ${worker_type} worker with a single-dot segment in its URL string by the URL string without it`,
    worker_type,
    csp: policy`script-src ${url_hash("workerScript.js")}`,
    script_url: "./workerScript.js",
    expected: 'CSP_VIOLATION',
  });

  // Workers are checked against worker-src, which falls back to script-src
  // above. Here script-src only gets the nonce, so worker-src has to allow the
  // worker.
  url_string_worker_test({
    name: `worker-src should allow ${worker_type} worker with an absolute URL string by its URL string`,
    worker_type,
    csp: policy`script-src; worker-src ${url_hash(`${ORIGIN}${DIR}workerScript.js`)}`,
    script_url: `${ORIGIN}${DIR}workerScript.js`,
    expected: 'SCRIPT_RAN',
  });

  // Scripts imported with importScripts() are checked against the policy
  // of the worker.
  url_string_worker_test({
    name: `url hashes should allow script imported by a ${worker_type} worker with an absolute URL string by its URL string`,
    worker_type,
    imported_with: "importScripts",
    csp: policy`script-src ${url_hash(`${ORIGIN}${DIR}workerScript.js`)}`,
    script_url: `${ORIGIN}${DIR}workerScript.js`,
    expected: 'SCRIPT_RAN',
  });

  url_string_worker_test({
    name: `url hashes should allow script imported by a ${worker_type} worker with a single-dot segment in its URL string by its URL string`,
    worker_type,
    imported_with: "importScripts",
    csp: policy`script-src ${url_hash("./workerScript.js")}`,
    script_url: "./workerScript.js",
    expected: 'SCRIPT_RAN',
  });

  url_string_worker_test({
    name: `url hashes should not allow script imported by a ${worker_type} worker with a single-dot segment in its URL string by the URL string without it`,
    worker_type,
    imported_with: "importScripts",
    csp: policy`script-src ${url_hash("workerScript.js")}`,
    script_url: "./workerScript.js",
    expected: 'CSP_VIOLATION',
  });

  // Module workers, and the scripts they import. Like the module worker's
  // script itself, its static imports are fetched for the document, so they're
  // checked against the policy of the document rather than the worker's.
  // Module specifiers which aren't absolute URLs must start with "/", "./" or
  // "../".
  const module_contexts = [
    {what: `${worker_type} module worker`},
    {
      what: `script imported by a ${worker_type} module worker`,
      imported_with: "import",
    },
  ];
  // import() isn't allowed in service workers.
  if (worker_type != "service") {
    module_contexts.push({
      what: `script imported with import() by a ${worker_type} module worker`,
      imported_with: "import()",
    });
  }

  for (const {what, ...context} of module_contexts) {
    url_string_worker_test({
      name: `url hashes should allow ${what} with an absolute URL string by its URL string`,
      worker_type,
      module: true,
      ...context,
      csp: policy`script-src ${url_hash(`${ORIGIN}${DIR}workerScript.js`)}`,
      script_url: `${ORIGIN}${DIR}workerScript.js`,
      expected: 'SCRIPT_RAN',
    });

    url_string_worker_test({
      name: `url hashes should allow ${what} with a single-dot segment in its URL string by its URL string`,
      worker_type,
      module: true,
      ...context,
      csp: policy`script-src ${url_hash("./workerScript.js")}`,
      script_url: "./workerScript.js",
      expected: 'SCRIPT_RAN',
    });

    url_string_worker_test({
      name: `url hashes should not allow ${what} with a single-dot segment in its URL string by the URL string without it`,
      worker_type,
      module: true,
      ...context,
      csp: policy`script-src ${url_hash("workerScript.js")}`,
      script_url: "./workerScript.js",
      expected: 'CSP_VIOLATION',
    });
  }
}
