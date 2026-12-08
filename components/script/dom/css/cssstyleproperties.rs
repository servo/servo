/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use dom_struct::dom_struct;
use js::context::{JSContext, NoGC};
use script_bindings::reflector::reflect_dom_object;
use style::properties::{LonghandId, PropertyId, ShorthandId};
use style::selector_parser::PseudoElement;

use crate::dom::bindings::codegen::Bindings::CSSStyleDeclarationBinding::CSSStyleDeclarationMethods;
use crate::dom::bindings::codegen::Bindings::CSSStylePropertiesBinding::CSSStylePropertiesMethods;
use crate::dom::bindings::error::ErrorResult;
use crate::dom::bindings::inheritance::Castable;
use crate::dom::bindings::root::DomRoot;
use crate::dom::bindings::str::DOMString;
use crate::dom::css::cssstyledeclaration::{
    CSSModificationAccess, CSSStyleDeclaration, CSSStyleOwner,
};
use crate::dom::window::Window;

/// <https://drafts.csswg.org/cssom/#cssstyleproperties>
#[dom_struct]
pub(crate) struct CSSStyleProperties {
    style_declaration: CSSStyleDeclaration,
}

macro_rules! css_properties(
    ( $([$getter:ident, $setter:ident, $id:expr],)* ) => (
        $(
            fn $getter(&self, cx: &mut JSContext) -> DOMString {
                debug_assert!(
                    $id.enabled_for_all_content(),
                    "Someone forgot a #[Pref] annotation"
                );
                self.upcast::<CSSStyleDeclaration>().get_property_value(cx, $id)
            }
            fn $setter(&self, cx: &mut JSContext, value: DOMString) -> ErrorResult {
                debug_assert!(
                    $id.enabled_for_all_content(),
                    "Someone forgot a #[Pref] annotation"
                );
                self.upcast::<CSSStyleDeclaration>().set_property(cx, $id, value, DOMString::new())
            }
        )*
    );
);
pub(crate) use css_properties;

impl CSSStyleProperties {
    #[cfg_attr(crown, expect(crown::unrooted_must_root))]
    pub(crate) fn new(
        cx: &mut JSContext,
        global: &Window,
        owner: CSSStyleOwner,
        pseudo: Option<PseudoElement>,
        modification_access: CSSModificationAccess,
    ) -> DomRoot<CSSStyleProperties> {
        reflect_dom_object(
            cx,
            Box::new(CSSStyleProperties {
                style_declaration: CSSStyleDeclaration::new_inherited(
                    owner,
                    pseudo,
                    modification_access,
                ),
            }),
            global,
        )
    }
}

impl CSSStylePropertiesMethods<crate::DomTypeHolder> for CSSStyleProperties {
    /// <https://drafts.csswg.org/cssom/#dom-cssstyleproperties-cssfloat>
    fn CssFloat(&self, cx: &mut JSContext) -> DOMString {
        self.style_declaration
            .get_property_value(cx, PropertyId::NonCustom(LonghandId::Float.into()))
    }

    /// <https://drafts.csswg.org/cssom/#dom-cssstyleproperties-cssfloat>
    fn SetCssFloat(&self, cx: &mut JSContext, value: DOMString) -> ErrorResult {
        self.style_declaration.set_property(
            cx,
            PropertyId::NonCustom(LonghandId::Float.into()),
            value,
            DOMString::new(),
        )
    }

    fn IndexedGetter(&self, no_gc: &NoGC, index: u32) -> Option<DOMString> {
        self.style_declaration.IndexedGetter(no_gc, index)
    }

    fn Length(&self, cx: &JSContext) -> u32 {
        self.style_declaration.Length(cx.no_gc())
    }

    // https://drafts.csswg.org/cssom/#dom-cssstyleproperties-camel-cased-attribute
    style::css_properties_accessors!(css_properties);
}
