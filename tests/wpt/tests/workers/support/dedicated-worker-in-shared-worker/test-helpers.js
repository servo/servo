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

function sendCommand(sw, cmd) {
  return new Promise((resolve, reject) => {
    const {port1, port2} = new MessageChannel();
    let settled = false;
    const cleanup = () => {
      port1.onmessage = null;
      port1.onmessageerror = null;
      port1.close();
      sw.removeEventListener('error', onError);
    };
    const onError = e => {
      if (settled) {
        return;
      }
      settled = true;
      cleanup();
      reject(new Error(e.message || 'SharedWorker error'));
    };
    port1.onmessage = e => {
      if (settled) {
        return;
      }
      settled = true;
      cleanup();
      resolve(e.data);
    };
    port1.onmessageerror = () => {
      if (settled) {
        return;
      }
      settled = true;
      cleanup();
      reject(new Error('SharedWorker reply deserialization error'));
    };
    sw.addEventListener('error', onError);
    try {
      sw.port.postMessage({...cmd, useReplyPort: true}, [port2]);
    } catch (e) {
      settled = true;
      cleanup();
      port2.close();
      reject(e);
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
