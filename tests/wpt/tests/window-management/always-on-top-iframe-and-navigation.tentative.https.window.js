// META: global=window
// META: timeout=long
// META: script=/common/get-host-info.sub.js
// META: script=/common/utils.js
// META: script=/common/dispatcher/dispatcher.js
// META: script=/resources/testdriver.js
// META: script=/resources/testdriver-vendor.js
'use strict';

async function openWindowWithFeatures(t, features, targetWindow = window) {
  await test_driver.bless('window.open', null, targetWindow);
  const popup = targetWindow.open('/resources/blank.html', '', features);
  assert_not_equals(popup, null,
                    `window.open with '${features}' should succeed`);
  t.add_cleanup(() => {
    popup.close();
  });
  return popup;
}

function waitForLoad(targetWindow) {
  return new Promise(resolve => {
    if (targetWindow.location.href.endsWith('/resources/blank.html') &&
        targetWindow.document.readyState === 'complete') {
      resolve();
      return;
    }
    targetWindow.addEventListener('load', resolve, {once: true});
  });
}

promise_test(async t => {
  await test_driver.set_permission({name: 'window-management'}, 'granted');
  const popup = await openWindowWithFeatures(t, 'popup,alwaysOnTop=true');
  await waitForLoad(popup);
  assert_true(popup.alwaysOnTopPopup);

  // Same-origin iframe inside an always-on-top popup.
  const sameOriginIframe = popup.document.createElement('iframe');
  sameOriginIframe.src = '/resources/blank.html';
  popup.document.body.appendChild(sameOriginIframe);
  await new Promise(resolve => sameOriginIframe.addEventListener(
                        'load', resolve, {once: true}));
  assert_false(
      sameOriginIframe.contentWindow.alwaysOnTopPopup,
      'Same-origin iframe inside always-on-top popup should have alwaysOnTopPopup === false');

  // Cross-origin iframe inside an always-on-top popup.
  const uuid = token();
  const remoteCtx = new RemoteContext(uuid);
  const crossOriginIframe = popup.document.createElement('iframe');
  crossOriginIframe.src = `${
      get_host_info()
          .HTTPS_REMOTE_ORIGIN}/common/dispatcher/remote-executor.html?uuid=${
      uuid}`;
  popup.document.body.appendChild(crossOriginIframe);
  const crossOriginValue =
      await remoteCtx.execute_script(() => window.alwaysOnTopPopup);
  assert_false(
      crossOriginValue,
      'Cross-origin iframe inside always-on-top popup should have alwaysOnTopPopup === false');
}, 'Iframes inside an always-on-top popup have alwaysOnTopPopup === false');

promise_test(async t => {
  await test_driver.set_permission({name: 'window-management'}, 'granted');
  const popup = await openWindowWithFeatures(t, 'popup,alwaysOnTop=true');
  await waitForLoad(popup);
  assert_true(popup.alwaysOnTopPopup);

  // Navigate the always-on-top popup cross-origin with COOP: same-origin to
  // force a browsing-context-group swap.
  const uuid = token();
  const remoteCtx = new RemoteContext(uuid);
  t.add_cleanup(() => remoteCtx.execute_script(() => {
    executor.suspend(() => window.close());
  }));
  popup.location.href =
      `${
          get_host_info()
              .HTTPS_REMOTE_ORIGIN}/common/dispatcher/remote-executor.html` +
      `?uuid=${uuid}&pipe=header(Cross-Origin-Opener-Policy,same-origin)`;

  const alwaysOnTopPopup =
      await remoteCtx.execute_script(() => window.alwaysOnTopPopup);
  assert_true(
      alwaysOnTopPopup,
      'alwaysOnTopPopup should remain true after cross-origin COOP navigation');
}, 'alwaysOnTopPopup persists across cross-origin COOP navigation');

promise_test(async t => {
  await test_driver.set_permission({name: 'window-management'}, 'granted');
  const uuid = token();
  const remoteCtx = new RemoteContext(uuid);
  t.add_cleanup(() => remoteCtx.execute_script(() => {
    executor.suspend(() => window.close());
  }));
  const url =
      `${
          get_host_info()
              .HTTPS_REMOTE_ORIGIN}/common/dispatcher/remote-executor.html` +
      `?uuid=${uuid}&pipe=header(Cross-Origin-Opener-Policy,same-origin)`;

  await test_driver.bless('window.open noopener');
  const popup = window.open(url, '', 'popup,alwaysOnTop=true,noopener');
  assert_equals(popup, null, 'window.open with noopener should return null');

  const alwaysOnTopPopup =
      await remoteCtx.execute_script(() => window.alwaysOnTopPopup);
  assert_true(
      alwaysOnTopPopup,
      'alwaysOnTopPopup should be true for cross-origin COOP noopener popup');
}, 'alwaysOnTopPopup is true for cross-origin COOP popup opened with noopener');
