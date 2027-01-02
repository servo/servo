/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */
#![expect(rustdoc::private_intra_doc_links)]

//! Flow layout, also known as block-and-inline layout.

use std::sync::Arc;

use app_units::{Au, MAX_AU};
use inline::InlineFormattingContext;
use layout_api::{LayoutNode, TextAreaSize};
use malloc_size_of_derive::MallocSizeOf;
use rayon::iter::{IndexedParallelIterator, IntoParallelRefIterator, ParallelIterator};
use script::layout_dom::ServoLayoutNode;
use servo_arc::Arc as ServoArc;
use style::Zero;
use style::computed_values::clear::T as StyleClear;
use style::context::{QuirksMode, SharedStyleContext};
use style::logical_geometry::LogicalAxis;
use style::properties::ComputedValues;
use style::servo::selector_parser::PseudoElement;
use style::values::computed::{AlignmentBaseline, BaselineShift};
use style::values::generics::box_::BaselineShiftKeyword;
use style::values::specified::align::AlignFlags;
use style::values::specified::{Display, FieldSizing, TextAlignKeyword};

use crate::cell::ArcRefCell;
use crate::containing_block::{
    ConstraintSpace, ContainingBlock, ContainingBlockSize, IndefiniteContainingBlock,
};
use crate::context::LayoutContext;
use crate::dom::WeakLayoutBox;
use crate::dom_traversal::NodeAndStyleInfo;
use crate::flow::float::{Clear, FloatBox, FloatSide, PlacementAmongFloats, SequentialLayoutState};
use crate::flow::inline::text_run::get_font_for_first_font_for_style;
use crate::flow::inline::{InlineContainerStateFlags, line_height};
use crate::flow::same_formatting_context_block::SameFormattingContextBlock;
use crate::formatting_contexts::{Baselines, IndependentFormattingContext};
use crate::fragment_tree::{
    BaseFragmentInfo, BlockLevelLayoutInfo, BoxFragment, CollapsedBlockMargins, CollapsedMargin,
    Fragment, FragmentAndLogicalRect, FragmentChildren, FragmentFlags, PhysicalBoxSides,
    PositioningFragment, WithLogicalRect,
};
use crate::geom::{AuOrAuto, LogicalRect, LogicalSides, LogicalSides1D, LogicalVec2};
use crate::layout_box_base::{IndependentFormattingContextLayoutResult, LayoutBoxBase};
use crate::positioned::{
    AbsolutelyPositionedBox, PositioningContext, PositioningContextLength, StaticPositionRect,
};
use crate::sizing::{
    self, ComputeInlineContentSizes, ContentSizes, InlineContentSizesResult, LazySize, Size,
    SizeConstraint, Sizes, compute_ratio_dependent_block_size,
};
use crate::style_ext::{
    AspectRatio, ComputedValuesExt, ContentBoxSizesAndPBM, LayoutStyle, PaddingBorderMargin,
};
mod construct;
pub mod float;
pub mod inline;
mod root;
mod same_formatting_context_block;

pub(crate) use construct::{BlockContainerBuilder, BlockLevelCreator};
pub(crate) use root::BoxTree;

#[derive(Debug, MallocSizeOf)]
pub(crate) struct BlockFormattingContext {
    pub contents: BlockContainer,
    pub contains_floats: bool,
    pub kind: BlockFormattingContextKind,
}

// This enum is private in order to require using the `BlockFormattingContextKind`
// methods. This ensures the right variant gets chosen.
#[derive(Debug, MallocSizeOf)]
enum BlockFormattingContextKindInner {
    /// Block formatting context without special behavior.
    Normal,
    /// Block formatting context established by a table cell element
    /// (`display: table-cell`, not necessarily `<td>` or `<th>`).
    /// Note the used `display` value for widgets like `<textarea>` and `<input>`
    /// can't be `table-cell`, so there is no overlap with the other options.
    TableCell,
    /// Block formatting context established by a `<textarea>` HTML element.
    TextArea(TextAreaSize),
    /// Block formatting context established by an `<input>` HTML element
    /// with a `type` that suports the `size` attribute.
    /// The argument is the size determined from that attribute.
    SizableInput(u32),
}

#[derive(Debug, MallocSizeOf)]
pub(crate) struct BlockFormattingContextKind(BlockFormattingContextKindInner);

impl BlockFormattingContextKind {
    /// Determines the correct kind from the provided info.
    /// Do not use this for table cells, use [`Self::table_cell()`] instead.
    #[inline]
    pub(crate) fn new(info: &NodeAndStyleInfo) -> Self {
        if let Some(input_size) = info.node.input_size() {
            Self(BlockFormattingContextKindInner::SizableInput(input_size))
        } else if let Some(textarea_size) = info.node.textarea_size() {
            Self(BlockFormattingContextKindInner::TextArea(textarea_size))
        } else {
            Self(BlockFormattingContextKindInner::Normal)
        }
    }

    /// The block formatting context of a table cell.
    #[inline]
    pub(crate) fn table_cell() -> Self {
        Self(BlockFormattingContextKindInner::TableCell)
    }

    /// The root formatting context of the document, into which the root element
    /// participates as a block-level.
    #[inline]
    pub(crate) fn root() -> Self {
        // We don't have any special behavior for the root, so just pick Normal.
        // However, this method should only be used for the root.
        Self(BlockFormattingContextKindInner::Normal)
    }
}

#[derive(Debug, MallocSizeOf)]
pub(crate) enum BlockContainer {
    BlockLevelBoxes(Vec<ArcRefCell<BlockLevelBox>>),
    InlineFormattingContext(InlineFormattingContext),
}

impl BlockContainer {
    fn contains_floats(&self) -> bool {
        match self {
            BlockContainer::BlockLevelBoxes(boxes) => boxes
                .iter()
                .any(|block_level_box| block_level_box.borrow().contains_floats()),
            BlockContainer::InlineFormattingContext(context) => context.contains_floats,
        }
    }

    pub(crate) fn repair_style(
        &mut self,
        context: &SharedStyleContext,
        node: &ServoLayoutNode,
        new_style: &ServoArc<ComputedValues>,
    ) {
        match self {
            BlockContainer::BlockLevelBoxes(..) => {},
            BlockContainer::InlineFormattingContext(inline_formatting_context) => {
                inline_formatting_context.repair_style(context, node, new_style)
            },
        }
    }

    pub(crate) fn subtree_size(&self) -> usize {
        match self {
            BlockContainer::BlockLevelBoxes(boxes) => boxes
                .iter()
                .map(|block_level_box| block_level_box.borrow().subtree_size())
                .sum(),
            BlockContainer::InlineFormattingContext(inline_formatting_context) => {
                inline_formatting_context.subtree_size()
            },
        }
    }

    pub(crate) fn inline_formatting_context(&self) -> Option<&InlineFormattingContext> {
        match self {
            BlockContainer::BlockLevelBoxes(..) => None,
            BlockContainer::InlineFormattingContext(inline_formatting_context) => {
                Some(inline_formatting_context)
            },
        }
    }
}

#[derive(Debug, MallocSizeOf)]
pub(crate) enum BlockLevelBox {
    Independent(IndependentFormattingContext),
    OutOfFlowAbsolutelyPositionedBox(ArcRefCell<AbsolutelyPositionedBox>),
    OutOfFlowFloatBox(FloatBox),
    OutsideMarker(OutsideMarker),
    SameFormattingContextBlock(SameFormattingContextBlock),
}

impl BlockLevelBox {
    pub(crate) fn repair_style(
        &mut self,
        context: &SharedStyleContext,
        node: &ServoLayoutNode,
        new_style: &ServoArc<ComputedValues>,
    ) {
        match self {
            BlockLevelBox::Independent(independent_formatting_context) => {
                independent_formatting_context.repair_style(context, node, new_style)
            },
            BlockLevelBox::OutOfFlowAbsolutelyPositionedBox(positioned_box) => positioned_box
                .borrow_mut()
                .context
                .repair_style(context, node, new_style),
            BlockLevelBox::OutOfFlowFloatBox(float_box) => {
                float_box.contents.repair_style(context, node, new_style)
            },
            BlockLevelBox::OutsideMarker(outside_marker) => {
                outside_marker.repair_style(context, node, new_style)
            },
            BlockLevelBox::SameFormattingContextBlock(same_formatting_context_block) => {
                same_formatting_context_block.repair_style(context, node, new_style)
            },
        }
    }

    pub(crate) fn with_base<T>(&self, callback: impl FnOnce(&LayoutBoxBase) -> T) -> T {
        match self {
            BlockLevelBox::Independent(independent_formatting_context) => {
                callback(&independent_formatting_context.base)
            },
            BlockLevelBox::OutOfFlowAbsolutelyPositionedBox(positioned_box) => {
                callback(&positioned_box.borrow().context.base)
            },
            BlockLevelBox::OutOfFlowFloatBox(float_box) => callback(&float_box.contents.base),
            BlockLevelBox::OutsideMarker(outside_marker) => callback(&outside_marker.context.base),
            BlockLevelBox::SameFormattingContextBlock(same_formatting_context_block) => {
                callback(&same_formatting_context_block.base)
            },
        }
    }

    pub(crate) fn with_base_mut<T>(&mut self, callback: impl FnOnce(&mut LayoutBoxBase) -> T) -> T {
        match self {
            BlockLevelBox::Independent(independent_formatting_context) => {
                callback(&mut independent_formatting_context.base)
            },
            BlockLevelBox::OutOfFlowAbsolutelyPositionedBox(positioned_box) => {
                callback(&mut positioned_box.borrow_mut().context.base)
            },
            BlockLevelBox::OutOfFlowFloatBox(float_box) => callback(&mut float_box.contents.base),
            BlockLevelBox::OutsideMarker(outside_marker) => {
                callback(&mut outside_marker.context.base)
            },
            BlockLevelBox::SameFormattingContextBlock(same_formatting_context_block) => {
                callback(&mut same_formatting_context_block.base)
            },
        }
    }

    pub(crate) fn attached_to_tree(&self, layout_box: WeakLayoutBox) {
        match self {
            Self::Independent(independent_formatting_context) => {
                independent_formatting_context.attached_to_tree(layout_box)
            },
            Self::OutOfFlowAbsolutelyPositionedBox(positioned_box) => {
                positioned_box.borrow().context.attached_to_tree(layout_box)
            },
            Self::OutOfFlowFloatBox(float_box) => float_box.contents.attached_to_tree(layout_box),
            Self::OutsideMarker(outside_marker) => {
                outside_marker.context.attached_to_tree(layout_box)
            },
            Self::SameFormattingContextBlock(same_formatting_context_block) => {
                same_formatting_context_block
                    .contents
                    .attached_to_tree(layout_box)
            },
        }
    }

    fn contains_floats(&self) -> bool {
        match self {
            BlockLevelBox::SameFormattingContextBlock(same_formatting_context_block) => {
                same_formatting_context_block.contains_floats
            },
            BlockLevelBox::OutOfFlowFloatBox { .. } => true,
            _ => false,
        }
    }

    fn find_block_margin_collapsing_with_parent(
        &self,
        layout_context: &LayoutContext,
        collected_margin: &mut CollapsedMargin,
        containing_block: &ContainingBlock,
    ) -> bool {
        let layout_style = match self {
            BlockLevelBox::SameFormattingContextBlock(same_formatting_context_block) => {
                same_formatting_context_block.layout_style()
            },
            BlockLevelBox::OutOfFlowAbsolutelyPositionedBox(_) |
            BlockLevelBox::OutOfFlowFloatBox(_) => return true,
            BlockLevelBox::OutsideMarker(_) => return false,
            BlockLevelBox::Independent(context) => {
                // FIXME: If the element doesn't fit next to floats, it will get clearance.
                // In that case this should be returning false.
                context.layout_style()
            },
        };

        // FIXME: This should only return false when 'clear' causes clearance.
        let style = layout_style.style();
        if style.get_box().clear != StyleClear::None {
            return false;
        }

        let ContentBoxSizesAndPBM {
            content_box_sizes,
            pbm,
            ..
        } = layout_style.content_box_sizes_and_padding_border_margin(&containing_block.into());
        let margin = pbm.margin.auto_is(Au::zero);
        collected_margin.adjoin_assign(&CollapsedMargin::new(margin.block_start));

        let BlockLevelBox::SameFormattingContextBlock(same_formatting_context_block) = self else {
            return false;
        };

        if !pbm.padding.block_start.is_zero() || !pbm.border.block_start.is_zero() {
            return false;
        }

        let inline_stretch_size = containing_block
            .inline_stretch_size(pbm.padding_border_sums.inline + margin.inline_sum());
        let block_stretch_size =
            containing_block.block_stretch_size(pbm.padding_border_sums.block + margin.block_sum());

        let mut tentative_block_size = content_box_sizes.block.resolve_extrinsic(
            automatic_block_size(layout_context, &same_formatting_context_block.base),
            Au::zero(),
            block_stretch_size,
        );
        let mut has_quirky_block_size = false;
        if skippable_for_block_percentage_quirk(
            layout_context,
            &same_formatting_context_block.base,
            None,
        ) {
            has_quirky_block_size = !tentative_block_size.is_definite();
            tentative_block_size
                .replace_if_indefinite_with(containing_block.maybe_quirky_block_size());
        }

        let get_inline_content_sizes = || {
            // TODO: support preferred aspect ratios on non-replaced boxes
            let preferred_aspect_ratio = None;
            let constraint_space = if has_quirky_block_size {
                ConstraintSpace::new_quirky(
                    tentative_block_size,
                    style,
                    preferred_aspect_ratio,
                    containing_block.style.writing_mode,
                )
            } else {
                ConstraintSpace::new(
                    tentative_block_size,
                    style,
                    preferred_aspect_ratio,
                    containing_block.style.writing_mode,
                )
            };
            self.inline_content_sizes(layout_context, &constraint_space)
                .sizes
        };
        let inline_size = content_box_sizes.inline.resolve(
            LogicalAxis::Inline,
            Size::Stretch,
            Au::zero,
            inline_stretch_size,
            get_inline_content_sizes,
            false,   /* is_table */
            || None, /* ratio_dependent_block_size */
        );

        let containing_block_for_children = ContainingBlock {
            size: if has_quirky_block_size {
                ContainingBlockSize::new_quirky(inline_size, tentative_block_size)
            } else {
                ContainingBlockSize::new(inline_size, tentative_block_size)
            },
            style,
        };

        if !same_formatting_context_block
            .contents
            .find_block_margin_collapsing_with_parent(
                layout_context,
                collected_margin,
                &containing_block_for_children,
            )
        {
            return false;
        }

        if !tentative_block_size.definite_or_min().is_zero() ||
            !pbm.padding_border_sums.block.is_zero()
        {
            return false;
        }

        collected_margin.adjoin_assign(&CollapsedMargin::new(margin.block_end));

        true
    }

