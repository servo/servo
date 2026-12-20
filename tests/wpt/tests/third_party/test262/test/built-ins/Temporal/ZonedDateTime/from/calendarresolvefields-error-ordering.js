// Copyright (C) 2025 Igalia, S.L. All rights reserved.
// This code is governed by the BSD license found in the LICENSE file.

/*---
esid: sec-temporal.zoneddatetime.from
description: CalendarResolveFields throws TypeError before RangeError
info: |
  CalendarResolveFields validates field types before validating field ranges,
  ensuring TypeError is thrown before RangeError when both conditions exist.
features: [Temporal]
---*/

// Missing required property (year) should throw TypeError even with invalid monthCode
assert.throws(
  TypeError,
  () => Temporal.ZonedDateTime.from({ monthCode: "M99L", day: 1, timeZone: "UTC" }),
  "Missing year throws TypeError before invalid monthCode throws RangeError"
);

// Missing required property (month/monthCode) should throw TypeError even with out-of-range day
assert.throws(
  TypeError,
  () => Temporal.ZonedDateTime.from({ year: 2021, day: 32, timeZone: "UTC" }, { overflow: "reject" }),
  "Missing month throws TypeError before out-of-range day throws RangeError"
);

// Missing required property (month/monthCode) should throw TypeError even with out-of-range year
assert.throws(
  TypeError,
  () => Temporal.ZonedDateTime.from({ year: 1000000000, day: 1, timeZone: "UTC" }),
  "Missing month throws TypeError before out-of-range year throws RangeError"
);

// Missing required property (day) should throw TypeError even with invalid monthCode
assert.throws(
  TypeError,
  () => Temporal.ZonedDateTime.from({ year: 2021, monthCode: "M99L", timeZone: "UTC" }),
  "Missing day throws TypeError before invalid monthCode throws RangeError"
);

// Missing required property (day) should throw TypeError even with invalid hour
assert.throws(
  TypeError,
  () => Temporal.ZonedDateTime.from({ year: 2021, month: 1, hour: 25, timeZone: "UTC" }, { overflow: "reject" }),
  "Missing day throws TypeError before invalid hour throws RangeError"
);

// After type validation passes, range validation should throw RangeError
assert.throws(
  RangeError,
  () => Temporal.ZonedDateTime.from({ year: 2021, monthCode: "M99L", day: 1, timeZone: "UTC" }),
  "Invalid monthCode throws RangeError when all types are valid"
);

assert.throws(
  RangeError,
  () => Temporal.ZonedDateTime.from({ year: 2021, month: 11, monthCode: "M12", day: 18, timeZone: "UTC" }),
  "Conflicting month/monthCode throws RangeError when all types are valid"
);

assert.throws(
  RangeError,
  () => Temporal.ZonedDateTime.from({ year: 2021, month: 1, day: 32, timeZone: "UTC" }, { overflow: "reject" }),
  "Out-of-range day throws RangeError when all types are valid"
);
