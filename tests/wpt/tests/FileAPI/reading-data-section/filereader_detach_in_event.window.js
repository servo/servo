// META: title=FileAPI Test: detaching iframe during FileReader events

for (const eventName of ['loadstart', 'progress']) {
  promise_test(t => {
    const iframe = document.createElement('iframe');
    document.body.appendChild(iframe);
    t.add_cleanup(() => iframe.remove());

    const reader = new iframe.contentWindow.FileReader();
    return new Promise(resolve => {
      reader.addEventListener(eventName, t.step_func(() => {
        iframe.remove();
        t.step_timeout(resolve, 0);
      }));
      reader.addEventListener('load', t.unreached_func('load should not fire'));
      reader.addEventListener('error',
                              t.unreached_func('error should not fire'));

      reader.readAsText(
          new iframe.contentWindow.Blob([`test detach in ${eventName}`]));
    });
  }, `Detaching iframe synchronously in ${eventName} does not crash`);
}
