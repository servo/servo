// META: title=DedicatedWorker in SharedWorker: reconnect, MessagePort transfer, concurrency, and blob URLs
// META: spec=https://html.spec.whatwg.org/multipage/workers.html#dom-sharedworker
// META: spec=https://html.spec.whatwg.org/multipage/workers.html#dedicated-workers-and-the-worker-interface
// META: spec=https://html.spec.whatwg.org/multipage/web-messaging.html#message-ports
// META: spec=https://w3c.github.io/FileAPI/#dfn-revokeObjectURL
// META: script=/common/utils.js
// META: script=support/dedicated-worker-in-shared-worker/test-helpers.js
// META: timeout=long

'use strict';

function waitForPortMessage(port) {
  return new Promise((resolve, reject) => {
    const cleanup = () => {
      port.onmessage = null;
      port.onmessageerror = null;
    };
    port.onmessage = e => {
      cleanup();
      resolve(e.data);
    };
    port.onmessageerror = () => {
      cleanup();
      reject(new Error('MessagePort deserialization error'));
    };
  });
}

// Spec: https://html.spec.whatwg.org/multipage/workers.html#dom-sharedworker
promise_test(async t => {
  const name = token();
  const lockName = `reconnect_lock_${token()}`;

  const frame1 = await createIframe(t);
  const sw1 = connectSharedWorker(t, frame1.contentWindow, name);
  const startRes = await sendCommand(sw1, {cmd: 'spawn'});
  assert_true(startRes.spawned, startRes.error);
  const firstPing = await sendCommand(
      sw1, {cmd: 'send', payload: {cmd: 'ping', value: 'initial'}});
  assert_true(firstPing.ok, firstPing.error);
  assert_equals(firstPing.count, 1, firstPing.error);
  const holdRes = await sendCommand(sw1, {
    cmd: 'send',
    payload: {cmd: 'request-lock', lockName, mode: 'shared', holdForever: true},
  });
  assert_true(holdRes.acquired, holdRes.error);
  await assertLockHeld(lockName);

  const frame2 = await createIframe(t);
  frame1.remove();
  const sw2 = connectSharedWorker(t, frame2.contentWindow, name);

  const info = await sendCommand(sw2, {cmd: 'get-instance-id'});
  let finalLockName = lockName;
  if (info.instanceId === startRes.instanceId) {
    assert_true(info.hasDefaultChild,
                'Surviving SharedWorker must retain its child worker');
    await assertLockHeld(lockName);
    const ping = await sendCommand(
        sw2, {cmd: 'send', payload: {cmd: 'ping', value: 'reconnected'}});
    assert_true(ping.ok, ping.error);
    assert_equals(ping.value, 'reconnected', ping.error);
    assert_equals(ping.count, 2, 'Surviving child must preserve state');
  } else {
    assert_false(info.hasDefaultChild,
                 'Recreated SharedWorker must start without prior child');
    await acquireExclusiveLock(lockName);
    const ensureRes = await sendCommand(sw2, {cmd: 'spawn'});
    assert_true(ensureRes.spawned, ensureRes.error);
    finalLockName = `reconnect_lock2_${token()}`;
    const holdRes2 = await sendCommand(sw2, {
      cmd: 'send',
      payload: {
        cmd: 'request-lock',
        lockName: finalLockName,
        mode: 'shared',
        holdForever: true,
      },
    });
    assert_true(holdRes2.acquired, holdRes2.error);
    await assertLockHeld(finalLockName);
    const ping = await sendCommand(
        sw2, {cmd: 'send', payload: {cmd: 'ping', value: 'reconnected'}});
    assert_true(ping.ok, ping.error);
    assert_equals(ping.value, 'reconnected', ping.error);
    assert_equals(ping.count, 1, 'Fresh child starts with count 1');
  }

  frame2.remove();
  await acquireExclusiveLock(finalLockName);
}, 'Rapid last-client disconnect and immediate reconnect leaves child worker consistent');

