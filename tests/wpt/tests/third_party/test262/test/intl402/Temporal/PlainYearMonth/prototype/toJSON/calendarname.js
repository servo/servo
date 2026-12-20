// Copyright (C) 2026 Peter Lafreniere. All rights reserved.
// This code is governed by the BSD license found in the LICENSE file.

/*---
esid: sec-temporal.plainyearmonth.prototype.tojson
description: If [[Calendar]] is not "iso8601", [[Calendar]] should be printed.
features: [Temporal]
---*/

const date = new Temporal.PlainYearMonth(2000, 5, "gregory");
const result = date.toJSON();
assert.sameValue(result, "2000-05-01[u-ca=gregory]", "built-in Gregorian");
