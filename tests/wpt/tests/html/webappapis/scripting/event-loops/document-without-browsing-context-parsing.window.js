// https://html.spec.whatwg.org/multipage/dynamic-markup-insertion.html#dom-domparser-parsefromstring
// https://xhr.spec.whatwg.org/#document-response

// A document without a browsing context is parsed while script is running, so
// parsing it must not perform a microtask checkpoint.
function assertNoMicrotaskCheckpoint(parse) {
  let ran = false;
  queueMicrotask(() => ran = true);
  parse();
  assert_false(ran);
}

for (const [markup, type] of [
  ["<!DOCTYPE html>", "text/html"],
  ["<script></script>", "text/html"],
  ["<root/>", "text/xml"],
  ["<root/>", "application/xml"],
  ["<html xmlns='http://www.w3.org/1999/xhtml'/>", "application/xhtml+xml"],
  ["<svg xmlns='http://www.w3.org/2000/svg'/>", "image/svg+xml"],
]) {
  test(() => {
    assertNoMicrotaskCheckpoint(() => new DOMParser().parseFromString(markup, type));
  }, `DOMParser parsing ${markup} as ${type}`);
}

test(() => {
  assertNoMicrotaskCheckpoint(() => Document.parseHTMLUnsafe("<!DOCTYPE html>"));
}, "Document.parseHTMLUnsafe()");

async_test(t => {
  const xhr = new XMLHttpRequest();
  xhr.open("GET", "/common/dummy.xml");
  xhr.responseType = "document";
  xhr.onload = t.step_func_done(() => {
    assertNoMicrotaskCheckpoint(() => xhr.response);
  });
  xhr.send();
}, "XMLHttpRequest response document");
