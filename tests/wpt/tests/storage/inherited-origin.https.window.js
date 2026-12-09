// META: title=StorageManager API in frames that inherit their origin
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

promise_test(async () => {
  assert_equals(
      await frame.executeScript(
          async () => typeof await navigator.storage.persisted()),
      'boolean');
}, `navigator.storage.persisted() works in a ${urlType} frame`);

promise_test(async () => {
  const types = await frame.executeScript(async () => {
    const {usage, quota} = await navigator.storage.estimate();
    return [typeof usage, typeof quota];
  });
  assert_array_equals(types, ['number', 'number']);
}, `navigator.storage.estimate() works in a ${urlType} frame`);
