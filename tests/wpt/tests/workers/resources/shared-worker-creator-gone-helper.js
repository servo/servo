'use strict';

// Helpers for tests of a shared worker whose creator is gone. The worker is
// created by a popup, which then closes. With extendedLifetime, the worker
// keeps running without any document; otherwise, the test document keeps it
// alive.
//
// Needs /common/utils.js and /common/dispatcher/dispatcher.js.

// Whether the test runs with extendedLifetime, from its variant.
const extendedLifetime =
    new URL(location).searchParams.get('extendedLifetime') === 'true';
const variant = extendedLifetime ? 'with extendedLifetime' :
                                   'kept alive by another document';

/**
 * Connects to a SharedWorker and performs a single request.
 * Used both in this document and in the popup via execute_script.
 */
const connectAndRequest = async (url, options, request) => {
  const worker = new SharedWorker(url, options);
  worker.port.start();
  return new Promise(resolve => {
    const listener = event => {
      if (event.data.reqid === request.reqid) {
        worker.port.removeEventListener('message', listener);
        resolve(event.data);
      }
    };
    worker.port.addEventListener('message', listener);
    worker.port.postMessage(request);
  });
};

/**
 * Returns a function that sends a request to a shared worker whose creator is
 * gone. `requestsFromCreator` are sent by the popup before it closes.
 */
async function sharedWorkerWithoutCreator(t, requestsFromCreator = []) {
  const url = `/workers/resources/shared-worker-creator-gone.js?${token()}`;
  const options = {extendedLifetime};
  const request = r =>
      connectAndRequest(url, options, Object.assign({reqid: token()}, r));

  const ctx = new RemoteContext(token());
  const popup = window.open(remoteExecutorUrl(ctx.context_id));
  t.add_cleanup(() => popup.close());
  for (const r of [{op: 'ping'}, ...requestsFromCreator]) {
    const response = await ctx.execute_script(
        connectAndRequest, [url, options, Object.assign({reqid: token()}, r)]);
    assert_equals(response.status, 'OK', `${r.op} from the creator`);
  }

  if (!extendedLifetime) {
    const response = await request({op: 'ping'});
    assert_equals(response.status, 'OK', 'this document keeps the worker alive');
  }

  popup.close();
  // Wait to ensure the creator is gone before the worker is used again.
  await new Promise(resolve => t.step_timeout(resolve, 1000));
  return request;
}
