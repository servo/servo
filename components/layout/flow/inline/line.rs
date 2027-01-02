/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::cell::Cell;
use std::ops::{Add, Range, Sub};
use std::rc::Rc;
use std::sync::Arc;

use app_units::Au;
use bitflags::bitflags;
use fonts::{FontRef, ShapedTextSlice, TrailingWhiteSpace};
use itertools::Either;
use servo_base::text::Utf32CodeUnits;
use strum::EnumCount;
use style::Zero;
use style::computed_values::position::T as Position;
use style::logical_geometry::WritingMode;
use style::values::computed::BaselineShift;
use style::values::generics::box_::BaselineShiftKeyword;
use style::values::specified::align::AlignFlags;
use style::values::specified::box_::DisplayOutside;
use unicode_bidi::{BidiInfo, Level};

use super::inline_box::{InlineBoxContainerState, InlineBoxIdentifier, InlineBoxTreePathToken};
use super::{InlineFormattingContextLayout, LineBlockSizes, line_height};
use crate::cell::ArcRefCell;
use crate::containing_block::ContainingBlock;
use crate::flow::inline::TypesetOrientation;
use crate::flow::inline::text_run::SharedTextRunData;
use crate::fragment_tree::{
    BaseFragment, BaseFragmentInfo, BoxFragment, Fragment, FragmentAndLogicalRect,
    FragmentChildren, FragmentFlags, PhysicalBoxSides, TextFragment, WithLogicalRect,
};
use crate::geom::{LogicalRect, LogicalSides, LogicalVec2, PhysicalSize};
use crate::positioned::{
    AbsolutelyPositionedBox, PositioningContext, PositioningContextLength, StaticPositionRect,
    relative_adjustement,
};
use crate::style_ext::ComputedValuesExt;

/// A block axis offset in the line that is an offset from the line-over edge with increasing
/// positives values moving toward the line-under edge. In some cases line-over is not block-start,
/// so this type of offset must be handled differently from typical flow-relative offsets.
#[derive(Copy, Clone)]
pub(crate) struct LineRelativeBlockOffset(Au);

impl Add<Au> for LineRelativeBlockOffset {
    type Output = Self;
    fn add(self, rhs: Au) -> Self::Output {
        Self(self.0 + rhs)
    }
}

impl Sub<Au> for LineRelativeBlockOffset {
    type Output = Self;
    fn sub(self, rhs: Au) -> Self::Output {
        Self(self.0 - rhs)
    }
}

impl LineRelativeBlockOffset {
    pub(crate) fn new(value: Au) -> Self {
        Self(value)
    }
}

#[derive(Clone, Copy)]
pub(super) struct LineMetrics {
    /// The block offset of the line start in the containing
    /// [`crate::flow::InlineFormattingContext`] in flow-relative coordinates.
    pub block_start_offset: Au,

    /// The block size of this line.
    pub block_size: Au,

    /// The block offset of this line's baseline from the line's line-over edge.
    pub baseline_offset_from_line_over: LineRelativeBlockOffset,

    /// True if the line uses inverted layout. This is true for some vertical writing modes where
    /// the line-over side is at the block-end side of the line. This is equivalent to
    /// [`WritingMode::LINE_INVERTED`].
    line_over_is_block_end: bool,
}

impl LineMetrics {
    pub(crate) fn new(
        block_start_offset: Au,
        effective_block_advance: &LineBlockSizes,
        writing_mode: WritingMode,
    ) -> Self {
        Self {
            block_start_offset,
            block_size: effective_block_advance.resolve(),
            baseline_offset_from_line_over: effective_block_advance.find_baseline_offset(),
            line_over_is_block_end: writing_mode.contains(WritingMode::LINE_INVERTED),
        }
    }

    /// Given an offset from the line-over position and a block size, calculate the final block
    /// start in the line. This accounts for lines that have inverted line layout (i.e. where
    /// line-under is block-start).
    fn flow_relative_block_start(
        &self,
        line_over_offset: LineRelativeBlockOffset,
        block_size: Au,
    ) -> Au {
        if !self.line_over_is_block_end {
            return line_over_offset.0;
        }
        self.block_size - (line_over_offset.0 + block_size)
    }

    /// Get the baseline offset for this line in flow-relative coordinates relative to the block
    /// start of the containing inline formatting context.
    pub(crate) fn flow_relative_baseline_in_ifc(&self) -> Au {
        self.block_start_offset +
            self.flow_relative_block_start(self.baseline_offset_from_line_over, Au::zero())
    }
}

bitflags! {
    struct LineLayoutInlineContainerFlags: u8 {
        /// The containing block's inline-start padding, border, and margin of this inline
        /// box were encoutered when processing this piece of the box.
        const HAD_INLINE_START_PBM = 1 << 2;
        /// The containing block's inline-end padding, border, and margin of this inline
        /// box were encoutered when processing this piece of the box.
        const HAD_INLINE_END_PBM = 1 << 3;
    }
}

/// The state used when laying out a collection of [`LineItem`]s into a line. This state is stored
/// per-inline container. For instance, when laying out the conents of a `<span>` a fresh
/// [`LineItemLayoutInlineContainerState`] is pushed onto [`LineItemLayout`]'s stack of states.
pub(super) struct LineItemLayoutInlineContainerState {
    /// If this inline container is not the root inline container, the identifier of the [`super::InlineBox`]
    /// that is currently being laid out.
    pub identifier: Option<InlineBoxIdentifier>,

    /// The fragments and their associated logical rectangles
    fragments_and_logical_rect: Vec<FragmentAndLogicalRect>,

    /// The current inline advance of the layout in the coordinates of this inline box.
    pub inline_advance: Au,

    /// Flags which track various features during layout.
    flags: LineLayoutInlineContainerFlags,

    /// The offset of the parent content box, relative to the start position of the line, including
    /// any inline-start padding, border, and margin (in the writing mode of the containing block).
    /// This is in *flow-relative coordinates*.
    pub content_box_offset_in_line: LogicalVec2<Au>,

    /// The block offset of the parent's baseline relative to the line-over edge of the line.
    pub baseline_offset_from_line_over: LineRelativeBlockOffset,

