// META: title=DedicatedWorker in SharedWorker: in-flight script fetch cancellation and handoff
// META: spec=https://html.spec.whatwg.org/multipage/workers.html#dom-worker
// META: spec=https://html.spec.whatwg.org/multipage/workers.html#run-a-worker
// META: spec=https://html.spec.whatwg.org/multipage/workers.html#terminate-a-worker
// META: spec=https://html.spec.whatwg.org/multipage/workers.html#the-worker's-lifetime
// META: script=/common/utils.js
// META: script=support/dedicated-worker-in-shared-worker/test-helpers.js
// META: timeout=long

'use strict';

// Spec: https://html.spec.whatwg.org/multipage/workers.html#terminate-a-worker
promise_test(async t => {
  const name = token();
  const bcName = `bc_${token()}`;
  const lockName = `lock_${token()}`;
  const reqKey = token();
  const relKey = token();
  t.add_cleanup(() => releaseControllableRequest(relKey));

  let childStarted = false;
  const bc = new BroadcastChannel(bcName);
  t.add_cleanup(() => bc.close());
  bc.onmessage = () => {
    childStarted = true;
  };

  const frame = await createIframe(t);
  const sw = connectSharedWorker(t, frame.contentWindow, name);
  const scriptUrl = `${CONTROLLABLE_URL}?reqKey=${reqKey}&relKey=${
      relKey}&bcName=${bcName}&lockName=${lockName}`;

  const startRes = await sendCommand(sw, {cmd: 'spawn', url: scriptUrl});
  assert_true(startRes.spawned, startRes.error);

  await waitForControllableRequest(t, reqKey);

  const termRes = await sendCommand(sw, {cmd: 'terminate'});
  assert_true(termRes.terminated, termRes.error);

  await releaseControllableRequest(relKey);
  await new Promise(r => t.step_timeout(r, 300));

  assert_false(childStarted, 'Terminated in-flight child must not execute');
  await assertLockNotHeld(lockName);

  const ensureRes = await sendCommand(sw, {cmd: 'spawn'});
  assert_true(ensureRes.spawned, ensureRes.error);
  const ping =
      await sendCommand(sw, {cmd: 'send', payload: {cmd: 'ping', value: 'ok'}});
  assert_true(ping.ok, ping.error);
  assert_equals(ping.value, 'ok', ping.error);
}, 'In-flight child script fetch cancelled by child.terminate() does not execute');

// Spec: https://html.spec.whatwg.org/multipage/workers.html#terminate-a-worker
promise_test(async t => {
  const name = token();
  const bcName = `bc_${token()}`;
  const lockName = `lock_${token()}`;
  const reqKey = token();
  const relKey = token();
  t.add_cleanup(() => releaseControllableRequest(relKey));

  let childStarted = false;
  const bc = new BroadcastChannel(bcName);
  t.add_cleanup(() => bc.close());
  bc.onmessage = () => {
    childStarted = true;
  };

  const frame = await createIframe(t);
  const sw = connectSharedWorker(t, frame.contentWindow, name);
  const scriptUrl = `${CONTROLLABLE_URL}?reqKey=${reqKey}&relKey=${
      relKey}&bcName=${bcName}&lockName=${lockName}`;

  const res = await sendCommand(
      sw, {cmd: 'spawn', url: scriptUrl, terminateImmediately: true});
  assert_true(res.terminatedImmediately, res.error);

  // Synchronous terminate() may abort before any HTTP request reaches the
  // server, so do not wait on reqKey; release relKey in case a fetch started.
  await releaseControllableRequest(relKey);
  await new Promise(r => t.step_timeout(r, 300));

  assert_false(childStarted, 'Synchronously terminated child must not execute');
  await assertLockNotHeld(lockName);
}, 'Synchronously terminating child right after new Worker() prevents execution');

// Spec:
// https://html.spec.whatwg.org/multipage/workers.html#close-a-worker
// https://html.spec.whatwg.org/multipage/workers.html#dom-sharedworkerglobalscope-close
promise_test(async t => {
  const name = token();
  const bcName = `bc_${token()}`;
  const lockName = `lock_${token()}`;
  const swLockName = `sw_lock_${token()}`;
  const reqKey = token();
  const relKey = token();
  t.add_cleanup(() => releaseControllableRequest(relKey));

  let childStarted = false;
  const bc = new BroadcastChannel(bcName);
  t.add_cleanup(() => bc.close());
  bc.onmessage = () => {
    childStarted = true;
  };

  const frame = await createIframe(t);
  const sw = connectSharedWorker(t, frame.contentWindow, name);
  const scriptUrl = `${CONTROLLABLE_URL}?reqKey=${reqKey}&relKey=${
      relKey}&bcName=${bcName}&lockName=${lockName}`;

  const startRes = await sendCommand(sw, {cmd: 'spawn', url: scriptUrl});
  assert_true(startRes.spawned, startRes.error);
  const swLockRes = await sendCommand(sw, {
    cmd: 'request-lock',
    lockName: swLockName,
    mode: 'shared',
    holdForever: true,
  });
  assert_true(swLockRes.acquired, swLockRes.error);
  await assertLockHeld(swLockName);
  await waitForControllableRequest(t, reqKey);

  const closeRes = await sendCommand(sw, {cmd: 'close-self'});
  assert_true(closeRes.closing, closeRes.error);
  await acquireExclusiveLock(swLockName);

  await releaseControllableRequest(relKey);
  await new Promise(r => t.step_timeout(r, 300));

  assert_false(childStarted,
               'Child must not execute after SharedWorker self.close()');
  await assertLockNotHeld(lockName);
}, 'In-flight child script fetch cancelled by SharedWorker self.close() does not execute');