    fn subtree_size(&self) -> usize {
        self.with_base(|base| base.subtree_size())
    }
}

#[derive(Clone, Copy, MallocSizeOf, PartialEq)]
pub(crate) struct CollapsibleWithParentStartMargin(bool);

/// The contentes of a BlockContainer created to render a list marker
/// for a list that has `list-style-position: outside`.
#[derive(Debug, MallocSizeOf)]
pub(crate) struct OutsideMarker {
    pub list_item_style: ServoArc<ComputedValues>,
    pub context: IndependentFormattingContext,
}

impl OutsideMarker {
    fn layout(
        &self,
        layout_context: &LayoutContext<'_>,
        containing_block: &ContainingBlock<'_>,
        positioning_context: &mut PositioningContext,
    ) -> FragmentAndLogicalRect {
        let style = &self.context.base.style;
        let containing_block_writing_mode = containing_block.style.writing_mode;
        let preferred_aspect_ratio = self
            .context
            .preferred_aspect_ratio(&LogicalVec2::zero(), containing_block_writing_mode);
        let constraint_space = ConstraintSpace::new(
            SizeConstraint::default(),
            style,
            preferred_aspect_ratio,
            containing_block_writing_mode,
        );
        let content_sizes = self
            .context
            .inline_content_sizes(layout_context, &constraint_space);
        let containing_block_for_children = ContainingBlock {
            size: ContainingBlockSize::new(
                content_sizes.sizes.max_content, /* inline_size */
                SizeConstraint::default(),       /* block_size */
            ),
            style,
        };

        let layout = self.context.layout(
            layout_context,
            positioning_context,
            &containing_block_for_children,
            &containing_block.into(),
            preferred_aspect_ratio,
            &LazySize::intrinsic(),
        );

        let max_inline_size = layout
            .fragments
            .0
            .iter()
            .map(|fragment| fragment.logical_rect.max_inline_position())
            .max()
            .unwrap_or_default();

        // Position the marker beyond the inline start of the border box list item. This needs to
        // take into account the border and padding of the item.
        //
        // TODO: This is the wrong containing block, as it should be the containing block of the
        // parent of this list item. What this means in practice is that the writing mode could be
        // wrong and padding defined as a percentage will be resolved incorrectly.
        //
        // TODO: This should use the LayoutStyle of the list item, not the default one. Currently
        // they are the same, but this could change in the future.
        let pbm_of_list_item =
            LayoutStyle::Default(&self.list_item_style).padding_border_margin(containing_block);
        let content_size = LogicalVec2 {
            inline: max_inline_size,
            block: layout.content_block_size,
        };
        let content_rect = LogicalRect {
            start_corner: LogicalVec2 {
                inline: -max_inline_size -
                    (pbm_of_list_item.border.inline_start +
                        pbm_of_list_item.padding.inline_start),
                block: Zero::zero(),
            },
            size: content_size,
        };

        let mut base_fragment_info = BaseFragmentInfo::anonymous();
        base_fragment_info.flags |= FragmentFlags::IS_OUTSIDE_LIST_ITEM_MARKER;

        let fragment = Fragment::Box(
            BoxFragment::new(
                base_fragment_info,
                style.clone(),
                layout.fragments,
                content_size.to_physical_size(containing_block.style.writing_mode),
                PhysicalBoxSides::zero(),
                layout.specific_layout_info,
            )
            .with_baselines(
                layout.baselines,
                containing_block.style.writing_mode,
                self.context.is_block_container(),
            )
            .into(),
        );
        WithLogicalRect::new(fragment, content_rect)
    }

    fn repair_style(
        &mut self,
        context: &SharedStyleContext,
        node: &ServoLayoutNode,
        new_style: &ServoArc<ComputedValues>,
    ) {
        self.list_item_style = node
            .parent_style(context)
            .expect("::marker must have an originatign element");
        self.context.repair_style(context, node, new_style);
    }
}

/// The used value of `align-content` for a block formatting context.
#[derive(PartialEq)]
pub(crate) enum ContentAlignment {
    Start,
    SafeEnd,
    UnsafeEnd,
    SafeCenter,
    UnsafeCenter,
    Baseline,
}

impl ContentAlignment {
    pub(crate) fn resolve_offset(
        &self,
        free_space: impl FnOnce() -> Au,
        baseline: impl FnOnce() -> Au,
    ) -> Au {
        match self {
            Self::Start => Au::zero(),
            Self::SafeEnd => Au::zero().max(free_space()),
            Self::UnsafeEnd => free_space(),
            Self::SafeCenter => Au::zero().max(free_space() / 2),
            Self::UnsafeCenter => free_space() / 2,
            Self::Baseline => baseline(),
        }
    }
}

impl BlockFormattingContext {
    pub(super) fn layout(
        &self,
        layout_context: &LayoutContext,
        positioning_context: &mut PositioningContext,
        containing_block: &ContainingBlock,
        lazy_block_size: &LazySize,
        base: Option<&LayoutBoxBase>,
    ) -> IndependentFormattingContextLayoutResult {
        let mut sequential_layout_state =
            if self.contains_floats || !layout_context.allow_parallel_layout {
                Some(SequentialLayoutState::new(containing_block.inline_size()))
            } else {
                None
            };

        // Since this is an independent formatting context, we don't ignore block margins when
        // resolving a stretch block size of the children.
        // https://drafts.csswg.org/css-sizing-4/#stretch-fit-sizing
        let ignore_block_margins_for_stretch = LogicalSides1D::new(false, false);

        // Store the current length of the positioning context, because below we may need to
        // adjust the static positions of the abspos within this BFC.
        let previous_positioning_context_len = positioning_context.len();

        let mut flow_layout = self.contents.layout(
            layout_context,
            positioning_context,
            containing_block,
            sequential_layout_state.as_mut(),
            CollapsibleWithParentStartMargin(false),
            ignore_block_margins_for_stretch,
        );
        debug_assert!(
            !flow_layout
                .collapsible_margins_in_children
                .collapsed_through
        );

        // The content height of a BFC root should include any float participating in that BFC
        // (https://drafts.csswg.org/css2/#root-height), we implement this by imagining there is
        // an element with `clear: both` after the actual contents.
        let clearance = sequential_layout_state.and_then(|sequential_layout_state| {
            sequential_layout_state.calculate_clearance(Clear::Both, &CollapsedMargin::zero())
        });

        let content_block_size = flow_layout.content_block_size +
            flow_layout.collapsible_margins_in_children.end.solve() +
            clearance.unwrap_or_default();

        let intrinsic_block_size = (|| match &self.kind.0 {
            BlockFormattingContextKindInner::TextArea(textarea_size)
                if base
                    .is_some_and(|base| *base.style.get_field_sizing() == FieldSizing::Fixed) =>
            {
                // Use the "textarea effective height" as the intrinsic block size.
                //
                // <https://html.spec.whatwg.org/multipage/#textarea-effective-height>
                // > The "textarea effective height" of a textarea element is the height in CSS pixels
                // > of the number of lines given by the element's character height, plus the height
                // > of a scrollbar in CSS pixels.
                //
                // TODO(mttr): This should take scrollbar size into consideration.
                let style = &base?.style;
                let font_ref =
                    get_font_for_first_font_for_style(style, &layout_context.font_context)?;
                let line_height = line_height(
                    style,
                    font_ref.horizontal_metrics(),
                    &InlineContainerStateFlags::empty(),
                );
                let rows = i32::try_from(textarea_size.rows).unwrap_or(i32::MAX);
                Some(line_height * rows)
            },
            _ => None,
        })()
        .unwrap_or(content_block_size);

        let mut apply_align_content = || {
            // Don't handle `align-content` for table cells, since at this point we still
            // don't know how tall they will be. It's instead handled during table layout.
            if self.is_table_cell() {
                return;
            }
            // Also no need to do anything for the initial containing block.
            let Some(base) = base else {
                return;
            };

            let content_alignment = self.content_alignment(base);

            // No need to do anything for `start`. `baseline` is broken outside table cells,
            // treat it as `start` for now (<https://github.com/w3c/csswg-drafts/issues/13421>).
            if matches!(
                content_alignment,
                ContentAlignment::Start | ContentAlignment::Baseline
            ) {
                return;
            }

            flow_layout.depends_on_block_constraints = true;
            let align_offset = content_alignment.resolve_offset(
                // Compute the free space: final block size minus block size of the contents.
                // Note that the alignment subject is the actual contents of the box, even if
                // the intrinsic block size is different (as is the case with <textarea>)
                || lazy_block_size.resolve(|| intrinsic_block_size) - content_block_size,
                || unreachable!("Should have already returned for baseline"),
            );
            if align_offset.is_zero() {
                return;
            }

            // Create an `AnonymousFragment` that contains the fragments of the contents,
            // and place it as desired.
            let align_fragment_size = LogicalVec2 {
                inline: containing_block.inline_size(),
                block: content_block_size,
            };
            let align_fragment_rect = LogicalRect {
                start_corner: LogicalVec2 {
                    inline: Au::zero(),
                    block: align_offset,
                },
                size: align_fragment_size,
            };
            positioning_context.adjust_static_position_of_hoisted_fragments(
                &align_fragment_rect,
                containing_block.style.writing_mode,
                previous_positioning_context_len,
            );
            let align_fragment = PositioningFragment::new_anonymous(
                base.style.clone(),
                align_fragment_size,
                std::mem::take(&mut flow_layout.fragments),
                false, /* is_line_box */
            );
            flow_layout.baselines = flow_layout.baselines.offset(align_offset);
            flow_layout.fragments = FragmentChildren(vec![WithLogicalRect::new(
                Fragment::Positioning(align_fragment),
                align_fragment_rect,
            )]);
        };
        apply_align_content();

        IndependentFormattingContextLayoutResult {
            fragments: flow_layout.fragments,
            content_block_size: intrinsic_block_size,
            content_inline_size_for_table: None,
            baselines: flow_layout.baselines,
            depends_on_block_constraints: flow_layout.depends_on_block_constraints,
            specific_layout_info: None,
            collapsible_margins_in_children: CollapsedBlockMargins::zero(),
        }
    }

