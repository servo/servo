// META: script=/resources/testdriver.js
// META: script=/resources/testdriver-actions.js
// META: script=/resources/testdriver-vendor.js
// META: timeout=long

promise_test(async t => {
  t.add_cleanup(() => document.exitFullscreen().catch(() => {}));

  // Session 1: request keyboard lock, then leave fullscreen.
  await test_driver.bless("requestFullscreen", () => document.body.requestFullscreen({ keyboardLock: "browser" }));
  assert_equals(document.fullscreenElement, document.body, "fullscreen should activate");
  await document.exitFullscreen();
  assert_equals(document.fullscreenElement, null, "fullscreen should deactivate");

  // Session 2: no keyboard lock was requested, so a single Escape press must exit.
  const video = document.createElement("video");
  document.body.appendChild(video);
  await test_driver.bless("requestFullscreen", () => video.requestFullscreen());
  assert_equals(document.fullscreenElement, video, "fullscreen should activate");

  await test_driver.send_keys(document.body, '\uE00C');
  await new Promise(r => t.step_timeout(r, 2000));
  assert_equals(document.fullscreenElement, null, "fullscreen should deactivate");
}, "Keyboard lock requested by one fullscreen session should not apply to a later session");
