// Copyright (C) 2026 Kevin Gibbons. All rights reserved.
// This code is governed by the BSD license found in the LICENSE file.

/*---
esid: sec-maybesimplecasefolding
description: With the `i` and `v` flags, the strings in `\q{...}` are case folded
features: [regexp-v-flag]
---*/

assert.sameValue(/[\q{a}]/iv.test("A"), true, "A folds to a");
assert.sameValue(/[^\q{a}]/iv.test("A"), false, "A folds to a and so is removed by the complement");
assert.sameValue(/[\p{Any}--\q{K}]/iv.test("k"), false, "U+212A KELVIN SIGN folds to k and so is removed by the subtraction");
assert.sameValue(/[\p{ASCII}&&\q{K}]/iv.test("k"), true, "U+212A folds to k and so has nonempty intersection with ASCII");

assert.sameValue(/^[\q{sk}--\q{ſK}]$/iv.test("sk"), false, "U+017F U+212A folds to sk and so is removed by the subtraction");
assert.sameValue(/^[\q{SK}&&\q{ſK}]$/iv.test("sk"), true, "SK and U+017F U+212A both fold to sk");

assert.sameValue(/^[\q{sk}--\q{ſK}]$/v.test("sk"), true, "U+017F U+212A is not sk without the i flag");
