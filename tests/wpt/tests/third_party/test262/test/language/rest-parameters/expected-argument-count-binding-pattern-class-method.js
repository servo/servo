// Copyright (C) 2026 Sungmin Park. All rights reserved.
// This code is governed by the BSD license found in the LICENSE file.

/*---
esid: sec-static-semantics-expectedargumentcount
description: >
  A rest parameter whose binding is a pattern is not counted in the length of a class method
info: |
  Static Semantics: ExpectedArgumentCount

  FormalParameters :
    [empty]
    FunctionRestParameter

  1. Return 0.

  FormalParameters : FormalParameterList , FunctionRestParameter

  1. Return the ExpectedArgumentCount of FormalParameterList.
features: [class, destructuring-binding]
---*/

assert.sameValue(class { m(...[a]) {} }.prototype.m.length, 0, "array pattern only");
assert.sameValue(class { m(...{a}) {} }.prototype.m.length, 0, "object pattern only");
assert.sameValue(class { m(a, ...[b]) {} }.prototype.m.length, 1, "array pattern after one parameter");
assert.sameValue(class { m(a, ...{b}) {} }.prototype.m.length, 1, "object pattern after one parameter");
assert.sameValue(class { m(a, b, ...[c, d]) {} }.prototype.m.length, 2, "array pattern after two parameters");
assert.sameValue(class { static m(...[a]) {} }.m.length, 0, "static, array pattern only");
assert.sameValue(class { static m(...{a}) {} }.m.length, 0, "static, object pattern only");
assert.sameValue(class { static m(a, ...[b]) {} }.m.length, 1, "static, array pattern after one parameter");
assert.sameValue(class { static m(a, ...{b}) {} }.m.length, 1, "static, object pattern after one parameter");
assert.sameValue(class { static m(a, b, ...[c, d]) {} }.m.length, 2, "static, array pattern after two parameters");
