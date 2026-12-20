// META: title=IndexedDB: Storing slices of Blobs read from IndexedDB
// META: global=window,worker
// META: script=resources/support-promises.js
'use strict';

// Stores `blob`, reads it back, stores `makeSlice(storedBlob)` and resolves
// with the slice as read back from the database.
async function putSliceOfStoredBlob(testCase, blob, makeSlice) {
  const db = await createDatabase(testCase, db => {
    db.createObjectStore('store');
  });

  let tx = db.transaction('store', 'readwrite');
  tx.objectStore('store').put(blob, 'blob');
  await promiseForTransaction(testCase, tx);

  tx = db.transaction('store', 'readonly');
  const storedBlob =
      await promiseForRequest(testCase, tx.objectStore('store').get('blob'));

  tx = db.transaction('store', 'readwrite');
  tx.objectStore('store').put(makeSlice(storedBlob), 'slice');
  await promiseForTransaction(testCase, tx);

  tx = db.transaction('store', 'readonly');
  return promiseForRequest(testCase, tx.objectStore('store').get('slice'));
}

promise_test(async testCase => {
  const storedSlice = await putSliceOfStoredBlob(
      testCase, new Blob(['abcdef']), blob => blob.slice(1, 3));

  assert_equals(storedSlice.size, 2, 'size');
  assert_equals(await storedSlice.text(), 'bc', 'contents');
}, 'A slice of a Blob read from IndexedDB is stored with the contents of the ' +
   'slice');

promise_test(async testCase => {
  const storedSlice = await putSliceOfStoredBlob(
      testCase, new Blob(['abcdef']),
      blob => blob.slice(0, blob.size, 'text/plain'));

  assert_equals(storedSlice.size, 6, 'size');
  assert_equals(storedSlice.type, 'text/plain', 'type');
  assert_equals(await storedSlice.text(), 'abcdef', 'contents');
}, 'A slice covering a whole Blob read from IndexedDB is stored with the ' +
   'contents of the Blob');