    pub(crate) fn content_alignment(&self, base: &LayoutBoxBase) -> ContentAlignment {
        let align_content_style = base.style.get_align_content().primary();

        // If no overflow alignment is specified, the spec describes a "smart" behavior.
        // But if that isn't implemented, the default behavior must be `safe` on block
        // containers. See <https://drafts.csswg.org/css-align/#auto-safety-default>.
        let is_safe = align_content_style.flags() != AlignFlags::UNSAFE;

        match align_content_style.value() {
            // - On table cells, `align-content: normal` defers to `vertical-align`.
            //   The spec still assumes that `vertical-align` is a longhand, so it's not very
            //   clear if this logic is completely correct, but it seems to match Firefox.
            //   See <https://github.com/w3c/csswg-drafts/issues/13458>.
            // - On `<button>` or `<input>` laid out as a button, and also on `<select>`,
            //   it behaves as `safe center`.
            //   On textual or password `<input>`, it behaves as `unsafe center`.
            //   See <https://github.com/w3c/csswg-drafts/issues/14190>.
            // - Otherwise behaves as `start`.
            AlignFlags::NORMAL if self.is_table_cell() => match base.style.get_baseline_shift() {
                BaselineShift::Keyword(BaselineShiftKeyword::Top) => ContentAlignment::Start,
                BaselineShift::Keyword(BaselineShiftKeyword::Bottom) => ContentAlignment::SafeEnd,
                _ => match base.style.get_alignment_baseline() {
                    AlignmentBaseline::Middle => ContentAlignment::SafeCenter,
                    _ => ContentAlignment::Baseline,
                },
            },
            AlignFlags::NORMAL => {
                let flags = base.base_fragment_info.flags;
                if flags.contains(FragmentFlags::IS_TEXTUAL_OR_PASSWORD_INPUT_ELEMENT) {
                    ContentAlignment::UnsafeCenter
                } else if flags
                    .intersects(FragmentFlags::IS_BUTTON | FragmentFlags::IS_SELECT_ELEMENT)
                {
                    ContentAlignment::SafeCenter
                } else {
                    ContentAlignment::Start
                }
            },

            // Explicit <content-position>.
            AlignFlags::CENTER if is_safe => ContentAlignment::SafeCenter,
            AlignFlags::CENTER => ContentAlignment::UnsafeCenter,
            AlignFlags::START | AlignFlags::FLEX_START => ContentAlignment::Start,
            AlignFlags::END | AlignFlags::FLEX_END if is_safe => ContentAlignment::SafeEnd,
            AlignFlags::END | AlignFlags::FLEX_END => ContentAlignment::UnsafeEnd,

            // For <content-distribution>, use the fallback alignment.
            AlignFlags::SPACE_AROUND | AlignFlags::SPACE_EVENLY => ContentAlignment::SafeCenter,
            AlignFlags::SPACE_BETWEEN | AlignFlags::STRETCH => ContentAlignment::Start,

            // The CSSWG resolved to unship the baseline values for `align-content`, and Blink
            // doesn't even parse `align-content: last baseline`, so don't bother telling them
            // apart. For now, treat them as `vertical-align: baseline` on table cells.
            // See <https://github.com/w3c/csswg-drafts/issues/13421>
            AlignFlags::BASELINE | AlignFlags::LAST_BASELINE => ContentAlignment::Baseline,

            // Other `AlignFlags` values shouldn't be valid for `align-content`.
            unexpected => {
                debug_assert!(false, "Unexpected align-content value: {:?}", unexpected);
                ContentAlignment::Start
            },
        }
    }

    #[inline]
    pub(crate) fn layout_style<'a>(&self, base: &'a LayoutBoxBase) -> LayoutStyle<'a> {
        LayoutStyle::Default(&base.style)
    }

    pub(crate) fn repair_style(
        &mut self,
        context: &SharedStyleContext,
        node: &ServoLayoutNode,
        new_style: &ServoArc<ComputedValues>,
    ) {
        self.contents.repair_style(context, node, new_style);
    }

    pub(crate) fn attached_to_tree(&self, layout_box: WeakLayoutBox) {
        self.contents.attached_to_tree(layout_box);
    }

    pub(crate) fn inline_formatting_context(&self) -> Option<&InlineFormattingContext> {
        self.contents.inline_formatting_context()
    }

    #[inline]
    pub(crate) fn is_table_cell(&self) -> bool {
        matches!(self.kind.0, BlockFormattingContextKindInner::TableCell)
    }
}

impl ComputeInlineContentSizes for BlockFormattingContext {
    fn compute_inline_content_sizes(
        &self,
        layout_context: &LayoutContext,
        constraint_space: &ConstraintSpace,
    ) -> InlineContentSizesResult {
        let from_input_size = |size: u32| {
            // This applies the *converting a character width to pixels* algorithm
            // as specified in HTML5 § 14.5.4.
            // FIXME(#4378): Implement the calculation of average character width for
            //               textual input correctly.
            let reference_font_size = constraint_space.style.get_font().font_size.computed_size();
            let average_advance = reference_font_size * 0.5;
            let max_advance = reference_font_size;
            let intrinsic_size = (average_advance * (size as f32 - 1.0) + max_advance).finite();
            InlineContentSizesResult {
                sizes: Au::from(intrinsic_size).into(),
                depends_on_block_constraints: false,
            }
        };
        match self.kind.0 {
            BlockFormattingContextKindInner::SizableInput(size)
                if *constraint_space.style.get_field_sizing() == FieldSizing::Fixed =>
            {
                from_input_size(size)
            },
            // TODO(mttr) ServoCharacterWidth uses the size math for <input type="text">, but
            // the math for <textarea> is a little different since we need to take
            // scrollbar size into consideration (but we don't have a scrollbar yet!)
            //
            // <https://html.spec.whatwg.org/multipage/#textarea-effective-width>
            BlockFormattingContextKindInner::TextArea(ref textarea_size)
                if *constraint_space.style.get_field_sizing() == FieldSizing::Fixed =>
            {
                from_input_size(textarea_size.columns)
            },
            _ => self
                .contents
                .compute_inline_content_sizes(layout_context, constraint_space),
        }
    }
}

/// Finds the min/max-content inline size of the block-level children of a block container.
/// The in-flow boxes will stack vertically, so we only need to consider the maximum size.
/// But floats can flow horizontally depending on 'clear', so we may need to sum their sizes.
/// CSS 2 does not define the exact algorithm, this logic is based on the behavior observed
/// on Gecko and Blink.
fn compute_inline_content_sizes_for_block_level_boxes(
    boxes: &[ArcRefCell<BlockLevelBox>],
    layout_context: &LayoutContext,
    containing_block: &IndefiniteContainingBlock,
) -> InlineContentSizesResult {
    let get_box_info = |box_: &ArcRefCell<BlockLevelBox>| {
        match &*box_.borrow() {
            BlockLevelBox::OutOfFlowAbsolutelyPositionedBox(_) |
            BlockLevelBox::OutsideMarker { .. } => None,
            BlockLevelBox::OutOfFlowFloatBox(float_box) => {
                let inline_content_sizes_result = float_box.contents.outer_inline_content_sizes(
                    layout_context,
                    containing_block,
                    &LogicalVec2::zero(),
                    false, /* auto_block_size_stretches_to_containing_block */
                    skippable_for_block_percentage_quirk(
                        layout_context,
                        &float_box.contents.base,
                        Some(&float_box.contents),
                    ),
                );
                let style = &float_box.contents.style();
                let container_writing_mode = containing_block.style.writing_mode;
                Some((
                    inline_content_sizes_result,
                    FloatSide::from_style_and_container_writing_mode(style, container_writing_mode),
                    Clear::from_style_and_container_writing_mode(style, container_writing_mode),
                ))
            },
            BlockLevelBox::SameFormattingContextBlock(same_formatting_context_block) => {
                let base = &same_formatting_context_block.base;
                let contents = &same_formatting_context_block.contents;
                let is_anonymous_block =
                    matches!(base.style.pseudo(), Some(PseudoElement::ServoAnonymousBox));
                let inline_content_sizes_result = sizing::outer_inline(
                    base,
                    &contents.layout_style(base),
                    containing_block,
                    &LogicalVec2::zero(),
                    false,               /* auto_block_size_stretches_to_containing_block */
                    false,               /* is_replaced */
                    !is_anonymous_block, /* establishes_containing_block */
                    skippable_for_block_percentage_quirk(layout_context, base, None),
                    |_| None, /* TODO: support preferred aspect ratios on non-replaced boxes */
                    |constraint_space| {
                        base.inline_content_sizes(layout_context, constraint_space, contents)
                    },
                    |_aspect_ratio| None,
                );
                // A block in the same BFC can overlap floats, it's not moved next to them,
                // so we shouldn't add its size to the size of the floats.
                // Instead, we treat it like an independent block with 'clear: both',
                // except if it's an anonymous block.
                // Presumably, the exception is because an anonymous block will always have
                // inline-level contents, which don't overlap floats. However, the same might
                // also happen with a non-anonymous block, so the logic is a bit arbitrary,
                // but matches other browsers (see #41280).
                let clear = if is_anonymous_block {
                    Clear::None
                } else {
                    Clear::Both
                };
                Some((inline_content_sizes_result, None, clear))
            },
            BlockLevelBox::Independent(independent) => {
                let inline_content_sizes_result = independent.outer_inline_content_sizes(
                    layout_context,
                    containing_block,
                    &LogicalVec2::zero(),
                    false, /* auto_block_size_stretches_to_containing_block */
                    skippable_for_block_percentage_quirk(
                        layout_context,
                        &independent.base,
                        Some(independent),
                    ),
                );
                Some((
                    inline_content_sizes_result,
                    None,
                    Clear::from_style_and_container_writing_mode(
                        independent.style(),
                        containing_block.style.writing_mode,
                    ),
                ))
            },
        }
    };

    /// When iterating the block-level boxes to compute the inline content sizes,
    /// this struct contains the data accumulated up to the current box.
    #[derive(Default)]
    struct AccumulatedData {
        /// Whether the inline size depends on the block one.
        depends_on_block_constraints: bool,
        /// The maximum size seen so far, not including trailing uncleared floats.
        max_size: ContentSizes,
        /// The size of the trailing uncleared floats on the inline-start and
        /// inline-end sides of the containing block.
        floats: LogicalSides1D<ContentSizes>,
    }

    impl AccumulatedData {
        fn max_size_including_uncleared_floats(&self) -> ContentSizes {
            self.max_size.max(self.floats.start.union(&self.floats.end))
        }
        fn clear_floats(&mut self, clear: Clear) {
            match clear {
                Clear::InlineStart => {
                    self.max_size = self.max_size_including_uncleared_floats();
                    self.floats.start = ContentSizes::default();
                },
                Clear::InlineEnd => {
                    self.max_size = self.max_size_including_uncleared_floats();
                    self.floats.end = ContentSizes::default();
                },
                Clear::Both => {
                    self.max_size = self.max_size_including_uncleared_floats();
                    self.floats = LogicalSides1D::default();
                },
                Clear::None => {},
            };
        }
    }

    let accumulate =
        |mut data: AccumulatedData,
         (inline_content_sizes_result, float, clear): (InlineContentSizesResult, _, _)| {
            let size = inline_content_sizes_result.sizes.max(ContentSizes::zero());
            let depends_on_block_constraints =
                inline_content_sizes_result.depends_on_block_constraints;
            data.depends_on_block_constraints |= depends_on_block_constraints;
            data.clear_floats(clear);
            match float {
                Some(FloatSide::InlineStart) => data.floats.start.union_assign(&size),
                Some(FloatSide::InlineEnd) => data.floats.end.union_assign(&size),
                None => {
                    data.max_size
                        .max_assign(data.floats.start.union(&data.floats.end).union(&size));
                    data.floats = LogicalSides1D::default();
                },
            }
            data
        };

    let job_counts = boxes
        .iter()
        .map(|block_level_box| block_level_box.borrow().subtree_size());
    let data = if layout_context.should_parallelize_layout(job_counts) {
        boxes
            .par_iter()
            .filter_map(get_box_info)
            .collect::<Vec<_>>()
            .into_iter()
            .fold(AccumulatedData::default(), accumulate)
    } else {
        boxes
            .iter()
            .filter_map(get_box_info)
            .fold(AccumulatedData::default(), accumulate)
    };
    InlineContentSizesResult {
        depends_on_block_constraints: data.depends_on_block_constraints,
        sizes: data.max_size_including_uncleared_floats(),
    }
}

impl BlockContainer {
    fn layout(
        &self,
        layout_context: &LayoutContext,
        positioning_context: &mut PositioningContext,
        containing_block: &ContainingBlock,
        sequential_layout_state: Option<&mut SequentialLayoutState>,
        collapsible_with_parent_start_margin: CollapsibleWithParentStartMargin,
        ignore_block_margins_for_stretch: LogicalSides1D<bool>,
    ) -> IndependentFormattingContextLayoutResult {
        match self {
            BlockContainer::BlockLevelBoxes(child_boxes) => layout_block_level_children(
                layout_context,
                positioning_context,
                child_boxes,
                containing_block,
                sequential_layout_state,
                collapsible_with_parent_start_margin,
                ignore_block_margins_for_stretch,
            ),
            BlockContainer::InlineFormattingContext(ifc) => ifc.layout(
                layout_context,
                positioning_context,
                containing_block,
                sequential_layout_state,
                collapsible_with_parent_start_margin,
                ignore_block_margins_for_stretch,
            ),
        }
    }

    #[inline]
    pub(crate) fn layout_style<'a>(&self, base: &'a LayoutBoxBase) -> LayoutStyle<'a> {
        LayoutStyle::Default(&base.style)
    }

    pub(crate) fn attached_to_tree(&self, layout_box: WeakLayoutBox) {
        match self {
            Self::BlockLevelBoxes(child_boxes) => {
                for child_box in child_boxes {
                    child_box.borrow_mut().with_base_mut(|base| {
                        base.parent_box.replace(layout_box.clone());
                    });
                }
            },
            Self::InlineFormattingContext(ifc) => ifc.attached_to_tree(layout_box),
        }
    }

    fn find_block_margin_collapsing_with_parent(
        &self,
        layout_context: &LayoutContext,
        collected_margin: &mut CollapsedMargin,
        containing_block_for_children: &ContainingBlock,
    ) -> bool {
        match self {
            BlockContainer::BlockLevelBoxes(boxes) => boxes.iter().all(|block_level_box| {
                block_level_box
                    .borrow()
                    .find_block_margin_collapsing_with_parent(
                        layout_context,
                        collected_margin,
                        containing_block_for_children,
                    )
            }),
            BlockContainer::InlineFormattingContext(context) => context
                .find_block_margin_collapsing_with_parent(
                    layout_context,
                    collected_margin,
                    containing_block_for_children,
                ),
        }
    }
}

