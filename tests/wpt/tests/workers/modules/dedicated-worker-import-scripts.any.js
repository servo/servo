// META: title=DedicatedWorker: importScripts() depends on the worker's type
// META: global=window,dedicatedworker,dedicatedworker-module

const scriptURL = new URL('/workers/modules/resources/empty-worker.js', location);

function blobURL(source) {
  return URL.createObjectURL(new Blob([source], { type: 'text/javascript' }));
}

function importScriptsSource(args) {
  return `try { importScripts(${args}); postMessage('LOADED'); }
          catch (e) { postMessage(e.name); }`;
}

function import_scripts_test(type, source, expected, description) {
  promise_test(async () => {
    const worker = new Worker(blobURL(source), { type });
    const result = await new Promise((resolve, reject) => {
      worker.onmessage = e => resolve(e.data);
      worker.onerror = e => reject(new Error(e.message));
    });
    assert_equals(result, expected);
  }, `${description} in a ${type} worker`);
}

const source = importScriptsSource(`'${scriptURL}'`);

import_scripts_test(
    'classic', source, 'LOADED', 'importScripts() with a valid URL');

import_scripts_test(
    'module', source, 'TypeError', 'importScripts() with a valid URL');

import_scripts_test(
    'module', importScriptsSource(''),
    'TypeError', 'importScripts() without arguments');

import_scripts_test(
    'module', importScriptsSource(`'http://invalid:123$'`),
    'TypeError', 'importScripts() with an invalid URL');

import_scripts_test(
    'classic',
    `import('${blobURL(source)}').catch(e => postMessage(e.name));`,
    'LOADED', 'importScripts() from a dynamically imported module');

import_scripts_test(
    'module', `setTimeout(${JSON.stringify(source)}, 0);`,
    'TypeError', 'importScripts() from a setTimeout() string');
