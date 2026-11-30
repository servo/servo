/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::cell::RefCell;

use dom_struct::dom_struct;
use js::context::{JSContext, NoGC};
use script_bindings::reflector::reflect_dom_object;
use servo_arc::Arc;
use style::properties::{LonghandId, PropertyDeclarationBlock, PropertyId, ShorthandId};
use style::shared_lock::Locked;

use crate::dom::bindings::codegen::Bindings::CSSPositionTryDescriptorsBinding::CSSPositionTryDescriptorsMethods;
use crate::dom::bindings::codegen::Bindings::CSSStyleDeclarationBinding::CSSStyleDeclarationMethods;
use crate::dom::bindings::error::ErrorResult;
use crate::dom::bindings::inheritance::Castable;
use crate::dom::bindings::root::{Dom, DomRoot};
use crate::dom::bindings::str::DOMString;
use crate::dom::css::csspositiontryrule::CSSPositionTryRule;
use crate::dom::css::cssstyledeclaration::{
    CSSModificationAccess, CSSStyleDeclaration, CSSStyleOwner,
};
use crate::dom::window::Window;

/// <https://drafts.csswg.org/css-anchor-position/#csspositiontrydescriptors>
#[dom_struct]
pub(crate) struct CSSPositionTryDescriptors {
    style_declaration: CSSStyleDeclaration,
}

impl CSSPositionTryDescriptors {
    pub(crate) fn new(
        cx: &mut JSContext,
        window: &Window,
        rule: &CSSPositionTryRule,
        block: Arc<Locked<PropertyDeclarationBlock>>,
    ) -> DomRoot<CSSPositionTryDescriptors> {
        reflect_dom_object(
            cx,
            Box::new(CSSPositionTryDescriptors {
                style_declaration: CSSStyleDeclaration::new_inherited(
                    CSSStyleOwner::CSSRule(Dom::from_ref(rule.upcast()), RefCell::new(block)),
                    None,
                    CSSModificationAccess::ReadWrite,
                ),
            }),
            window,
        )
    }

    pub(crate) fn update_property_declaration_block(
        &self,
        block: &Arc<Locked<PropertyDeclarationBlock>>,
    ) {
        self.style_declaration
            .update_property_declaration_block(block);
    }
}

/// <https://drafts.csswg.org/cssom/#dom-cssstyleproperties-camel-cased-attribute>.
macro_rules! property {
    ($getter:ident, $setter:ident, $id:path) => {
        fn $getter(&self, no_gc: &NoGC) -> DOMString {
            self.style_declaration
                .get_property_value(no_gc, PropertyId::NonCustom($id.into()))
        }

        fn $setter(&self, cx: &mut JSContext, value: DOMString) -> ErrorResult {
            self.style_declaration.set_property(
                cx,
                PropertyId::NonCustom($id.into()),
                value,
                DOMString::new(),
            )
        }
    };
}

impl CSSPositionTryDescriptorsMethods<crate::DomTypeHolder> for CSSPositionTryDescriptors {
    // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-margin>
    property!(Margin, SetMargin, ShorthandId::Margin);

    // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-margintop>
    property!(MarginTop, SetMarginTop, LonghandId::MarginTop);

    // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-marginright>
    property!(MarginRight, SetMarginRight, LonghandId::MarginRight);

    // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-marginbottom>
    property!(MarginBottom, SetMarginBottom, LonghandId::MarginBottom);

    // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-marginleft>
    property!(MarginLeft, SetMarginLeft, LonghandId::MarginLeft);

    // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-marginblock>
    property!(MarginBlock, SetMarginBlock, ShorthandId::MarginBlock);

    // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-marginblockstart>
    property!(
        MarginBlockStart,
        SetMarginBlockStart,
        LonghandId::MarginBlockStart
    );

    // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-marginblockend>
    property!(
        MarginBlockEnd,
        SetMarginBlockEnd,
        LonghandId::MarginBlockEnd
    );

    // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-margininline>
    property!(MarginInline, SetMarginInline, ShorthandId::MarginInline);

    // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-margininlinestart>
    property!(
        MarginInlineStart,
        SetMarginInlineStart,
        LonghandId::MarginInlineStart
    );

    // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-margininlineend>
    property!(
        MarginInlineEnd,
        SetMarginInlineEnd,
        LonghandId::MarginInlineEnd
    );

    // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-margin-top>
    property!(Margin_top, SetMargin_top, LonghandId::MarginTop);

    // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-margin-right>
    property!(Margin_right, SetMargin_right, LonghandId::MarginRight);

    // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-margin-bottom>
    property!(Margin_bottom, SetMargin_bottom, LonghandId::MarginBottom);

    // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-margin-left>
    property!(Margin_left, SetMargin_left, LonghandId::MarginLeft);

    // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-margin-block>
    property!(Margin_block, SetMargin_block, ShorthandId::MarginBlock);

    // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-margin-block-start>
    property!(
        Margin_block_start,
        SetMargin_block_start,
        LonghandId::MarginBlockStart
    );

    // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-margin-block-end>
    property!(
        Margin_block_end,
        SetMargin_block_end,
        LonghandId::MarginBlockEnd
    );

    // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-margin-inline>
    property!(Margin_inline, SetMargin_inline, ShorthandId::MarginInline);

    // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-margin-inline-start>
    property!(
        Margin_inline_start,
        SetMargin_inline_start,
        LonghandId::MarginInlineStart
    );

    // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-margin-inline-end>
    property!(
        Margin_inline_end,
        SetMargin_inline_end,
        LonghandId::MarginInlineEnd
    );

    // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-inset>
    property!(Inset, SetInset, ShorthandId::Inset);

    // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-insetblock>
    property!(InsetBlock, SetInsetBlock, ShorthandId::InsetBlock);

    // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-insetblockstart>
    property!(
        InsetBlockStart,
        SetInsetBlockStart,
        LonghandId::InsetBlockStart
    );

    // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-insetblockend>
    property!(InsetBlockEnd, SetInsetBlockEnd, LonghandId::InsetBlockEnd);

    // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-insetinline>
    property!(InsetInline, SetInsetInline, ShorthandId::InsetInline);

    // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-insetinlinestart>
    property!(
        InsetInlineStart,
        SetInsetInlineStart,
        LonghandId::InsetInlineStart
    );

    // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-insetinlineend>
    property!(
        InsetInlineEnd,
        SetInsetInlineEnd,
        LonghandId::InsetInlineEnd
    );

    // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-top>
    property!(Top, SetTop, LonghandId::Top);

    // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-left>
    property!(Left, SetLeft, LonghandId::Left);

    // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-right>
    property!(Right, SetRight, LonghandId::Right);

    // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-bottom>
    property!(Bottom, SetBottom, LonghandId::Bottom);

    // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-inset-block>
    property!(Inset_block, SetInset_block, ShorthandId::InsetBlock);

    // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-inset-block-start>
    property!(
        Inset_block_start,
        SetInset_block_start,
        LonghandId::InsetBlockStart
    );

    // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-inset-block-end>
    property!(
        Inset_block_end,
        SetInset_block_end,
        LonghandId::InsetBlockEnd
    );

    // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-inset-inline>
    property!(Inset_inline, SetInset_inline, ShorthandId::InsetInline);

    // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-inset-inline-start>
    property!(
        Inset_inline_start,
        SetInset_inline_start,
        LonghandId::InsetInlineStart
    );

    // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-inset-inline-end>
    property!(
        Inset_inline_end,
        SetInset_inline_end,
        LonghandId::InsetInlineEnd
    );

    // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-width>
    property!(Width, SetWidth, LonghandId::Width);

    // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-minwidth>
    property!(MinWidth, SetMinWidth, LonghandId::MinWidth);

    // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-maxwidth>
    property!(MaxWidth, SetMaxWidth, LonghandId::MaxWidth);

    // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-height>
    property!(Height, SetHeight, LonghandId::Height);

    // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-minheight>
    property!(MinHeight, SetMinHeight, LonghandId::MinHeight);

    // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-maxheight>
    property!(MaxHeight, SetMaxHeight, LonghandId::MaxHeight);

    // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-blocksize>
    property!(BlockSize, SetBlockSize, LonghandId::BlockSize);

    // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-minblocksize>
    property!(MinBlockSize, SetMinBlockSize, LonghandId::MinBlockSize);

    // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-maxblocksize>
    property!(MaxBlockSize, SetMaxBlockSize, LonghandId::MaxBlockSize);

    // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-inlinesize>
    property!(InlineSize, SetInlineSize, LonghandId::InlineSize);

    // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-mininlinesize>
    property!(MinInlineSize, SetMinInlineSize, LonghandId::MinInlineSize);

    // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-maxinlinesize>
    property!(MaxInlineSize, SetMaxInlineSize, LonghandId::MaxInlineSize);

    // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-min-width>
    property!(Min_width, SetMin_width, LonghandId::MinWidth);

    // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-max-width>
    property!(Max_width, SetMax_width, LonghandId::MaxWidth);

    // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-min-height>
    property!(Min_height, SetMin_height, LonghandId::MinHeight);

    // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-max-height>
    property!(Max_height, SetMax_height, LonghandId::MaxHeight);

    // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-block-size>
    property!(Block_size, SetBlock_size, LonghandId::BlockSize);

    // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-min-block-size>
    property!(Min_block_size, SetMin_block_size, LonghandId::MinBlockSize);

    // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-max-block-size>
    property!(Max_block_size, SetMax_block_size, LonghandId::MaxBlockSize);

    // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-inline-size>
    property!(Inline_size, SetInline_size, LonghandId::InlineSize);

    // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-min-inline-size>
    property!(
        Min_inline_size,
        SetMin_inline_size,
        LonghandId::MinInlineSize
    );

    // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-max-inline-size>
    property!(
        Max_inline_size,
        SetMax_inline_size,
        LonghandId::MaxInlineSize
    );

    // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-placeself>
    property!(PlaceSelf, SetPlaceSelf, ShorthandId::PlaceSelf);

    // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-alignself>
    property!(AlignSelf, SetAlignSelf, LonghandId::AlignSelf);

    // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-justifyself>
    property!(JustifySelf, SetJustifySelf, LonghandId::JustifySelf);

    // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-place-self>
    property!(Place_self, SetPlace_self, ShorthandId::PlaceSelf);

    // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-align-self>
    property!(Align_self, SetAlign_self, LonghandId::AlignSelf);

    // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-justify-self>
    property!(Justify_self, SetJustify_self, LonghandId::JustifySelf);

    // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-positionanchor>
    property!(
        PositionAnchor,
        SetPositionAnchor,
        LonghandId::PositionAnchor
    );

    // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-position-anchor>
    property!(
        Position_anchor,
        SetPosition_anchor,
        LonghandId::PositionAnchor
    );

    // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-positionarea>
    property!(PositionArea, SetPositionArea, LonghandId::PositionArea);

    // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-position-area>
    property!(Position_area, SetPosition_area, LonghandId::PositionArea);

    fn Length(&self, cx: &JSContext) -> u32 {
        self.style_declaration.Length(cx.no_gc())
    }

    fn IndexedGetter(&self, cx: &mut JSContext, index: u32) -> Option<DOMString> {
        self.style_declaration.IndexedGetter(cx.no_gc(), index)
    }
}