impl ComputeInlineContentSizes for BlockContainer {
    fn compute_inline_content_sizes(
        &self,
        layout_context: &LayoutContext,
        constraint_space: &ConstraintSpace,
    ) -> InlineContentSizesResult {
        match &self {
            Self::BlockLevelBoxes(boxes) => compute_inline_content_sizes_for_block_level_boxes(
                boxes,
                layout_context,
                &constraint_space.into(),
            ),
            Self::InlineFormattingContext(context) => {
                context.compute_inline_content_sizes(layout_context, constraint_space)
            },
        }
    }
}

fn layout_block_level_children(
    layout_context: &LayoutContext,
    positioning_context: &mut PositioningContext,
    child_boxes: &[ArcRefCell<BlockLevelBox>],
    containing_block: &ContainingBlock,
    mut sequential_layout_state: Option<&mut SequentialLayoutState>,
    collapsible_with_parent_start_margin: CollapsibleWithParentStartMargin,
    ignore_block_margins_for_stretch: LogicalSides1D<bool>,
) -> IndependentFormattingContextLayoutResult {
    let mut placement_state =
        PlacementState::new(collapsible_with_parent_start_margin, containing_block);

    let mut fragments = match sequential_layout_state {
        Some(ref mut sequential_layout_state) => layout_block_level_children_sequentially(
            layout_context,
            positioning_context,
            child_boxes,
            sequential_layout_state,
            &mut placement_state,
            ignore_block_margins_for_stretch,
        ),
        None => layout_block_level_children_maybe_in_parallel(
            layout_context,
            positioning_context,
            child_boxes,
            &mut placement_state,
            ignore_block_margins_for_stretch,
        ),
    };

    let depends_on_block_constraints = fragments.0.iter().any(|fragment| {
        fragment.fragment.base().is_some_and(|base| {
            base.flags.contains(
                FragmentFlags::SIZE_DEPENDS_ON_BLOCK_CONSTRAINTS_AND_CAN_BE_CHILD_OF_FLEX_ITEM,
            )
        })
    });

    placement_state.adjust_outside_marker_position(&mut fragments);

    let (content_block_size, collapsible_margins_in_children, baselines) = placement_state.finish();
    IndependentFormattingContextLayoutResult {
        fragments,
        content_block_size,
        collapsible_margins_in_children,
        baselines,
        depends_on_block_constraints,
        content_inline_size_for_table: None,
        specific_layout_info: None,
    }
}

fn layout_block_level_children_maybe_in_parallel(
    layout_context: &LayoutContext,
    positioning_context: &mut PositioningContext,
    child_boxes: &[ArcRefCell<BlockLevelBox>],
    placement_state: &mut PlacementState,
    ignore_block_margins_for_stretch: LogicalSides1D<bool>,
) -> FragmentChildren {
    let mut layout_results: Vec<(FragmentAndLogicalRect, PositioningContext)> =
        Vec::with_capacity(child_boxes.len());

    let layout = |child_box: &ArcRefCell<BlockLevelBox>| {
        let mut child_positioning_context = PositioningContext::default();
        let fragment = child_box.borrow().layout(
            layout_context,
            &mut child_positioning_context,
            placement_state.containing_block,
            /* sequential_layout_state = */ None,
            /* collapsible_with_parent_start_margin = */ None,
            ignore_block_margins_for_stretch,
            false, /* has_inline_parent */
        );
        (fragment, child_positioning_context)
    };

    let job_counts = child_boxes
        .iter()
        .map(|block_level_box| block_level_box.borrow().subtree_size());
    if layout_context.should_parallelize_layout(job_counts) {
        child_boxes
            .par_iter()
            .map(layout)
            .collect_into_vec(&mut layout_results);
    } else {
        layout_results.extend(child_boxes.iter().map(layout));
    };

    let fragments = layout_results
        .into_iter()
        .map(|(mut fragment, mut child_positioning_context)| {
            placement_state.place_fragment_and_update_baseline(&mut fragment, None);

            child_positioning_context.adjust_static_position_of_hoisted_fragments(
                &fragment.logical_rect,
                placement_state.containing_block.style.writing_mode,
                PositioningContextLength::zero(),
            );

            positioning_context.append(child_positioning_context);
            fragment
        })
        .collect();
    FragmentChildren(fragments)
}

fn layout_block_level_children_sequentially(
    layout_context: &LayoutContext,
    positioning_context: &mut PositioningContext,
    child_boxes: &[ArcRefCell<BlockLevelBox>],
    sequential_layout_state: &mut SequentialLayoutState,
    placement_state: &mut PlacementState,
    ignore_block_margins_for_stretch: LogicalSides1D<bool>,
) -> FragmentChildren {
    // Because floats are involved, we do layout for this block formatting context in tree
    // order without parallelism. This enables mutable access to a `SequentialLayoutState` that
    // tracks every float encountered so far (again in tree order).
    let fragments = child_boxes
        .iter()
        .map(|child_box| {
            layout_block_level_child(
                layout_context,
                positioning_context,
                &child_box.borrow(),
                Some(sequential_layout_state),
                placement_state,
                ignore_block_margins_for_stretch,
                false, /* has_inline_parent */
            )
        })
        .collect();
    FragmentChildren(fragments)
}

fn layout_block_level_child(
    layout_context: &LayoutContext,
    positioning_context: &mut PositioningContext,
    child_box: &BlockLevelBox,
    mut sequential_layout_state: Option<&mut SequentialLayoutState>,
    placement_state: &mut PlacementState,
    ignore_block_margins_for_stretch: LogicalSides1D<bool>,
    has_inline_parent: bool,
) -> FragmentAndLogicalRect {
    let positioning_context_length_before_layout = positioning_context.len();
    let mut fragment = child_box.layout(
        layout_context,
        positioning_context,
        placement_state.containing_block,
        sequential_layout_state.as_deref_mut(),
        Some(CollapsibleWithParentStartMargin(
            placement_state.next_in_flow_margin_collapses_with_parent_start_margin,
        )),
        ignore_block_margins_for_stretch,
        has_inline_parent,
    );

    placement_state.place_fragment_and_update_baseline(&mut fragment, sequential_layout_state);
    positioning_context.adjust_static_position_of_hoisted_fragments(
        &fragment.logical_rect,
        placement_state.containing_block.style.writing_mode,
        positioning_context_length_before_layout,
    );

    fragment
}

impl BlockLevelBox {
    #[expect(clippy::too_many_arguments)]
    fn layout(
        &self,
        layout_context: &LayoutContext,
        positioning_context: &mut PositioningContext,
        containing_block: &ContainingBlock,
        sequential_layout_state: Option<&mut SequentialLayoutState>,
        collapsible_with_parent_start_margin: Option<CollapsibleWithParentStartMargin>,
        ignore_block_margins_for_stretch: LogicalSides1D<bool>,
        has_inline_parent: bool,
    ) -> FragmentAndLogicalRect {
        let fragment = match self {
            BlockLevelBox::SameFormattingContextBlock(same_formatting_context_block) => {
                same_formatting_context_block
                    .layout_in_flow_non_replaced_block_level_cached(
                        layout_context,
                        positioning_context,
                        containing_block,
                        sequential_layout_state,
                        collapsible_with_parent_start_margin,
                        ignore_block_margins_for_stretch,
                        has_inline_parent,
                    )
                    .map_fragment(Fragment::Box)
            },
            BlockLevelBox::Independent(independent) => positioning_context
                .layout_maybe_position_relative_fragment(
                    layout_context,
                    containing_block,
                    &independent.base,
                    |positioning_context| {
                        independent.layout_in_flow_block_level(
                            layout_context,
                            positioning_context,
                            containing_block,
                            sequential_layout_state,
                            ignore_block_margins_for_stretch,
                            has_inline_parent,
                        )
                    },
                )
                .map_fragment(|fragment| Fragment::Box(Arc::new(fragment))),
            BlockLevelBox::OutOfFlowAbsolutelyPositionedBox(box_) => {
                // The static position of zero here is incorrect, however we do not know
                // the correct positioning until later, in place_block_level_fragment, and
                // this value will be adjusted there.
                let hoisted_box = AbsolutelyPositionedBox::to_hoisted(
                    box_.clone(),
                    // This is incorrect, however we do not know the correct positioning
                    // until later, in PlacementState::place_fragment, and this value will be
                    // adjusted there
                    StaticPositionRect::default(),
                    LogicalVec2 {
                        inline: AlignFlags::START,
                        block: AlignFlags::START,
                    },
                    containing_block.style.writing_mode,
                );
                let hoisted_fragment = hoisted_box.fragment.clone();
                positioning_context.push(hoisted_box);

                // Unused for `AbsoluteOrFixedPositionedPlaceholder` because `Fragment::base()`
                // returns `None`:
                let logical_rect = Default::default();

                WithLogicalRect::new(
                    Fragment::AbsoluteOrFixedPositionedPlaceholder(hoisted_fragment),
                    logical_rect,
                )
            },
            BlockLevelBox::OutOfFlowFloatBox(float_box) => float_box
                .layout(layout_context, positioning_context, containing_block)
                .map_fragment(|fragment| Fragment::Float(Arc::new(fragment))),
            BlockLevelBox::OutsideMarker(outside_marker) => {
                outside_marker.layout(layout_context, containing_block, positioning_context)
            },
        };

        self.with_base(|base| base.set_fragment(fragment.fragment.clone()));

        fragment
    }

    fn inline_content_sizes(
        &self,
        layout_context: &LayoutContext,
        constraint_space: &ConstraintSpace,
    ) -> InlineContentSizesResult {
        let independent_formatting_context = match self {
            BlockLevelBox::Independent(independent) => independent,
            BlockLevelBox::OutOfFlowAbsolutelyPositionedBox(box_) => &box_.borrow().context,
            BlockLevelBox::OutOfFlowFloatBox(float_box) => &float_box.contents,
            BlockLevelBox::OutsideMarker(outside_marker) => &outside_marker.context,
            BlockLevelBox::SameFormattingContextBlock(same_formatting_context_block) => {
                return same_formatting_context_block
                    .inline_content_sizes(layout_context, constraint_space);
            },
        };
        independent_formatting_context.inline_content_sizes(layout_context, constraint_space)
    }
}

impl IndependentFormattingContext {
    /// Lay out an in-flow block-level box that establishes an independent
    /// formatting context in its containing formatting context.
    ///
    /// - <https://drafts.csswg.org/css2/visudet.html#blockwidth>
    /// - <https://drafts.csswg.org/css2/visudet.html#block-replaced-width>
    /// - <https://drafts.csswg.org/css2/visudet.html#normal-block>
    /// - <https://drafts.csswg.org/css2/visudet.html#inline-replaced-height>
    pub(crate) fn layout_in_flow_block_level(
        &self,
        layout_context: &LayoutContext,
        positioning_context: &mut PositioningContext,
        containing_block: &ContainingBlock,
        sequential_layout_state: Option<&mut SequentialLayoutState>,
        ignore_block_margins_for_stretch: LogicalSides1D<bool>,
        has_inline_parent: bool,
    ) -> WithLogicalRect<BoxFragment> {
        if let Some(sequential_layout_state) = sequential_layout_state {
            return self.layout_in_flow_block_level_sequentially(
                layout_context,
                positioning_context,
                containing_block,
                sequential_layout_state,
                ignore_block_margins_for_stretch,
                has_inline_parent,
                self,
            );
        }

        let get_inline_content_sizes = |constraint_space: &ConstraintSpace| {
            self.inline_content_sizes(layout_context, constraint_space)
                .sizes
        };
        let layout_style = self.layout_style();
        let ContainingBlockPaddingAndBorder {
            containing_block: containing_block_for_children,
            pbm,
            block_sizes,
            depends_on_block_constraints,
            tentative_block_size: _,
            block_stretch_size,
            justify_self,
            preferred_aspect_ratio,
            automatic_block_size,
        } = solve_containing_block_padding_and_border_for_in_flow_box(
            layout_context,
            containing_block,
            &layout_style,
            get_inline_content_sizes,
            ignore_block_margins_for_stretch,
            &self.base,
            Some(self),
            has_inline_parent,
        );

        let lazy_block_size = LazySize::new(
            &block_sizes,
            LogicalAxis::Block,
            automatic_block_size,
            Au::zero,
            block_stretch_size,
            layout_style.is_table(),
            compute_ratio_dependent_block_size(
                preferred_aspect_ratio,
                containing_block_for_children.inline_size(),
            ),
        );

        let layout = self.layout(
            layout_context,
            positioning_context,
            &containing_block_for_children,
            &containing_block.into(),
            preferred_aspect_ratio,
            &lazy_block_size,
        );

        let inline_size = layout
            .content_inline_size_for_table
            .unwrap_or(containing_block_for_children.inline_size());
        let block_size = lazy_block_size.resolve(|| layout.content_block_size);

        let ResolvedMargins {
            margin,
            effective_margin_inline_start,
        } = solve_margins(containing_block, &pbm, inline_size, justify_self);

        let content_size = LogicalVec2 {
            block: block_size,
            inline: inline_size,
        };
        let content_rect = LogicalRect {
            start_corner: LogicalVec2 {
                block: pbm.padding.block_start + pbm.border.block_start,
                inline: pbm.padding.inline_start +
                    pbm.border.inline_start +
                    effective_margin_inline_start,
            },
            size: content_size,
        };

        let block_margins_collapsed_with_children = CollapsedBlockMargins::from_margin(&margin);
        let containing_block_writing_mode = containing_block.style.writing_mode;

        let mut base_fragment_info = self.base.base_fragment_info;
        if depends_on_block_constraints {
            base_fragment_info.flags.insert(
                FragmentFlags::SIZE_DEPENDS_ON_BLOCK_CONSTRAINTS_AND_CAN_BE_CHILD_OF_FLEX_ITEM,
            );
        }
        let fragment = BoxFragment::new(
            base_fragment_info,
            self.base.style.clone(),
            layout.fragments,
            content_size.to_physical_size(containing_block_writing_mode),
            PhysicalBoxSides::from_pbm(&pbm, margin, containing_block_writing_mode),
            layout.specific_layout_info,
        )
        .with_baselines(
            layout.baselines,
            containing_block_writing_mode,
            self.is_block_container(),
        )
        .with_block_level_layout_info(block_margins_collapsed_with_children, None);
        WithLogicalRect::new(fragment, content_rect)
    }

