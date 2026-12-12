// META: title=IndexedDB: read request result events are delivered in order
// META: global=window,worker
// META: script=resources/support-promises.js
// META: script=resources/support.js
// META: script=resources/request-event-ordering-common.js
// META: timeout=long

// Spec: https://w3c.github.io/IndexedDB/#asynchronously-execute-a-request

// Only read requests on the object store, without cursors, index requests or
// errors, in a readonly transaction. Requests with large results (getall, and
// get of records 1 and 3) are mixed with requests with small results.

'use strict';

eventsTest('large values mixed with small values, read requests only', [
  ['get', 2],
  ['getall', 4],
  ['get-empty', 5],
  ['get', 4],
  ['getall', 4],
  ['get-empty', 6],
  ['get', 2],
  ['get', 1],
  ['get', 4],
  ['getall', 4],
  ['get', 2],
  ['get', 3],
  ['get-empty', 5],
], 'readonly');
