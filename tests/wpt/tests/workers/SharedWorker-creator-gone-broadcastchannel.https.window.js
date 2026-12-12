// META: title=BroadcastChannel in a SharedWorker whose creator is gone
// META: script=/common/utils.js
// META: script=/common/dispatcher/dispatcher.js
// META: script=resources/shared-worker-creator-gone-helper.js
// META: timeout=long
// META: variant=?extendedLifetime=false
// META: variant=?extendedLifetime=true

'use strict';

function nextMessage(channel) {
  return new Promise(resolve => {
    channel.addEventListener('message', event => resolve(event.data), {once: true});
  });
}

promise_test(async t => {
  const channelName = token();
  const channel = new BroadcastChannel(channelName);
  t.add_cleanup(() => channel.close());
  const request = await sharedWorkerWithoutCreator(t);

  const received = nextMessage(channel);
  const response = await request({op: 'broadcast', channelName});
  assert_equals(response.status, 'OK');
  assert_equals(await received, 'from worker');
}, `A shared worker ${variant} can create a BroadcastChannel and post on it ` +
   `after its creator is gone`);

promise_test(async t => {
  const channelName = token();
  const channel = new BroadcastChannel(channelName);
  t.add_cleanup(() => channel.close());
  const request =
      await sharedWorkerWithoutCreator(t, [{op: 'create-channel', channelName}]);

  const received = nextMessage(channel);
  const response = await request({op: 'broadcast', channelName});
  assert_equals(response.status, 'OK');
  assert_equals(await received, 'from worker');
}, `A shared worker ${variant} can post on a BroadcastChannel it created ` +
   `before its creator went away`);
