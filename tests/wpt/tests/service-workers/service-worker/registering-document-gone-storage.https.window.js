// META: title=Storage APIs in a service worker whose registering document is gone
// META: script=/common/utils.js
// META: script=resources/test-helpers.sub.js
// META: script=resources/registering-document-gone-helper.js
// META: timeout=long

'use strict';

promise_test(async t => {
  const request = await serviceWorkerWithoutRegisteringDocument(t);
  const response = await request({op: 'persisted'});
  assert_equals(response.status, 'OK');
  assert_equals(response.data, 'boolean');
}, 'StorageManager works in a service worker after its registering document ' +
   'is gone');

promise_test(async t => {
  const request = await serviceWorkerWithoutRegisteringDocument(t);
  const response = await request({op: 'indexeddb', name: token()});
  assert_equals(response.status, 'OK');
}, 'IndexedDB works in a service worker after its registering document is gone');

promise_test(async t => {
  const request = await serviceWorkerWithoutRegisteringDocument(t);
  const response = await request({op: 'caches', name: token()});
  assert_equals(response.status, 'OK');
}, 'Cache Storage works in a service worker after its registering document ' +
   'is gone');
