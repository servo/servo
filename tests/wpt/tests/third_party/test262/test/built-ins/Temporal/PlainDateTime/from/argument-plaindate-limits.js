// Copyright (C) 2026 Peter Lafreniere. All rights reserved.
// This code is governed by the BSD license found in the LICENSE file.

/*---
esid: sec-temporal.plaindatetime.from
description: PlainDate at the limits of the representable range
features: [Temporal]
includes: [temporalHelpers.js]
---*/

// Minimum/maximum representable PlainDates.
const minimum = new Temporal.PlainDate(-271821, 4, 19);

const maximum = new Temporal.PlainDate(275760, 9, 13);

assert.throws(
  RangeError,
  () => Temporal.PlainDateTime.from(minimum),
  "minimum PlainDate is not representable as PlainDateTime at midnight",
);

TemporalHelpers.assertPlainDateTime(
  Temporal.PlainDateTime.from(maximum),
  275760, 9, "M09", 13, 0, 0, 0, 0, 0, 0,
  "maximum PlainDate is representable as PlainDateTime at midnight",
);
