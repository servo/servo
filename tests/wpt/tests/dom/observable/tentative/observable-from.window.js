setup({allow_uncaught_exception: true});

async function loadIframeAndReturnContentWindow(t) {
  const iframe = document.createElement('iframe');
  t.add_cleanup(() => iframe.remove());
  const iframeLoadPromise = new Promise((resolve, reject) => {
    iframe.onload = resolve;
    iframe.onerror = reject;
  });
  document.body.append(iframe);
  await iframeLoadPromise;
  return iframe.contentWindow;
}

// When a subscription to `Observable.from(iterable)` is aborted, the iterator's
// `return()` method is invoked from an abort algorithm. Abort algorithms can
// run synchronously while *another* realm's script is on the stack: here, the
// child frame's script focuses an input, which fires `blur` in the parent,
// whose native `when('blur')` listener completes `takeUntil()` and aborts the
// `from()` subscription. An exception thrown by `return()` must never escape
// into the child's frame; it must be reported to the subscriber's (parent's)
// global instead.
promise_test(async t => {
  window.results = [];
  const contentWin = await loadIframeAndReturnContentWindow(t);

  const parentInput = document.createElement('input');
  document.body.append(parentInput);
  t.add_cleanup(() => parentInput.remove());

  // A plain object rather than an `Error`: it carries no stack of its own, so
  // the reported location must come from the throw site in `return()` below,
  // not from whatever script (the child's) happens to be on the stack when the
  // exception is reported.
  const thrownError = {message: 'return() error'};
  const onError = t.step_func(e => {
    results.push(`parent error event: ${e.error === thrownError ?
        'same object' : 'different object'}`);
    assert_true(e.filename.endsWith('/observable-from.window.js'),
        `Error is attributed to the subscriber's script, got ${e.filename}`);
    assert_greater_than(e.lineno, 0, 'Error has a line number');
  });
  window.addEventListener('error', onError);
  t.add_cleanup(() => window.removeEventListener('error', onError));

  contentWin.eval(`
    const parentResults = parent.results;
    const input = document.createElement('input');
    document.body.append(input);
    window.addEventListener('error',
        () => parentResults.push('child error event'));
    window.focusChildInput = () => {
      try {
        input.focus();
        parentResults.push('child focus() returned normally');
      } catch (e) {
        parentResults.push('child focus() threw: ' + e.message);
      }
    };
  `);

  parentInput.focus();

  const iterable = {
    [Symbol.iterator]() {
      return {
        next() {
          // Synchronously runs the child's script, which moves focus into the
          // child frame and blurs `parentInput`.
          contentWin.focusChildInput();
          return {value: 1, done: false};
        },
        return() {
          results.push('return() called');
          throw thrownError;
        },
      };
    },
  };

  // Note: no JS callbacks are passed to `subscribe()`. Before the fix, invoking
  // a `complete()` callback after `return()` threw would cause V8 to drop the
  // pending exception, masking the bug this test guards against.
  Observable.from(iterable).takeUntil(parentInput.when('blur')).subscribe();

  assert_array_equals(results, [
    'return() called',
    'parent error event: same object',
    'child focus() returned normally',
  ]);
}, "from(): Sync iterable: exception thrown by return() during an abort " +
   "triggered from another realm is reported to the subscriber's global, " +
   "not thrown into the other realm");

// If `return()` detaches the subscriber's document before throwing, there is
// no global to report the exception to; the exception is dropped and nothing
// crashes or escapes `abort()`.
promise_test(async t => {
  window.results = [];
  const contentWin = await loadIframeAndReturnContentWindow(t);

  const onError = t.unreached_func('No error should be reported to the parent');
  window.addEventListener('error', onError);
  t.add_cleanup(() => window.removeEventListener('error', onError));
  contentWin.addEventListener('error',
      t.unreached_func('No error should be reported to the detached child'));

  const ac = new AbortController();
  window.ac = ac;
  t.add_cleanup(() => {
    delete window.ac;
  });

  contentWin.eval(`
    const parentResults = parent.results;
    Observable.from({
      [Symbol.iterator]() {
        return {
          next() {
            return {value: 1, done: false};
          },
          return() {
            parentResults.push('return() detaching document');
            window.frameElement.remove();
            throw new Error('return() error after detach');
          },
        };
      },
    }).subscribe(() => {
      try {
        parent.ac.abort();
        parentResults.push('abort() returned normally');
      } catch (e) {
        parentResults.push('abort() threw: ' + e.message);
      }
    }, {signal: parent.ac.signal});
  `);

  assert_array_equals(results, [
    'return() detaching document',
    'abort() returned normally',
  ]);
}, "from(): Sync iterable: exception thrown by return() after it detaches " +
   "the document is not reported and does not escape abort()");
