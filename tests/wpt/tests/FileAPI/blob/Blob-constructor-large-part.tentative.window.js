// META: title=Blob and File constructors with parts too large to hold in memory
'use strict';

// An implementation that holds the bytes of a blob in memory may not be able to hold a part this large. If it cannot,
// constructing the blob should throw a RangeError, as allocating an ArrayBuffer that is too large does, instead of
// crashing. An implementation that can hold the part should give the blob the right size.
const largeSize = 2 ** 31;

function allocate(allocatePart) {
  try {
    return allocatePart();
  } catch (e) {
    assert_implements_optional(false, `Could not allocate the part: ${e.name}`);
  }
}

function assertSizeOrRangeError(construct, expectedSize) {
  let blob;
  try {
    blob = construct();
  } catch (e) {
    assert_equals(e.constructor, RangeError, `Expected a RangeError, got ${e.name}`);
    return;
  }
  assert_equals(blob.size, expectedSize);
}

let buffer;
function largeBuffer() {
  if (!buffer)
    buffer = allocate(() => new ArrayBuffer(largeSize));
  return buffer;
}

test(() => {
  const part = largeBuffer();
  assertSizeOrRangeError(() => new Blob([part]), largeSize);
}, 'ArrayBuffer part');

test(() => {
  const part = new Uint8Array(largeBuffer());
  assertSizeOrRangeError(() => new Blob([part]), largeSize);
}, 'ArrayBufferView part');

test(() => {
  // Each of these characters is 2 bytes in UTF-8.
  const part = allocate(() => '\xe9'.repeat(largeSize / 2));
  assertSizeOrRangeError(() => new Blob([part]), largeSize);
}, 'String part');

test(() => {
  const part = new Uint8Array(largeBuffer(), 1);
  assertSizeOrRangeError(() => new Blob(['x', part]), largeSize);
}, 'Parts that are only too large together');

test(() => {
  const part = largeBuffer();
  assertSizeOrRangeError(() => new File([part], 'file.bin'), largeSize);
}, 'File with an ArrayBuffer part');
