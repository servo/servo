// META: title=Storage APIs in a SharedWorker whose creator is gone
// META: script=/common/utils.js
// META: script=/common/dispatcher/dispatcher.js
// META: script=resources/shared-worker-creator-gone-helper.js
// META: timeout=long
// META: variant=?extendedLifetime=false
// META: variant=?extendedLifetime=true

'use strict';

promise_test(async t => {
  const request = await sharedWorkerWithoutCreator(t);
  const response = await request({op: 'persisted'});
  assert_equals(response.status, 'OK');
  assert_equals(response.data, 'boolean');
}, `StorageManager works in a shared worker ${variant} after its creator is gone`);

promise_test(async t => {
  const request = await sharedWorkerWithoutCreator(t);
  const response = await request({op: 'indexeddb', name: token()});
  assert_equals(response.status, 'OK');
}, `IndexedDB works in a shared worker ${variant} after its creator is gone`);

promise_test(async t => {
  const request = await sharedWorkerWithoutCreator(t);
  const response = await request({op: 'caches', name: token()});
  assert_equals(response.status, 'OK');
}, `Cache Storage works in a shared worker ${variant} after its creator is gone`);
