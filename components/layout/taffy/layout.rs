/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use app_units::Au;
use atomic_refcell::{AtomicRef, AtomicRefCell};
use style::logical_geometry::LogicalAxis;
use style::properties::ComputedValues;
use style::values::computed::length_percentage::CalcLengthPercentage;
use style::values::computed::{CSSPixelLength, LengthPercentage};
use style::values::specified::align::AlignFlags;
use style::values::specified::box_::DisplayInside;
use style::{Atom, Zero};
use taffy::style_helpers::{TaffyMaxContent, TaffyMinContent};
use taffy::{AvailableSpace, MaybeMath, RequestedAxis, RunMode};

use super::{TaffyContainer, TaffyItemBox, TaffyItemBoxInner, TaffyStyloStyle};
use crate::cell::ArcRefCell;
use crate::containing_block::{
    ConstraintSpace, ContainingBlock, ContainingBlockSize, IndefiniteContainingBlock,
    IndefiniteContainingBlockSize,
};
use crate::context::LayoutContext;
use crate::dom::WeakLayoutBox;
use crate::formatting_contexts::{Baselines, IndependentFormattingContext};
use crate::fragment_tree::{
    BoxFragment, CollapsedBlockMargins, Fragment, FragmentAndLogicalRect, FragmentChildren,
    FragmentFlags, PhysicalBoxSides, SpecificLayoutInfo,
};
use crate::geom::{
    LogicalRect, LogicalVec2, PhysicalPoint, PhysicalRect, PhysicalSides, PhysicalSize, PhysicalVec,
};
use crate::layout_box_base::IndependentFormattingContextLayoutResult;
use crate::positioned::{
    AbsolutelyPositionedBox, PositioningContext, PositioningContextLength, StaticPositionRect,
};
use crate::sizing::{
    ComputeInlineContentSizes, ContentSizes, InlineContentSizesResult, LazySize, Size,
    SizeConstraint, compute_ratio_dependent_block_size,
};
use crate::style_ext::{Clamp, ComputedValuesExt, ContentBoxSizesAndPBM, LayoutStyle};

const DUMMY_NODE_ID: taffy::NodeId = taffy::NodeId::new(u64::MAX);

fn resolve_content_size(constraint: AvailableSpace, content_sizes: ContentSizes) -> f32 {
    match constraint {
        AvailableSpace::Definite(limit) => {
            let min = content_sizes.min_content.to_f32_px();
            let max = content_sizes.max_content.to_f32_px();
            limit.min(max).max(min)
        },
        AvailableSpace::MinContent => content_sizes.min_content.to_f32_px(),
        AvailableSpace::MaxContent => content_sizes.max_content.to_f32_px(),
    }
}

#[inline(always)]
fn with_independent_formatting_context<T>(
    item: &mut TaffyItemBoxInner,
    cb: impl FnOnce(&IndependentFormattingContext) -> T,
) -> T {
    match item {
        TaffyItemBoxInner::InFlowBox(context) => cb(context),
        TaffyItemBoxInner::OutOfFlowAbsolutelyPositionedBox(abspos_box) => {
            cb(&AtomicRefCell::borrow(abspos_box).context)
        },
    }
}

/// Layout parameters and intermediate results about a taffy container,
/// grouped to avoid passing around many parameters
struct TaffyContainerContext<'a> {
    source_child_nodes: &'a [ArcRefCell<TaffyItemBox>],
    layout_context: &'a LayoutContext<'a>,
    positioning_context: &'a mut PositioningContext,
    content_box_size_override: &'a ContainingBlock<'a>,
    style: &'a ComputedValues,
    fragment_flags: FragmentFlags,
    specific_layout_info: Option<SpecificLayoutInfo>,

    /// Temporary location for children specific info, which will be moved into child fragments
    child_specific_layout_infos: Vec<Option<SpecificLayoutInfo>>,
}

impl TaffyContainerContext<'_> {
    /// Run the Taffy layout algorithm that corresponds to the container's `display` value.
    fn compute_container_layout(&mut self, inputs: taffy::LayoutInput) -> taffy::LayoutOutput {
        match self.style.get_display().inside() {
            DisplayInside::Grid => taffy::compute_grid_layout(self, DUMMY_NODE_ID, inputs),
            DisplayInside::GridLanes => {
                taffy::compute_grid_lanes_layout(self, DUMMY_NODE_ID, inputs)
            },
            _ => panic!("Servo is only configured to use Taffy for CSS Grid and Grid Lanes layout"),
        }
    }
}