    /// Lay out a normal in flow non-replaced block that establishes an independent
    /// formatting context in its containing formatting context but handling sequential
    /// layout concerns, such clearing and placing the content next to floats.
    #[expect(clippy::too_many_arguments)]
    fn layout_in_flow_block_level_sequentially(
        &self,
        layout_context: &LayoutContext<'_>,
        positioning_context: &mut PositioningContext,
        containing_block: &ContainingBlock<'_>,
        sequential_layout_state: &mut SequentialLayoutState,
        ignore_block_margins_for_stretch: LogicalSides1D<bool>,
        has_inline_parent: bool,
        context: &IndependentFormattingContext,
    ) -> WithLogicalRect<BoxFragment> {
        let style = &self.base.style;
        let containing_block_writing_mode = containing_block.style.writing_mode;
        let ContentBoxSizesAndPBM {
            content_box_sizes,
            pbm,
            depends_on_block_constraints,
            ..
        } = self
            .layout_style()
            .content_box_sizes_and_padding_border_margin(&containing_block.into());

        let (margin_block_start, margin_block_end) =
            solve_block_margins_for_in_flow_block_level(&pbm);
        let collapsed_margin_block_start = CollapsedMargin::new(margin_block_start);

        // From https://drafts.csswg.org/css2/#floats:
        // "The border box of a table, a block-level replaced element, or an element in
        //  the normal flow that establishes a new block formatting context (such as an
        //  element with overflow other than visible) must not overlap the margin box of
        //  any floats in the same block formatting context as the element itself. If
        //  necessary, implementations should clear the said element by placing it below
        //  any preceding floats, but may place it adjacent to such floats if there is
        //  sufficient space. They may even make the border box of said element narrower
        //  than defined by section 10.3.3. CSS 2 does not define when a UA may put said
        //  element next to the float or by how much said element may become narrower."
        let mut content_size;
        let mut layout;
        let mut placement_rect;

        // First compute the clear position required by the 'clear' property.
        // The code below may then add extra clearance when the element can't fit
        // next to floats not covered by 'clear'.
        let clear_position = sequential_layout_state.calculate_clear_position(
            Clear::from_style_and_container_writing_mode(style, containing_block_writing_mode),
            &collapsed_margin_block_start,
        );
        let ceiling = clear_position.unwrap_or_else(|| {
            sequential_layout_state.position_without_clearance(&collapsed_margin_block_start)
        });

        // Then compute a tentative block size.
        let pbm_sums = pbm.sums_auto_is_zero(ignore_block_margins_for_stretch);
        let block_stretch_size = containing_block.block_stretch_size(pbm_sums.block);
        let automatic_block_size = automatic_block_size(layout_context, &self.base);
        let is_table = self.is_table();
        let preferred_aspect_ratio =
            self.preferred_aspect_ratio(&pbm.padding_border_sums, containing_block_writing_mode);
        let skippable_for_block_percentage_quirk =
            skippable_for_block_percentage_quirk(layout_context, &context.base, Some(context));

        #[derive(Default)]
        struct Cache {
            min_block_size: Au,
            max_block_size: Option<Au>,
            tentative_block_size: SizeConstraint,
            has_quirky_block_size: bool,
            depends_on_stretch_size: bool,
        }
        let mut cache = Cache {
            depends_on_stretch_size: true,
            ..Default::default()
        };

        let update_cache = |cache: &mut Cache, stretch_size| {
            let tentative_block_content_size = self.tentative_block_content_size_with_dependency(
                preferred_aspect_ratio,
                stretch_size,
                containing_block_writing_mode,
            );
            let (preferred_block_size, min_block_size, max_block_size, depends_on_stretch_size) =
                if let Some(result) = tentative_block_content_size {
                    let (block_content_size, depends_on_stretch_size) = result;
                    let (preferred, min, max) = content_box_sizes.block.resolve_each(
                        automatic_block_size,
                        Au::zero,
                        block_stretch_size,
                        || block_content_size,
                        is_table,
                    );
                    (Some(preferred), min, max, depends_on_stretch_size)
                } else {
                    let (preferred, min, max) = content_box_sizes.block.resolve_each_extrinsic(
                        automatic_block_size,
                        Au::zero(),
                        block_stretch_size,
                    );
                    (preferred, min, max, false)
                };
            cache.min_block_size = min_block_size;
            cache.max_block_size = max_block_size;
            cache.tentative_block_size =
                SizeConstraint::new(preferred_block_size, min_block_size, max_block_size);
            cache.has_quirky_block_size = false;
            if skippable_for_block_percentage_quirk {
                cache.has_quirky_block_size = !cache.tentative_block_size.is_definite();
                cache
                    .tentative_block_size
                    .replace_if_indefinite_with(containing_block.maybe_quirky_block_size());
            }
            cache.depends_on_stretch_size = depends_on_stretch_size;
        };

        // With the tentative block size we can compute the inline min/max-content sizes.
        let get_inline_content_sizes = |cache: &Cache| {
            let constraint_space = if cache.has_quirky_block_size {
                ConstraintSpace::new_quirky(
                    cache.tentative_block_size,
                    style,
                    preferred_aspect_ratio,
                    containing_block_writing_mode,
                )
            } else {
                ConstraintSpace::new(
                    cache.tentative_block_size,
                    style,
                    preferred_aspect_ratio,
                    containing_block_writing_mode,
                )
            };
            self.inline_content_sizes(layout_context, &constraint_space)
                .sizes
        };

        let justify_self = resolve_justify_self(style, containing_block.style, has_inline_parent);
        let automatic_inline_size = automatic_inline_size(justify_self, Some(self));
        let compute_inline_size = |cache: &mut Cache, stretch_size| {
            let stretch_size = Some(stretch_size);
            if cache.depends_on_stretch_size {
                update_cache(cache, stretch_size);
            }
            content_box_sizes.inline.resolve(
                LogicalAxis::Inline,
                automatic_inline_size,
                Au::zero,
                stretch_size,
                || get_inline_content_sizes(cache),
                is_table,
                || None, /* ratio_dependent_block_size */
            )
        };

        let get_lazy_block_size = |inline_size: Au| {
            LazySize::new(
                &content_box_sizes.block,
                LogicalAxis::Block,
                automatic_block_size,
                Au::zero,
                block_stretch_size,
                is_table,
                compute_ratio_dependent_block_size(preferred_aspect_ratio, inline_size),
            )
        };

        // The final inline size can depend on the available space, which depends on where
        // we are placing the box, since floats reduce the available space.
        // Here we assume that `compute_inline_size()` is a monotonically increasing function
        // with respect to the available space. Therefore, if we get the same result for 0
        // and for MAX_AU, it means that the function is constant.
        // TODO: `compute_inline_size()` may not be monotonic with `calc-size()`. For example,
        // `calc-size(stretch, (1px / (size + 1px) + sign(size)) * 1px)` would result in 1px
        // both when the available space is zero and infinity, but it's not constant.
        let inline_size_with_max_available_space = compute_inline_size(&mut cache, MAX_AU);
        let inline_size_with_no_available_space = compute_inline_size(&mut cache, Au::zero());
        if inline_size_with_no_available_space == inline_size_with_max_available_space {
            // If the inline size doesn't depend on the available inline space, we can just
            // compute it with an available inline space of zero. Then, after layout we can
            // compute the block size, and finally place among floats.
            let inline_size = inline_size_with_no_available_space;
            let lazy_block_size = get_lazy_block_size(inline_size);
            layout = self.layout(
                layout_context,
                positioning_context,
                &ContainingBlock {
                    // `cache.tentative_block_size` can only depend on the inline stretch size
                    // for replaced elements, whose layout doesn't use the block size of the
                    // containing block for children.
                    size: if cache.has_quirky_block_size {
                        ContainingBlockSize::new_quirky(inline_size, cache.tentative_block_size)
                    } else {
                        ContainingBlockSize::new(inline_size, cache.tentative_block_size)
                    },
                    style,
                },
                &containing_block.into(),
                preferred_aspect_ratio,
                &lazy_block_size,
            );

            content_size = LogicalVec2 {
                block: lazy_block_size.resolve(|| layout.content_block_size),
                inline: layout.content_inline_size_for_table.unwrap_or(inline_size),
            };

            let mut placement = PlacementAmongFloats::new(
                &sequential_layout_state.floats,
                ceiling,
                content_size + pbm.padding_border_sums,
                &pbm,
            );
            placement_rect = placement.place();
        } else {
            // If the inline size depends on the available space, then we need to iterate
            // the various placement candidates, resolve both the inline and block sizes
            // on each one placement area, and then check if the box actually fits it.
            // As an optimization, we first compute a lower bound of the final box size,
            // and skip placement candidates where not even the lower bound would fit.
            let minimum_size_of_block = LogicalVec2 {
                // For the lower bound of the inline size, simply assume no available space.
                // TODO: this won't work for things like `calc-size(stretch, 100px - size)`,
                // which should result in a bigger size when the available space gets smaller.
                inline: inline_size_with_no_available_space,
                // For the lower bound of the block size, also use the cached data that was
                // computed with no inline available space. If there is a dependency, it will
                // be monotonically increasing.
                // TODO: won't work e.g. for `block-size: calc-size(max-content, 100px - size)`
                // on a stretchable replaced element with an aspect ratio of 1/1: when the
                // inline available space is 0, it will resolve to 100px, but for 100px it
                // will resolve to 0.
                block: match cache.tentative_block_size {
                    // If we were able to resolve the preferred and maximum block sizes,
                    // use the tentative block size (it takes the 3 sizes into account).
                    SizeConstraint::Definite(size) if cache.max_block_size.is_some() => size,
                    // Oherwise the preferred or maximum block size might end up being zero,
                    // so can only rely on the minimum block size.
                    _ => cache.min_block_size,
                },
            } + pbm.padding_border_sums;
            let mut placement = PlacementAmongFloats::new(
                &sequential_layout_state.floats,
                ceiling,
                minimum_size_of_block,
                &pbm,
            );

            loop {
                // First try to place the block using the minimum size as the object size.
                placement_rect = placement.place();

                // PlacementAmongFloats should guarantee that the inline size of the placement rect
                // is big enough, but that may fail when dealing with huge sizes that need to be
                // saturated to MAX_AU. So floor by zero, see #49235.
                let inline_stretch_size =
                    Au::zero().max(placement_rect.size.inline - pbm.padding_border_sums.inline);
                let proposed_inline_size = compute_inline_size(&mut cache, inline_stretch_size);

                // Now lay out the block using the inline size we calculated from the placement.
                // Later we'll check to see if the resulting block size is compatible with the
                // placement.
                let positioning_context_length = positioning_context.len();
                let lazy_block_size = get_lazy_block_size(proposed_inline_size);
                layout = self.layout(
                    layout_context,
                    positioning_context,
                    &ContainingBlock {
                        size: if cache.has_quirky_block_size {
                            ContainingBlockSize::new_quirky(
                                proposed_inline_size,
                                cache.tentative_block_size,
                            )
                        } else {
                            ContainingBlockSize::new(
                                proposed_inline_size,
                                cache.tentative_block_size,
                            )
                        },
                        style,
                    },
                    &containing_block.into(),
                    preferred_aspect_ratio,
                    &lazy_block_size,
                );

                let inline_size = if let Some(inline_size) = layout.content_inline_size_for_table {
                    // This is a table that ended up being smaller than predicted because of
                    // collapsed columns. Note we don't backtrack to consider areas that we
                    // previously thought weren't big enough.
                    // TODO: Should `minimum_size_of_block.inline` be zero for tables?
                    debug_assert!(inline_size < proposed_inline_size);
                    inline_size
                } else {
                    proposed_inline_size
                };
                content_size = LogicalVec2 {
                    block: lazy_block_size.resolve(|| layout.content_block_size),
                    inline: inline_size,
                };

                // Now we know the block size of this attempted layout of a box with block
                // size of auto. Try to fit it into our precalculated placement among the
                // floats. If it fits, then we can stop trying layout candidates.
                if placement.try_to_expand_for_auto_block_size(
                    content_size.block + pbm.padding_border_sums.block,
                    &placement_rect.size,
                ) {
                    break;
                }

                // The previous attempt to lay out this independent formatting context
                // among the floats did not work, so we must unhoist any boxes from that
                // attempt.
                positioning_context.truncate(&positioning_context_length);
            }
        }

        // Only set clearance if we would have cleared or the placement among floats moves
        // the block further in the block direction. These two situations are the ones that
        // prevent margin collapse.
        let has_clearance = clear_position.is_some() || placement_rect.start_corner.block > ceiling;
        let clearance = has_clearance.then(|| {
            placement_rect.start_corner.block -
                sequential_layout_state
                    .position_with_zero_clearance(&collapsed_margin_block_start)
        });

        let ((margin_inline_start, margin_inline_end), effective_margin_inline_start) =
            solve_inline_margins_avoiding_floats(
                sequential_layout_state,
                containing_block,
                &pbm,
                content_size.inline + pbm.padding_border_sums.inline,
                placement_rect,
                justify_self,
            );

        let margin = LogicalSides {
            inline_start: margin_inline_start,
            inline_end: margin_inline_end,
            block_start: margin_block_start,
            block_end: margin_block_end,
        };

        // Clearance prevents margin collapse between this block and previous ones,
        // so in that case collapse margins before adjoining them below.
        if clearance.is_some() {
            sequential_layout_state.commit_margin();
        }
        sequential_layout_state.adjoin_assign(&collapsed_margin_block_start);

        // Margins can never collapse into independent formatting contexts.
        sequential_layout_state.commit_margin();
        sequential_layout_state.advance_block_position(
            pbm.padding_border_sums.block + content_size.block + clearance.unwrap_or_else(Au::zero),
        );
        sequential_layout_state.adjoin_assign(&CollapsedMargin::new(margin.block_end));

        let content_rect = LogicalRect {
            start_corner: LogicalVec2 {
                block: pbm.padding.block_start +
                    pbm.border.block_start +
                    clearance.unwrap_or_else(Au::zero),
                inline: pbm.padding.inline_start +
                    pbm.border.inline_start +
                    effective_margin_inline_start,
            },
            size: content_size,
        };

        let mut base_fragment_info = self.base.base_fragment_info;
        if depends_on_block_constraints {
            base_fragment_info.flags.insert(
                FragmentFlags::SIZE_DEPENDS_ON_BLOCK_CONSTRAINTS_AND_CAN_BE_CHILD_OF_FLEX_ITEM,
            );
        }

        let fragment = BoxFragment::new(
            base_fragment_info,
            style.clone(),
            layout.fragments,
            content_size.to_physical_size(containing_block_writing_mode),
            PhysicalBoxSides::from_pbm(&pbm, margin, containing_block_writing_mode),
            layout.specific_layout_info,
        )
        .with_baselines(
            layout.baselines,
            containing_block_writing_mode,
            self.is_block_container(),
        )
        .with_block_level_layout_info(CollapsedBlockMargins::from_margin(&margin), clearance);
        WithLogicalRect::new(fragment, content_rect)
    }
}

