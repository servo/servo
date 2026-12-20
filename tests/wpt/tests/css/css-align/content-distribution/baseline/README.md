# align-content: baseline

The tests in this directory exercise `align-content: baseline`, `first baseline`,
and `last baseline`. These tests are kept separate so that engines which don't
support `align-content: baseline` (which at the moment is all of them) can
manage their expectations more rigorously.

**All of these tests MUST fail unless `align-content: baseline` is correctly
supported on table cells, flex items, and grid items.**
These tests should thus all pass or fail together.

## Provenance

Most of these tests were *extracted* from tests elsewhere, with the `baseline`
cases split out and the remainder left behind. Each extracted file has a comment
below its `<title>`:

    <!-- Extracted from blocks/align-content-block-002.html -->

naming the test it was extracted from (relative to `css/css-align/`, or to `css/`
for tests from other directories, e.g. `css-grid/alignment/grid-baseline-align-001.html`).
When the original changes, the extracted copy should be updated to match
(and vice versa).

Some tests were *moved* wholesale; they carry a `<!-- Moved from ... -->`
comment instead.
