// META: script=/common/sab.js
// META: script=/html/webappapis/structured-clone/structured-clone-battery-of-tests.js
// META: script=/html/webappapis/structured-clone/structured-clone-battery-of-tests-with-transferables.js
// META: script=/html/webappapis/structured-clone/structured-clone-battery-of-tests-harness.js

runStructuredCloneBatteryOfTests({
  structuredClone(data, transfer) {
    return new Promise((resolve, reject) => {
      const controller = new AbortController();
      window.addEventListener('message', ev => {
        controller.abort();
        resolve(ev.data.data);
      }, {signal: controller.signal});
      window.addEventListener('messageerror', () => {
        controller.abort();
        reject(new Error("Relayed messageerror."));
      }, {signal: controller.signal});
      window.postMessage({data, transfer}, "/", transfer);
    });
  }
});
