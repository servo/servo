// META: title=IDBFactory in frames that inherit their origin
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
  const result = await frame.executeScript(async name => {
    const requestResult = request => new Promise((resolve, reject) => {
      request.onsuccess = () => resolve(request.result);
      request.onerror = () => reject(request.error);
    });
    try {
      const database = await requestResult(indexedDB.open(name));
      database.close();
      await requestResult(indexedDB.deleteDatabase(name));
      return 'OK';
    } catch (error) {
      return `${error.name}: ${error.message}`;
    }
  }, [token()]);
  assert_equals(result, 'OK');
}, `A database can be opened and deleted in a ${urlType} frame`);