struct ChildIter(std::ops::Range<usize>);
impl Iterator for ChildIter {
    type Item = taffy::NodeId;
    fn next(&mut self) -> Option<Self::Item> {
        self.0.next().map(taffy::NodeId::from)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.0.len(), Some(self.0.len()))
    }
}

impl taffy::TraversePartialTree for TaffyContainerContext<'_> {
    type ChildIter<'a>
        = ChildIter
    where
        Self: 'a;

    fn child_ids(&self, _node_id: taffy::NodeId) -> Self::ChildIter<'_> {
        ChildIter(0..self.source_child_nodes.len())
    }

    fn child_count(&self, _node_id: taffy::NodeId) -> usize {
        self.source_child_nodes.len()
    }

    fn get_child_id(&self, _node_id: taffy::NodeId, index: usize) -> taffy::NodeId {
        taffy::NodeId::from(index)
    }
}

impl taffy::LayoutPartialTree for TaffyContainerContext<'_> {
    type CustomIdent = Atom;

    type CoreContainerStyle<'a>
        = TaffyStyloStyle<&'a ComputedValues>
    where
        Self: 'a;

    fn get_core_container_style(&self, _node_id: taffy::NodeId) -> Self::CoreContainerStyle<'_> {
        TaffyStyloStyle::new(self.style, self.fragment_flags)
    }

    fn set_unrounded_layout(&mut self, node_id: taffy::NodeId, layout: &taffy::Layout) {
        let id = usize::from(node_id);
        (*self.source_child_nodes[id]).borrow_mut().taffy_layout = *layout;
    }

    #[expect(unsafe_code)]
    fn resolve_calc_value(&self, val: taffy::CalcHandle, basis: f32) -> f32 {
        // SAFETY:
        // - The calc `val` here is the same pointer we return to Taffy in `convert::length_percentage`
        //   so it is safe to cast the type back to `*const CalcLengthPercentage`
        // - Taffy guarantees that it never retains style values beyond the scope of it's style
        //   computation methods, so we can be sure that the pointer we have passed it is still valid.
        // - The reference we create here has a lifetime that does not escape this function, so it does
        //   not matter if the pointer is later destroyed.
        let calc = unsafe { &*(val.ptr() as *const CalcLengthPercentage) };
        calc.resolve(CSSPixelLength::new(basis)).px()
    }

    fn compute_child_layout(
        &mut self,
        node_id: taffy::NodeId,
        inputs: taffy::LayoutInput,
    ) -> taffy::LayoutOutput {
        let mut child = (*self.source_child_nodes[usize::from(node_id)]).borrow_mut();
        let child = &mut *child;

        let output = with_independent_formatting_context(
            &mut child.taffy_level_box,
            |independent_context| -> taffy::LayoutOutput {
                // TODO: re-evaluate sizing constraint conversions in light of recent layout changes
                let containing_block = self.content_box_size_override;
                let style = independent_context.style();

                let child_containing_block = IndefiniteContainingBlock {
                    size: IndefiniteContainingBlockSize::new(
                        inputs.parent_size.width.map(Au::from_f32_px), /* inline_size */
                        inputs.parent_size.height.map(Au::from_f32_px), /* block_size */
                    ),
                    style: containing_block.style,
                };

                // Adjust known_dimensions from border box to content box
                let ContentBoxSizesAndPBM {
                    content_box_sizes,
                    pbm,
                    ..
                } = independent_context
                    .layout_style()
                    .content_box_sizes_and_padding_border_margin(&child_containing_block);
                let pb_sum = pbm.padding_border_sums.map(|v| v.to_f32_px());
                let content_box_known_dimensions = taffy::Size {
                    width: inputs
                        .known_dimensions
                        .width
                        .map(|width| width - pb_sum.inline),
                    height: inputs
                        .known_dimensions
                        .height
                        .map(|height| height - pb_sum.block),
                };
                let containing_block_writing_mode = containing_block.style.writing_mode;
                let preferred_aspect_ratio = independent_context.preferred_aspect_ratio(
                    &pbm.padding_border_sums,
                    containing_block_writing_mode,
                );

                // TODO: pass min- and max- size
                let tentative_block_size = content_box_known_dimensions
                    .height
                    .filter(|_| inputs.known_dimensions_are_definite.height)
                    .map(Au::from_f32_px)
                    .map_or_else(SizeConstraint::default, SizeConstraint::Definite);

                // Compute inline size
                let inline_size = content_box_known_dimensions.width.unwrap_or_else(|| {
                    let constraint_space = ConstraintSpace::new(
                        tentative_block_size,
                        style,
                        preferred_aspect_ratio,
                        containing_block_writing_mode,
                    );

                    // TODO: pass min- and max- size
                    let result = independent_context
                        .inline_content_sizes(self.layout_context, &constraint_space);
                    let adjusted_available_space = inputs
                        .available_space
                        .width
                        .map_definite_value(|width| (width - pb_sum.inline).max(0.0));

                    let stretch_size = adjusted_available_space.into_option().map(Au::from_f32_px);
                    let (_, min_size, mut max_size) = content_box_sizes.inline.resolve_each(
                        Size::FitContent,
                        Au::zero,
                        stretch_size,
                        || result.sizes,
                        independent_context.layout_style().is_table(),
                    );
                    let mut content_size = Au::from_f32_px(resolve_content_size(
                        adjusted_available_space,
                        result.sizes,
                    ));
                    // <https://drafts.csswg.org/css-sizing-3/#replaced-percentage-min-contribution>
                    // For replaced boxes, cyclic percentages in preferred/max size properties
                    // resolve against zero when calculating the min-content contribution.
                    if independent_context.is_replaced() &&
                        matches!(adjusted_available_space, AvailableSpace::MinContent)
                    {
                        let has_percentage = |size: Size<LengthPercentage>| {
                            // Same treatment of cyclic percentages as `sizing::outer_inline`.
                            matches!(size, Size::Numeric(numeric) if numeric.has_percentage())
                        };
                        let writing_mode = child_containing_block.style.writing_mode;
                        if content_box_sizes.inline.preferred.is_initial() &&
                            has_percentage(style.box_size(writing_mode).inline)
                        {
                            content_size = Au::zero();
                        }
                        if content_box_sizes.inline.max.is_initial() &&
                            has_percentage(style.max_box_size(writing_mode).inline)
                        {
                            max_size = Some(Au::zero());
                        }
                    }
                    content_size
                        .clamp_between_extremums(min_size, max_size)
                        .to_f32_px()
                });

                // Return early if only inline content sizes are requested
                if inputs.run_mode == RunMode::ComputeSize &&
                    inputs.axis == RequestedAxis::Horizontal
                {
                    return taffy::LayoutOutput::from_outer_size(taffy::Size {
                        width: inline_size + pb_sum.inline,
                        // If RequestedAxis is Horizontal then height will be ignored.
                        height: 0.0,
                    });
                }

                let lazy_block_size = match content_box_known_dimensions.height {
                    None => LazySize::new(
                        &content_box_sizes.block,
                        LogicalAxis::Block,
                        Size::FitContent,
                        Au::zero,
                        None,
                        independent_context.layout_style().is_table(),
                        compute_ratio_dependent_block_size(
                            preferred_aspect_ratio,
                            Au::from_f32_px(inline_size),
                        ),
                    ),
                    Some(height) => Au::from_f32_px(height).into(),
                };

                if inputs.run_mode == RunMode::ComputeSize {
                    if let Some(height) = inputs.known_dimensions.height {
                        return taffy::LayoutOutput::from_outer_size(taffy::Size {
                            width: inline_size + pb_sum.inline,
                            height,
                        });
                    }

                    // When the height is unknown we can use a cached block size under default
                    // constraints.
                    //
                    // Note: This throws away baselines, but that's okay because Taffy internally
                    // performs a full layout of the item when sizing items for baseline alignment.
                    // This is slow, but correct.
                    let content_block_size = independent_context
                        .content_block_size_under_default_constraint(
                            self.layout_context,
                            &mut PositioningContext::default(),
                            Au::from_f32_px(inline_size),
                            &containing_block.into(),
                            preferred_aspect_ratio,
                            &lazy_block_size,
                        );
                    let block_size = lazy_block_size.resolve(|| content_block_size).to_f32_px();
                    return taffy::LayoutOutput::from_outer_size(taffy::Size {
                        width: inline_size + pb_sum.inline,
                        height: block_size + pb_sum.block,
                    });
                }

                let content_box_size_override = ContainingBlock {
                    size: ContainingBlockSize::new(
                        Au::from_f32_px(inline_size),
                        tentative_block_size,
                    ),
                    style,
                };

                child.positioning_context = PositioningContext::default();
                let layout = independent_context.layout(
                    self.layout_context,
                    &mut child.positioning_context,
                    &content_box_size_override,
                    &containing_block.into(),
                    preferred_aspect_ratio,
                    &lazy_block_size,
                );

                child.child_fragments = layout.fragments;
                self.child_specific_layout_infos[usize::from(node_id)] =
                    layout.specific_layout_info;

                let block_size = lazy_block_size
                    .resolve(|| layout.content_block_size)
                    .to_f32_px();

                let computed_size = taffy::Size {
                    width: inline_size + pb_sum.inline,
                    height: block_size + pb_sum.block,
                };
                let size = inputs.known_dimensions.unwrap_or(computed_size);

                taffy::LayoutOutput {
                    size,
                    baselines: taffy::Baselines {
                        first: layout.baselines.first.map(|baseline| {
                            (baseline + pbm.padding.block_start + pbm.border.block_start)
                                .to_f32_px()
                        }),
                        last: layout.baselines.last.map(|baseline| {
                            (baseline + pbm.padding.block_start + pbm.border.block_start)
                                .to_f32_px()
                        }),
                    },
                    ..taffy::LayoutOutput::DEFAULT
                }
            },
        );
        child.taffy_baselines = output.baselines;
        output
    }
}

