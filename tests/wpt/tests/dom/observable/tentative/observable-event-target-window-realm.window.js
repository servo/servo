'use strict';

function loadIframe(t, src) {
  return new Promise((resolve, reject) => {
    const iframe = document.createElement('iframe');
    t.add_cleanup(() => iframe.remove());
    iframe.onload = () => resolve(iframe);
    iframe.onerror = reject;
    if (src !== undefined) {
      iframe.src = src;
    }
    document.body.appendChild(iframe);
  });
}

promise_test(async (t) => {
  assert_implements(EventTarget.prototype.when,
                    'EventTarget.prototype.when is supported');

  const iframe1 = await loadIframe(t);
  const iframe2 = await loadIframe(t);
  const w1 = iframe1.contentWindow;
  const w2 = iframe2.contentWindow;

  const obs = w1.EventTarget.prototype.when.call(w2, 'click');
  assert_equals(Object.getPrototypeOf(obs), w2.Observable.prototype);
  assert_not_equals(Object.getPrototypeOf(obs), w1.Observable.prototype);
  assert_not_equals(Object.getPrototypeOf(obs), window.Observable.prototype);
}, 'EventTarget.prototype.when.call creates Observable in the receiver Window\'s realm');

promise_test(async (t) => {
  assert_implements(EventTarget.prototype.when,
                    'EventTarget.prototype.when is supported');

  const iframe1 = await loadIframe(t);
  const iframe2 = await loadIframe(t);
  const w1 = iframe1.contentWindow;
  const w2 = iframe2.contentWindow;
  const w2Proto = w2.Observable.prototype;

  iframe2.remove();

  const directObs = w2.when('click');
  assert_equals(Object.getPrototypeOf(directObs), w2Proto);

  const crossRealmObs = w1.EventTarget.prototype.when.call(w2, 'click');
  assert_equals(Object.getPrototypeOf(crossRealmObs), w2Proto);
  assert_not_equals(Object.getPrototypeOf(crossRealmObs),
                    w1.Observable.prototype);
}, 'EventTarget.prototype.when on a detached iframe Window preserves the receiver realm');

promise_test(async (t) => {
  assert_implements(EventTarget.prototype.when,
                    'EventTarget.prototype.when is supported');

  const iframe = await loadIframe(t);
  const w = iframe.contentWindow;
  const oldProto = w.Observable.prototype;

  const obs = EventTarget.prototype.when.call(w, 'click', {
    get capture() {
      iframe.remove();
      return true;
    },
  });

  assert_equals(Object.getPrototypeOf(obs), oldProto);
  assert_not_equals(Object.getPrototypeOf(obs), window.Observable.prototype);
}, 'EventTarget.prototype.when preserves receiver realm when receiver iframe is detached in options getter');

promise_test(async (t) => {
  assert_implements(EventTarget.prototype.when,
                    'EventTarget.prototype.when is supported');

  const openerFrame = await loadIframe(
      t, '/common/blank.html?pipe=header(Origin-Agent-Cluster,%3F0)');
  const popup = openerFrame.contentWindow.open('javascript:void(0)');
  assert_not_equals(popup, null, 'popup opened');
  t.add_cleanup(() => popup.close());

  const reloadDone = new Promise((resolve, reject) => {
    openerFrame.onload = resolve;
    openerFrame.onerror = reject;
  });
  openerFrame.src =
      '/common/blank.html?reloaded&pipe=header(Origin-Agent-Cluster,%3F0)';
  await reloadDone;

  // Diverge the opener's document.domain from the popup's initial document
  // while keeping them same-origin so navigating the popup to about:blank
  // replaces its Window.
  openerFrame.contentDocument.domain = openerFrame.contentDocument.domain;

  const oldProto = popup.Observable.prototype;
  const obs = EventTarget.prototype.when.call(popup, {
    toString() {
      popup.location.href = 'about:blank';
      return 'click';
    },
  });

  assert_equals(Object.getPrototypeOf(obs), oldProto);
  assert_not_equals(Object.getPrototypeOf(obs), window.Observable.prototype);
}, 'EventTarget.prototype.when preserves pre-navigation realm when type toString navigates receiver to about:blank');
