/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

// https://w3c.github.io/mathml-core/#dom-mathmlanchorelement
[Exposed=Window, Pref="mathml_core_enabled"]
interface MathMLAnchorElement : MathMLElement {
  attribute USVString href;
  attribute DOMString target;
};
MathMLAnchorElement includes HyperlinkElementUtils;
