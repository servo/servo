// Copyright (C) 2026 Peter Lafreniere. All rights reserved.
// This code is governed by the BSD license found in the LICENSE file.

/*---
esid: sec-temporal.zoneddatetime.prototype.withcalendar
description: An instant string is valid input for Calendar
features: [Temporal]
---*/

const instance = Temporal.ZonedDateTime.from({ year: 1976, month: 11, day: 18, timeZone: "UTC" });

const calendars = [
  "buddhist",
  "chinese",
  "coptic",
  "dangi",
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

calendars.forEach((cal) => {
  const str = `2000-10-11T11:30Z[u-ca=${cal}]`;
  const result = instance.withCalendar(str);
  assert.sameValue(result.calendarId, cal, `Calendar created from string "${str}"`);
});
