/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::cell::RefCell;

use dom_struct::dom_struct;
use js::context::JSContext;
use script_bindings::reflector::reflect_dom_object;
use servo_arc::Arc;
use style::font_face::{DescriptorId, FontFaceRule};
use style::shared_lock::Locked;

use crate::dom::GlobalScope;
use crate::dom::bindings::codegen::Bindings::CSSFontFaceDescriptorsBinding::CSSFontFaceDescriptorsMethods;
use crate::dom::bindings::inheritance::Castable;
use crate::dom::bindings::root::{Dom, DomRoot};
use crate::dom::bindings::str::DOMString;
use crate::dom::css::cssfontfacerule::CSSFontFaceRule;
use crate::dom::cssstyledeclaration::{
    CSSModificationAccess, CSSPropertyDeclarationBlock, CSSPropertyDeclarationBlockRef,
    CSSStyleDeclaration, CSSStyleOwner,
};

#[dom_struct]
pub(crate) struct CSSFontFaceDescriptors {
    style_declaration: CSSStyleDeclaration,
}

impl CSSFontFaceDescriptors {
    pub(crate) fn new_inherited(
        font_face_rule: &CSSFontFaceRule,
        rule: Arc<Locked<FontFaceRule>>,
    ) -> CSSFontFaceDescriptors {
        CSSFontFaceDescriptors {
            // FIXME: Don't use CSSModificationAccess::Readonly
            style_declaration: CSSStyleDeclaration::new_inherited(
                CSSStyleOwner::CSSRule(
                    Dom::from_ref(font_face_rule.upcast()),
                    RefCell::new(CSSPropertyDeclarationBlock::FontFaceRule(rule)),
                ),
                None,
                CSSModificationAccess::Readonly,
            ),
        }
    }

    pub(crate) fn new(
        cx: &mut JSContext,
        global: &GlobalScope,
        font_face_rule: &CSSFontFaceRule,
        rule: Arc<Locked<FontFaceRule>>,
    ) -> DomRoot<CSSFontFaceDescriptors> {
        reflect_dom_object(
            cx,
            Box::new(CSSFontFaceDescriptors::new_inherited(font_face_rule, rule)),
            global,
        )
    }

    /// <https://drafts.csswg.org/cssom/#dom-cssstyledeclaration-getpropertyvalue>
    pub(crate) fn get_property_value(&self, property: &str) -> DOMString {
        let Ok(descriptor_id) = DescriptorId::from_ident(property) else {
            return Default::default();
        };
        self.get_descriptor_value(descriptor_id)
    }

    fn with_block<F, R>(&self, f: F) -> R
    where
        F: FnOnce(&FontFaceRule) -> R,
    {
        self.style_declaration.with_declaration_block(|desc| {
            if let CSSPropertyDeclarationBlockRef::FontFaceRule(desc_inner) = desc {
                f(desc_inner)
            } else {
                unreachable!("CSSFontFaceDescriptors should always be backed by a FontFaceRule")
            }
        })
    }

    /// Retrieve the name of a given descriptor in the `@font-face` rule.
    pub(crate) fn get_descriptor_name_by_index(&self, index: u32) -> Option<DOMString> {
        self.with_block(|rule| {
            let descriptor_id_at_index = rule.descriptors.at(index as usize)?;

            Some(descriptor_id_at_index.name().into())
        })
    }

    pub(crate) fn get_descriptor_value(&self, descriptor_id: DescriptorId) -> DOMString {
        let mut string = String::new();
        self.with_block(|rule| {
            rule.descriptors
                .get(descriptor_id, &mut string)
                .expect("Writing to a string should never fail")
        });

        string.into()
    }

    /// Return the number of descriptors in this `@font-face` rule.
    pub(crate) fn descriptor_length(&self) -> usize {
        self.with_block(|rule| rule.descriptors.len())
    }
}

impl CSSFontFaceDescriptorsMethods<crate::DomTypeHolder> for CSSFontFaceDescriptors {
    /// <https://drafts.csswg.org/css-fonts/#dom-cssfontfacedescriptors-src>
    fn Src(&self) -> DOMString {
        self.get_descriptor_value(DescriptorId::Src)
    }

    /// <https://drafts.csswg.org/css-fonts/#dom-cssfontfacedescriptors-fontfamily>
    fn FontFamily(&self) -> DOMString {
        self.get_descriptor_value(DescriptorId::FontFamily)
    }

    /// <https://drafts.csswg.org/css-fonts/#dom-cssfontfacedescriptors-font-family>
    fn Font_family(&self) -> DOMString {
        self.get_descriptor_value(DescriptorId::FontFamily)
    }

    /// <https://drafts.csswg.org/css-fonts/#dom-cssfontfacedescriptors-fontstyle>
    fn FontStyle(&self) -> DOMString {
        self.get_descriptor_value(DescriptorId::FontStyle)
    }

    /// <https://drafts.csswg.org/css-fonts/#dom-cssfontfacedescriptors-font-style>
    fn Font_style(&self) -> DOMString {
        self.get_descriptor_value(DescriptorId::FontStyle)
    }

    /// <https://drafts.csswg.org/css-fonts/#dom-cssfontfacedescriptors-fontweight>
    fn FontWeight(&self) -> DOMString {
        self.get_descriptor_value(DescriptorId::FontWeight)
    }

