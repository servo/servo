// Copyright (C) 2026 Peter Lafreniere. All rights reserved.
// This code is governed by the BSD license found in the LICENSE file.

/*---
esid: sec-temporal.zoneddatetime.prototype.tojson
description: If [[Calendar]] is not "iso8601", [[Calendar]] should be printed.
features: [Temporal]
---*/

const date = new Temporal.ZonedDateTime(3661_987_654_321n, "UTC", "gregory");
const result = date.toJSON();
assert.sameValue(result, "1970-01-01T01:01:01.987654321+00:00[UTC][u-ca=gregory]", "built-in Gregorian");
