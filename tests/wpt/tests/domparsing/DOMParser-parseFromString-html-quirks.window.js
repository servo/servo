// Markup without a DOCTYPE is parsed in quirks mode, however simple it is.
for (const input of ["", "x", "<p>x</p>", "<div>x</div>", "<span>x</span>", "<p>x</p><div><b>y</b></div>"]) {
  test(() => {
    const doc = new DOMParser().parseFromString(input, "text/html");
    assert_equals(doc.compatMode, "BackCompat");
  }, `compatMode for ${JSON.stringify(input)}`);
}

test(() => {
  const doc = new DOMParser().parseFromString("<!DOCTYPE html><p>x</p>", "text/html");
  assert_equals(doc.compatMode, "CSS1Compat");
}, "compatMode with a DOCTYPE");
