// Copyright (C) 2026 Sungmin Park. All rights reserved.
// This code is governed by the BSD license found in the LICENSE file.

/*---
esid: sec-static-semantics-expectedargumentcount
description: >
  A rest parameter whose binding is a pattern is not counted in the length of an async generator function
info: |
  Static Semantics: ExpectedArgumentCount

  FormalParameters :
    [empty]
    FunctionRestParameter

  1. Return 0.

  FormalParameters : FormalParameterList , FunctionRestParameter

  1. Return the ExpectedArgumentCount of FormalParameterList.
features: [async-iteration, destructuring-binding]
---*/

assert.sameValue((async function*(...[a]) {}).length, 0, "expression, array pattern only");
assert.sameValue((async function*(...{a}) {}).length, 0, "expression, object pattern only");
assert.sameValue((async function*(a, ...[b]) {}).length, 1, "expression, array pattern after one parameter");
assert.sameValue((async function*(a, ...{b}) {}).length, 1, "expression, object pattern after one parameter");
assert.sameValue((async function*(a, b, ...[c, d]) {}).length, 2, "expression, array pattern after two parameters");
assert.sameValue({ async *m(...[a]) {} }.m.length, 0, "method, array pattern only");
assert.sameValue({ async *m(...{a}) {} }.m.length, 0, "method, object pattern only");
assert.sameValue({ async *m(a, ...[b]) {} }.m.length, 1, "method, array pattern after one parameter");
assert.sameValue({ async *m(a, ...{b}) {} }.m.length, 1, "method, object pattern after one parameter");
assert.sameValue({ async *m(a, b, ...[c, d]) {} }.m.length, 2, "method, array pattern after two parameters");