impl taffy::LayoutGridContainer for TaffyContainerContext<'_> {
    type GridContainerStyle<'a>
        = TaffyStyloStyle<&'a ComputedValues>
    where
        Self: 'a;

    type GridItemStyle<'a>
        = TaffyStyloStyle<AtomicRef<'a, ComputedValues>>
    where
        Self: 'a;

    fn get_grid_container_style(
        &self,
        _node_id: taffy::prelude::NodeId,
    ) -> Self::GridContainerStyle<'_> {
        TaffyStyloStyle::new(self.style, self.fragment_flags)
    }

    fn get_grid_child_style(
        &self,
        child_node_id: taffy::prelude::NodeId,
    ) -> Self::GridItemStyle<'_> {
        let id = usize::from(child_node_id);
        let child = (*self.source_child_nodes[id]).borrow();
        let fragment_flags = child.with_base(|base| base.base_fragment_info.flags);
        let stylo_style = AtomicRef::map(child, |c| &*c.style);
        TaffyStyloStyle::new(stylo_style, fragment_flags)
    }

    fn set_detailed_grid_info(
        &mut self,
        _node_id: taffy::NodeId,
        specific_layout_info: taffy::DetailedGridInfo<Atom>,
    ) {
        self.specific_layout_info = Some(SpecificLayoutInfo::Grid(Box::new(specific_layout_info)));
    }

    fn set_detailed_grid_lanes_info(
        &mut self,
        _node_id: taffy::NodeId,
        specific_layout_info: taffy::DetailedGridLanesInfo<Atom>,
    ) {
        self.specific_layout_info = Some(SpecificLayoutInfo::GridLanes(Box::new(
            specific_layout_info,
        )));
    }
}

