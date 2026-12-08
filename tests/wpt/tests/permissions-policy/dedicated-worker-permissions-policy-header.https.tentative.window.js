// META: title=Permissions Policy for Dedicated Workers: Permissions-Policy header
// META: script=/common/dispatcher/dispatcher.js
// META: script=/common/utils.js

function createWorkerBlobUrl(code) {
  const blob = new Blob([code], {type: 'application/javascript'});
  return URL.createObjectURL(blob);
}

function createRemoteWorker(t, pipe) {
  const uuid = token();
  const worker = new Worker(
      `/common/dispatcher/remote-executor-worker.js?uuid=${uuid}&pipe=${pipe}`);
  t.add_cleanup(() => worker.terminate());
  return new RemoteContext(uuid);
}

function nestedWorkerOutcome(remoteWorker, childUrl, options) {
  return remoteWorker.execute_script((url, opts) => new Promise(resolve => {
                                       const child = new Worker(url, opts);
                                       child.onerror = err => {
                                         resolve('error');
                                       };
                                       child.onmessage = msg => {
                                         child.terminate();
                                         resolve(msg.data);
                                       };
                                     }),
                                     [childUrl, options]);
}

promise_test(
    async t => {
      const childUrl = createWorkerBlobUrl(`postMessage('running');`);
      t.add_cleanup(() => URL.revokeObjectURL(childUrl));
      const remoteWorker =
          createRemoteWorker(t, 'header(Permissions-Policy,usb=\\(\\))');
      assert_equals(
          await nestedWorkerOutcome(remoteWorker, childUrl, {allow: 'usb'}),
          'error');
    },
    'Nested DedicatedWorker cannot be created with \'allow\' for a feature ' +
        'disabled by the parent worker\'s Permissions-Policy header');

promise_test(
    async t => {
      const childUrl = createWorkerBlobUrl(`postMessage('running');`);
      t.add_cleanup(() => URL.revokeObjectURL(childUrl));
      const remoteWorker =
          createRemoteWorker(t, 'header(Permissions-Policy,usb=\\(\\))');
      assert_equals(
          await nestedWorkerOutcome(remoteWorker, childUrl, {allow: 'serial'}),
          'running');
    },
    'Nested DedicatedWorker can be created with \'allow\' for a feature ' +
        'not disabled by the parent worker\'s Permissions-Policy header');
