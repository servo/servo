/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

// https://drafts.csswg.org/cssom/#the-cssstyledeclaration-interface

[Exposed=Window]
interface CSSStyleProperties : CSSStyleDeclaration {
  [CEReactions, SetterThrows]
  attribute [LegacyNullToEmptyString] DOMString cssFloat;
};

// Auto-generated in GlobalGen.py: accessors for each CSS property