    /// The adjustment to this inline container's final position due to relative positioning.
    /// This is used to find the offset from the line start for floats, which are positioned
    /// relative to the inline formatting context itself.
    relative_offset: LogicalVec2<Au>,

    /// If this inline box establishes a containing block for positioned elements, this
    /// is a fresh positioning context to contain them. Otherwise, this holds the starting
    /// offset in the *parent* positioning context so that static positions can be updated
    /// at the end of layout.
    pub positioning_context_or_start_offset_in_parent:
        Either<PositioningContext, PositioningContextLength>,
}

impl LineItemLayoutInlineContainerState {
    fn new(
        identifier: Option<InlineBoxIdentifier>,
        content_box_offset_in_line: LogicalVec2<Au>,
        relative_offset: LogicalVec2<Au>,
        baseline_offset_from_line_over: LineRelativeBlockOffset,
        positioning_context_or_start_offset_in_parent: Either<
            PositioningContext,
            PositioningContextLength,
        >,
        flags: LineLayoutInlineContainerFlags,
    ) -> Self {
        Self {
            identifier,
            fragments_and_logical_rect: Vec::new(),
            inline_advance: Au::zero(),
            flags,
            content_box_offset_in_line,
            baseline_offset_from_line_over,
            relative_offset,
            positioning_context_or_start_offset_in_parent,
        }
    }

    fn root(
        starting_inline_advance: Au,
        baseline_offset_from_line_over: LineRelativeBlockOffset,
    ) -> Self {
        let mut state = Self::new(
            None,
            LogicalVec2::zero(),
            LogicalVec2::zero(),
            baseline_offset_from_line_over,
            Either::Right(PositioningContextLength::zero()),
            LineLayoutInlineContainerFlags::empty(),
        );
        state.inline_advance = starting_inline_advance;
        state
    }
}

/// The second phase of [`super::InlineFormattingContext`] layout: once items are gathered
/// for a line, we must lay them out and create fragments for them, properly positioning them
/// according to their baselines and also handling absolutely positioned children.
pub(super) struct LineItemLayout<'layout_data, 'layout> {
    /// The state of the overall [`super::InlineFormattingContext`] layout.
    layout: &'layout mut InlineFormattingContextLayout<'layout_data>,

    /// The set of [`LineItemLayoutInlineContainerState`] created while laying out items
    /// on this line. This does not include the current level of recursion.
    pub state_stack: Vec<LineItemLayoutInlineContainerState>,

    /// The current [`LineItemLayoutInlineContainerState`].
    pub current_state: LineItemLayoutInlineContainerState,

    /// The metrics of this line, which should remain constant throughout the
    /// layout process.
    pub line_metrics: LineMetrics,

    /// The amount of space to add to each justification opportunity in order to implement
    /// `text-align: justify`.
    pub justification_adjustment: Au,

    /// Whether this is a phantom line box.
    /// <https://drafts.csswg.org/css-inline-3/#invisible-line-boxes>
    is_phantom_line: bool,

    /// Whether this line contains only a block-level box.
    for_block_level: bool,

    /// The cumulative relative offset of all the current inline boxes due to relative positioning.
    cumulative_relative_offset: LogicalVec2<Au>,
}

impl LineItemLayout<'_, '_> {
    #[expect(clippy::fn_params_excessive_bools)]
    pub(super) fn layout_line_items(
        layout: &mut InlineFormattingContextLayout,
        line_items: Vec<LineItem>,
        line_metrics: LineMetrics,
        inline_start_position: Au,
        justification_adjustment: Au,
        is_phantom_line: bool,
        for_block_level: bool,
    ) -> Vec<FragmentAndLogicalRect> {
        LineItemLayout {
            layout,
            state_stack: Vec::new(),
            current_state: LineItemLayoutInlineContainerState::root(
                inline_start_position,
                line_metrics.baseline_offset_from_line_over,
            ),
            line_metrics,
            justification_adjustment,
            is_phantom_line,
            for_block_level,
            cumulative_relative_offset: LogicalVec2::zero(),
        }
        .layout(line_items)
    }

    /// Start and end inline boxes in tree order, so that it reflects the given inline box.
    fn prepare_layout_for_inline_box(&mut self, new_inline_box: Option<InlineBoxIdentifier>) {
        // Optimize the case where we are moving to the root of the inline box stack.
        let Some(new_inline_box) = new_inline_box else {
            while !self.state_stack.is_empty() {
                self.end_inline_box();
            }
            return;
        };

        // Otherwise, follow the path given to us by our collection of inline boxes, so we know which
        // inline boxes to start and end.
        let path = self
            .layout
            .ifc
            .inline_boxes
            .get_path(self.current_state.identifier, new_inline_box);
        for token in path {
            match token {
                InlineBoxTreePathToken::Start(ref identifier) => self.start_inline_box(identifier),
                InlineBoxTreePathToken::End(_) => self.end_inline_box(),
            }
        }
    }

