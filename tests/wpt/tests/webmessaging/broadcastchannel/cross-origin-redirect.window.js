// META: title=BroadcastChannel in a frame that was redirected to another origin
// META: script=/common/dispatcher/dispatcher.js
// META: script=/common/get-host-info.sub.js
// META: script=/common/utils.js

'use strict';

// Adds a frame running a remote context on the remote origin, either loaded
// directly or through a redirect from this origin.
async function addRemoteFrame(t, {redirected}) {
  const uuid = token();
  const url = remoteExecutorUrl(
      uuid, {host: new URL(get_host_info().HTTP_REMOTE_ORIGIN).host});
  const frame = document.createElement('iframe');
  frame.src = redirected ?
      `/common/redirect.py?location=${encodeURIComponent(url.href)}` :
      url.href;
  document.body.append(frame);
  t.add_cleanup(() => frame.remove());
  return new RemoteContext(uuid);
}

promise_test(async t => {
  const direct = await addRemoteFrame(t, {redirected: false});
  const redirected = await addRemoteFrame(t, {redirected: true});
  assert_equals(
      await redirected.execute_script(() => self.origin),
      get_host_info().HTTP_REMOTE_ORIGIN,
      'the redirected frame has the remote origin');

  const name = token();
  await direct.execute_script(name => {
    const channel = new BroadcastChannel(name);
    window.received = new Promise(resolve => {
      channel.onmessage = event => resolve(event.data);
    });
  }, [name]);
  await redirected.execute_script(name => {
    new BroadcastChannel(name).postMessage('from redirected frame');
  }, [name]);
  assert_equals(
      await direct.execute_script(() => window.received),
      'from redirected frame');
}, 'BroadcastChannel messages from a frame redirected to another origin ' +
   'reach that origin');

promise_test(async t => {
  const direct = await addRemoteFrame(t, {redirected: false});
  const redirected = await addRemoteFrame(t, {redirected: true});

  const name = token();
  await redirected.execute_script(name => {
    const channel = new BroadcastChannel(name);
    window.received = new Promise(resolve => {
      channel.onmessage = event => resolve(event.data);
    });
  }, [name]);
  await direct.execute_script(name => {
    new BroadcastChannel(name).postMessage('to redirected frame');
  }, [name]);
  assert_equals(
      await redirected.execute_script(() => window.received),
      'to redirected frame');
}, 'BroadcastChannel messages from another origin reach a frame redirected ' +
   'to it');
