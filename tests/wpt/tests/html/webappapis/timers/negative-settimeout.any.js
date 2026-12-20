setup({ single_test: true });
setTimeout(() => {
  clearTimeout(failureTimer);
  done();
}, -100);
const failureTimer = setTimeout(assert_unreached, 10);