    /// If the inline formatting context that this line is being laid out for had
    /// right-to-left content, reorder the line contents according to their pre-calculated
    /// BiDi levels.
    fn reorder_line_items_for_bidi(&self, line_items: &mut [LineItem]) {
        if line_items.len() <= 1 {
            return;
        }

        // Fast path if there is no right-to-left text, since then the permutation returned by
        // `BidiInfo::reorder_visual` would simply be the identity.
        let is_bidi_ltr = self.containing_block().style.writing_mode.is_bidi_ltr();
        if !self.layout.ifc.has_right_to_left_content {
            if is_bidi_ltr {
                return;
            }

            // Even if it doesn't contain right-to-left text, when the the inline formatting
            // context has a right-to-left direction, we still need to reverse the order
            // between the first and the last non-absolutely positioned items, and then adjust
            // the indices for the padding/border/margin of inline boxes. See the general path
            // for detailed explanations.
            let is_not_abspos =
                |item: &LineItem| !matches!(item, LineItem::AbsolutelyPositioned(..));
            if let Some(reverse_start) = line_items.iter().position(is_not_abspos) {
                let reverse_end = line_items
                    .iter()
                    .rposition(is_not_abspos)
                    .expect("We already know that there is some non-abspos");
                let line_items_slice = &mut line_items[reverse_start..=reverse_end];
                let visual_indices = (0..line_items_slice.len()).rev().collect();
                let visual_indices =
                    adjust_visual_indices_for_inline_boxes(line_items_slice, visual_indices);
                sort_by_indices_in_place(line_items_slice, visual_indices);
            }
            return;
        }

        let mut last_level = Level::ltr();
        let mut levels = Vec::with_capacity(line_items.len());
        for item in line_items.iter() {
            let level = match item {
                LineItem::TextRun(_, text_run) => text_run.bidi_level,
                LineItem::InlineStartBoxPaddingBorderMargin(_) |
                LineItem::InlineEndBoxPaddingBorderMargin(_) => {
                    // Use `last_level` as a fallback in case that the inline box is empty. But if not
                    // empty, `adjust_visual_indices_for_inline_boxes()` will adjust the visual position
                    // of the inline-start/end padding/border/margin according to the contents.
                    last_level
                },
                LineItem::Atomic(_, atomic) => atomic.bidi_level,
                LineItem::AbsolutelyPositioned(..) => last_level,
                LineItem::Float(..) => {
                    // At this point the float is already positioned, so it doesn't really matter what
                    // position it's fragment has in the order of line items.
                    last_level
                },
                LineItem::BlockLevel(..) => last_level,
                LineItem::Tab { bidi_level, .. } => *bidi_level,
            };
            levels.push(level);
            last_level = level;
        }

        let mut visual_indices = BidiInfo::reorder_visual(&levels);
        if !is_bidi_ltr {
            // `BidiInfo::reorder_visual` sorts the in-flow contents of the line so that they
            // are in the correct order as if one was looking at the line from left-to-right.
            // During this layout we do not lay out from left to right. Instead we lay out
            // from inline-start to inline-end. If the overall line contents have been flipped
            // for BiDi, flip them again so that they are in line start-to-end order rather
            // than left-to-right order.
            // However, other browsers seem to avoid flipping leading and trailing abspos boxes.
            // TODO: This logic doesn't make much sense.
            let is_not_abspos =
                |index: &usize| !matches!(line_items[*index], LineItem::AbsolutelyPositioned(..));
            if let Some(reverse_start) = visual_indices.iter().position(is_not_abspos) {
                let reverse_end = visual_indices
                    .iter()
                    .rposition(is_not_abspos)
                    .expect("We already know that there is some non-abspos");
                visual_indices[reverse_start..=reverse_end].reverse();
            }
        }
        let visual_indices = adjust_visual_indices_for_inline_boxes(line_items, visual_indices);
        sort_by_indices_in_place(line_items, visual_indices);
    }

    pub(super) fn layout(&mut self, mut line_items: Vec<LineItem>) -> Vec<FragmentAndLogicalRect> {
        self.reorder_line_items_for_bidi(&mut line_items);
        for item in line_items.into_iter() {
            // When preparing to lay out a new line item, start and end inline boxes, so that the current
            // inline box state reflects the item's parent. Items in the line are not necessarily in tree
            // order due to BiDi and other reordering so the inline box of the item could potentially be
            // any in the inline formatting context.
            self.prepare_layout_for_inline_box(item.inline_box_identifier());

            match item {
                LineItem::InlineStartBoxPaddingBorderMargin(state) => {
                    if state.writing_direction_reversed {
                        self.current_state
                            .flags
                            .insert(LineLayoutInlineContainerFlags::HAD_INLINE_END_PBM);
                    }
                },
                LineItem::InlineEndBoxPaddingBorderMargin(state) => {
                    if !state.writing_direction_reversed {
                        self.current_state
                            .flags
                            .insert(LineLayoutInlineContainerFlags::HAD_INLINE_END_PBM);
                    }
                },
                LineItem::TextRun(_, text_run) => self.layout_text_run(text_run),
                LineItem::Atomic(_, atomic) => self.layout_atomic(atomic),
                LineItem::AbsolutelyPositioned(_, absolute) => self.layout_absolute(absolute),
                LineItem::Float(_, float) => self.layout_float(float),
                LineItem::BlockLevel(_, block_level) => self.layout_block_level(block_level),
                LineItem::Tab { advance, .. } => self.layout_tab(advance),
            }
        }

        // Move back to the root of the inline box tree, so that all boxes are ended.
        self.prepare_layout_for_inline_box(None);

        std::mem::take(&mut self.current_state.fragments_and_logical_rect)
    }

    fn current_positioning_context_mut(&mut self) -> &mut PositioningContext {
        if let Either::Left(ref mut positioning_context) = self
            .current_state
            .positioning_context_or_start_offset_in_parent
        {
            return positioning_context;
        }
        self.state_stack
            .iter_mut()
            .rev()
            .find_map(
                |state| match state.positioning_context_or_start_offset_in_parent {
                    Either::Left(ref mut positioning_context) => Some(positioning_context),
                    Either::Right(_) => None,
                },
            )
            .unwrap_or(self.layout.positioning_context)
    }

    fn adjusted_block_size_for_inline_box(&self, state: &InlineBoxContainerState) -> Au {
        if self.is_phantom_line {
            Au::zero()
        } else {
            state.base.font_metrics.line_height
        }
    }

