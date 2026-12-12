/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::cell::RefCell;

use dom_struct::dom_struct;
use js::context::JSContext;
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
    CSSModificationAccess, CSSPropertyDeclarationBlock, CSSStyleDeclaration, CSSStyleOwner,
};
use crate::dom::css::cssstyleproperties::css_properties;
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
                    CSSStyleOwner::CSSRule(
                        Dom::from_ref(rule.upcast()),
                        RefCell::new(CSSPropertyDeclarationBlock::PropertyDeclarationBlock(block)),
                    ),
                    None,
                    CSSModificationAccess::ReadWrite,
                ),
            }),
            window,
        )
    }
}

impl CSSPositionTryDescriptorsMethods<crate::DomTypeHolder> for CSSPositionTryDescriptors {
    css_properties!(
        // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-margin>
        [
            Margin,
            SetMargin,
            PropertyId::NonCustom(ShorthandId::Margin.into())
        ],
        // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-margintop>
        [
            MarginTop,
            SetMarginTop,
            PropertyId::NonCustom(LonghandId::MarginTop.into())
        ],
        // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-marginright>
        [
            MarginRight,
            SetMarginRight,
            PropertyId::NonCustom(LonghandId::MarginRight.into())
        ],
        // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-marginbottom>
        [
            MarginBottom,
            SetMarginBottom,
            PropertyId::NonCustom(LonghandId::MarginBottom.into())
        ],
        // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-marginleft>
        [
            MarginLeft,
            SetMarginLeft,
            PropertyId::NonCustom(LonghandId::MarginLeft.into())
        ],
        // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-marginblock>
        [
            MarginBlock,
            SetMarginBlock,
            PropertyId::NonCustom(ShorthandId::MarginBlock.into())
        ],
        // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-marginblockstart>
        [
            MarginBlockStart,
            SetMarginBlockStart,
            PropertyId::NonCustom(LonghandId::MarginBlockStart.into())
        ],
        // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-marginblockend>
        [
            MarginBlockEnd,
            SetMarginBlockEnd,
            PropertyId::NonCustom(LonghandId::MarginBlockEnd.into())
        ],
        // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-margininline>
        [
            MarginInline,
            SetMarginInline,
            PropertyId::NonCustom(ShorthandId::MarginInline.into())
        ],
        // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-margininlinestart>
        [
            MarginInlineStart,
            SetMarginInlineStart,
            PropertyId::NonCustom(LonghandId::MarginInlineStart.into())
        ],
        // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-margininlineend>
        [
            MarginInlineEnd,
            SetMarginInlineEnd,
            PropertyId::NonCustom(LonghandId::MarginInlineEnd.into())
        ],
        // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-margin-top>
        [
            Margin_top,
            SetMargin_top,
            PropertyId::NonCustom(LonghandId::MarginTop.into())
        ],
        // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-margin-right>
        [
            Margin_right,
            SetMargin_right,
            PropertyId::NonCustom(LonghandId::MarginRight.into())
        ],
        // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-margin-bottom>
        [
            Margin_bottom,
            SetMargin_bottom,
            PropertyId::NonCustom(LonghandId::MarginBottom.into())
        ],
        // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-margin-left>
        [
            Margin_left,
            SetMargin_left,
            PropertyId::NonCustom(LonghandId::MarginLeft.into())
        ],
        // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-margin-block>
        [
            Margin_block,
            SetMargin_block,
            PropertyId::NonCustom(ShorthandId::MarginBlock.into())
        ],
        // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-margin-block-start>
        [
            Margin_block_start,
            SetMargin_block_start,
            PropertyId::NonCustom(LonghandId::MarginBlockStart.into())
        ],
        // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-margin-block-end>
        [
            Margin_block_end,
            SetMargin_block_end,
            PropertyId::NonCustom(LonghandId::MarginBlockEnd.into())
        ],
        // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-margin-inline>
        [
            Margin_inline,
            SetMargin_inline,
            PropertyId::NonCustom(ShorthandId::MarginInline.into())
        ],
        // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-margin-inline-start>
        [
            Margin_inline_start,
            SetMargin_inline_start,
            PropertyId::NonCustom(LonghandId::MarginInlineStart.into())
        ],
        // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-margin-inline-end>
        [
            Margin_inline_end,
            SetMargin_inline_end,
            PropertyId::NonCustom(LonghandId::MarginInlineEnd.into())
        ],
        // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-inset>
        [
            Inset,
            SetInset,
            PropertyId::NonCustom(ShorthandId::Inset.into())
        ],
        // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-insetblock>
        [
            InsetBlock,
            SetInsetBlock,
            PropertyId::NonCustom(ShorthandId::InsetBlock.into())
        ],
        // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-insetblockstart>
        [
            InsetBlockStart,
            SetInsetBlockStart,
            PropertyId::NonCustom(LonghandId::InsetBlockStart.into())
        ],
        // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-insetblockend>
        [
            InsetBlockEnd,
            SetInsetBlockEnd,
            PropertyId::NonCustom(LonghandId::InsetBlockEnd.into())
        ],
        // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-insetinline>
        [
            InsetInline,
            SetInsetInline,
            PropertyId::NonCustom(ShorthandId::InsetInline.into())
        ],
        // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-insetinlinestart>
        [
            InsetInlineStart,
            SetInsetInlineStart,
            PropertyId::NonCustom(LonghandId::InsetInlineStart.into())
        ],
        // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-insetinlineend>
        [
            InsetInlineEnd,
            SetInsetInlineEnd,
            PropertyId::NonCustom(LonghandId::InsetInlineEnd.into())
        ],
        // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-top>
        [Top, SetTop, PropertyId::NonCustom(LonghandId::Top.into())],
        // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-left>
        [
            Left,
            SetLeft,
            PropertyId::NonCustom(LonghandId::Left.into())
        ],
        // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-right>
        [
            Right,
            SetRight,
            PropertyId::NonCustom(LonghandId::Right.into())
        ],
        // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-bottom>
        [
            Bottom,
            SetBottom,
            PropertyId::NonCustom(LonghandId::Bottom.into())
        ],
        // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-inset-block>
        [
            Inset_block,
            SetInset_block,
            PropertyId::NonCustom(ShorthandId::InsetBlock.into())
        ],
        // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-inset-block-start>
        [
            Inset_block_start,
            SetInset_block_start,
            PropertyId::NonCustom(LonghandId::InsetBlockStart.into())
        ],
        // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-inset-block-end>
        [
            Inset_block_end,
            SetInset_block_end,
            PropertyId::NonCustom(LonghandId::InsetBlockEnd.into())
        ],
        // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-inset-inline>
        [
            Inset_inline,
            SetInset_inline,
            PropertyId::NonCustom(ShorthandId::InsetInline.into())
        ],
        // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-inset-inline-start>
        [
            Inset_inline_start,
            SetInset_inline_start,
            PropertyId::NonCustom(LonghandId::InsetInlineStart.into())
        ],
        // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-inset-inline-end>
        [
            Inset_inline_end,
            SetInset_inline_end,
            PropertyId::NonCustom(LonghandId::InsetInlineEnd.into())
        ],
        // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-width>
        [
            Width,
            SetWidth,
            PropertyId::NonCustom(LonghandId::Width.into())
        ],
        // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-minwidth>
        [
            MinWidth,
            SetMinWidth,
            PropertyId::NonCustom(LonghandId::MinWidth.into())
        ],
        // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-maxwidth>
        [
            MaxWidth,
            SetMaxWidth,
            PropertyId::NonCustom(LonghandId::MaxWidth.into())
        ],
        // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-height>
        [
            Height,
            SetHeight,
            PropertyId::NonCustom(LonghandId::Height.into())
        ],
        // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-minheight>
        [
            MinHeight,
            SetMinHeight,
            PropertyId::NonCustom(LonghandId::MinHeight.into())
        ],
        // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-maxheight>
        [
            MaxHeight,
            SetMaxHeight,
            PropertyId::NonCustom(LonghandId::MaxHeight.into())
        ],
        // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-blocksize>
        [
            BlockSize,
            SetBlockSize,
            PropertyId::NonCustom(LonghandId::BlockSize.into())
        ],
        // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-minblocksize>
        [
            MinBlockSize,
            SetMinBlockSize,
            PropertyId::NonCustom(LonghandId::MinBlockSize.into())
        ],
        // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-maxblocksize>
        [
            MaxBlockSize,
            SetMaxBlockSize,
            PropertyId::NonCustom(LonghandId::MaxBlockSize.into())
        ],
        // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-inlinesize>
        [
            InlineSize,
            SetInlineSize,
            PropertyId::NonCustom(LonghandId::InlineSize.into())
        ],
        // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-mininlinesize>
        [
            MinInlineSize,
            SetMinInlineSize,
            PropertyId::NonCustom(LonghandId::MinInlineSize.into())
        ],
        // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-maxinlinesize>
        [
            MaxInlineSize,
            SetMaxInlineSize,
            PropertyId::NonCustom(LonghandId::MaxInlineSize.into())
        ],
        // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-min-width>
        [
            Min_width,
            SetMin_width,
            PropertyId::NonCustom(LonghandId::MinWidth.into())
        ],
        // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-max-width>
        [
            Max_width,
            SetMax_width,
            PropertyId::NonCustom(LonghandId::MaxWidth.into())
        ],
        // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-min-height>
        [
            Min_height,
            SetMin_height,
            PropertyId::NonCustom(LonghandId::MinHeight.into())
        ],
        // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-max-height>
        [
            Max_height,
            SetMax_height,
            PropertyId::NonCustom(LonghandId::MaxHeight.into())
        ],
        // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-block-size>
        [
            Block_size,
            SetBlock_size,
            PropertyId::NonCustom(LonghandId::BlockSize.into())
        ],
        // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-min-block-size>
        [
            Min_block_size,
            SetMin_block_size,
            PropertyId::NonCustom(LonghandId::MinBlockSize.into())
        ],
        // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-max-block-size>
        [
            Max_block_size,
            SetMax_block_size,
            PropertyId::NonCustom(LonghandId::MaxBlockSize.into())
        ],
        // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-inline-size>
        [
            Inline_size,
            SetInline_size,
            PropertyId::NonCustom(LonghandId::InlineSize.into())
        ],
        // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-min-inline-size>
        [
            Min_inline_size,
            SetMin_inline_size,
            PropertyId::NonCustom(LonghandId::MinInlineSize.into())
        ],
        // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-max-inline-size>
        [
            Max_inline_size,
            SetMax_inline_size,
            PropertyId::NonCustom(LonghandId::MaxInlineSize.into())
        ],
        // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-placeself>
        [
            PlaceSelf,
            SetPlaceSelf,
            PropertyId::NonCustom(ShorthandId::PlaceSelf.into())
        ],
        // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-alignself>
        [
            AlignSelf,
            SetAlignSelf,
            PropertyId::NonCustom(LonghandId::AlignSelf.into())
        ],
        // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-justifyself>
        [
            JustifySelf,
            SetJustifySelf,
            PropertyId::NonCustom(LonghandId::JustifySelf.into())
        ],
        // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-place-self>
        [
            Place_self,
            SetPlace_self,
            PropertyId::NonCustom(ShorthandId::PlaceSelf.into())
        ],
        // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-align-self>
        [
            Align_self,
            SetAlign_self,
            PropertyId::NonCustom(LonghandId::AlignSelf.into())
        ],
        // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-justify-self>
        [
            Justify_self,
            SetJustify_self,
            PropertyId::NonCustom(LonghandId::JustifySelf.into())
        ],
        // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-positionanchor>
        [
            PositionAnchor,
            SetPositionAnchor,
            PropertyId::NonCustom(LonghandId::PositionAnchor.into())
        ],
        // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-position-anchor>
        [
            Position_anchor,
            SetPosition_anchor,
            PropertyId::NonCustom(LonghandId::PositionAnchor.into())
        ],
        // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-positionarea>
        [
            PositionArea,
            SetPositionArea,
            PropertyId::NonCustom(LonghandId::PositionArea.into())
        ],
        // <https://drafts.csswg.org/css-anchor-position/#dom-csspositiontrydescriptors-position-area>
        [
            Position_area,
            SetPosition_area,
            PropertyId::NonCustom(LonghandId::PositionArea.into())
        ],
    );

    fn Length(&self, cx: &JSContext) -> u32 {
        self.style_declaration.Length(cx.no_gc())
    }

    fn IndexedGetter(&self, cx: &mut JSContext, index: u32) -> Option<DOMString> {
        self.style_declaration.IndexedGetter(cx.no_gc(), index)
    }
}
