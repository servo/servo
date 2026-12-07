// META: title=MessagePort whose iframe is removed while serializing its message
// META: script=/service-workers/service-worker/resources/test-helpers.sub.js

// While MessagePort.postMessage() serializes its message, a getter can remove
// the iframe that owns the port. The outer postMessage() must return normally.

promise_test(async t => {
  const iframe = await with_iframe('about:blank');
  const mc = new iframe.contentWindow.MessageChannel();
  mc.port1.postMessage({
    get x() {
      iframe.remove();
      return 1;
    }
  });
  assert_equals(iframe.contentWindow, null, 'the iframe is detached');
}, 'A getter can detach the port\'s iframe during postMessage()');