    fn start_inline_box(&mut self, identifier: &InlineBoxIdentifier) {
        let inline_box_state =
            &*self.layout.inline_box_states[identifier.index_in_inline_boxes as usize];
        let inline_box = self.layout.ifc.inline_boxes.get(identifier);
        let inline_box = &*(inline_box.borrow());

        let space_above_baseline = inline_box_state.calculate_space_above_baseline();
        let line_over_offset =
            self.calculate_inline_box_line_over_offset(inline_box_state, space_above_baseline);

        let leading_edge_on_line = inline_box_state.leading_edge_on_current_line.take();
        let flags = if leading_edge_on_line {
            LineLayoutInlineContainerFlags::HAD_INLINE_START_PBM
        } else {
            LineLayoutInlineContainerFlags::empty()
        };

        let apply_leading_edge_pbm =
            !self.for_block_level && (inline_box_state.should_clone_pbm() || leading_edge_on_line);
        let leading_pbm = if apply_leading_edge_pbm {
            inline_box_state.pbm_inline_start()
        } else {
            Au::zero()
        };

        let block_size = self.adjusted_block_size_for_inline_box(inline_box_state);
        let positioning_context_or_start_offset_in_parent =
            match PositioningContext::new_for_layout_box_base(&inline_box.base) {
                Some(positioning_context) => Either::Left(positioning_context),
                None => Either::Right(self.current_positioning_context_mut().len()),
            };

        let containing_block = self.layout.containing_block();
        let style = &inline_box.base.style;
        let relative_offset = if style.get_box().position == Position::Relative {
            relative_adjustement(style, containing_block)
        } else {
            LogicalVec2::zero()
        };

        let content_box_offset_in_line = LogicalVec2 {
            inline: self.current_state.inline_advance +
                self.current_state.content_box_offset_in_line.inline +
                leading_pbm,
            block: self
                .line_metrics
                .flow_relative_block_start(line_over_offset, block_size),
        };

        self.cumulative_relative_offset += relative_offset;
        let outer_state = std::mem::replace(
            &mut self.current_state,
            LineItemLayoutInlineContainerState::new(
                Some(*identifier),
                content_box_offset_in_line,
                relative_offset,
                line_over_offset + space_above_baseline,
                positioning_context_or_start_offset_in_parent,
                flags,
            ),
        );

        self.state_stack.push(outer_state);
    }

    fn end_inline_box(&mut self) {
        let outer_state = self.state_stack.pop().expect("Ended unknown inline box");
        let inner_state = std::mem::replace(&mut self.current_state, outer_state);
        self.cumulative_relative_offset -= inner_state.relative_offset;

        let identifier = inner_state.identifier.expect("Ended unknown inline box");
        let inline_box_state =
            &*self.layout.inline_box_states[identifier.index_in_inline_boxes as usize];
        let inline_box = self.layout.ifc.inline_boxes.get(&identifier);
        let inline_box = &*(inline_box.borrow());

        let containing_block = self.layout.containing_block();
        let containing_block_writing_mode = containing_block.style.writing_mode;

        let mut padding = inline_box_state.pbm.padding;
        let mut border = inline_box_state.pbm.border;
        let mut margin = inline_box_state.pbm.margin.auto_is(Au::zero);
        // PBM must not be cloned onto lines that exist only to support a block-level box.
        // See https://github.com/w3c/csswg-drafts/issues/14104
        if self.for_block_level {
            padding = LogicalSides::zero();
            border = LogicalSides::zero();
            margin = LogicalSides::zero();
        } else if !inline_box_state.should_clone_pbm() {
            let had_start = inner_state
                .flags
                .contains(LineLayoutInlineContainerFlags::HAD_INLINE_START_PBM);
            let had_end = inner_state
                .flags
                .contains(LineLayoutInlineContainerFlags::HAD_INLINE_END_PBM);

            if !had_start {
                padding.inline_start = Au::zero();
                border.inline_start = Au::zero();
                margin.inline_start = Au::zero();
            }
            if !had_end {
                padding.inline_end = Au::zero();
                border.inline_end = Au::zero();
                margin.inline_end = Au::zero();
            }
        }
        let pbm_sums = padding + border + margin;

        let content_size = LogicalVec2 {
            inline: inner_state.inline_advance,
            block: self.adjusted_block_size_for_inline_box(inline_box_state),
        };
        // Make `content_rect` relative to the parent Fragment.
        let content_rect = LogicalRect {
            start_corner: LogicalVec2 {
                inline: self.current_state.inline_advance + pbm_sums.inline_start,
                block: inner_state.content_box_offset_in_line.block -
                    self.current_state.content_box_offset_in_line.block,
            } + inner_state.relative_offset,
            size: content_size,
        };

        let mut fragment = BoxFragment::new_with_writing_mode_override(
            inline_box.base.base_fragment_info,
            inline_box.base.style.clone(),
            FragmentChildren(inner_state.fragments_and_logical_rect),
            // Previously all the fragment's children were positioned relative to the linebox,
            // but they need to be made relative to this fragment.
            content_size.to_physical_size(containing_block_writing_mode),
            PhysicalBoxSides::from_logical(padding, border, margin, containing_block_writing_mode),
            None, /* specific_layout_info */
            containing_block_writing_mode,
        );
        if self.for_block_level {
            fragment.base.flags.insert(FragmentFlags::DO_NOT_PAINT);
        }

        match inner_state.positioning_context_or_start_offset_in_parent {
            Either::Left(mut positioning_context) => {
                positioning_context
                    .layout_collected_children(self.layout.layout_context, &mut fragment);
                positioning_context.adjust_static_position_of_hoisted_fragments(
                    &content_rect,
                    containing_block_writing_mode,
                    PositioningContextLength::zero(),
                );
                self.current_positioning_context_mut()
                    .append(positioning_context);
            },
            Either::Right(start_offset) => {
                self.current_positioning_context_mut()
                    .adjust_static_position_of_hoisted_fragments(
                        &content_rect,
                        containing_block_writing_mode,
                        start_offset,
                    );
            },
        }

        self.current_state.inline_advance += inner_state.inline_advance + pbm_sums.inline_sum();

        let fragment = Fragment::Box(Arc::new(fragment));
        inline_box.base.add_fragment(fragment.clone());
        self.current_state
            .fragments_and_logical_rect
            .push(FragmentAndLogicalRect::new(fragment, content_rect));
    }

