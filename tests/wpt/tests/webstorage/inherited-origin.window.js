// META: title=Web Storage in frames that inherit their origin
// META: script=/common/utils.js
// META: variant=?urlType=origin
// META: variant=?urlType=srcdoc
// META: variant=?urlType=blank

'use strict';

// A same-origin frame of the given type in this document. 'origin' loads a
// same-origin URL, while 'srcdoc' and 'blank' frames inherit the origin of
// this document. The frame shares both local and session storage with it.
const urlType = new URL(location).searchParams.get('urlType');
let frame;

promise_setup(async () => {
  const iframe = document.createElement('iframe');
  let loaded = Promise.resolve();
  if (urlType === 'origin') {
    iframe.src = '/common/blank.html';
    loaded = new Promise(resolve => iframe.onload = resolve);
  } else if (urlType === 'srcdoc') {
    iframe.srcdoc = '<!DOCTYPE html>';
    loaded = new Promise(resolve => iframe.onload = resolve);
  }
  document.body.append(iframe);
  await loaded;
  frame = iframe.contentWindow;
  assert_equals(frame.origin, self.origin, 'the frame has the origin of its parent');
});

for (const storage of ['localStorage', 'sessionStorage']) {
  promise_test(async t => {
    const key = token();
    t.add_cleanup(() => self[storage].removeItem(key));

    self[storage].setItem(key, 'from parent');
    assert_equals(frame[storage].getItem(key), 'from parent');
  }, `${storage} set by its parent can be read in a ${urlType} frame`);

  promise_test(async t => {
    const key = token();
    t.add_cleanup(() => self[storage].removeItem(key));

    frame[storage].setItem(key, 'from frame');
    assert_equals(self[storage].getItem(key), 'from frame');
  }, `${storage} set in a ${urlType} frame can be read by its parent`);
}

// Resolves with the next storage event for `key` in `target`.
function nextStorageEvent(target, key) {
  return new Promise(resolve => {
    target.addEventListener('storage', function listener(event) {
      if (event.key === key) {
        target.removeEventListener('storage', listener);
        resolve(event);
      }
    });
  });
}

promise_test(async t => {
  const key = token();
  t.add_cleanup(() => localStorage.removeItem(key));
  const event = nextStorageEvent(self, key);

  frame.localStorage.setItem(key, 'from frame');
  const {newValue, url} = await event;
  assert_equals(newValue, 'from frame');
  assert_equals(url, frame.location.href);
}, `A change in a ${urlType} frame fires a storage event in its parent`);

promise_test(async t => {
  const key = token();
  t.add_cleanup(() => localStorage.removeItem(key));
  const event = nextStorageEvent(frame, key);

  localStorage.setItem(key, 'from parent');
  const {newValue, url} = await event;
  assert_equals(newValue, 'from parent');
  assert_equals(url, location.href);
}, `A change in its parent fires a storage event in a ${urlType} frame`);
