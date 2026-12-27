'use strict';

let nextBackgroundFetchId = 0;
let activeServiceWorker = null;

function loadScript(path) {
  let script = document.createElement('script');
  let promise = new Promise(resolve => script.onload = resolve);
  script.src = path;
  script.async = false;
  document.head.appendChild(script);
  return promise;
}

// Waits for a single message received from a registered Service Worker.
// Call this before triggering the action that causes the Service Worker to
// post a message so the listener is registered before the message arrives.
function getMessageFromServiceWorker(test,
                                     serviceWorker = activeServiceWorker) {
  return new Promise(resolve => {
    function listener(event) {
      if (serviceWorker && event.source !== serviceWorker) {
        return;
      }
      navigator.serviceWorker.removeEventListener('message', listener);
      resolve(event.data);
    }

    navigator.serviceWorker.addEventListener('message', listener);
    if (test) {
      test.add_cleanup(() => {
        navigator.serviceWorker.removeEventListener('message', listener);
      });
    }
  });
}

// Registers the |name| instrumentation Service Worker located at "service_workers/"
// with a scope unique to the test page that's running, and waits for it to be
// activated. The Service Worker will be unregistered automatically.
//
// Depends on /service-workers/service-worker/resources/test-helpers.sub.js
async function registerAndActivateServiceWorker(test, name) {
  const script = `service_workers/${name}`;
  const scope = 'service_workers/scope' + location.pathname;

  let serviceWorkerRegistration =
      await service_worker_unregister_and_register(test, script, scope);

  test.add_cleanup(() => serviceWorkerRegistration.unregister());

  await wait_for_state(test, serviceWorkerRegistration.installing, 'activated');
  return serviceWorkerRegistration;
}

// Creates a Promise test for |func| given the |description|. The |func| will be
// executed with the `backgroundFetch` object of an activated Service Worker
// Registration.
// |workerName| is the name of the service worker file in the service_workers
// directory to register.
function backgroundFetchTest(func, description, workerName = 'sw.js') {
  promise_test(async t => {
    if (typeof test_driver === 'undefined') {
      await loadScript('/resources/testdriver.js');
      await loadScript('/resources/testdriver-vendor.js');
    }

    await test_driver.set_permission({name: 'background-fetch'}, 'granted');

    const serviceWorkerRegistration =
        await registerAndActivateServiceWorker(t, workerName);
    activeServiceWorker = serviceWorkerRegistration.active;
    try {
      const readyPromise =
          getMessageFromServiceWorker(t, serviceWorkerRegistration.active);
      serviceWorkerRegistration.active.postMessage(null);

      assert_equals(await readyPromise, 'ready');

      return await func(t, serviceWorkerRegistration.backgroundFetch);
    } finally {
      activeServiceWorker = null;
      const ids = await serviceWorkerRegistration.backgroundFetch.getIds();
      await Promise.all(ids.map(async id => {
        const registration =
            await serviceWorkerRegistration.backgroundFetch.get(id);
        if (registration) {
          await registration.abort();
        }
      }));
    }
  }, description);
}

// Returns a Background Fetch ID that's unique for the current page.
function uniqueId() {
  return 'id' + nextBackgroundFetchId++;
}