    fn calculate_inline_box_line_over_offset(
        &self,
        inline_box_state: &InlineBoxContainerState,
        space_above_baseline: Au,
    ) -> LineRelativeBlockOffset {
        if self.is_phantom_line {
            return LineRelativeBlockOffset(Au::zero());
        };
        let font_metrics = &inline_box_state.base.font_metrics;
        let style = &inline_box_state.base.style;
        let line_gap = font_metrics.line_height;

        // The baseline offset that we have in `Self::baseline_offset` is relative to the baseline,
        // so we need to make it relative to the line-over edge.
        match inline_box_state.base.style.get_baseline_shift() {
            BaselineShift::Keyword(BaselineShiftKeyword::Top) => {
                let line_height = line_height(style, font_metrics, &inline_box_state.base.flags);
                LineRelativeBlockOffset((line_height - line_gap).scale_by(0.5))
            },
            BaselineShift::Keyword(BaselineShiftKeyword::Center) => {
                LineRelativeBlockOffset((self.line_metrics.block_size - line_gap).scale_by(0.5))
            },
            BaselineShift::Keyword(BaselineShiftKeyword::Bottom) => {
                let line_height = line_height(style, font_metrics, &inline_box_state.base.flags);
                let half_leading = (line_height - line_gap).scale_by(0.5);
                LineRelativeBlockOffset(self.line_metrics.block_size - line_height + half_leading)
            },
            _ => {
                self.line_metrics.baseline_offset_from_line_over +
                    inline_box_state.base.baseline_offset -
                    space_above_baseline
            },
        }
    }

    /// Given the offset from line-over and a block size, calculate a flow-relative block offset
    /// relative to the current container box.
    fn block_start_position_in_current_container(
        &self,
        line_over_offset: LineRelativeBlockOffset,
        block_size: Au,
    ) -> Au {
        self.line_metrics
            .flow_relative_block_start(line_over_offset, block_size) -
            self.current_state.content_box_offset_in_line.block
    }

    fn layout_text_run(&mut self, text_item: TextRunLineItem) {
        if text_item.shaped_text_slice.is_none() && !text_item.is_empty_for_text_cursor {
            return;
        }

        let (mut inline_advance, number_of_justification_opportunities) = text_item
            .shaped_text_slice
            .as_ref()
            .map(|shaped_text_slice| {
                (
                    shaped_text_slice.total_advance(),
                    shaped_text_slice.total_word_separators(),
                )
            })
            .unwrap_or_default();

        if !self.justification_adjustment.is_zero() {
            inline_advance += self
                .justification_adjustment
                .scale_by(number_of_justification_opportunities as f32);
        }

        // The block-start of the TextRun is often zero (meaning it has the same font metrics as the
        // inline box's strut), but for children of the inline formatting context root or for
        // fallback fonts that use baseline relative alignment, it might be different.
        let typographic_mode = text_item
            .text_fragment_run_data
            .inline_styles
            .style
            .borrow()
            .typographic_mode();
        let font_metrics = text_item.font.metrics(typographic_mode);

        let block_size = font_metrics.line_height;
        let block_start = self.block_start_position_in_current_container(
            self.current_state.baseline_offset_from_line_over - font_metrics.ascent,
            block_size,
        );
        let start_corner = LogicalVec2 {
            inline: self.current_state.inline_advance,
            block: block_start,
        };
        let content_rect = LogicalRect {
            start_corner,
            size: LogicalVec2 {
                block: font_metrics.line_height,
                inline: inline_advance,
            },
        };

        let font = text_item.font.clone();
        let font_key = font.key(
            self.layout.layout_context.painter_id,
            &self.layout.layout_context.font_context,
            text_item.orientation.webrender_font_instance_flags(),
        );

        self.current_state.inline_advance += inline_advance;
        self.current_state
            .fragments_and_logical_rect
            .push(FragmentAndLogicalRect::new(
                Fragment::Text(Arc::new(TextFragment {
                    base: BaseFragment::new(text_item.base_fragment_info, PhysicalSize::zero()),
                    run_data: text_item.text_fragment_run_data,
                    font,
                    font_key,
                    orientation: text_item.orientation,
                    shaped_text_slice: text_item.shaped_text_slice,
                    justification_adjustment: self.justification_adjustment,
                    character_range_in_dom_node: text_item.character_range_in_dom_node,
                    is_empty_for_text_cursor: text_item.is_empty_for_text_cursor,
                    synthetic_oblique: text_item.font.synthetic_oblique(),
                })),
                content_rect,
            ));
    }

    fn layout_atomic(&mut self, atomic: AtomicLineItem) {
        // The initial `start_corner` of the Fragment is only the PaddingBorderMargin sum start
        // offset, which is the sum of the start component of the padding, border, and margin.
        // This needs to be added to the calculated block and inline positions.
        // Make the final result relative to the parent box.
        let containing_block = self.containing_block();
        let ifc_writing_mode = containing_block.style.writing_mode;
        let content_rect = {
            let atomic_fragment = &atomic.fragment;
            let padding_border_margin_sides = LogicalSides::from_physical(
                &atomic_fragment.padding_border_margin(),
                ifc_writing_mode,
            );

            let block_start = self.block_start_position_in_current_container(
                atomic.calculate_line_over_offset(&self.line_metrics),
                atomic.size.block,
            );
            let mut atomic_offset = LogicalVec2 {
                inline: self.current_state.inline_advance +
                    padding_border_margin_sides.inline_start,
                block: block_start + padding_border_margin_sides.block_start,
            };

            let style = atomic_fragment.style();
            if style.get_box().position == Position::Relative {
                atomic_offset += relative_adjustement(&style, containing_block);
            }

            // Reconstruct a logical rectangle relative to the inline box container that will be used
            // after the inline box is processed to find a final physical rectangle.
            LogicalRect {
                start_corner: atomic_offset,
                size: atomic.size - padding_border_margin_sides.sum(),
            }
        };

        let mut positioning_context = atomic.positioning_context;
        positioning_context.adjust_static_position_of_hoisted_fragments(
            &content_rect,
            containing_block.style.writing_mode,
            PositioningContextLength::zero(),
        );
        self.current_positioning_context_mut()
            .append(positioning_context);

        self.current_state.inline_advance += atomic.size.inline;

        self.current_state
            .fragments_and_logical_rect
            .push(FragmentAndLogicalRect::new(
                Fragment::Box(atomic.fragment),
                content_rect,
            ));
    }