// Spec:
// https://html.spec.whatwg.org/multipage/workers.html#the-worker's-lifetime
promise_test(async t => {
  const name = token();
  const bcName = `bc_${token()}`;
  const lockName = `lock_${token()}`;
  const swLockName = `sw_lock_${token()}`;
  const reqKey = token();
  const relKey = token();
  t.add_cleanup(() => releaseControllableRequest(relKey));

  let childStarted = false;
  const bc = new BroadcastChannel(bcName);
  t.add_cleanup(() => bc.close());
  bc.onmessage = () => {
    childStarted = true;
  };

  const frame = await createIframe(t);
  const sw = connectSharedWorker(t, frame.contentWindow, name);
  const scriptUrl = `${CONTROLLABLE_URL}?reqKey=${reqKey}&relKey=${
      relKey}&bcName=${bcName}&lockName=${lockName}`;

  const startRes = await sendCommand(sw, {cmd: 'spawn', url: scriptUrl});
  assert_true(startRes.spawned, startRes.error);
  const swLockRes = await sendCommand(sw, {
    cmd: 'request-lock',
    lockName: swLockName,
    mode: 'shared',
    holdForever: true,
  });
  assert_true(swLockRes.acquired, swLockRes.error);
  await assertLockHeld(swLockName);
  await waitForControllableRequest(t, reqKey);

  frame.remove();
  await acquireExclusiveLock(swLockName);

  await releaseControllableRequest(relKey);
  await new Promise(r => t.step_timeout(r, 300));

  assert_false(childStarted,
               'Child must not execute after sole client disconnects');
  await assertLockNotHeld(lockName);
}, 'In-flight child script fetch cancelled when sole client disconnects');

// Spec:
// https://html.spec.whatwg.org/multipage/workers.html#the-worker's-lifetime
promise_test(async t => {
  const name = token();
  const frame1Lock = `frame1_lock_${token()}`;
  const reqKey = token();
  const relKey = token();
  t.add_cleanup(() => releaseControllableRequest(relKey));

  const frame1 = await createIframe(t);
  const sw1 = connectSharedWorker(t, frame1.contentWindow, name);
  const scriptUrl =
      `${CONTROLLABLE_URL}?reqKey=${reqKey}&relKey=${relKey}&tag=handoff`;

  const startRes = await sendCommand(sw1, {
    cmd: 'spawn',
    url: scriptUrl,
    earlyMessages: ['first', 'second'],
  });
  assert_true(startRes.spawned, startRes.error);
  await new Promise((resolve, reject) => {
    frame1.contentWindow.navigator.locks
        .request(frame1Lock, {mode: 'shared'},
                 () => {
                   resolve();
                   return new frame1.contentWindow.Promise(() => {});
                 })
        .catch(reject);
  });
  await assertLockHeld(frame1Lock);
  await waitForControllableRequest(t, reqKey);

  const frame2 = await createIframe(t);
  const sw2 = connectSharedWorker(t, frame2.contentWindow, name);
  const info = await sendCommand(sw2, {cmd: 'get-instance-id'});
  assert_equals(info.instanceId, startRes.instanceId,
                'Second client connects to the same SharedWorker instance');
  assert_true(info.hasDefaultChild, 'Second client sees the same SharedWorker');

  frame1.remove();
  await acquireExclusiveLock(frame1Lock);

  const infoAfter = await sendCommand(sw2, {cmd: 'get-instance-id'});
  assert_equals(infoAfter.instanceId, startRes.instanceId,
                'SharedWorker instance persists after creator disconnects');
  assert_true(infoAfter.hasDefaultChild,
              'In-flight child remains tracked after creator disconnects');

  await releaseControllableRequest(relKey);

  const reply = await sendCommand(
      sw2, {cmd: 'send', raw: true, payload: 'ping-after-handoff'});
  assert_equals(reply.tag, 'handoff', reply.error);
  assert_equals(reply.echo, 'ping-after-handoff', reply.error);
  assert_array_equals(reply.earlyLog, ['first', 'second']);
}, 'In-flight child script fetch completes for surviving client after creator client disconnects');
