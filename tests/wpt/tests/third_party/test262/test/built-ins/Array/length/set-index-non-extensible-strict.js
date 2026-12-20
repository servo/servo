// Copyright (C) 2026 Hanzhi. All rights reserved.
// This code is governed by the BSD license found in the LICENSE file.

/*---
esid: sec-array-exotic-objects-defineownproperty-p-desc
description: >
  In strict mode code, assigning an array index at or past "length" on a
  non-extensible array throws a TypeError and does not change "length"
flags: [onlyStrict]
---*/

var arrayFactories = [
  ["empty", function() { return []; }],
  ["dense", function() { return [1, 2]; }],
  ["holey", function() { return [1, , 3]; }],
  ["new Array(2)", function() { return new Array(2); }]
];

arrayFactories.forEach(function(entry) {
  var length = entry[1]().length;
  [length, length + 4, 4294967294].forEach(function(index) {
    var label = entry[0] + " array, index " + index;
    var array = Object.preventExtensions(entry[1]());

    assert.throws(TypeError, function() {
      array[index] = 0;
    }, label);

    assert.sameValue(array.length, length, label + ": length");
    assert.sameValue(Object.prototype.hasOwnProperty.call(array, index), false, label + ": no element");
  });
});
