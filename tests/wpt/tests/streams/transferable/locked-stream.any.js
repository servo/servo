// META: global=window,dedicatedworker

// These streams are in the transfer list but not in the value.

test(() => {
  const rs = new ReadableStream();
  rs.getReader();
  assert_throws_dom(
    "DataCloneError",
    () => structuredClone(null, { transfer: [rs] }),
    "structuredClone should throw"
  );
}, "Transferring a locked ReadableStream should fail");

test(() => {
  const ws = new WritableStream();
  ws.getWriter();
  assert_throws_dom(
    "DataCloneError",
    () => structuredClone(null, { transfer: [ws] }),
    "structuredClone should throw"
  );
}, "Transferring a locked WritableStream should fail");
