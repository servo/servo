'use strict';

// User agents that do not implement spell checking should not expose
// document.spellCheckCustomDictionary, so tests that need the API treat its
// absence as "not implemented" rather than as a failure.
function assert_dictionary_implemented() {
  assert_implements('spellCheckCustomDictionary' in Document.prototype,
                    'document.spellCheckCustomDictionary is not exposed');
}

const kMethods = ['addWords', 'removeWords'];