struct ContainingBlockPaddingAndBorder<'a> {
    containing_block: ContainingBlock<'a>,
    pbm: PaddingBorderMargin,
    block_sizes: Sizes,
    depends_on_block_constraints: bool,
    tentative_block_size: SizeConstraint,
    block_stretch_size: Option<Au>,
    justify_self: AlignFlags,
    preferred_aspect_ratio: Option<AspectRatio>,
    automatic_block_size: Size<Au>,
}

struct ResolvedMargins {
    /// Used value for the margin properties, as exposed in getComputedStyle().
    pub margin: LogicalSides<Au>,

    /// Distance between the border box and the containing block on the inline-start side.
    /// This is typically the same as the inline-start margin, but can be greater when
    /// the box is justified within the free space in the containing block.
    /// The reason we aren't just adjusting the used margin-inline-start is that
    /// this shouldn't be observable via getComputedStyle().
    /// <https://drafts.csswg.org/css-align/#justify-self-property>
    pub effective_margin_inline_start: Au,
}

/// Given the style for an in-flow box and its containing block, determine the containing
/// block for its children.
/// Note that in the presence of floats, this shouldn't be used for a block-level box
/// that establishes an independent formatting context (or is replaced), since the
/// inline size could then be incorrect.
#[expect(clippy::too_many_arguments)]
fn solve_containing_block_padding_and_border_for_in_flow_box<'a>(
    layout_context: &LayoutContext,
    containing_block: &ContainingBlock<'_>,
    layout_style: &'a LayoutStyle,
    get_inline_content_sizes: impl FnOnce(&ConstraintSpace) -> ContentSizes,
    ignore_block_margins_for_stretch: LogicalSides1D<bool>,
    base: &LayoutBoxBase,
    context: Option<&IndependentFormattingContext>,
    has_inline_parent: bool,
) -> ContainingBlockPaddingAndBorder<'a> {
    let style = layout_style.style();
    if matches!(style.pseudo(), Some(PseudoElement::ServoAnonymousBox)) {
        // <https://drafts.csswg.org/css2/#anonymous-block-level>
        // > Anonymous block boxes are ignored when resolving percentage values that would
        // > refer to it: the closest non-anonymous ancestor box is used instead.
        let containing_block_for_children = ContainingBlock {
            size: containing_block.size.clone(),
            style,
        };
        // <https://drafts.csswg.org/css2/#anonymous-block-level>
        // > Non-inherited properties have their initial value.
        return ContainingBlockPaddingAndBorder {
            containing_block: containing_block_for_children,
            pbm: PaddingBorderMargin::zero(),
            block_sizes: Sizes::default(),
            depends_on_block_constraints: false,
            tentative_block_size: SizeConstraint::default(),
            // The block stretch size may actually be definite, but it should be irrelevant
            // since the sizing properties are set to their initial value.
            block_stretch_size: None,
            // The initial `justify-self` is `auto`, but use `normal` (behaving as `stretch`).
            // This is being discussed in <https://github.com/w3c/csswg-drafts/issues/11461>.
            justify_self: AlignFlags::NORMAL,
            preferred_aspect_ratio: None,
            automatic_block_size: Size::FitContent,
        };
    }

    let ContentBoxSizesAndPBM {
        content_box_sizes,
        pbm,
        depends_on_block_constraints,
        ..
    } = layout_style.content_box_sizes_and_padding_border_margin(&containing_block.into());

    let pbm_sums = pbm.sums_auto_is_zero(ignore_block_margins_for_stretch);
    let inline_stretch_size = containing_block.inline_stretch_size(pbm_sums.inline);
    let block_stretch_size = containing_block.block_stretch_size(pbm_sums.block);
    let automatic_block_size = automatic_block_size(layout_context, base);

    let containing_block_writing_mode = containing_block.style.writing_mode;
    let preferred_aspect_ratio = match context {
        Some(context) => {
            context.preferred_aspect_ratio(&pbm.padding_border_sums, containing_block_writing_mode)
        },
        // `SameFormattingContextBlock` has no `IndependentFormattingContext`,
        // so resolve the ratio directly from its style.
        None => style.preferred_aspect_ratio_for_non_replaced(
            &pbm.padding_border_sums,
            containing_block_writing_mode,
        ),
    };
    let is_table = layout_style.is_table();

    // https://drafts.csswg.org/css2/#the-height-property
    // https://drafts.csswg.org/css2/visudet.html#min-max-heights
    let tentative_block_content_size = context.and_then(|context| {
        context.tentative_block_content_size(
            preferred_aspect_ratio,
            inline_stretch_size,
            containing_block_writing_mode,
        )
    });
    let mut tentative_block_size = if let Some(block_content_size) = tentative_block_content_size {
        SizeConstraint::Definite(content_box_sizes.block.resolve(
            LogicalAxis::Block,
            automatic_block_size,
            Au::zero,
            block_stretch_size,
            || block_content_size,
            is_table,
            || None, /* ratio_dependent_block_size */
        ))
    } else {
        content_box_sizes.block.resolve_extrinsic(
            automatic_block_size,
            Au::zero(),
            block_stretch_size,
        )
    };
    let mut block_size_for_children = tentative_block_size;
    let mut has_quirky_block_size = false;
    if skippable_for_block_percentage_quirk(layout_context, base, context) {
        has_quirky_block_size = !tentative_block_size.is_definite();
        block_size_for_children
            .replace_if_indefinite_with(containing_block.maybe_quirky_block_size());
    }

    // https://drafts.csswg.org/css2/#the-width-property
    // https://drafts.csswg.org/css2/visudet.html#min-max-widths
    let get_inline_content_sizes = || {
        get_inline_content_sizes(&if has_quirky_block_size {
            ConstraintSpace::new_quirky(
                block_size_for_children,
                style,
                preferred_aspect_ratio,
                containing_block_writing_mode,
            )
        } else {
            ConstraintSpace::new(
                block_size_for_children,
                style,
                preferred_aspect_ratio,
                containing_block_writing_mode,
            )
        })
    };
    let justify_self = resolve_justify_self(style, containing_block.style, has_inline_parent);
    let inline_size = content_box_sizes.inline.resolve(
        LogicalAxis::Inline,
        automatic_inline_size(justify_self, context),
        Au::zero,
        inline_stretch_size,
        get_inline_content_sizes,
        is_table,
        || None, /* ratio_dependent_block_size */
    );

    // If there is a preferred aspect ratio, adjust `tentative_block_size` for margin collapse
    // purposes, and `block_size_for_children` so that children can resolve block percentages.
    if let Some(ratio_dependent_block_size) =
        compute_ratio_dependent_block_size(preferred_aspect_ratio, inline_size)
    {
        block_size_for_children = SizeConstraint::Definite(content_box_sizes.block.resolve(
            LogicalAxis::Block,
            automatic_block_size,
            Au::zero,
            block_stretch_size,
            ContentSizes::default,
            is_table,
            || Some(ratio_dependent_block_size),
        ));
        tentative_block_size = block_size_for_children;
        has_quirky_block_size = false;
    }

    let containing_block_for_children = ContainingBlock {
        size: if has_quirky_block_size {
            ContainingBlockSize::new_quirky(inline_size, block_size_for_children)
        } else {
            ContainingBlockSize::new(inline_size, block_size_for_children)
        },
        style,
    };
    // TODO: https://drafts.csswg.org/css-writing-modes/#orthogonal-flows
    ContainingBlockPaddingAndBorder {
        containing_block: containing_block_for_children,
        pbm,
        block_sizes: content_box_sizes.block,
        depends_on_block_constraints,
        tentative_block_size,
        block_stretch_size,
        justify_self,
        preferred_aspect_ratio,
        automatic_block_size,
    }
}

/// Given the containing block and size of an in-flow box, determine the margins.
/// Note that in the presence of floats, this shouldn't be used for a block-level box
/// that establishes an independent formatting context (or is replaced), since the
/// margins could then be incorrect.
fn solve_margins(
    containing_block: &ContainingBlock<'_>,
    pbm: &PaddingBorderMargin,
    inline_size: Au,
    justify_self: AlignFlags,
) -> ResolvedMargins {
    let (inline_margins, effective_margin_inline_start) =
        solve_inline_margins_for_in_flow_block_level(
            containing_block,
            pbm,
            inline_size,
            justify_self,
        );
    let block_margins = solve_block_margins_for_in_flow_block_level(pbm);
    ResolvedMargins {
        margin: LogicalSides {
            inline_start: inline_margins.0,
            inline_end: inline_margins.1,
            block_start: block_margins.0,
            block_end: block_margins.1,
        },
        effective_margin_inline_start,
    }
}

/// Resolves 'auto' margins of an in-flow block-level box in the block axis.
/// <https://drafts.csswg.org/css2/#normal-block>
/// <https://drafts.csswg.org/css2/#block-root-margin>
fn solve_block_margins_for_in_flow_block_level(pbm: &PaddingBorderMargin) -> (Au, Au) {
    (
        pbm.margin.block_start.auto_is(Au::zero),
        pbm.margin.block_end.auto_is(Au::zero),
    )
}

