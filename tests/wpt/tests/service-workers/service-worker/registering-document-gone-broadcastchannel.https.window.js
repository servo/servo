// META: title=BroadcastChannel in a service worker whose registering document is gone
// META: script=/common/utils.js
// META: script=resources/test-helpers.sub.js
// META: script=resources/registering-document-gone-helper.js
// META: timeout=long

'use strict';

promise_test(async t => {
  const channelName = token();
  const channel = new BroadcastChannel(channelName);
  t.add_cleanup(() => channel.close());
  const request = await serviceWorkerWithoutRegisteringDocument(t);

  const received = new Promise(resolve => {
    channel.addEventListener('message', event => resolve(event.data), {once: true});
  });
  const response = await request({op: 'broadcast', channelName});
  assert_equals(response.status, 'OK');
  assert_equals(await received, 'from worker');
}, 'A service worker can post on a BroadcastChannel after its registering ' +
   'document is gone');