    fn layout_absolute(&mut self, absolute: AbsolutelyPositionedLineItem) {
        let absolutely_positioned_box = (*absolute.absolutely_positioned_box).borrow();
        let style = absolutely_positioned_box.context.style();

        // From https://drafts.csswg.org/css2/#abs-non-replaced-width
        // > The static-position containing block is the containing block of a
        // > hypothetical box that would have been the first box of the element if its
        // > specified position value had been static and its specified float had been
        // > none. (Note that due to the rules in section 9.7 this hypothetical
        // > calculation might require also assuming a different computed value for
        // > display.)
        //
        // This box is different based on the original `display` value of the
        // absolutely positioned element. If it's `inline` it would be placed inline
        // at the top of the line, but if it's block it would be placed in a new
        // block position after the linebox established by this line.
        let block_position = self.layout.placement_state.current_margin.solve() -
            self.current_state.content_box_offset_in_line.block;
        let initial_start_corner =
            if style.get_box().original_display.outside() == DisplayOutside::Inline {
                // Top of the line at the current inline position.
                LogicalVec2 {
                    inline: self.current_state.inline_advance,
                    block: block_position,
                }
            } else {
                // After the bottom of the line at the start of the inline formatting context.
                // Note that phantom lines are treated as being zero-height for this purpose.
                // <https://drafts.csswg.org/css-inline-3/#invisible-line-boxes>
                LogicalVec2 {
                    inline: -self.current_state.content_box_offset_in_line.inline,
                    block: if absolute.preceding_line_content_would_produce_phantom_line {
                        block_position
                    } else {
                        block_position + self.line_metrics.block_size
                    },
                }
            };

        // Since alignment of absolutes in inlines is currently always `start`, the size of
        // of the static position rectangle does not matter.
        let containing_block = self.containing_block();
        let containing_block_writing_mode = containing_block.style.writing_mode;
        let static_position_rect = LogicalRect {
            start_corner: initial_start_corner,
            size: LogicalVec2::zero(),
        };

        let hoisted_box = AbsolutelyPositionedBox::to_hoisted(
            absolute.absolutely_positioned_box.clone(),
            StaticPositionRect::new(static_position_rect, containing_block_writing_mode),
            LogicalVec2 {
                inline: AlignFlags::START,
                block: AlignFlags::START,
            },
            containing_block_writing_mode,
        );

        let hoisted_fragment = hoisted_box.fragment.clone();
        self.current_positioning_context_mut().push(hoisted_box);
        self.current_state
            .fragments_and_logical_rect
            .push(FragmentAndLogicalRect::new(
                Fragment::AbsoluteOrFixedPositionedPlaceholder(hoisted_fragment),
                LogicalRect::zero(),
            ));
    }

    fn layout_float(&mut self, mut float: FloatLineItem) {
        // The `BoxFragment` for this float is positioned relative to the IFC, so we need
        // to move it to be positioned relative to our parent InlineBox line item. Float
        // fragments are children of these InlineBoxes and not children of the inline
        // formatting context, so that they are parented properly for StackingContext
        // properties such as opacity & filters.
        let offset = LogicalVec2 {
            inline: Au::zero(),
            block: -self.line_metrics.block_start_offset,
        } - self.current_state.content_box_offset_in_line -
            self.cumulative_relative_offset;
        float.fragment.logical_rect.start_corner += offset;

        self.current_state
            .fragments_and_logical_rect
            .push(float.fragment.map_fragment(Fragment::Float));
    }

    fn layout_block_level(&mut self, mut block_level: FragmentAndLogicalRect) {
        let content_rect = &mut block_level.logical_rect;
        // Block-level boxes are always placed at the logical origin of the line.
        content_rect.start_corner.inline -= self.current_state.content_box_offset_in_line.inline;
        content_rect.start_corner.block -= self.line_metrics.block_start_offset;
        self.current_state
            .fragments_and_logical_rect
            .push(block_level);
    }

    #[inline]
    fn containing_block(&self) -> &ContainingBlock<'_> {
        self.layout.containing_block()
    }

    fn layout_tab(&mut self, advance: Au) {
        self.current_state.inline_advance += advance;
    }
}

pub(super) enum LineItem {
    InlineStartBoxPaddingBorderMargin(Rc<InlineBoxContainerState>),
    InlineEndBoxPaddingBorderMargin(Rc<InlineBoxContainerState>),
    TextRun(Option<InlineBoxIdentifier>, TextRunLineItem),
    Atomic(Option<InlineBoxIdentifier>, AtomicLineItem),
    AbsolutelyPositioned(Option<InlineBoxIdentifier>, AbsolutelyPositionedLineItem),
    Float(Option<InlineBoxIdentifier>, FloatLineItem),
    BlockLevel(Option<InlineBoxIdentifier>, FragmentAndLogicalRect),
    Tab {
        inline_box_identifier: Option<InlineBoxIdentifier>,
        advance: Au,
        bidi_level: Level,
        conditionally_hangs: bool,
    },
}

impl LineItem {
    pub(crate) fn is_in_flow_content(&self) -> bool {
        matches!(
            self,
            Self::TextRun(..) | Self::Atomic(..) | Self::BlockLevel(..)
        )
    }

    fn inline_box_identifier(&self) -> Option<InlineBoxIdentifier> {
        match self {
            LineItem::InlineStartBoxPaddingBorderMargin(state) => Some(state.identifier),
            LineItem::InlineEndBoxPaddingBorderMargin(state) => Some(state.identifier),
            LineItem::TextRun(identifier, _) => *identifier,
            LineItem::Atomic(identifier, _) => *identifier,
            LineItem::AbsolutelyPositioned(identifier, _) => *identifier,
            LineItem::Float(identifier, _) => *identifier,
            LineItem::BlockLevel(identifier, _) => *identifier,
            LineItem::Tab {
                inline_box_identifier,
                ..
            } => *inline_box_identifier,
        }
    }

