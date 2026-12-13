// Copyright (C) 2026 Linus Groh (Bloomberg LP). All rights reserved.
// This code is governed by the BSD license found in the LICENSE file.

/*---
esid: sec-temporal.zoneddatetime.prototype.until
description: Time zones that compare equal give matching durations
features: [Temporal]
includes: [temporalHelpers.js]
---*/

// Each backward-compatibility name became a Link in tzdata 2024b and a separate Zone again in 2026d.
// https://github.com/eggert/tz/blob/2024b/NEWS#L51-L62
// https://github.com/eggert/tz/blob/2026d/NEWS#L30-L39
const cases = [
  // New York sprang forward on 1966-04-24, but EST5EDT only follows federal US rules.
  // https://github.com/eggert/tz/blob/2026d/northamerica#L341
  ["America/New_York", "EST5EDT", "1966-04-23T18:00Z"],
  // Chicago sprang forward on 1966-04-24, but CST6CDT only follows federal US rules.
  // https://github.com/eggert/tz/blob/2026d/northamerica#L427
  ["America/Chicago", "CST6CDT", "1966-04-23T18:00Z"],
  // Denver sprang forward on 1966-04-24, but MST7MDT only follows federal US rules.
  // https://github.com/eggert/tz/blob/2026d/northamerica#L496
  ["America/Denver", "MST7MDT", "1966-04-23T18:00Z"],
  // Los Angeles sprang forward on 1966-04-24, but PST8PDT only follows federal US rules.
  // https://github.com/eggert/tz/blob/2026d/northamerica#L548
  ["America/Los_Angeles", "PST8PDT", "1966-04-23T18:00Z"],
];

for (const [one, two, string] of cases) {
  const instant = Temporal.Instant.from(string);
  const z1 = instant.toZonedDateTimeISO(one);
  const z2 = instant.toZonedDateTimeISO(two);
  const later = z1.add({ hours: 24 });
  if (z1.equals(z2)) {
    TemporalHelpers.assertDurationsEqual(
      z2.until(later, { largestUnit: "days" }),
      z1.until(later, { largestUnit: "days" }),
      `${one} and ${two} are equal but give different durations from ${string}`
    );
  }
}