/// Resolves the `justify-self` value, preserving flags.
fn resolve_justify_self(
    style: &ComputedValues,
    containing_block_style: &ComputedValues,
    has_inline_parent: bool,
) -> AlignFlags {
    // `justify-self: auto` behaves as the computed `justify-items` value of the parent box.
    // The parent box is generally the containing block, but it can also be an inline box.
    // In that case, since `justify-items` doesn't apply to inline boxes, we need to treat
    // `justify-self: auto` as `normal`.
    // See the resolution in <https://github.com/w3c/csswg-drafts/issues/11462>.
    let alignment = match style.get_justify_self().0 {
        AlignFlags::AUTO if has_inline_parent => AlignFlags::NORMAL,
        AlignFlags::AUTO => containing_block_style.get_justify_items().computed.0.0,
        alignment => alignment,
    };
    let is_ltr = |style: &ComputedValues| style.writing_mode.line_left_is_inline_start();
    let alignment_value = match alignment.value() {
        AlignFlags::LEFT if is_ltr(containing_block_style) => AlignFlags::START,
        AlignFlags::LEFT => AlignFlags::END,
        AlignFlags::RIGHT if is_ltr(containing_block_style) => AlignFlags::END,
        AlignFlags::RIGHT => AlignFlags::START,
        AlignFlags::SELF_START if is_ltr(containing_block_style) == is_ltr(style) => {
            AlignFlags::START
        },
        AlignFlags::SELF_START => AlignFlags::END,
        AlignFlags::SELF_END if is_ltr(containing_block_style) == is_ltr(style) => AlignFlags::END,
        AlignFlags::SELF_END => AlignFlags::START,
        alignment_value => alignment_value,
    };
    alignment.flags() | alignment_value
}

/// Determines the automatic size for the inline axis of an in-flow block-level box.
/// <https://drafts.csswg.org/css-sizing-3/#automatic-size>
#[inline]
fn automatic_inline_size<T>(
    justify_self: AlignFlags,
    context: Option<&IndependentFormattingContext>,
) -> Size<T> {
    let normal_stretches = || {
        !context.is_some_and(|context| {
            context
                .base
                .base_fragment_info
                .flags
                .intersects(FragmentFlags::IS_REPLACED | FragmentFlags::IS_WIDGET) ||
                context.is_table()
        })
    };
    match justify_self {
        AlignFlags::STRETCH => Size::Stretch,
        AlignFlags::NORMAL if normal_stretches() => Size::Stretch,
        _ => Size::FitContent,
    }
}

/// Determines the automatic size for the block axis of an in-flow block-level box.
/// <https://drafts.csswg.org/css-sizing-3/#automatic-size>
#[inline]
fn automatic_block_size<T>(layout_context: &LayoutContext, base: &LayoutBoxBase) -> Size<T> {
    // https://quirks.spec.whatwg.org/#the-html-element-fills-the-viewport-quirk
    // The spec says to only apply it if the root element is an `html` element,
    // but Blink and WebKit ignore that, so do we.
    //
    // https://quirks.spec.whatwg.org/#the-body-element-fills-the-html-element-quirk
    // The spec says to only apply it to the document's body element, so we differ
    // from Blink and WebKit which stretch every body element.
    //
    // Note that Gecko doesn't have these quirks, but then it needs other replacements.
    if layout_context.style_context.quirks_mode() == QuirksMode::Quirks &&
        base.base_fragment_info.flags.intersects(
            FragmentFlags::IS_ROOT_ELEMENT | FragmentFlags::IS_BODY_ELEMENT_OF_HTML_ELEMENT_ROOT,
        )
    {
        Size::QuirkyStretch
    } else {
        Size::FitContent
    }
}

/// Justifies a block-level box, distributing the free space according to `justify-self`.
/// Note `<center>` and `<div align>` are implemented via internal 'text-align' values,
/// which are also handled here.
/// The provided free space should already take margins into account. In particular,
/// it should be zero if there is an auto margin.
/// <https://drafts.csswg.org/css-align/#justify-block>
fn justify_self_alignment(
    containing_block: &ContainingBlock,
    free_space: Au,
    justify_self: AlignFlags,
) -> Au {
    let mut alignment = justify_self.value();
    let is_safe = justify_self.flags() == AlignFlags::SAFE || alignment == AlignFlags::NORMAL;
    if is_safe && free_space <= Au::zero() {
        alignment = AlignFlags::START
    }
    match alignment {
        AlignFlags::NORMAL => {},
        AlignFlags::CENTER => return free_space / 2,
        AlignFlags::END => return free_space,
        _ => return Au::zero(),
    }

    // For `justify-self: normal`, fall back to the special 'text-align' values.
    let style = containing_block.style;
    match style.get_text_align() {
        TextAlignKeyword::MozCenter => free_space / 2,
        TextAlignKeyword::MozLeft if !style.writing_mode.line_left_is_inline_start() => free_space,
        TextAlignKeyword::MozRight if style.writing_mode.line_left_is_inline_start() => free_space,
        _ => Au::zero(),
    }
}

/// Resolves 'auto' margins of an in-flow block-level box in the inline axis,
/// distributing the free space in the containing block.
///
/// This is based on CSS2.1 § 10.3.3 <https://drafts.csswg.org/css2/#blockwidth>
/// but without adjusting the margins in "over-contrained" cases, as mandated by
/// <https://drafts.csswg.org/css-align/#justify-block>.
///
/// Note that in the presence of floats, this shouldn't be used for a block-level box
/// that establishes an independent formatting context (or is replaced).
///
/// In addition to the used margins, it also returns the effective margin-inline-start
/// (see ContainingBlockPaddingAndBorder).
fn solve_inline_margins_for_in_flow_block_level(
    containing_block: &ContainingBlock,
    pbm: &PaddingBorderMargin,
    inline_size: Au,
    justify_self: AlignFlags,
) -> ((Au, Au), Au) {
    let free_space = containing_block.inline_size() - pbm.padding_border_sums.inline - inline_size;
    let mut justification = Au::zero();
    let inline_margins = match (pbm.margin.inline_start, pbm.margin.inline_end) {
        (AuOrAuto::Auto, AuOrAuto::Auto) => {
            let start = Au::zero().max(free_space / 2);
            (start, free_space - start)
        },
        (AuOrAuto::Auto, AuOrAuto::LengthPercentage(end)) => {
            (Au::zero().max(free_space - end), end)
        },
        (AuOrAuto::LengthPercentage(start), AuOrAuto::Auto) => (start, free_space - start),
        (AuOrAuto::LengthPercentage(start), AuOrAuto::LengthPercentage(end)) => {
            // In the cases above, the free space is zero after taking 'auto' margins into account.
            // But here we may still have some free space to perform 'justify-self' alignment.
            // This aligns the margin box within the containing block, or in other words,
            // aligns the border box within the margin-shrunken containing block.
            justification =
                justify_self_alignment(containing_block, free_space - start - end, justify_self);
            (start, end)
        },
    };
    let effective_margin_inline_start = inline_margins.0 + justification;
    (inline_margins, effective_margin_inline_start)
}

/// Resolves 'auto' margins of an in-flow block-level box in the inline axis
/// similarly to |solve_inline_margins_for_in_flow_block_level|. However,
/// they align within the provided rect (instead of the containing block),
/// to avoid overlapping floats.
/// In addition to the used margins, it also returns the effective
/// margin-inline-start (see ContainingBlockPaddingAndBorder).
/// It may differ from the used inline-start margin if the computed value
/// wasn't 'auto' and there are floats to avoid or the box is justified.
/// See <https://github.com/w3c/csswg-drafts/issues/9174>
fn solve_inline_margins_avoiding_floats(
    sequential_layout_state: &SequentialLayoutState,
    containing_block: &ContainingBlock,
    pbm: &PaddingBorderMargin,
    inline_size: Au,
    placement_rect: LogicalRect<Au>,
    justify_self: AlignFlags,
) -> ((Au, Au), Au) {
    // PlacementAmongFloats should guarantee that the inline size of the placement rect
    // is at least as big as `inline_size`. However, that may fail when dealing with
    // huge sizes that need to be saturated to MAX_AU, so floor by zero. See #37312.
    let free_space = Au::zero().max(placement_rect.size.inline - inline_size);
    let cb_info = &sequential_layout_state.floats.containing_block_info;
    let start_adjustment = placement_rect.start_corner.inline - cb_info.inline_start;
    let end_adjustment = cb_info.inline_end - placement_rect.max_inline_position();
    let mut justification = Au::zero();
    let inline_margins = match (pbm.margin.inline_start, pbm.margin.inline_end) {
        (AuOrAuto::Auto, AuOrAuto::Auto) => {
            let half = free_space / 2;
            (start_adjustment + half, end_adjustment + free_space - half)
        },
        (AuOrAuto::Auto, AuOrAuto::LengthPercentage(end)) => (start_adjustment + free_space, end),
        (AuOrAuto::LengthPercentage(start), AuOrAuto::Auto) => (start, end_adjustment + free_space),
        (AuOrAuto::LengthPercentage(start), AuOrAuto::LengthPercentage(end)) => {
            // The spec says 'justify-self' aligns the margin box within the float-shrunken
            // containing block. That's wrong (https://github.com/w3c/csswg-drafts/issues/9963),
            // and Blink and WebKit are broken anyways. So we match Gecko instead: this aligns
            // the border box within the instersection of the float-shrunken containing-block
            // and the margin-shrunken containing-block.
            justification = justify_self_alignment(containing_block, free_space, justify_self);
            (start, end)
        },
    };
    let effective_margin_inline_start = inline_margins.0.max(start_adjustment) + justification;
    (inline_margins, effective_margin_inline_start)
}

/// State that we maintain when placing blocks.
///
/// In parallel mode, this placement is done after all child blocks are laid out. In
/// sequential mode, this is done right after each block is laid out.
struct PlacementState<'container> {
    next_in_flow_margin_collapses_with_parent_start_margin: bool,
    last_in_flow_margin_collapses_with_parent_end_margin: bool,
    start_margin: CollapsedMargin,
    current_margin: CollapsedMargin,
    current_block_direction_position: Au,
    inflow_baselines: Baselines,
    is_inline_block_context: bool,

    /// If this [`PlacementState`] is laying out a list item with an outside marker. Record the
    /// block size of that marker, because the content block size of the list item needs to be at
    /// least as tall as the marker size -- even though the marker doesn't advance the block
    /// position of the placement.
    marker_block_size: Option<Au>,

    /// The [`ContainingBlock`] of the container into which this [`PlacementState`] is laying out
    /// fragments. This is used to convert between physical and logical geometry.
    containing_block: &'container ContainingBlock<'container>,
}

