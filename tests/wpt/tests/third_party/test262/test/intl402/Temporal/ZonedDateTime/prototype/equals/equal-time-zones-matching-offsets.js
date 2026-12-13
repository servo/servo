// Copyright (C) 2026 Linus Groh (Bloomberg LP). All rights reserved.
// This code is governed by the BSD license found in the LICENSE file.

/*---
esid: sec-temporal.zoneddatetime.prototype.equals
description: Time zones that compare equal have matching offsets
features: [Temporal]
---*/

// Each backward-compatibility name became a Link in tzdata 2024b and a separate Zone again in 2026d.
// https://github.com/eggert/tz/blob/2024b/NEWS#L51-L62
// https://github.com/eggert/tz/blob/2026d/NEWS#L30-L39
const cases = [
  // New York had its own DST in 1920–1941 and 1946–1966, but EST5EDT only follows federal US rules.
  // https://github.com/eggert/tz/blob/2026d/northamerica#L339-L351
  ["America/New_York", "EST5EDT", "1966-07-01T00:00Z"],
  // Chicago had its own rules in 1920–1941 and 1946–1966, but CST6CDT only follows federal US rules.
  // https://github.com/eggert/tz/blob/2026d/northamerica#L424-L438
  ["America/Chicago", "CST6CDT", "1966-07-01T00:00Z"],
  // Denver had its own DST in 1920–1921 and 1965–1966, but MST7MDT only follows federal US rules.
  // https://github.com/eggert/tz/blob/2026d/northamerica#L493-L504
  ["America/Denver", "MST7MDT", "1966-07-01T00:00Z"],
  // Los Angeles had its own DST in 1948 and 1950–1966, but PST8PDT only follows federal US rules.
  // https://github.com/eggert/tz/blob/2026d/northamerica#L546-L555
  ["America/Los_Angeles", "PST8PDT", "1966-07-01T00:00Z"],
];

for (const [one, two, string] of cases) {
  const instant = Temporal.Instant.from(string);
  const z1 = instant.toZonedDateTimeISO(one);
  const z2 = instant.toZonedDateTimeISO(two);
  if (z1.equals(z2)) {
    assert.sameValue(z2.offset, z1.offset, `${one} and ${two} are equal but have different offsets at ${string}`);
  }
}
