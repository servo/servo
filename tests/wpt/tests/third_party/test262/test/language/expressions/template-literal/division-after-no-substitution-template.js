// Copyright (C) 2026 Hanzhi. All rights reserved.
// This code is governed by the BSD license found in the LICENSE file.

/*---
esid: sec-ecmascript-language-lexical-grammar
description: >
  A `/` after a NoSubstitutionTemplate is a division operator
---*/

var a = `8` / 2;
assert.sameValue(a, 4, "`8` / 2");

var b = `8` /2/ 2;
assert.sameValue(b, 2, "`8` /2/ 2");

var c = (`8` / 2);
assert.sameValue(c, 4, "(`8` / 2)");

var d = [`8` / 2, `9` / 3];
assert.sameValue(d[0] + d[1], 7, "[`8` / 2, `9` / 3]");

var e = (`t` / 2);
assert.sameValue(e, NaN, "(`t` / 2)");

var f = `8`
/ 2;
assert.sameValue(f, 4, "`8` <LF> / 2");