// Spec: https://html.spec.whatwg.org/multipage/web-messaging.html#message-ports
promise_test(async t => {
  const name = token();
  const frame1Lock = `frame1_lock_${token()}`;
  const reqKey = token();
  const relKey = token();
  t.add_cleanup(() => releaseControllableRequest(relKey));

  const frame1 = await createIframe(t);
  const sw1 = connectSharedWorker(t, frame1.contentWindow, name);

  const {port1: directPort, port2: portForChild} = new MessageChannel();
  t.add_cleanup(() => directPort.close());

  const scriptUrl =
      `${CONTROLLABLE_URL}?reqKey=${reqKey}&relKey=${relKey}&tag=direct-port`;
  const startRes = await sendCommand(sw1, {
    cmd: 'spawn',
    url: scriptUrl,
    earlyMessages: ['alpha', 'beta'],
  },
                                     [portForChild]);
  assert_true(startRes.spawned, startRes.error);
  await holdWindowLock(frame1.contentWindow, frame1Lock);

  const frame2 = await createIframe(t);
  const sw2 = connectSharedWorker(t, frame2.contentWindow, name);
  const info = await sendCommand(sw2, {cmd: 'get-instance-id'});
  assert_equals(info.instanceId, startRes.instanceId,
                'Second client connects to the same SharedWorker instance');
  assert_true(info.hasDefaultChild, 'Second client sees the same SharedWorker');

  await waitForControllableRequest(t, reqKey);
  const readyPromise = waitForPortMessage(directPort);
  await releaseControllableRequest(relKey);

  const readyMsg = await readyPromise;
  assert_true(readyMsg.ready);
  assert_array_equals(readyMsg.earlyLog, ['alpha', 'beta']);

  await new Promise((resolve, reject) => {
    frame1.onload = resolve;
    frame1.onerror = () =>
        reject(new Error('Failed to navigate creator iframe'));
    frame1.src = '/common/blank.html?navigated';
  });
  await acquireExclusiveLock(frame1Lock);

  const infoAfter = await sendCommand(sw2, {cmd: 'get-instance-id'});
  assert_equals(infoAfter.instanceId, startRes.instanceId,
                'SharedWorker instance persists after creator navigation');
  assert_true(infoAfter.hasDefaultChild,
              'Child worker remains tracked after creator navigation');

  const directReplyPromise = waitForPortMessage(directPort);
  directPort.postMessage('direct-hello');
  const directReply = await directReplyPromise;
  assert_equals(directReply.echo, 'direct-hello');
  assert_equals(directReply.count, 1);
}, 'Transferred MessagePort to slow child DW preserves early messages and survives creator navigation');

// Spec:
// https://html.spec.whatwg.org/multipage/workers.html#dedicated-workers-and-the-worker-interface
promise_test(async t => {
  const name = token();
  const frame = await createIframe(t);
  const sw = connectSharedWorker(t, frame.contentWindow, name);
  const keys = Array.from({length: 5}, (_, i) => `sibling_${i}`);
  const childLocks = keys.map(key => `child_lock_${key}_${token()}`);
  const grandLocks = keys.map(key => `grand_lock_${key}_${token()}`);

  const startResults =
      await Promise.all(keys.map(key => sendCommand(sw, {cmd: 'spawn', key})));
  for (const r of startResults) {
    assert_true(r.spawned, r.error);
  }

  const childLockResults =
      await Promise.all(keys.map((key, i) => sendCommand(sw, {
                                   cmd: 'send',
                                   key,
                                   payload: {
                                     cmd: 'request-lock',
                                     lockName: childLocks[i],
                                     mode: 'shared',
                                     holdForever: true,
                                   },
                                 })));
  for (const r of childLockResults) {
    assert_true(r.acquired, r.error);
  }

  const grandResults = await Promise.all(keys.map(
      key => sendCommand(
          sw, {cmd: 'send', key, payload: {cmd: 'spawn-grandchild'}})));
  for (const r of grandResults) {
    assert_true(r.spawned, r.error);
  }

  const grandLockResults =
      await Promise.all(keys.map((key, i) => sendCommand(sw, {
                                   cmd: 'send',
                                   key,
                                   payload: {
                                     cmd: 'grandchild-send',
                                     payload: {
                                       cmd: 'request-lock',
                                       lockName: grandLocks[i],
                                       mode: 'shared',
                                       holdForever: true,
                                     },
                                   },
                                 })));
  for (const r of grandLockResults) {
    assert_true(r.acquired, r.error);
  }

  await Promise.all([
    ...childLocks.map(lock => assertLockHeld(lock)),
    ...grandLocks.map(lock => assertLockHeld(lock)),
  ]);

  const pingResults = await Promise.all(keys.map(
      (key, i) => sendCommand(sw, {
        cmd: 'send',
        key,
        payload: {cmd: 'grandchild-send', payload: {cmd: 'ping', value: i}},
      })));
  pingResults.forEach((r, i) => {
    assert_equals(r.value, i, r.error);
    assert_equals(r.count, 1, r.error);
  });

  const termResults = await Promise.all(
      keys.filter((_, i) => i % 2 === 1)
          .map(key => sendCommand(sw, {cmd: 'terminate', key})));
  for (const r of termResults) {
    assert_true(r.terminated, r.error);
  }

  await Promise.all(keys.flatMap((_, i) => i % 2 === 1 ?
                                     [
                                       acquireExclusiveLock(childLocks[i]),
                                       acquireExclusiveLock(grandLocks[i]),
                                     ] :
                                     []));
  await Promise.all(keys.flatMap(
      (_, i) => i % 2 === 0 ?
          [assertLockHeld(childLocks[i]), assertLockHeld(grandLocks[i])] :
          []));

  const survivingPings = await Promise.all(
      keys.filter((_, i) => i % 2 === 0)
          .map((key, idx) => sendCommand(sw, {
                 cmd: 'send',
                 key,
                 payload: {
                   cmd: 'grandchild-send',
                   payload: {cmd: 'ping', value: `alive_${idx}`},
                 },
               })));
  survivingPings.forEach((r, idx) => {
    assert_equals(r.value, `alive_${idx}`, r.error);
    assert_equals(r.count, 2, r.error);
  });
}, 'Concurrent sibling and grandchild dedicated workers operate independently');

