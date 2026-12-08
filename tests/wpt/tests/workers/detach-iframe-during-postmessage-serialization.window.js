// META: title=Worker whose iframe is removed while serializing its message
// META: script=/service-workers/service-worker/resources/test-helpers.sub.js

// While Worker.postMessage() serializes its message, a getter can remove the
// iframe that owns the worker. The outer postMessage() must return normally.

promise_test(async t => {
  const iframe = await with_iframe('about:blank');
  const worker = new iframe.contentWindow.Worker(
      'data:text/javascript,onmessage = () => {};');
  worker.postMessage({
    get x() {
      iframe.remove();
      return 1;
    }
  });
  assert_equals(iframe.contentWindow, null, 'the iframe is detached');
}, 'A getter can detach the worker\'s iframe during postMessage()');