impl ComputeInlineContentSizes for TaffyContainer {
    fn compute_inline_content_sizes(
        &self,
        layout_context: &LayoutContext,
        _constraint_space: &ConstraintSpace,
    ) -> InlineContentSizesResult {
        let style = &self.style;

        let max_content_inputs = taffy::LayoutInput {
            run_mode: taffy::RunMode::ComputeSize,
            sizing_mode: taffy::SizingMode::InherentSize,
            axis: taffy::RequestedAxis::Horizontal,
            vertical_margins_are_collapsible: taffy::Line::FALSE,

            known_dimensions_are_definite: taffy::Size {
                width: true,
                height: true,
            },
            known_dimensions: taffy::Size::NONE,
            parent_size: taffy::Size::NONE,
            available_space: taffy::Size::MAX_CONTENT,
        };

        let min_content_inputs = taffy::LayoutInput {
            available_space: taffy::Size::MIN_CONTENT,
            ..max_content_inputs
        };

        let containing_block = &ContainingBlock {
            size: ContainingBlockSize::new(
                Au::zero(),                /* inline_size */
                SizeConstraint::default(), /* block_size */
            ),
            style,
        };

        let mut grid_context = TaffyContainerContext {
            layout_context,
            positioning_context: &mut PositioningContext::default(),
            content_box_size_override: containing_block,
            style,
            fragment_flags: self.fragment_flags,
            source_child_nodes: &self.children,
            specific_layout_info: None,
            child_specific_layout_infos: vec![None; self.children.len()],
        };

        let max_content_output = grid_context.compute_container_layout(max_content_inputs);
        let min_content_output = grid_context.compute_container_layout(min_content_inputs);

        let pb_sums = self
            .layout_style()
            .padding_border_margin(containing_block)
            .padding_border_sums;

        InlineContentSizesResult {
            sizes: ContentSizes {
                max_content: Au::from_f32_px(max_content_output.size.width) - pb_sums.inline,
                min_content: Au::from_f32_px(min_content_output.size.width) - pb_sums.inline,
            },

            // TODO: determine this accurately
            //
            // "true" is a safe default as it will prevent Servo from performing optimizations based
            // on the assumption that the node's size does not depend on block constraints.
            depends_on_block_constraints: true,
        }
    }
}