impl<'container> PlacementState<'container> {
    fn new(
        collapsible_with_parent_start_margin: CollapsibleWithParentStartMargin,
        containing_block: &'container ContainingBlock<'container>,
    ) -> PlacementState<'container> {
        let is_inline_block_context =
            containing_block.style.get_box().get_display() == &Display::InlineBlock;
        PlacementState {
            next_in_flow_margin_collapses_with_parent_start_margin:
                collapsible_with_parent_start_margin.0,
            last_in_flow_margin_collapses_with_parent_end_margin: true,
            start_margin: CollapsedMargin::zero(),
            current_margin: CollapsedMargin::zero(),
            current_block_direction_position: Au::zero(),
            inflow_baselines: Baselines::default(),
            is_inline_block_context,
            marker_block_size: None,
            containing_block,
        }
    }

    fn place_fragment_and_update_baseline(
        &mut self,
        fragment: &mut FragmentAndLogicalRect,
        sequential_layout_state: Option<&mut SequentialLayoutState>,
    ) {
        self.place_fragment(fragment, sequential_layout_state);

        let box_fragment = match &fragment.fragment {
            Fragment::LayoutRoot(..) | Fragment::Box(..) => fragment
                .fragment
                .retrieve_box_fragment()
                .expect("Should be guaranteed by surrounding check"),
            _ => return,
        };

        // From <https://drafts.csswg.org/css-align-3/#baseline-export>:
        // > When finding the first/last baseline set of an inline-block, any baselines
        // > contributed by table boxes must be skipped. (This quirk is a legacy behavior from
        // > [CSS2].)
        if self.is_inline_block_context && box_fragment.is_table_wrapper() {
            return;
        }

        let box_block_offset = fragment.logical_rect.start_corner.block;
        let box_fragment_baselines = box_fragment.baselines();
        if box_fragment.is_outside_marker() {
            // Prevent an outside list marker from contributing baselines, because later on
            // we will adjust its position, to align its baseline with the first baseline
            // resulting from the other contents.
            return;
        }
        if let (None, Some(first)) = (self.inflow_baselines.first, box_fragment_baselines.first) {
            self.inflow_baselines.first = Some(first + box_block_offset);
        }
        if let Some(last) = box_fragment_baselines.last {
            self.inflow_baselines.last = Some(last + box_block_offset);
        }
    }

    /// Place a single [Fragment] in a block level context using the state so far and
    /// information gathered from the [Fragment] itself.
    fn place_fragment(
        &mut self,
        fragment: &mut FragmentAndLogicalRect,
        sequential_layout_state: Option<&mut SequentialLayoutState>,
    ) {
        match &fragment.fragment {
            Fragment::LayoutRoot(..) | Fragment::Box(..) => {
                let box_fragment = fragment
                    .fragment
                    .retrieve_box_fragment()
                    .expect("Should be guaranteed by surrounding condition");

                // If this child is a marker positioned outside of a list item, then record its
                // size, but also ensure that it doesn't advance the block position of the placement.
                // This ensures item content is placed next to the marker.
                //
                // This is a pretty big hack because it doesn't properly handle all interactions
                // between the marker and the item. For instance, the first line of the item content
                // should be at least as tall as the marker -- not the entire list item itself.
                //
                // Note that the marker should be positioned at the first baseline of the list item
                // content. But we don't know that yet, so we will adjust the position later.
                if box_fragment.is_outside_marker() {
                    assert!(self.marker_block_size.is_none());
                    self.marker_block_size = Some(fragment.logical_rect.size.block);
                    return;
                }

                let BlockLevelLayoutInfo {
                    clearance,
                    block_margins_collapsed_with_children: fragment_block_margins,
                } = *box_fragment
                    .block_level_layout_info
                    .clone()
                    .expect("A block-level fragment should have a BlockLevelLayoutInfo.");
                let mut fragment_block_size = LogicalVec2::from_physical_size(
                    &box_fragment.border_rect().size,
                    self.containing_block.style.writing_mode,
                )
                .block;

                // We use `last_in_flow_margin_collapses_with_parent_end_margin` to implement
                // this quote from https://drafts.csswg.org/css2/#collapsing-margins
                // > If the top and bottom margins of an element with clearance are adjoining,
                // > its margins collapse with the adjoining margins of following siblings but that
                // > resulting margin does not collapse with the bottom margin of the parent block.
                if let Some(clearance) = clearance {
                    fragment_block_size += clearance;
                    // Margins can't be adjoining if they are separated by clearance.
                    // Setting `next_in_flow_margin_collapses_with_parent_start_margin` to false
                    // prevents collapsing with the start margin of the parent, and will set
                    // `collapsed_through` to false, preventing the parent from collapsing through.
                    self.current_block_direction_position += self.current_margin.solve();
                    self.current_margin = CollapsedMargin::zero();
                    self.next_in_flow_margin_collapses_with_parent_start_margin = false;
                    if fragment_block_margins.collapsed_through {
                        self.last_in_flow_margin_collapses_with_parent_end_margin = false;
                    }
                } else if !fragment_block_margins.collapsed_through {
                    self.last_in_flow_margin_collapses_with_parent_end_margin = true;
                }

                if self.next_in_flow_margin_collapses_with_parent_start_margin {
                    debug_assert!(self.current_margin.solve().is_zero());
                    self.start_margin
                        .adjoin_assign(&fragment_block_margins.start);
                    if fragment_block_margins.collapsed_through {
                        self.start_margin.adjoin_assign(&fragment_block_margins.end);
                        return;
                    }
                    self.next_in_flow_margin_collapses_with_parent_start_margin = false;
                } else {
                    self.current_margin
                        .adjoin_assign(&fragment_block_margins.start);
                }

                let offset = LogicalVec2 {
                    inline: Au::zero(),
                    block: self.current_margin.solve() + self.current_block_direction_position,
                };
                fragment.logical_rect.start_corner += offset;

                if fragment_block_margins.collapsed_through {
                    // `fragment_block_size` is typically zero when collapsing through,
                    // but we still need to consider it in case there is clearance.
                    self.current_block_direction_position += fragment_block_size;
                    self.current_margin
                        .adjoin_assign(&fragment_block_margins.end);
                } else {
                    self.current_block_direction_position +=
                        self.current_margin.solve() + fragment_block_size;
                    self.current_margin = fragment_block_margins.end;
                }
            },
            Fragment::AbsoluteOrFixedPositionedPlaceholder(fragment) => {
                // The alignment of absolutes in block flow layout is always "start", so the size of
                // the static position rectangle does not matter.
                let rect = LogicalRect {
                    start_corner: LogicalVec2 {
                        block: (self.current_margin.solve() +
                            self.current_block_direction_position),
                        inline: Au::zero(),
                    },
                    size: LogicalVec2::zero(),
                };
                fragment.borrow_mut().original_static_position_rect =
                    StaticPositionRect::new(rect, self.containing_block.style.writing_mode);
            },
            Fragment::Float(box_fragment) => {
                let sequential_layout_state = sequential_layout_state
                    .expect("Found float fragment without SequentialLayoutState");
                let block_offset_from_containing_block_top =
                    self.current_block_direction_position + self.current_margin.solve();
                fragment.logical_rect = sequential_layout_state.place_float_fragment(
                    box_fragment,
                    &fragment.logical_rect,
                    self.containing_block,
                    self.start_margin,
                    block_offset_from_containing_block_top,
                );
            },
            Fragment::Positioning(_) => {},
            _ => unreachable!("Unexpected Fragment type encountered during flow layout"),
        }
    }

    /// Given the fragment children of a block container, adjusts the position of the
    /// outside list marker (if present) to align its baseline with the first baseline
    /// of the other contents.
    // TODO: `place_fragment_and_update_baseline()` prevented the baselines of the marker
    // from being included in `inflow_baselines`. Now that we will determine the final
    // position of the marker, sould `inflow_baselines` be updated to include it?
    fn adjust_outside_marker_position(&self, fragments: &mut FragmentChildren) {
        // If there is an outside list marker, it must be the first fragment.
        let Some(fragment_with_rect) = fragments.0.first_mut() else {
            return;
        };
        let Fragment::Box(box_fragment) = &fragment_with_rect.fragment else {
            return;
        };
        if !box_fragment.is_outside_marker() {
            return;
        }
        let Some(first_baseline) = self.inflow_baselines.first else {
            return;
        };

        // This chooses the last baseline because outside markers are block containers,
        // so that's what `IndependentFormattingContext::pick_baseline()` would do.
        // This matches Gecko, but Blink and Webkit use the first baseline instead.
        // See discussion in <https://github.com/w3c/csswg-drafts/issues/15065>.
        let Some(marker_baseline) = box_fragment.baselines().last else {
            return;
        };

        // If the offset is negative, give up and don't align the marker with the
        // first baseline of the other contents, since letting it overflow doesn't
        // seem ideal. It's not clear what should happen, browsers don't agree.
        // See discussion in <https://github.com/w3c/csswg-drafts/issues/15064>.
        let offset = first_baseline - marker_baseline;
        if offset > Au::zero() {
            fragment_with_rect.logical_rect.start_corner.block += offset;
        }
    }

    fn finish(mut self) -> (Au, CollapsedBlockMargins, Baselines) {
        if !self.last_in_flow_margin_collapses_with_parent_end_margin {
            self.current_block_direction_position += self.current_margin.solve();
            self.current_margin = CollapsedMargin::zero();
        }
        let (total_block_size, collapsed_through) = match self.marker_block_size {
            Some(marker_block_size) => (
                self.current_block_direction_position.max(marker_block_size),
                // If this is a list item (even empty) with an outside marker, then it
                // should not collapse through.
                false,
            ),
            None => (
                self.current_block_direction_position,
                self.next_in_flow_margin_collapses_with_parent_start_margin,
            ),
        };

        (
            total_block_size,
            CollapsedBlockMargins {
                collapsed_through,
                start: self.start_margin,
                end: self.current_margin,
            },
            self.inflow_baselines,
        )
    }
}

pub(crate) struct IndependentFloatOrAtomicLayoutResult {
    pub fragment: WithLogicalRect<BoxFragment>,
    pub baselines: Baselines,
    pub pbm_sums: LogicalSides<Au>,
}

impl IndependentFormattingContext {
    pub(crate) fn layout_float_or_atomic_inline(
        &self,
        layout_context: &LayoutContext,
        child_positioning_context: &mut PositioningContext,
        containing_block: &ContainingBlock,
    ) -> IndependentFloatOrAtomicLayoutResult {
        let style = self.style();
        let container_writing_mode = containing_block.style.writing_mode;
        let layout_style = self.layout_style();
        let content_box_sizes_and_pbm =
            layout_style.content_box_sizes_and_padding_border_margin(&containing_block.into());
        let pbm = &content_box_sizes_and_pbm.pbm;
        let margin = pbm.margin.auto_is(Au::zero);
        let pbm_sums = pbm.padding + pbm.border + margin;
        let preferred_aspect_ratio =
            self.preferred_aspect_ratio(&pbm.padding_border_sums, container_writing_mode);
        let is_table = self.is_table();

        let inline_stretch_size = containing_block.inline_stretch_size(pbm_sums.inline_sum());
        let block_stretch_size = containing_block.block_stretch_size(pbm_sums.block_sum());

        let automatic_block_size = Size::FitContent;
        let tentative_block_content_size = self.tentative_block_content_size(
            preferred_aspect_ratio,
            inline_stretch_size,
            container_writing_mode,
        );
        let mut tentative_block_size =
            if let Some(block_content_size) = tentative_block_content_size {
                SizeConstraint::Definite(content_box_sizes_and_pbm.content_box_sizes.block.resolve(
                    LogicalAxis::Block,
                    automatic_block_size,
                    Au::zero,
                    block_stretch_size,
                    || block_content_size,
                    is_table,
                    // TODO: Resolve the ratio-dependent block size here, so that the contents
                    // can resolve block percentages against it.
                    || None, /* ratio_dependent_block_size */
                ))
            } else {
                content_box_sizes_and_pbm
                    .content_box_sizes
                    .block
                    .resolve_extrinsic(automatic_block_size, Au::zero(), block_stretch_size)
            };
        let mut has_quirky_block_size = false;
        if skippable_for_block_percentage_quirk(layout_context, &self.base, Some(self)) {
            has_quirky_block_size = !tentative_block_size.is_definite();
            tentative_block_size
                .replace_if_indefinite_with(containing_block.maybe_quirky_block_size());
        }

        let get_content_size = || {
            let constraint_space = if has_quirky_block_size {
                ConstraintSpace::new_quirky(
                    tentative_block_size,
                    style,
                    preferred_aspect_ratio,
                    container_writing_mode,
                )
            } else {
                ConstraintSpace::new(
                    tentative_block_size,
                    style,
                    preferred_aspect_ratio,
                    container_writing_mode,
                )
            };
            self.inline_content_sizes(layout_context, &constraint_space)
                .sizes
        };

        let inline_size = content_box_sizes_and_pbm.content_box_sizes.inline.resolve(
            LogicalAxis::Inline,
            automatic_block_size,
            Au::zero,
            inline_stretch_size,
            get_content_size,
            is_table,
            || None, /* ratio_dependent_block_size */
        );

        let containing_block_for_children = ContainingBlock {
            size: if has_quirky_block_size {
                ContainingBlockSize::new_quirky(inline_size, tentative_block_size)
            } else {
                ContainingBlockSize::new(inline_size, tentative_block_size)
            },
            style,
        };

        // TODO: https://drafts.csswg.org/css-writing-modes/#orthogonal-flows

        let lazy_block_size = LazySize::new(
            &content_box_sizes_and_pbm.content_box_sizes.block,
            LogicalAxis::Block,
            automatic_block_size,
            Au::zero,
            block_stretch_size,
            is_table,
            compute_ratio_dependent_block_size(preferred_aspect_ratio, inline_size),
        );

        let IndependentFormattingContextLayoutResult {
            content_inline_size_for_table,
            content_block_size,
            fragments,
            baselines,
            specific_layout_info,
            ..
        } = self.layout(
            layout_context,
            child_positioning_context,
            &containing_block_for_children,
            &containing_block.into(),
            preferred_aspect_ratio,
            &lazy_block_size,
        );

        let logical_content_size = LogicalVec2 {
            inline: content_inline_size_for_table.unwrap_or(inline_size),
            block: lazy_block_size.resolve(|| content_block_size),
        };
        let logical_rect = LogicalRect {
            start_corner: LogicalVec2::zero(),
            size: logical_content_size,
        };
        let content_size = logical_content_size.to_physical_size(container_writing_mode);

        let mut base_fragment_info = self.base_fragment_info();
        if content_box_sizes_and_pbm.depends_on_block_constraints {
            base_fragment_info.flags.insert(
                FragmentFlags::SIZE_DEPENDS_ON_BLOCK_CONSTRAINTS_AND_CAN_BE_CHILD_OF_FLEX_ITEM,
            );
        }

        // Floats can have clearance, but it's handled internally by the float placement logic,
        // so there's no need to store it explicitly in the fragment.
        // And atomic inlines don't have clearance.
        let fragment = BoxFragment::new(
            base_fragment_info,
            style.clone(),
            fragments,
            content_size,
            PhysicalBoxSides::from_pbm(pbm, margin, container_writing_mode),
            specific_layout_info,
        );

        IndependentFloatOrAtomicLayoutResult {
            fragment: WithLogicalRect::new(fragment, logical_rect),
            baselines,
            pbm_sums,
        }
    }
}

/// Whether a box may be skipped (deferring to its containing block) when resolving percentages
/// in the block size of a descendant. This is known as "The percentage height calculation quirk".
/// Note that even if returning true, it won't be skipped if it has a definite size.
/// <https://quirks.spec.whatwg.org/#the-percentage-height-calculation-quirk>
#[inline]
fn skippable_for_block_percentage_quirk(
    layout_context: &LayoutContext,
    base: &LayoutBoxBase,
    context: Option<&IndependentFormattingContext>,
) -> bool {
    // This logic doesn't match the algorithm in the spec, but it should be roughly
    // equivalent to the desired behavior. The spec is written with a CSS2 mindset
    // that ignores modern features, and browsers aren't fully interoperable.
    layout_context.style_context.quirks_mode() == QuirksMode::Quirks &&
        !base
            .base_fragment_info
            .flags
            .contains(FragmentFlags::IS_WIDGET) &&
        context.is_none_or(|context| context.is_block_container())
}