    pub(super) fn trim_whitespace_at_start(&mut self, whitespace_trimmed: &mut Au) -> bool {
        match self {
            LineItem::InlineStartBoxPaddingBorderMargin(_) => true,
            LineItem::InlineEndBoxPaddingBorderMargin(_) => true,
            LineItem::TextRun(_, item) => item.trim_whitespace_at_start(whitespace_trimmed),
            LineItem::Atomic(..) => false,
            LineItem::AbsolutelyPositioned(..) => true,
            LineItem::Float(..) => true,
            LineItem::BlockLevel(..) => true,
            LineItem::Tab { .. } => false,
        }
    }
}

pub(super) struct TextRunLineItem {
    pub text_fragment_run_data: Arc<SharedTextRunData>,
    /// The font used when shaping a [`TextRunSegment`].
    pub font: FontRef,
    /// The BiDi [`Level`] used when shaping a [`TextRunSegment`].
    pub bidi_level: Level,
    /// The orientation to use when shaping a [`TextRunSegment`].
    pub orientation: TypesetOrientation,
    pub base_fragment_info: BaseFragmentInfo,
    pub shaped_text_slice: Option<Arc<ShapedTextSlice>>,
    /// The range of characters this [`TextRunLineItem`] represents within the text of its
    /// original DOM node (modified by text transformation).
    pub character_range_in_dom_node: Range<Utf32CodeUnits>,
    /// Whether or not this [`TextFragment`] is an empty fragment added for the
    /// benefit of placing a text cursor on an otherwise empty editable line.
    pub is_empty_for_text_cursor: bool,
}

impl TextRunLineItem {
    /// Trim the removable white space at the end of this [`TextRunLineItem`].
    pub(crate) fn trim_removable_white_space_at_end(&mut self) {
        if let Some(shaped_text_slice) = self.shaped_text_slice.as_mut() {
            if shaped_text_slice.all_removable() {
                self.shaped_text_slice = None;
            } else {
                *shaped_text_slice = shaped_text_slice.without_removable_white_space();
            }
        }
    }

    fn trim_whitespace_at_start(&mut self, whitespace_trimmed: &mut Au) -> bool {
        if let Some(shaped_text_slice) = &self.shaped_text_slice &&
            shaped_text_slice.all_removable()
        {
            *whitespace_trimmed += shaped_text_slice.total_advance();
            self.shaped_text_slice = None;
        }
        // Only keep going if we only encountered whitespace.
        self.shaped_text_slice.is_none()
    }

    /// Returns a [`TrailingWhiteSpace`] with the measurement of hanging
    /// and removable white space and boolean saying whether or not there
    /// was preceding content.
    pub(crate) fn trailing_white_space(&self) -> (TrailingWhiteSpace<Au>, bool) {
        let slice = self.shaped_text_slice.as_ref();
        slice
            .map(|slice| {
                (
                    TrailingWhiteSpace {
                        hangable: slice.hangable_advance(),
                        removable: slice.removable_advance(),
                    },
                    slice.has_non_hangable_non_removable_content(),
                )
            })
            .unwrap_or_default()
    }
}

pub(super) struct AtomicLineItem {
    pub fragment: Arc<BoxFragment>,
    pub size: LogicalVec2<Au>,
    pub positioning_context: PositioningContext,

    /// The line-relative block offset of this item's baseline relative to the baseline of the line.
    /// This will be zero for boxes with `vertical-align: top` and `vertical-align: bottom` since
    /// their baselines are calculated late in layout.
    pub baseline_offset_in_parent: Au,

    /// The offset of the baseline inside this item.
    pub baseline_offset_in_item: Au,

    /// The BiDi level of this [`AtomicLineItem`] to enable reordering.
    pub bidi_level: Level,
}

impl AtomicLineItem {
    /// Given the metrics for a line, our vertical alignment, find the block axis offset of this
    /// item's line-over edge relative to the container's line-over edge.
    fn calculate_line_over_offset(&self, line_metrics: &LineMetrics) -> LineRelativeBlockOffset {
        match self.fragment.style().get_baseline_shift() {
            BaselineShift::Keyword(BaselineShiftKeyword::Top) => {
                LineRelativeBlockOffset(Au::zero())
            },
            BaselineShift::Keyword(BaselineShiftKeyword::Center) => {
                LineRelativeBlockOffset((line_metrics.block_size - self.size.block).scale_by(0.5))
            },
            BaselineShift::Keyword(BaselineShiftKeyword::Bottom) => {
                LineRelativeBlockOffset(line_metrics.block_size - self.size.block)
            },

            // This covers all baseline-relative vertical alignment.
            _ => {
                let baseline =
                    line_metrics.baseline_offset_from_line_over + self.baseline_offset_in_parent;
                baseline - self.baseline_offset_in_item
            },
        }
    }
}

pub(super) struct AbsolutelyPositionedLineItem {
    pub absolutely_positioned_box: ArcRefCell<AbsolutelyPositionedBox>,
    /// Whether the line would be phantom if it were to end before the abspos.
    /// This is used when computing the static position (in the block axis) of
    /// an abspos whose original display had a block outer display type.
    pub preceding_line_content_would_produce_phantom_line: bool,
}

pub(super) struct FloatLineItem {
    pub fragment: WithLogicalRect<Arc<BoxFragment>>,
    /// Whether or not this float Fragment has been placed yet. Fragments that
    /// do not fit on a line need to be placed after the hypothetical block-start
    /// of the next line.
    pub needs_placement: bool,
    /// The range of indices of the absolutes that escaped this `FloatBox`.
    /// This is used to adjust their static positioning rect once the final
    /// position of this float is known.
    pub range: Range<PositioningContextLength>,
}

/// Sort a mutable slice by the given indices array in place, reording the slice so that final
/// value of `slice[x]` is `slice[indices[x]]`.
fn sort_by_indices_in_place<T>(data: &mut [T], mut indices: Vec<usize>) {
    for idx in 0..data.len() {
        if indices[idx] == idx {
            continue;
        }

        let mut current_idx = idx;
        loop {
            let target_idx = indices[current_idx];
            indices[current_idx] = current_idx;
            if indices[target_idx] == target_idx {
                break;
            }
            data.swap(current_idx, target_idx);
            current_idx = target_idx;
        }
    }
}

