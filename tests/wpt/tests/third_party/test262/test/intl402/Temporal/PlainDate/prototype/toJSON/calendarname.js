// Copyright (C) 2026 Peter Lafreniere. All rights reserved.
// This code is governed by the BSD license found in the LICENSE file.

/*---
esid: sec-temporal.plaindate.prototype.tojson
description: If [[Calendar]] is not "iso8601", [[Calendar]] should be printed.
features: [Temporal]
---*/

const date = new Temporal.PlainDate(2000, 5, 2, "gregory");
const result = date.toJSON();
assert.sameValue(result, "2000-05-02[u-ca=gregory]", "built-in Gregorian");
