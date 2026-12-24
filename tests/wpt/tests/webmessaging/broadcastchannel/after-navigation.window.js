// META: title=BroadcastChannel in same-origin documents after navigations
// META: script=/common/utils.js
// META: variant=?srcdoc-fragment
// META: variant=?replaced-by-about-blank
// META: variant=?javascript-url-frame
// META: variant=?javascript-url-navigation

'use strict';

async function addFrame(t, attributes) {
  const frame = document.createElement('iframe');
  Object.assign(frame, attributes);
  const loaded = new Promise(resolve => frame.onload = resolve);
  document.body.append(frame);
  t.add_cleanup(() => frame.remove());
  await loaded;
  return frame;
}

function runInFrame(frame, source) {
  const script = frame.contentDocument.createElement('script');
  script.textContent = source;
  frame.contentDocument.documentElement.append(script);
}

// Each of these loads a document that has the origin of this document, and
// runs a script there.
const variants = {
  '?srcdoc-fragment': {
    description: 'a srcdoc frame that navigated to a fragment',
    async loadAndRun(t, source) {
      const frame = await addFrame(t, {srcdoc: '<!DOCTYPE html>'});
      runInFrame(frame, `location.hash = "fragment"; ${source}`);
    },
  },
  '?replaced-by-about-blank': {
    description: 'a frame that replaced its document with about:blank',
    async loadAndRun(t, source) {
      const frame = await addFrame(t, {src: '/common/blank.html'});
      const loaded = new Promise(resolve => frame.onload = resolve);
      runInFrame(frame, 'location.replace("about:blank")');
      await loaded;
      runInFrame(frame, source);
    },
  },
  '?javascript-url-frame': {
    description: 'a frame with a javascript: URL',
    async loadAndRun(t, source) {
      await addFrame(t, {src: `javascript:'<script>${source}</script>'`});
    },
  },
  '?javascript-url-navigation': {
    description: 'a frame that navigated itself to a javascript: URL',
    async loadAndRun(t, source) {
      const frame = await addFrame(t, {src: '/common/blank.html'});
      const loaded = new Promise(resolve => frame.onload = resolve);
      frame.contentWindow.html = `<script>${source}</script>`;
      runInFrame(frame, 'location.href = "javascript:html"');
      await loaded;
    },
  },
};

const {description, loadAndRun} = variants[location.search];

promise_test(async t => {
  const name = token();
  await loadAndRun(t, `
    const channel = new BroadcastChannel("${name}");
    channel.onmessage = () => channel.postMessage(self.origin);
  `);

  const channel = new BroadcastChannel(name);
  t.add_cleanup(() => channel.close());
  const received = new Promise(resolve => {
    channel.onmessage = event => resolve(event.data);
  });
  channel.postMessage('');
  assert_equals(await received, self.origin);
}, `BroadcastChannel works in ${description}`);
