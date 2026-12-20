'use strict';

const SUPPORT_DIR = document.currentScript ?
    new URL('./', document.currentScript.src) :
    new URL('support/dedicated-worker-in-shared-worker/', location.href);
const SHARED_WORKER_HELPER_URL =
    new URL('shared-worker-helper.js', SUPPORT_DIR).href;
const CHILD_WORKER_HELPER_URL =
    new URL('child-worker-helper.js', SUPPORT_DIR).href;
const CONTROLLABLE_URL = new URL('controllable-script.py', SUPPORT_DIR).href;

function createIframe(t, src = '/common/blank.html') {
  const frame = document.createElement('iframe');
  t.add_cleanup(() => frame.remove());
  return new Promise((resolve, reject) => {
    frame.onload = () => resolve(frame);
    frame.onerror = () => reject(new Error(`Failed to load iframe: ${src}`));
    frame.src = src;
    document.body.append(frame);
  });
}

function sendCommand(sw, cmd, transfer = [], options = {}) {
  const externalSignal = options.signal;
  return new Promise((resolve, reject) => {
    const {port1, port2} = new MessageChannel();
    const cleanupController = new AbortController();
    const cleanupSignal = cleanupController.signal;
    let settled = false;
    const finish = (fn, arg) => {
      if (settled) {
        return;
      }
      settled = true;
      cleanupController.abort();
      port1.close();
      fn(arg);
    };
    if (externalSignal) {
      if (externalSignal.aborted) {
        port2.close();
        finish(reject, externalSignal.reason);
        return;
      }
      externalSignal.addEventListener(
          'abort', () => finish(reject, externalSignal.reason),
          {signal: cleanupSignal});
    }
    port1.addEventListener('message', e => finish(resolve, e.data),
                           {signal: cleanupSignal});
    port1.addEventListener(
        'messageerror',
        () => finish(reject,
                     new Error('SharedWorker reply deserialization error')),
        {signal: cleanupSignal});
    port1.start();
    sw.addEventListener(
        'error',
        e => finish(reject, new Error(e.message || 'SharedWorker error')),
        {signal: cleanupSignal});
    try {
      sw.port.postMessage({...cmd, useReplyPort: true}, [port2, ...transfer]);
    } catch (e) {
      port2.close();
      finish(reject, e);
    }
  });
}

function connectSharedWorker(t, win, name, extraOptions = {},
                             url = SHARED_WORKER_HELPER_URL) {
  const options = {name, ...extraOptions};
  const sw = new win.SharedWorker(url, options);
  t.add_cleanup(() => sw.port.close());
  return sw;
}

function connectAutoCloseSharedWorker(t, name = token(), extraOptions = {}) {
  const options = {name, ...extraOptions};
  const sw = new SharedWorker(SHARED_WORKER_HELPER_URL, options);
  t.add_cleanup(async () => {
    const timeoutController = new AbortController();
    const timerId = step_timeout(() => timeoutController.abort(), 1000);
    try {
      await sendCommand(sw, {cmd: 'close-self'}, [],
                        {signal: timeoutController.signal});
    } catch (_) {
    } finally {
      clearTimeout(timerId);
      sw.port.close();
    }
  });
  return sw;
}

async function assertLockHeld(lockName) {
  let available = true;
  await navigator.locks.request(
      lockName, {mode: 'exclusive', ifAvailable: true}, lock => {
        available = lock !== null;
      });
  assert_false(available,
               `Exclusive lock ${lockName} should be unavailable while held`);
}

async function assertLockNotHeld(lockName) {
  let available = false;
  await navigator.locks.request(
      lockName, {mode: 'exclusive', ifAvailable: true}, lock => {
        available = lock !== null;
      });
  assert_true(available,
              `Exclusive lock ${lockName} should be immediately available`);
}

async function holdWindowLock(win, lockName) {
  await new Promise((resolve, reject) => {
    win.navigator.locks
        .request(lockName, {mode: 'shared'},
                 () => {
                   resolve();
                   return new win.Promise(() => {});
                 })
        .catch(reject);
  });
  await assertLockHeld(lockName);
}

async function acquireExclusiveLock(lockName) {
  let acquired = false;
  await navigator.locks.request(lockName, {mode: 'exclusive'}, () => {
    acquired = true;
  });
  assert_true(acquired, `Exclusive lock ${lockName} should be acquired`);
}

async function waitForControllableRequest(t, reqKey) {
  await t.step_wait(async () => {
    const res = await fetch(
        `${CONTROLLABLE_URL}?action=poll_requested&reqKey=${reqKey}`);
    return (await res.text()) === 'requested';
  }, 'Waiting for controllable script request to reach server');
}

async function releaseControllableRequest(relKey) {
  await fetch(`${CONTROLLABLE_URL}?action=release&relKey=${relKey}`);
}