// Spec:
//   - https://w3c.github.io/FileAPI/#dfn-revokeObjectURL
//   - https://html.spec.whatwg.org/multipage/workers.html#run-a-worker
for (const type of ['classic', 'module']) {
  promise_test(
      async t => {
        const sw = connectAutoCloseSharedWorker(t);
        const childCode = `
      self.onmessage = (e) => {
        const replyPort = e.ports[0];
        const grandCode = "const grandType = this === undefined ? 'module' : 'classic'; self.onmessage = (ge) => self.postMessage({grand: true, grandType, echo: ge.data});";
        const grandUrl = URL.createObjectURL(new Blob([grandCode], {type: 'text/javascript'}));
        const grand = new Worker(grandUrl, {type: e.data.type});
        URL.revokeObjectURL(grandUrl);
        grand.onmessage = (ge) => {
          replyPort.postMessage({
            childType: this === undefined ? 'module' : 'classic',
            ...ge.data,
          });
          replyPort.close();
        };
        grand.onerror = (ge) => {
          ge.preventDefault();
          replyPort.postMessage({error: ge.message || 'grand blob error'});
          replyPort.close();
        };
        grand.postMessage(e.data.value);
      };
    `;
        const spawn =
            await sendCommand(sw, {cmd: 'spawn', blobCode: childCode, type});
        assert_true(spawn.spawned, spawn.error);

        const res = await sendCommand(
            sw, {cmd: 'send', payload: {type, value: `blob-${type}`}});
        assert_false('error' in res, res.error);
        assert_equals(res.childType, type);
        assert_equals(res.grandType, type);
        assert_true(res.grand);
        assert_equals(res.echo, `blob-${type}`);
      },
      `SharedWorker ${
          type} blob: child and grandchild survive synchronous URL.revokeObjectURL()`);
}

// Spec: https://w3c.github.io/FileAPI/#lifetime
promise_test(async t => {
  const name = token();
  const frame1Lock = `frame1_lock_${token()}`;
  const frame1 = await createIframe(t);
  const blobUrl =
      frame1.contentWindow.URL.createObjectURL(new frame1.contentWindow.Blob(
          [
            `let c = 0; self.onmessage = (e) => self.postMessage({echo: e.data, c: ++c});`
          ],
          {type: 'text/javascript'}));

  const sw1 = connectSharedWorker(t, frame1.contentWindow, name);
  const startRes = await sendCommand(sw1, {cmd: 'spawn', url: blobUrl});
  assert_true(startRes.spawned, startRes.error);

  const frame2 = await createIframe(t);
  const sw2 = connectSharedWorker(t, frame2.contentWindow, name);
  const infoBefore = await sendCommand(sw2, {cmd: 'get-instance-id'});
  assert_equals(infoBefore.instanceId, startRes.instanceId,
                'Second client connects to the same SharedWorker instance');
  assert_true(infoBefore.hasDefaultChild,
              'Second client sees the same SharedWorker');

  await holdWindowLock(frame1.contentWindow, frame1Lock);

  const firstReply =
      await sendCommand(sw1, {cmd: 'send', raw: true, payload: 'one'});
  assert_equals(firstReply.echo, 'one', firstReply.error);
  assert_equals(firstReply.c, 1, firstReply.error);

  // Removing frame1 destroys its environment settings object and revokes its
  // blob URL store; the already-started child worker must keep running.
  frame1.remove();
  await acquireExclusiveLock(frame1Lock);
  await t.step_wait(async () => {
    try {
      const res = await fetch(blobUrl);
      await res.body?.cancel();
      return false;
    } catch (e) {
      return e instanceof TypeError;
    }
  }, 'Creator blob URL should be revoked after creator iframe removal');

  const infoAfter = await sendCommand(sw2, {cmd: 'get-instance-id'});
  assert_equals(infoAfter.instanceId, startRes.instanceId,
                'SharedWorker instance persists after creator closes');
  assert_true(infoAfter.hasDefaultChild,
              'Child worker remains tracked after creator closes');

  const secondReply =
      await sendCommand(sw2, {cmd: 'send', raw: true, payload: 'two'});
  assert_equals(secondReply.echo, 'two', secondReply.error);
  assert_equals(secondReply.c, 2, secondReply.error);
}, 'Child DW started from window-created blob URL keeps running after creator window closes');
