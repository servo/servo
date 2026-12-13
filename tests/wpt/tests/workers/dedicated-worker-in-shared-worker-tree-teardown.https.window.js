// META: title=DedicatedWorker in SharedWorker: tree teardown and busy-loop termination
// META: spec=https://html.spec.whatwg.org/multipage/workers.html#the-worker's-lifetime
// META: spec=https://html.spec.whatwg.org/multipage/workers.html#terminate-a-worker
// META: spec=https://html.spec.whatwg.org/multipage/workers.html#close-a-worker
// META: spec=https://html.spec.whatwg.org/multipage/workers.html#dom-dedicatedworkerglobalscope-close
// META: spec=https://html.spec.whatwg.org/multipage/workers.html#dom-sharedworkerglobalscope-close
// META: spec=https://w3c.github.io/web-locks/#termination
// META: script=/common/utils.js
// META: script=support/dedicated-worker-in-shared-worker/test-helpers.js
// META: timeout=long

'use strict';

async function setupThreeLevelTree(t) {
  const name = token();
  const childLock = `child_lock_${token()}`;
  const grandLock = `grand_lock_${token()}`;

  const frame = await createIframe(t);
  const sw = connectSharedWorker(t, frame.contentWindow, name);

  const startRes = await sendCommand(sw, {cmd: 'spawn'});
  assert_true(startRes.spawned, startRes.error);

  const childLockRes = await sendCommand(sw, {
    cmd: 'send',
    payload: {
      cmd: 'request-lock',
      lockName: childLock,
      mode: 'shared',
      holdForever: true,
    },
  });
  assert_true(childLockRes.acquired, childLockRes.error);

  const grandSpawn =
      await sendCommand(sw, {cmd: 'send', payload: {cmd: 'spawn-grandchild'}});
  assert_true(grandSpawn.spawned, grandSpawn.error);

  const grandLockRes = await sendCommand(sw, {
    cmd: 'send',
    payload: {
      cmd: 'grandchild-send',
      payload: {
        cmd: 'request-lock',
        lockName: grandLock,
        mode: 'shared',
        holdForever: true,
      },
    },
  });
  assert_true(grandLockRes.acquired, grandLockRes.error);

  await assertLockHeld(childLock);
  await assertLockHeld(grandLock);

  return {frame, sw, childLock, grandLock};
}

// ---------------------------------------------------------------------------
// 1. Cascade teardown across 3-level tree (SharedWorker -> Child -> Grandchild)
// Spec:
// https://html.spec.whatwg.org/multipage/workers.html#the-worker's-lifetime
// https://html.spec.whatwg.org/multipage/workers.html#terminate-a-worker
// https://w3c.github.io/web-locks/#termination
// ---------------------------------------------------------------------------

for (const stopMode of ['shared-worker-close', 'child-terminate',
                        'last-client-disconnect']) {
  promise_test(
      async t => {
        const {frame, sw, childLock, grandLock} = await setupThreeLevelTree(t);

        if (stopMode === 'shared-worker-close') {
          const closeRes = await sendCommand(sw, {cmd: 'close-self'});
          assert_true(closeRes.closing, closeRes.error);
        } else if (stopMode === 'child-terminate') {
          const termRes = await sendCommand(sw, {cmd: 'terminate'});
          assert_true(termRes.terminated, termRes.error);
        } else {
          frame.remove();
        }

        await acquireExclusiveLock(childLock);
        await acquireExclusiveLock(grandLock);

        if (stopMode === 'child-terminate') {
          const restartRes = await sendCommand(sw, {cmd: 'spawn'});
          assert_true(restartRes.spawned, restartRes.error);
          const ping = await sendCommand(
              sw, {cmd: 'send', payload: {cmd: 'ping', value: 'replacement'}});
          assert_equals(ping.value, 'replacement', ping.error);
        }
      },
      `3-level tree teardown (${
          stopMode}) terminates child and grandchild and releases locks`);
}

// Spec:
// https://html.spec.whatwg.org/multipage/workers.html#close-a-worker
// https://html.spec.whatwg.org/multipage/workers.html#dom-dedicatedworkerglobalscope-close
promise_test(async t => {
  const {sw, childLock, grandLock} = await setupThreeLevelTree(t);

  const closeRes =
      await sendCommand(sw, {cmd: 'send', payload: {cmd: 'close-self'}});
  assert_true(closeRes.closing, closeRes.error);

  await acquireExclusiveLock(childLock);
  await acquireExclusiveLock(grandLock);

  const recreateRes = await sendCommand(sw, {cmd: 'spawn', recreate: true});
  assert_true(recreateRes.spawned, recreateRes.error);
  const ping = await sendCommand(
      sw, {cmd: 'send', payload: {cmd: 'ping', value: 'after-self-close'}});
  assert_equals(ping.value, 'after-self-close', ping.error);
}, 'Child dedicated worker calling self.close() terminates grandchild and releases locks without terminating SharedWorker');

// ---------------------------------------------------------------------------
// 2. Busy-looping child termination via Worker.prototype.terminate()
// Spec: https://html.spec.whatwg.org/multipage/workers.html#terminate-a-worker
// ---------------------------------------------------------------------------

promise_test(async t => {
  const name = token();
  const lockName = `busy_lock_${token()}`;

  const frame = await createIframe(t);
  const sw = connectSharedWorker(t, frame.contentWindow, name);

  const startRes = await sendCommand(sw, {cmd: 'spawn'});
  assert_true(startRes.spawned, startRes.error);

  const holdRes = await sendCommand(sw, {
    cmd: 'send',
    payload: {
      cmd: 'request-lock',
      lockName,
      mode: 'shared',
      holdForever: true,
      busyLoop: true,
    },
  });
  assert_true(holdRes.acquired, holdRes.error);

  await assertLockHeld(lockName);

  const termRes = await sendCommand(sw, {cmd: 'terminate'});
  assert_true(termRes.terminated, termRes.error);

  await acquireExclusiveLock(lockName);

  const restartRes = await sendCommand(sw, {cmd: 'spawn'});
  assert_true(restartRes.spawned, restartRes.error);
  const ping = await sendCommand(
      sw, {cmd: 'send', payload: {cmd: 'ping', value: 'after-busy'}});
  assert_equals(ping.value, 'after-busy', ping.error);
}, 'Busy-looping child dedicated worker is forcibly terminated on child-terminate');