/// Adjusts the visual indices provided by [`BidiInfo::reorder_visual()`] so that inline boxes
/// have their padding/border/margin at the correct position.
///
/// From <https://www.w3.org/TR/css-writing-modes-4/#bidi-fragment-boxes>:
/// > For each line box, UAs must take the fragments of each inline box and assign the margins,
/// > borders and padding in visual order (not logical order). The start-most fragment on the
/// > first line box in which the box appears has the start edge’s margin, border, and padding;
/// > and the end-most fragment on the last line box in which the box appears has the end edge’s
/// > margin, border, and padding.
fn adjust_visual_indices_for_inline_boxes(
    line_items: &[LineItem],
    mut visual_indices: Vec<usize>,
) -> Vec<usize> {
    #[derive(strum::EnumCount)]
    enum TieBreaker {
        Before = 0,
        Normal = 1,
        After = 2,
    }

    struct OpenInlineBox {
        index: Option<usize>,
        visual_min: usize,
        visual_max: usize,
    }

    impl OpenInlineBox {
        fn new(index: Option<usize>) -> Self {
            Self {
                index,
                visual_min: usize::MAX,
                visual_max: 0,
            }
        }

        fn is_empty(&self) -> bool {
            self.visual_min > self.visual_max
        }

        fn propagate_to_parent(&self, parent: Option<&mut Self>) {
            if let Some(parent) = parent {
                parent.visual_min = parent.visual_min.min(self.visual_min);
                parent.visual_max = parent.visual_max.max(self.visual_max);
            }
        }

        fn include_visual_position(&mut self, visual_position: usize) {
            self.visual_min = self.visual_min.min(visual_position);
            self.visual_max = self.visual_max.max(visual_position);
        }
    }

    let len = line_items.len();
    let mut visual_position_with_tie_breaker = vec![0; len];
    let visual_position_with_tie_breaker_cells =
        Cell::from_mut(visual_position_with_tie_breaker.as_mut_slice()).as_slice_of_cells();

    // Overrides the visual position of the line item at the provided index. `tie_breaker`
    // is used to decide its order relatively to other items with the same visual position.
    let set_visual_position = |index: usize, visual_position: usize, tie_breaker: TieBreaker| {
        // The total size of a slice can't be larger than `isize::MAX`. In this case,
        // `len * size_of::<LineItem>() <= isize::MAX`, or multiplying both sides by 2,
        // `len * 2 * size_of::<LineItem>() <= usize::MAX - 1`. Thus the assert implies
        // `len * Anchor::COUNT < usize::MAX`, therefore the arithmetic won't overflow.
        const { assert!(2 * std::mem::size_of::<LineItem>() >= TieBreaker::COUNT) };
        visual_position_with_tie_breaker_cells[index]
            .set(TieBreaker::COUNT * visual_position + tie_breaker as usize);
    };

    // Given the index of a `LineItem` within `line_items`, returns its visual position,
    // disregarding the tie breaker.
    let get_visual_position =
        |index: usize| visual_position_with_tie_breaker_cells[index].get() / TieBreaker::COUNT;

    let mut open_inline_boxes = Vec::new();
    let close_last_inline_box = |open_inline_boxes: &mut Vec<OpenInlineBox>,
                                 close_index: Option<_>| {
        let Some(mut open_inline_box) = open_inline_boxes.pop() else {
            return false;
        };
        if let Some(open_index) = open_inline_box.index {
            // The visual position coming from `BidiInfo::reorder_visual()` is typically wrong,
            // but use it as a fallback if the inline box is empty.
            if open_inline_box.is_empty() {
                open_inline_box.include_visual_position(get_visual_position(open_index));
            }
            open_inline_box.propagate_to_parent(open_inline_boxes.last_mut());
            set_visual_position(open_index, open_inline_box.visual_min, TieBreaker::Before);
            if let Some(close_index) = close_index {
                set_visual_position(close_index, open_inline_box.visual_max, TieBreaker::After);
            }
            true
        } else {
            // This is a fake start of an inline box that we added in order to be able to
            // update a mismatched end.
            debug_assert!(!open_inline_box.is_empty());
            debug_assert!(open_inline_boxes.is_empty());
            if let Some(close_index) = close_index {
                set_visual_position(close_index, open_inline_box.visual_max, TieBreaker::After);
                // We may find another mismatched end of an inline box, so keep the fake
                // start just in case.
                open_inline_boxes.push(open_inline_box);
            }
            false
        }
    };

    // First, initialize the visual positions according to the provided visual indices.
    for (visual_position, index) in visual_indices.iter().enumerate() {
        set_visual_position(*index, visual_position, TieBreaker::Normal);
    }

    // Propagate the visual positions of the items up to their ancestor inline boxes.
    // Each open inline box tracks the min and max visual positions of their contents.
    for (index, item) in line_items.iter().enumerate() {
        match item {
            LineItem::InlineStartBoxPaddingBorderMargin(_) => {
                open_inline_boxes.push(OpenInlineBox::new(Some(index)));
            },
            LineItem::InlineEndBoxPaddingBorderMargin(_) => {
                close_last_inline_box(&mut open_inline_boxes, Some(index));
            },
            _ => {
                if let Some(parent) = open_inline_boxes.last_mut() {
                    parent.include_visual_position(get_visual_position(index));
                } else {
                    // Even if we didn't see the start of any inline box, it's possible
                    // that it started on a previous line. So insert a fake one in order
                    // to track the visual range of the contents, in case that we find
                    // the end of this hypothetical inline box later on.
                    let mut root_box = OpenInlineBox::new(None);
                    root_box.include_visual_position(get_visual_position(index));
                    open_inline_boxes.push(root_box);
                }
            },
        }
    }

    // Flush any unclosed inline boxes. This can happen when an inline box continues
    // on the following line.
    while close_last_inline_box(&mut open_inline_boxes, None) {}

    // Sort by the visual position and tie breaker. It's still possible to have duplicates,
    // in which case we use the index as a 2nd tie breaker.
    visual_indices.sort_unstable_by_key(|&index| (visual_position_with_tie_breaker[index], index));
    visual_indices
}
