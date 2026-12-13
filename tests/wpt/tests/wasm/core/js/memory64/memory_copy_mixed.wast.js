(function memory_copy_mixed_wast_js() {

// memory_copy_mixed.wast:5
let $$1 = module("\x00\x61\x73\x6d\x01\x00\x00\x00\x01\x97\x80\x80\x80\x00\x04\x60\x03\x7e\x7f\x7f\x00\x60\x03\x7f\x7e\x7f\x00\x60\x01\x7f\x01\x7f\x60\x01\x7e\x01\x7f\x03\x85\x80\x80\x80\x00\x04\x00\x01\x02\x03\x05\x87\x80\x80\x80\x00\x02\x01\x01\x01\x05\x01\x01\x07\xb7\x80\x80\x80\x00\x04\x0b\x63\x6f\x70\x79\x5f\x33\x32\x74\x6f\x36\x34\x00\x00\x0b\x63\x6f\x70\x79\x5f\x36\x34\x74\x6f\x33\x32\x00\x01\x0a\x6c\x6f\x61\x64\x38\x5f\x75\x5f\x33\x32\x00\x02\x0a\x6c\x6f\x61\x64\x38\x5f\x75\x5f\x36\x34\x00\x03\x0a\xbc\x80\x80\x80\x00\x04\x8c\x80\x80\x80\x00\x00\x20\x00\x20\x01\x20\x02\xfc\x0a\x01\x00\x0b\x8c\x80\x80\x80\x00\x00\x20\x00\x20\x01\x20\x02\xfc\x0a\x00\x01\x0b\x87\x80\x80\x80\x00\x00\x20\x00\x2d\x00\x00\x0b\x88\x80\x80\x80\x00\x00\x20\x00\x2d\x40\x01\x00\x0b\x0b\x9c\x80\x80\x80\x00\x02\x00\x41\x00\x0b\x08\x01\x02\x03\x04\x05\x06\x07\x08\x02\x01\x42\x00\x0b\x08\xa1\xa2\xa3\xa4\xa5\xa6\xa7\xa8", "memory_copy_mixed.wast:5");

// memory_copy_mixed.wast:5
let $1 = instance($$1);

// memory_copy_mixed.wast:25
assert_return(() => call($1, "copy_32to64", [100n, 2, 3]), "memory_copy_mixed.wast:25");

// memory_copy_mixed.wast:26
assert_return(() => call($1, "load8_u_64", [99n]), "memory_copy_mixed.wast:26", 0);

// memory_copy_mixed.wast:27
assert_return(() => call($1, "load8_u_64", [100n]), "memory_copy_mixed.wast:27", 3);

// memory_copy_mixed.wast:28
assert_return(() => call($1, "load8_u_64", [101n]), "memory_copy_mixed.wast:28", 4);

// memory_copy_mixed.wast:29
assert_return(() => call($1, "load8_u_64", [102n]), "memory_copy_mixed.wast:29", 5);

// memory_copy_mixed.wast:30
assert_return(() => call($1, "load8_u_64", [103n]), "memory_copy_mixed.wast:30", 0);

// memory_copy_mixed.wast:33
assert_return(() => call($1, "copy_64to32", [200, 5n, 3]), "memory_copy_mixed.wast:33");

// memory_copy_mixed.wast:34
assert_return(() => call($1, "load8_u_32", [199]), "memory_copy_mixed.wast:34", 0);

// memory_copy_mixed.wast:35
assert_return(() => call($1, "load8_u_32", [200]), "memory_copy_mixed.wast:35", 166);

// memory_copy_mixed.wast:36
assert_return(() => call($1, "load8_u_32", [201]), "memory_copy_mixed.wast:36", 167);

// memory_copy_mixed.wast:37
assert_return(() => call($1, "load8_u_32", [202]), "memory_copy_mixed.wast:37", 168);

// memory_copy_mixed.wast:38
assert_return(() => call($1, "load8_u_32", [203]), "memory_copy_mixed.wast:38", 0);

// memory_copy_mixed.wast:41
assert_return(() => call($1, "copy_32to64", [65_532n, 0, 4]), "memory_copy_mixed.wast:41");

// memory_copy_mixed.wast:42
assert_return(() => call($1, "load8_u_64", [65_532n]), "memory_copy_mixed.wast:42", 1);

// memory_copy_mixed.wast:43
assert_return(() => call($1, "load8_u_64", [65_535n]), "memory_copy_mixed.wast:43", 4);

// memory_copy_mixed.wast:44
assert_return(() => call($1, "copy_64to32", [65_532, 0n, 4]), "memory_copy_mixed.wast:44");

// memory_copy_mixed.wast:45
assert_return(() => call($1, "load8_u_32", [65_532]), "memory_copy_mixed.wast:45", 161);

// memory_copy_mixed.wast:46
assert_return(() => call($1, "load8_u_32", [65_535]), "memory_copy_mixed.wast:46", 164);

// memory_copy_mixed.wast:49
assert_return(() => call($1, "copy_32to64", [65_536n, 65_536, 0]), "memory_copy_mixed.wast:49");

// memory_copy_mixed.wast:50
assert_return(() => call($1, "copy_64to32", [65_536, 65_536n, 0]), "memory_copy_mixed.wast:50");

// memory_copy_mixed.wast:53
assert_trap(() => call($1, "copy_32to64", [65_533n, 0, 4]), "memory_copy_mixed.wast:53");

// memory_copy_mixed.wast:55
assert_trap(() => call($1, "copy_64to32", [0, 65_533n, 4]), "memory_copy_mixed.wast:55");

// memory_copy_mixed.wast:57
assert_trap(() => call($1, "copy_32to64", [4_294_967_296n, 0, 0]), "memory_copy_mixed.wast:57");

// memory_copy_mixed.wast:59
assert_trap(() => call($1, "copy_64to32", [0, 4_294_967_296n, 1]), "memory_copy_mixed.wast:59");

// memory_copy_mixed.wast:61
assert_trap(() => call($1, "copy_32to64", [-1n, 0, 1]), "memory_copy_mixed.wast:61");

// memory_copy_mixed.wast:63
assert_trap(() => call($1, "copy_64to32", [0, -1n, 1]), "memory_copy_mixed.wast:63");

// memory_copy_mixed.wast:67
assert_trap(() => call($1, "copy_32to64", [0n, 65_533, 4]), "memory_copy_mixed.wast:67");

// memory_copy_mixed.wast:69
assert_trap(() => call($1, "copy_64to32", [65_533, 0n, 4]), "memory_copy_mixed.wast:69");

// memory_copy_mixed.wast:71
assert_trap(() => call($1, "copy_32to64", [0n, 65_537, 0]), "memory_copy_mixed.wast:71");

// memory_copy_mixed.wast:73
assert_trap(() => call($1, "copy_64to32", [65_537, 0n, 0]), "memory_copy_mixed.wast:73");

// memory_copy_mixed.wast:77
assert_trap(() => call($1, "copy_32to64", [0n, 0, -1]), "memory_copy_mixed.wast:77");

// memory_copy_mixed.wast:79
assert_trap(() => call($1, "copy_64to32", [0, 0n, -1]), "memory_copy_mixed.wast:79");

// memory_copy_mixed.wast:83
assert_return(() => call($1, "load8_u_64", [0n]), "memory_copy_mixed.wast:83", 161);

// memory_copy_mixed.wast:84
assert_return(() => call($1, "load8_u_64", [65_532n]), "memory_copy_mixed.wast:84", 1);

// memory_copy_mixed.wast:85
assert_return(() => call($1, "load8_u_32", [0]), "memory_copy_mixed.wast:85", 1);

// memory_copy_mixed.wast:86
assert_return(() => call($1, "load8_u_32", [65_532]), "memory_copy_mixed.wast:86", 161);

// memory_copy_mixed.wast:89
assert_invalid("\x00\x61\x73\x6d\x01\x00\x00\x00\x01\x84\x80\x80\x80\x00\x01\x60\x00\x00\x03\x82\x80\x80\x80\x00\x01\x00\x05\x85\x80\x80\x80\x00\x02\x00\x01\x04\x01\x0a\x92\x80\x80\x80\x00\x01\x8c\x80\x80\x80\x00\x00\x41\x0d\x42\x02\x42\x03\xfc\x0a\x00\x01\x0b", "memory_copy_mixed.wast:89");

// memory_copy_mixed.wast:99
assert_invalid("\x00\x61\x73\x6d\x01\x00\x00\x00\x01\x84\x80\x80\x80\x00\x01\x60\x00\x00\x03\x82\x80\x80\x80\x00\x01\x00\x05\x85\x80\x80\x80\x00\x02\x00\x01\x04\x01\x0a\x92\x80\x80\x80\x00\x01\x8c\x80\x80\x80\x00\x00\x42\x0d\x41\x02\x42\x03\xfc\x0a\x01\x00\x0b", "memory_copy_mixed.wast:99");

// memory_copy_mixed.wast:109
assert_invalid("\x00\x61\x73\x6d\x01\x00\x00\x00\x01\x84\x80\x80\x80\x00\x01\x60\x00\x00\x03\x82\x80\x80\x80\x00\x01\x00\x05\x85\x80\x80\x80\x00\x02\x00\x01\x04\x01\x0a\x92\x80\x80\x80\x00\x01\x8c\x80\x80\x80\x00\x00\x41\x0d\x41\x02\x41\x03\xfc\x0a\x00\x01\x0b", "memory_copy_mixed.wast:109");

// memory_copy_mixed.wast:119
assert_invalid("\x00\x61\x73\x6d\x01\x00\x00\x00\x01\x84\x80\x80\x80\x00\x01\x60\x00\x00\x03\x82\x80\x80\x80\x00\x01\x00\x05\x85\x80\x80\x80\x00\x02\x00\x01\x04\x01\x0a\x92\x80\x80\x80\x00\x01\x8c\x80\x80\x80\x00\x00\x42\x0d\x42\x02\x41\x03\xfc\x0a\x01\x00\x0b", "memory_copy_mixed.wast:119");

// memory_copy_mixed.wast:129
assert_invalid("\x00\x61\x73\x6d\x01\x00\x00\x00\x01\x84\x80\x80\x80\x00\x01\x60\x00\x00\x03\x82\x80\x80\x80\x00\x01\x00\x05\x85\x80\x80\x80\x00\x02\x00\x01\x04\x01\x0a\x92\x80\x80\x80\x00\x01\x8c\x80\x80\x80\x00\x00\x42\x0d\x42\x02\x41\x03\xfc\x0a\x00\x01\x0b", "memory_copy_mixed.wast:129");

// memory_copy_mixed.wast:139
assert_invalid("\x00\x61\x73\x6d\x01\x00\x00\x00\x01\x84\x80\x80\x80\x00\x01\x60\x00\x00\x03\x82\x80\x80\x80\x00\x01\x00\x05\x85\x80\x80\x80\x00\x02\x00\x01\x04\x01\x0a\x92\x80\x80\x80\x00\x01\x8c\x80\x80\x80\x00\x00\x41\x0d\x41\x02\x41\x03\xfc\x0a\x01\x00\x0b", "memory_copy_mixed.wast:139");
reinitializeRegistry();
})();
