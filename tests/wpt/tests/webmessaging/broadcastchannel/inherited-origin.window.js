// META: title=BroadcastChannel in frames that inherit their origin
// META: script=/common/dispatcher/dispatcher.js
// META: script=/common/get-host-info.sub.js
// META: script=/common/utils.js
// META: script=/html/browsers/browsing-the-web/remote-context-helper/resources/remote-context-helper.js
// META: variant=?urlType=origin
// META: variant=?urlType=srcdoc
// META: variant=?urlType=blank

'use strict';

// A same-origin frame of the given type. 'origin' loads a same-origin URL,
// while 'srcdoc' and 'blank' frames inherit the origin of their creator.
const urlType = new URL(location).searchParams.get('urlType');
let frame;

promise_setup(async () => {
  const main = await new RemoteContextHelper().addWindow();
  frame = await (urlType === 'srcdoc' ? main.addIframeSrcdoc() :
                                        main.addIframe({urlType}));
  assert_equals(
      await frame.executeScript(() => self.origin), self.origin,
      'the frame has the origin of this document');
});

promise_test(async t => {
  const name = token();
  const channel = new BroadcastChannel(name);
  t.add_cleanup(() => channel.close());
  const received = new Promise(resolve => {
    channel.onmessage = event => resolve(event.data);
  });

  await frame.executeScript(name => {
    new BroadcastChannel(name).postMessage('from frame');
  }, [name]);
  assert_equals(await received, 'from frame');
}, `BroadcastChannel messages from a ${urlType} frame are delivered`);

promise_test(async t => {
  const name = token();
  await frame.executeScript(name => {
    const channel = new BroadcastChannel(name);
    window.received = new Promise(resolve => {
      channel.onmessage = event => resolve(event.data);
    });
  }, [name]);

  const channel = new BroadcastChannel(name);
  t.add_cleanup(() => channel.close());
  channel.postMessage('to frame');
  assert_equals(await frame.executeScript(() => window.received), 'to frame');
}, `BroadcastChannel messages are delivered to a ${urlType} frame`);
