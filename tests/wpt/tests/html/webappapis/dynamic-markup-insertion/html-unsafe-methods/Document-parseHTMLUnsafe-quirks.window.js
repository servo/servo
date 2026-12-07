// Markup without a DOCTYPE is parsed in quirks mode, however simple it is.
for (const input of ["", "x", "<p>x</p>", "<div>x</div>", "<span>x</span>", "<p>x</p><div><b>y</b></div>"]) {
  test(() => {
    const doc = Document.parseHTMLUnsafe(input);
    assert_equals(doc.compatMode, "BackCompat");
  }, `compatMode for ${JSON.stringify(input)}`);
}

test(() => {
  const doc = Document.parseHTMLUnsafe("<!DOCTYPE html><p>x</p>");
  assert_equals(doc.compatMode, "CSS1Compat");
}, "compatMode with a DOCTYPE");