    /// <https://drafts.csswg.org/css-fonts/#dom-cssfontfacedescriptors-font-weight>
    fn Font_weight(&self) -> DOMString {
        self.get_descriptor_value(DescriptorId::FontWeight)
    }

    /// <https://drafts.csswg.org/css-fonts/#dom-cssfontfacedescriptors-fontstretch>
    fn FontStretch(&self) -> DOMString {
        self.get_descriptor_value(DescriptorId::FontWidth)
    }

    /// <https://drafts.csswg.org/css-fonts/#dom-cssfontfacedescriptors-font-stretch>
    fn Font_stretch(&self) -> DOMString {
        self.get_descriptor_value(DescriptorId::FontWidth)
    }

    /// <https://drafts.csswg.org/css-fonts/#dom-cssfontfacedescriptors-fontwidth>
    fn FontWidth(&self) -> DOMString {
        self.get_descriptor_value(DescriptorId::FontWidth)
    }

    /// <https://drafts.csswg.org/css-fonts/#dom-cssfontfacedescriptors-font-width>
    fn Font_width(&self) -> DOMString {
        self.get_descriptor_value(DescriptorId::FontWidth)
    }

    /// <https://drafts.csswg.org/css-fonts/#dom-cssfontfacedescriptors-unicoderange>
    fn UnicodeRange(&self) -> DOMString {
        self.get_descriptor_value(DescriptorId::UnicodeRange)
    }

    /// <https://drafts.csswg.org/css-fonts/#dom-cssfontfacedescriptors-unicode-range>
    fn Unicode_range(&self) -> DOMString {
        self.get_descriptor_value(DescriptorId::UnicodeRange)
    }

    /// <https://drafts.csswg.org/css-fonts/#dom-cssfontfacedescriptors-fontfeaturesettings>
    fn FontFeatureSettings(&self) -> DOMString {
        self.get_descriptor_value(DescriptorId::FontFeatureSettings)
    }

    /// <https://drafts.csswg.org/css-fonts/#dom-cssfontfacedescriptors-font-feature-settings>
    fn Font_feature_settings(&self) -> DOMString {
        self.get_descriptor_value(DescriptorId::FontFeatureSettings)
    }

    /// <https://drafts.csswg.org/css-fonts/#dom-cssfontfacedescriptors-fontvariationsettings>
    fn FontVariationSettings(&self) -> DOMString {
        self.get_descriptor_value(DescriptorId::FontVariationSettings)
    }

    /// <https://drafts.csswg.org/css-fonts/#dom-cssfontfacedescriptors-font-variation-settings>
    fn Font_variation_settings(&self) -> DOMString {
        self.get_descriptor_value(DescriptorId::FontVariationSettings)
    }

    /// <https://drafts.csswg.org/css-fonts/#dom-cssfontfacedescriptors-fontdisplay>
    fn FontDisplay(&self) -> DOMString {
        self.get_descriptor_value(DescriptorId::FontDisplay)
    }

    /// <https://drafts.csswg.org/css-fonts/#dom-cssfontfacedescriptors-font-display>
    fn Font_display(&self) -> DOMString {
        self.get_descriptor_value(DescriptorId::FontDisplay)
    }

    /// <https://drafts.csswg.org/css-fonts/#dom-cssfontfacedescriptors-fontlanguageoverride>
    fn FontLanguageOverride(&self) -> DOMString {
        self.get_descriptor_value(DescriptorId::FontLanguageOverride)
    }

    /// <https://drafts.csswg.org/css-fonts/#dom-cssfontfacedescriptors-font-language-override>
    fn Font_language_override(&self) -> DOMString {
        self.get_descriptor_value(DescriptorId::FontLanguageOverride)
    }

    /// <https://drafts.csswg.org/css-fonts/#dom-cssfontfacedescriptors-ascentoverride>
    fn AscentOverride(&self) -> DOMString {
        self.get_descriptor_value(DescriptorId::AscentOverride)
    }

    /// <https://drafts.csswg.org/css-fonts/#dom-cssfontfacedescriptors-ascent-override>
    fn Ascent_override(&self) -> DOMString {
        self.get_descriptor_value(DescriptorId::AscentOverride)
    }

    /// <https://drafts.csswg.org/css-fonts/#dom-cssfontfacedescriptors-descentoverride>
    fn DescentOverride(&self) -> DOMString {
        self.get_descriptor_value(DescriptorId::DescentOverride)
    }

    /// <https://drafts.csswg.org/css-fonts/#dom-cssfontfacedescriptors-descent-override>
    fn Descent_override(&self) -> DOMString {
        self.get_descriptor_value(DescriptorId::DescentOverride)
    }

    /// <https://drafts.csswg.org/css-fonts/#dom-cssfontfacedescriptors-linegapoverride>
    fn LineGapOverride(&self) -> DOMString {
        self.get_descriptor_value(DescriptorId::LineGapOverride)
    }

    /// <https://drafts.csswg.org/css-fonts/#dom-cssfontfacedescriptors-line-gap-override>
    fn Line_gap_override(&self) -> DOMString {
        self.get_descriptor_value(DescriptorId::LineGapOverride)
    }

    fn IndexedGetter(&self, index: u32) -> Option<DOMString> {
        self.get_descriptor_name_by_index(index)
    }
    fn Length(&self, _cx: &JSContext) -> u32 {
        self.descriptor_length() as u32
    }
}
