async_test((t) => {
  let target;

  setTimeout(
    t.step_func(() => {
      clearTimeout(target);
    }),
    0
  );
  target = setTimeout(t.unreached_func("Timeout was not cancelled"), 0);

  setTimeout(t.step_func_done(), 0);
}, "Clear timeout from another timeout callback scheduled at the same time");

async_test((t) => {
  let target;

  setTimeout(
    t.step_func(() => {
      clearTimeout(target);
    }),
    0
  );

  for (let i = 0; i < 20; i++) {
    setTimeout(() => {}, 0);
  }

  target = setTimeout(t.unreached_func("Timeout was not cancelled"), 0);

  for (let i = 0; i < 20; i++) {
    setTimeout(() => {}, 0);
  }

  setTimeout(t.step_func_done(), 0);
}, "Cancel one timeout among many scheduled at the same time");