impl TaffyContainer {
    /// <https://drafts.csswg.org/css-grid/#layout-algorithm>
    pub(crate) fn layout(
        &self,
        layout_context: &LayoutContext,
        positioning_context: &mut PositioningContext,
        content_box_size_override: &ContainingBlock,
        containing_block: &IndefiniteContainingBlock,
    ) -> IndependentFormattingContextLayoutResult {
        let mut container_ctx = TaffyContainerContext {
            layout_context,
            positioning_context,
            content_box_size_override,
            style: content_box_size_override.style,
            fragment_flags: self.fragment_flags,
            source_child_nodes: &self.children,
            specific_layout_info: None,
            child_specific_layout_infos: vec![None; self.children.len()],
        };

        let container_style = &content_box_size_override.style;
        let align_items = container_style.get_align_items();
        let justify_items = container_style.get_justify_items();
        let pbm = self
            .layout_style()
            .padding_border_margin_with_writing_mode_and_containing_block_inline_size(
                containing_block.style.writing_mode,
                containing_block.inline_size().unwrap_or_default(),
            );

        let known_dimensions = taffy::Size {
            width: Some(
                (content_box_size_override.inline_size() + pbm.padding_border_sums.inline)
                    .to_f32_px(),
            ),
            height: content_box_size_override
                .block_size()
                .map(Au::to_f32_px)
                .maybe_add(pbm.padding_border_sums.block.to_f32_px()),
        };

        let taffy_containing_block = taffy::Size {
            width: containing_block.inline_size().map(Au::to_f32_px),
            height: containing_block.block_size().map(Au::to_f32_px),
        };

        let layout_input = taffy::LayoutInput {
            run_mode: taffy::RunMode::PerformLayout,
            sizing_mode: taffy::SizingMode::InherentSize,
            axis: taffy::RequestedAxis::Vertical,
            vertical_margins_are_collapsible: taffy::Line::FALSE,

            known_dimensions_are_definite: taffy::Size {
                width: true,
                height: true,
            },
            known_dimensions,
            parent_size: taffy_containing_block,
            available_space: taffy::Size {
                width: AvailableSpace::from(taffy_containing_block.width),
                height: AvailableSpace::MaxContent,
            },
        };

        let output = container_ctx.compute_container_layout(layout_input);

        let writing_mode = containing_block.style.writing_mode;
        let physical_padding = pbm.padding.to_physical(writing_mode);
        let physical_border = pbm.border.to_physical(writing_mode);
        let content_box_offset = PhysicalVec::new(
            physical_padding.left + physical_border.left,
            physical_padding.top + physical_border.top,
        );
        let mut out_of_flow_candidates = output.oof_candidates.iter();
        let container_content_size = LogicalVec2 {
            inline: content_box_size_override.inline_size(),
            block: Au::from_f32_px(output.size.height) - pbm.padding_border_sums.block,
        };

        // Convert `taffy::Layout` into Servo `Fragment`s
        // with container_ctx.child_specific_layout_infos will also moved to the corresponding `Fragment`s
        let fragments_and_rects = self
            .children
            .iter()
            .map(|child| (**child).borrow_mut())
            .enumerate()
            .map(|(child_id, mut child)| {
                fn rect_to_physical_sides<T>(rect: taffy::Rect<T>) -> PhysicalSides<T> {
                    PhysicalSides::new(rect.top, rect.right, rect.bottom, rect.left)
                }

                fn size_and_pos_to_physical_rect<T: Default>(
                    position: taffy::Point<T>,
                    size: taffy::Size<T>,
                ) -> PhysicalRect<T> {
                    PhysicalRect::new(
                        PhysicalPoint::new(position.x, position.y),
                        PhysicalSize::new(size.width, size.height),
                    )
                }

                let layout = &child.taffy_layout;

                let padding = rect_to_physical_sides(layout.padding.map(Au::from_f32_px));
                let border = rect_to_physical_sides(layout.border.map(Au::from_f32_px));
                let margin = rect_to_physical_sides(layout.margin.map(Au::from_f32_px));

                // Compute content box size and position.
                //
                // For the x/y position we have to correct for the difference between the
                // content box and the border box for both the parent and the child.
                let content_rect = size_and_pos_to_physical_rect(
                    taffy::Point {
                        x: Au::from_f32_px(
                            layout.location.x + layout.padding.left + layout.border.left,
                        ) - content_box_offset.x,
                        y: Au::from_f32_px(
                            layout.location.y + layout.padding.top + layout.border.top,
                        ) - content_box_offset.y,
                    },
                    taffy::Size {
                        width: layout.size.width -
                            layout.padding.left -
                            layout.padding.right -
                            layout.border.left -
                            layout.border.right,
                        height: layout.size.height -
                            layout.padding.top -
                            layout.padding.bottom -
                            layout.border.top -
                            layout.border.bottom,
                    }
                    .map(Au::from_f32_px),
                );

                let child_specific_layout_info: Option<SpecificLayoutInfo> =
                    std::mem::take(&mut container_ctx.child_specific_layout_infos[child_id]);

                let fragment_and_rect = match &mut child.taffy_level_box {
                    TaffyItemBoxInner::InFlowBox(independent_box) => {
                        let mut fragment_info = independent_box.base_fragment_info();
                        fragment_info
                            .flags
                            .insert(FragmentFlags::IS_FLEX_OR_GRID_ITEM);
                        let is_block_container = independent_box.is_block_container();
                        let mut box_fragment = BoxFragment::new(
                            fragment_info,
                            independent_box.style().clone(),
                            std::mem::take(&mut child.child_fragments),
                            content_rect.size,
                            PhysicalBoxSides {
                                padding,
                                border,
                                margin,
                            },
                            child_specific_layout_info,
                        )
                        .with_baselines(
                            Baselines {
                                first: child.taffy_baselines.first.map(|baseline| {
                                    Au::from_f32_px(baseline) - padding.top - border.top
                                }),
                                last: child.taffy_baselines.last.map(|baseline| {
                                    Au::from_f32_px(baseline) - padding.top - border.top
                                }),
                            },
                            container_style.writing_mode,
                            is_block_container,
                        );

                        child.positioning_context.layout_collected_children(
                            container_ctx.layout_context,
                            &mut box_fragment,
                        );

                        let logical_content_rect = LogicalRect::from_physical(
                            content_rect,
                            container_style.writing_mode,
                            container_content_size,
                        );
                        child
                            .positioning_context
                            .adjust_static_position_of_hoisted_fragments(
                                &logical_content_rect,
                                container_style.writing_mode,
                                PositioningContextLength::zero(),
                            );
                        container_ctx
                            .positioning_context
                            .append(std::mem::take(&mut child.positioning_context));

                        FragmentAndLogicalRect::new(
                            Fragment::Box(box_fragment.into()),
                            logical_content_rect,
                        )
                    },
                    TaffyItemBoxInner::OutOfFlowAbsolutelyPositionedBox(abs_pos_box) => {
                        fn resolve_alignment(value: AlignFlags, auto: AlignFlags) -> AlignFlags {
                            match value {
                                AlignFlags::AUTO => auto,
                                AlignFlags::NORMAL => AlignFlags::STRETCH,
                                value => value,
                            }
                        }

                        let candidate = out_of_flow_candidates.next();
                        debug_assert_eq!(
                            candidate.map(|candidate| usize::from(candidate.node)),
                            Some(child_id)
                        );
                        let static_position_rect = candidate
                            .map(|candidate| {
                                let taffy::Point { x, y } = candidate.static_position;
                                PhysicalRect::new(
                                    PhysicalPoint::new(
                                        Au::from_f32_px(x.area.start),
                                        Au::from_f32_px(y.area.start),
                                    ) - content_box_offset,
                                    PhysicalSize::new(
                                        Au::from_f32_px(x.area.end - x.area.start),
                                        Au::from_f32_px(y.area.end - y.area.start),
                                    ),
                                )
                            })
                            .unwrap_or_default();

                        let static_position_rect = LogicalRect::from_physical(
                            static_position_rect,
                            container_style.writing_mode,
                            container_content_size,
                        );

                        let hoisted_box = AbsolutelyPositionedBox::to_hoisted(
                            abs_pos_box.clone(),
                            StaticPositionRect::new(
                                static_position_rect,
                                container_style.writing_mode,
                            ),
                            LogicalVec2 {
                                inline: resolve_alignment(
                                    child.style.get_justify_self().0,
                                    justify_items.computed.0.0,
                                ),
                                block: resolve_alignment(
                                    child.style.get_align_self().0,
                                    align_items.0,
                                ),
                            },
                            container_ctx.style.writing_mode,
                        );
                        let hoisted_fragment = hoisted_box.fragment.clone();
                        container_ctx.positioning_context.push(hoisted_box);
                        FragmentAndLogicalRect::new(
                            Fragment::AbsoluteOrFixedPositionedPlaceholder(hoisted_fragment),
                            // The fragment is a `Fragment::AbsoluteOrFixedPositionedPlaceholder`
                            // with no `BaseFragment`, so the rect is unused.
                            LogicalRect::default(),
                        )
                    },
                };

                if let TaffyItemBoxInner::InFlowBox(independent_formatting_context) =
                    &child.taffy_level_box
                {
                    independent_formatting_context
                        .base
                        .set_fragment(fragment_and_rect.fragment.clone());
                }
                fragment_and_rect
            })
            .collect();
        debug_assert!(out_of_flow_candidates.next().is_none());

        IndependentFormattingContextLayoutResult {
            fragments: FragmentChildren(fragments_and_rects),
            content_block_size: container_content_size.block,
            content_inline_size_for_table: None,
            baselines: Baselines {
                first: output.baselines.first.map(|baseline| {
                    Au::from_f32_px(baseline) - pbm.padding.block_start - pbm.border.block_start
                }),
                last: output.baselines.last.map(|baseline| {
                    Au::from_f32_px(baseline) - pbm.padding.block_start - pbm.border.block_start
                }),
            },

            // TODO: determine this accurately
            //
            // "true" is a safe default as it will prevent Servo from performing optimizations based
            // on the assumption that the node's size does not depend on block constraints.
            depends_on_block_constraints: true,
            specific_layout_info: container_ctx.specific_layout_info,
            collapsible_margins_in_children: CollapsedBlockMargins::zero(),
        }
    }

    #[inline]
    pub(crate) fn layout_style(&self) -> LayoutStyle<'_> {
        LayoutStyle::Default(&self.style)
    }

    pub(crate) fn attached_to_tree(&self, layout_box: WeakLayoutBox) {
        for child in &self.children {
            child.borrow_mut().with_base_mut(|base| {
                base.parent_box.replace(layout_box.clone());
            });
        }
    }

    pub(crate) fn subtree_size(&self) -> usize {
        self.children
            .iter()
            .map(|child| child.borrow().with_base(|base| base.subtree_size()))
            .sum()
    }
}
