// Copyright (C) 2026 Peter Lafreniere. All rights reserved.
// This code is governed by the BSD license found in the LICENSE file.

/*---
esid: sec-temporal.plainmonthday.from
description: TypeError thrown if era is the empty string and eraYear is absent
features: [Temporal, Intl.Era-monthcode]
---*/

const calendarsWithEras = [
  "buddhist",
  "coptic",
  "ethioaa",
  "ethiopic",
  "gregory",
  "hebrew",
  "indian",
  "islamic-civil",
  "islamic-tbla",
  "islamic-umalqura",
  "japanese",
  "persian",
  "roc",
];

const calendarsWithoutEras = [
  "chinese",
  "dangi",
];

calendarsWithEras.forEach((calendar) => {
  assert.throws(TypeError,
    () => Temporal.PlainMonthDay.from({ year: 2000, month: 1, day: 1, era: "", calendar }),
    `missing eraYear with era present in calendar ${calendar}`);
});

calendarsWithoutEras.forEach((calendar) => {
  const result = Temporal.PlainMonthDay.from({ year: 2000, month: 1, day: 1, era: "", calendar });
  assert.sameValue(result instanceof Temporal.PlainMonthDay, true, `era should be ignored for calendar ${calendar}`);
});
