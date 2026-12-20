// Copyright (C) 2026 Sungmin Park. All rights reserved.
// This code is governed by the BSD license found in the LICENSE file.

/*---
esid: sec-static-semantics-expectedargumentcount
description: >
  A rest parameter whose binding is a pattern is not counted in the length of a method
info: |
  Static Semantics: ExpectedArgumentCount

  FormalParameters :
    [empty]
    FunctionRestParameter

  1. Return 0.

  FormalParameters : FormalParameterList , FunctionRestParameter

  1. Return the ExpectedArgumentCount of FormalParameterList.
features: [destructuring-binding]
---*/

assert.sameValue({ m(...[a]) {} }.m.length, 0, "array pattern only");
assert.sameValue({ m(...{a}) {} }.m.length, 0, "object pattern only");
assert.sameValue({ m(a, ...[b]) {} }.m.length, 1, "array pattern after one parameter");
assert.sameValue({ m(a, ...{b}) {} }.m.length, 1, "object pattern after one parameter");
assert.sameValue({ m(a, b, ...[c, d]) {} }.m.length, 2, "array pattern after two parameters");
