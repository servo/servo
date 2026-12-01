// META: title=Ensure multiple fetch do not crash the browser.

async_test(function(t) {
  onload = t.step_func(function() {
    const requestCount = 5000;
    let remaining = requestCount;
    let failures = 0;

    function requestSettled(event) {
      if (event.type === 'error') {
        // We cannot abort early here.
        // Need to wait all requests finish to not leak.
        failures++;
      }
      if (--remaining > 0) {
        return;
      }

      assert_equals(failures, 0, 'requests failed');
      t.done();
    }

    for (let i = 0; i < requestCount; i++) {
      const xhr = new XMLHttpRequest();
      // Fewer workload than '/' which lists directory.
      xhr.open('GET', '/common/blank.html?i=' + i, true);
      xhr.onload = t.step_func(requestSettled);
      xhr.onerror = t.step_func(requestSettled);
      xhr.send();
    }
  });
});
