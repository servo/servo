/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::rc::Rc;
use std::sync::Arc;

use app_units::Au;
use paint_api::display_list::TouchAction;
use servo_base::id::ScrollTreeNodeId;
use style::values::computed::TextDecorationLine;

use crate::DisplayListBuilderToken;
use crate::display_list::{
    ClipId, ContainerTimingRootChain, ContainerTimingRoots, FragmentTextDecoration,
    StackingContext, StackingContextFragments, resolve_underline_offset,
};
use crate::fragment_tree::{
    BoxFragment, BoxFragmentWithStyle, Fragment, FragmentFlags, IFrameFragment, ImageFragment,
    PositioningFragment, Tag, TextFragment,
};
use crate::geom::{PhysicalPoint, PhysicalRect};
use crate::style_ext::ComputedValuesExt;

pub(crate) struct PaintTraversal<'a, Handler: PaintTraversalHandler> {
    handler: &'a mut Handler,
    outlines: Vec<(TraversalState, Arc<BoxFragment>)>,
    floats: Vec<(TraversalState, Arc<BoxFragment>)>,
}

impl<'a, Handler: PaintTraversalHandler> PaintTraversal<'a, Handler> {
    pub(crate) fn traverse(
        root_stacking_context: &StackingContext,
        handler: &'a mut Handler,
        token: Option<&DisplayListBuilderToken>,
    ) {
        Self {
            handler,
            outlines: Vec::new(),
            floats: Vec::new(),
        }
        .traverse_stacking_context(
            &TraversalState::default(),
            root_stacking_context,
            token,
        );
    }

    /// <https://drafts.csswg.org/css-position-4/#paint-a-stacking-context>
    fn traverse_stacking_context(
        &mut self,
        state: &TraversalState,
        stacking_context: &StackingContext,
        token: Option<&DisplayListBuilderToken>,
    ) {
        let old_outlines_length = self.outlines.len();
        let state = state.push_stacking_context(stacking_context, token);
        let stacking_context_state = self.handler.visit_stacking_context(stacking_context);

        // > Step 1: If root is an element, paint a stacking context given root’s principal
        // > box and canvas, then return.
        // > Step 2: Assert: root is a box, and generates a stacking context.
        // > Ensured by the fact that `self` is a stacking context.

        // > Step 3: If root is a root element’s principal box, paint root’s background over
        // > the entire canvas, with the origin of the background positioning area being the
        // > position on canvas that would be used if root’s background was being painted
        // > normally.
        if let StackingContextFragments::Root = &stacking_context.fragment {
            self.handler.visit_box_for_root_background(&state);
        }

        // > Step 4: If root is a block-level box, paint a block’s decorations given root
        // > and canvas.
        let root_fragment = stacking_context.fragment();
        let root_fragment = root_fragment
            .as_ref()
            .map(|root_fragment| root_fragment.with_style());
        if let Some(root_fragment) = &root_fragment &&
            !root_fragment.is_inline_box()
        {
            self.handle_box(&state, root_fragment);
        }

        // > Step 5: For each of root’s positioned descendants with negative (non-zero) z-index
        // > values, sort those descendants by z-index order (most negative first) then tree
        // > order, and paint a stacking context given each descendant and canvas.
        let mut children = stacking_context.children.iter().peekable();
        while children.peek().is_some_and(|child| child.z_index < 0) {
            self.traverse_stacking_context(
                &state,
                children.next().expect("Should have a value due to peek."),
                token,
            );
        }

        if let Some(root_fragment) = &root_fragment {
            self.traverse_stacking_context_inner(&state, root_fragment, token);
        }

        // > Step 9: For each of root’s positioned descendants with z-index: auto or
        // > z-index: 0, in tree order:
        // >   ↪ descendant has z-index: auto
        // >     Paint a stacking container given the descendant and canvas.
        // >   ↪ descendant has z-index: 0
        // >     Paint a stacking context given the descendant and canvas.
        //
        // > Step 10: For each of root’s positioned descendants with positive (non-zero)
        // > z-index values, sort those descendants by z-index order (smallest first) then
        // > tree order, and paint a stacking context given each descendant and canvas.
        for child in children {
            assert!(child.z_index >= 0);
            self.traverse_stacking_context(&state, child, token);
        }

        // > Step 11: If the UA uses out-of-band outlines, draw all of root’s outlines
        // > (those that it skipped drawing due to not using in-band outlines during the
        // > current invocation of this algorithm) into canvas.
        if old_outlines_length < self.outlines.len() {
            for (state, outline_fragment) in &self.outlines.split_off(old_outlines_length) {
                self.handler.visit_box_for_outline(state, outline_fragment);
            }
        }

        self.handler
            .leave_stacking_context(&state, stacking_context_state);
    }

    fn traverse_stacking_context_inner(
        &mut self,
        state: &TraversalState,
        root: &BoxFragmentWithStyle<'_>,
        token: Option<&DisplayListBuilderToken>,
    ) {
        let old_float_length = self.floats.len();
        let mut saw_inline_level_or_replaced = root.is_replaced();

        // > Step 6: For each of root’s in-flow, non-positioned, block-level descendants, in
        // > tree order, paint a block’s decorations given the descendant and canvas.
        let inner_state = state.push_box_fragment(root, token);
        for child in root.children.iter() {
            saw_inline_level_or_replaced |=
                self.traverse_block_level_descendants_decorations(&inner_state, child, token);
        }

        // Collapsed table borders are painted after block-level descendants. This isn't
        // well specified, but is being discussed in <https://github.com/w3c/csswg-drafts/issues/11570>.
        if root.is_table_grid_with_collapsed_borders() {
            self.handler
                .visit_box_for_collapsed_table_borders(state, root);
        }

        // > Step 7: For each of root’s non-positioned floating descendants, in tree order,
        // > paint a stacking container given the descendant and canvas.
        if old_float_length < self.floats.len() {
            for (state, float_fragment) in &self.floats.split_off(old_float_length) {
                let float_fragment = &float_fragment.with_style();
                self.handle_box(state, float_fragment);
                self.traverse_stacking_context_inner(state, float_fragment, token);
            }
        }

        // Step 8:
        if root.is_inline_box() {
            // >  ↪ If root is an inline-level box
            // >     For each line box root is in, paint a box in a line box given root, the
            // >     line box, and canvas.

            // TODO(mrobinson): This is not actually the real line box, but the content rectangle
            // of the inline box. The real line box is hard to access when an inline box starts
            // a stacking container, so we fall back gracefully to this (perhaps smaller) rectangle.
            // To fix this, we'd need to put the containing line box rectangle on the `StackingContext`
            // data structure or onto the `TextFragment` itself somehow.
            let line_box_rect = PhysicalRect::new(inner_state.origin, root.content_rect().size);
            self.traverse_box_in_a_line_box(
                state,
                root,
                line_box_rect,
                true, /* at_stacking_context_root */
                token,
            );
        } else if saw_inline_level_or_replaced {
            // >  ↪ Otherwise
            // >    First for root, then for all its in-flow, non-positioned, block-level
            // >    descendant boxes, in tree order:
            // >    1. If the box is a replaced element, paint the replaced content into canvas,
            // >       atomically.
            // >    2. Otherwise, for each line box of the box, paint a box in a line box given the
            // >       box, the line box, and canvas.
            // >    3. If the UA uses in-band outlines, paint the outlines of the box into canvas.
            self.traverse_line_boxes_and_replaced_for_box(
                state, root, true, /* at_root_of_stacking_context */
                token,
            );
        }
    }

    /// An implementation of
    /// <https://drafts.csswg.org/css-position-4/#paint-a-stacking-context> that only
    /// implements the parts relevant to stacking containers. This is an optimization to
    /// avoid work when descending into positioned container and stacking context
    /// contents.
    fn traverse_stacking_container(
        &mut self,
        state: &TraversalState,
        root: &BoxFragmentWithStyle<'_>,
        is_block_level: bool,
        token: Option<&DisplayListBuilderToken>,
    ) {
        let old_outlines_length = self.outlines.len();

        // > Step 4: If root is a block-level box, paint a block’s decorations given root
        // > and canvas.
        if is_block_level {
            self.handle_box(state, root);
        }

        // This is steps 6 through 8.
        self.traverse_stacking_context_inner(state, root, token);

        // > Step 11: If the UA uses out-of-band outlines, draw all of root’s outlines
        // > (those that it skipped drawing due to not using in-band outlines during the
        // > current invocation of this algorithm) into canvas.
        if old_outlines_length < self.outlines.len() {
            for (state, outline_fragment) in &self.outlines.split_off(old_outlines_length) {
                self.handler.visit_box_for_outline(state, outline_fragment);
            }
        }
    }

    fn traverse_block_level_descendants_decorations(
        &mut self,
        state: &TraversalState,
        fragment: &Fragment,
        token: Option<&DisplayListBuilderToken>,
    ) -> bool {
        let mut saw_inline_level_or_replaced = false;

        match fragment {
            Fragment::LayoutRoot(layout_root_fragment) => {
                saw_inline_level_or_replaced = self.traverse_block_level_descendants_decorations(
                    state,
                    &layout_root_fragment.inner(),
                    token,
                );
            },
            Fragment::Box(box_fragment) => {
                let box_fragment = &box_fragment.with_style();

                // The stacking context tree traversal doesn't descend into collapsed block-level
                // fragments, so it is important not to do this here either.
                if box_fragment
                    .base
                    .flags
                    .contains(FragmentFlags::IS_COLLAPSED)
                {
                    return false;
                }

                // If this box establishes a stacking context or stacking container, do not paint
                // it during this phase. Instead it is painted when the stacking context or container
                // is processed.
                if box_fragment.stacking_context_type().is_some() {
                    return false;
                }

                // We will process inline atomics during the inline level and replaced traversal.
                if box_fragment.is_atomic_inline_level() || box_fragment.is_flex_or_grid_item() {
                    return true;
                }

                // Don't paint any inline boxes, but do descend into them, in case they contain floats.
                if box_fragment.is_inline_box() {
                    saw_inline_level_or_replaced = true;
                } else {
                    self.handle_box(state, box_fragment);
                }

                if box_fragment.is_replaced() {
                    return true;
                }

                let state_for_children = state.push_box_fragment(box_fragment, token);
                for child in box_fragment.children.iter() {
                    saw_inline_level_or_replaced |= self
                        .traverse_block_level_descendants_decorations(
                            &state_for_children,
                            child,
                            token,
                        );
                }

                // Collapsed table borders are painted after block-level descendants. This isn't
                // well specified, but is being discussed in <https://github.com/w3c/csswg-drafts/issues/11570>.
                if box_fragment.is_table_grid_with_collapsed_borders() {
                    self.handler
                        .visit_box_for_collapsed_table_borders(state, box_fragment);
                }
            },
            Fragment::Float(float_box_fragment) => {
                if float_box_fragment.stacking_context_type().is_none() {
                    self.floats
                        .push((state.without_text_decorations(), float_box_fragment.clone()));
                }
            },
            Fragment::Positioning(positioning_fragment) => {
                self.handler.visit_positioning(state, positioning_fragment);

                if positioning_fragment.is_line_box() {
                    saw_inline_level_or_replaced = true;
                }

                if !positioning_fragment.children.is_empty() {
                    let state = state.push_positioning_fragment(positioning_fragment);
                    for child in positioning_fragment.children.iter() {
                        saw_inline_level_or_replaced |=
                            self.traverse_block_level_descendants_decorations(&state, child, token);
                    }
                }
            },
            Fragment::AbsoluteOrFixedPositionedPlaceholder(..) |
            Fragment::Text(..) |
            Fragment::Image(..) |
            Fragment::IFrame(..) => {},
        }

        saw_inline_level_or_replaced
    }

    fn traverse_line_boxes_and_replaced_for_box(
        &mut self,
        state: &TraversalState,
        fragment: &BoxFragmentWithStyle<'_>,
        at_root_of_stacking_context: bool,
        token: Option<&DisplayListBuilderToken>,
    ) {
        let is_flex_or_grid = fragment.is_flex_or_grid_item();
        if fragment.is_replaced() {
            if is_flex_or_grid {
                self.handle_box(state, fragment);
            }

            let inner_state = state.push_box_fragment(fragment, token);
            self.traverse_replaced_content(&inner_state, fragment, token);
            return;
        }

        if !at_root_of_stacking_context && is_flex_or_grid {
            self.traverse_stacking_container(
                state, fragment, true, /* is_block_level */
                token,
            );
            return;
        }

        let inner_state = state.push_box_fragment(fragment, token);
        for child in fragment.children.iter() {
            self.traverse_line_boxes_and_replaced(
                &inner_state,
                child,
                false, /* at_root_of_stacking_context */
                token,
            );
        }
    }

    fn traverse_line_boxes_and_replaced(
        &mut self,
        state: &TraversalState,
        fragment: &Fragment,
        at_root_of_stacking_context: bool,
        token: Option<&DisplayListBuilderToken>,
    ) {
        match fragment {
            Fragment::LayoutRoot(layout_root_fragment) => self.traverse_line_boxes_and_replaced(
                state,
                &layout_root_fragment.inner(),
                at_root_of_stacking_context,
                token,
            ),
            Fragment::Box(box_fragment) => {
                // The stacking context tree traversal doesn't descend into collapsed block-level
                // fragments, so it is important not to do this here either.
                if box_fragment
                    .base
                    .flags
                    .contains(FragmentFlags::IS_COLLAPSED)
                {
                    return;
                }

                // If this box establishes a stacking context or stacking container, do not paint
                // it during this phase. Instead it is painted when the stacking context or container
                // is processed.
                if box_fragment.stacking_context_type().is_some() {
                    return;
                }
                self.traverse_line_boxes_and_replaced_for_box(
                    state,
                    &box_fragment.with_style(),
                    at_root_of_stacking_context,
                    token,
                );
            },
            Fragment::Positioning(positioning_fragment) if positioning_fragment.is_line_box() => {
                let state = state.push_positioning_fragment(positioning_fragment);
                let line_box_rect =
                    PhysicalRect::new(state.origin, positioning_fragment.base.rect().size);
                for child in &positioning_fragment.children {
                    self.traverse_fragment_in_a_line_box(&state, child, line_box_rect, token);
                }
            },
            Fragment::Positioning(positioning_fragment) => {
                if !positioning_fragment.children.is_empty() {
                    let state = state.push_positioning_fragment(positioning_fragment);
                    for child in &positioning_fragment.children {
                        self.traverse_line_boxes_and_replaced(
                            &state, child, false, /* at at_root_of_stacking_context */
                            token,
                        );
                    }
                }
            },
            Fragment::AbsoluteOrFixedPositionedPlaceholder(_) |
            Fragment::Float(..) |
            Fragment::IFrame(_) |
            Fragment::Image(_) |
            Fragment::Text(..) => {},
        }
    }

    fn traverse_fragment_in_a_line_box(
        &mut self,
        state: &TraversalState,
        fragment: &Fragment,
        line_box_rect: PhysicalRect<Au>,
        token: Option<&DisplayListBuilderToken>,
    ) {
        match fragment {
            Fragment::LayoutRoot(layout_root_fragment) => self.traverse_fragment_in_a_line_box(
                state,
                &layout_root_fragment.inner(),
                line_box_rect,
                token,
            ),
            Fragment::Box(box_fragment) => self.traverse_box_in_a_line_box(
                state,
                &box_fragment.with_style(),
                line_box_rect,
                false, /* at_stacking_context_root */
                token,
            ),
            Fragment::Text(text_fragment) => {
                self.handler.visit_text(state, line_box_rect, text_fragment);
            },
            Fragment::AbsoluteOrFixedPositionedPlaceholder(..) | Fragment::Float(..) => {},
            Fragment::Positioning(..) => {
                unreachable!("Unexpected direct descendant PositioningContext of inline.")
            },
            Fragment::Image(..) | Fragment::IFrame(..) => {
                unreachable!("Unexpected replaced content direct descendant of inline.")
            },
        }
    }

    /// <https://www.w3.org/TR/css-position-4/#paint-a-box-in-a-line-box>
    fn traverse_box_in_a_line_box(
        &mut self,
        state: &TraversalState,
        box_fragment: &BoxFragmentWithStyle<'_>,
        line_box_rect: PhysicalRect<Au>,
        at_stacking_context_root: bool,
        token: Option<&DisplayListBuilderToken>,
    ) {
        // If this box establishes a stacking context or stacking container, do not paint
        // it during this phase. Instead it is painted when the stacking context or container
        // is processed.
        if !at_stacking_context_root && box_fragment.stacking_context_type().is_some() {
            return;
        }

        // Block-in-inline split, return to block mode.
        let is_atomic_inline_level = box_fragment.is_atomic_inline_level();
        if !is_atomic_inline_level && !box_fragment.is_inline_box() {
            self.traverse_line_boxes_and_replaced_for_box(
                state,
                box_fragment,
                at_stacking_context_root,
                token,
            );
            return;
        }

        // > Step 1: Paint the backgrounds of root’s fragments that are in line box into canvas.
        // > Step 2: Paint the borders of root’s fragments that are in line box into canvas.
        self.handle_box(state, box_fragment);

        // > Step 3:
        //
        // Note: The following steps are in a different order than the specification
        // due to the way we classify fragments.
        //
        // > ↪ If root is an inline-level replaced element
        // >   Paint the replaced content into canvas, atomically.
        if box_fragment.is_replaced() {
            let state = state.push_box_fragment(box_fragment, token);
            self.traverse_replaced_content(&state, box_fragment, token);

        // > ↪ If root is an inline-level block or table wrapper box
        // >   Paint a stacking container given root and canvas.
        } else if is_atomic_inline_level || box_fragment.is_flex_or_grid_item() {
            self.traverse_stacking_container(
                state,
                box_fragment,
                false, /* is_block_level */
                token,
            );

        // > ↪ If root is an inline box
        // Note: This is handled via recursion into `paint_a_fragment_in_a_line_box`.
        } else {
            let state = state.push_box_fragment(box_fragment, token);
            for child in &box_fragment.children {
                self.traverse_fragment_in_a_line_box(&state, child, line_box_rect, token);
            }
        }
    }

    fn traverse_replaced_content(
        &mut self,
        state: &TraversalState,
        box_fragment: &Arc<BoxFragment>,
        token: Option<&DisplayListBuilderToken>,
    ) {
        for child in &box_fragment.children {
            match child {
                Fragment::LayoutRoot(layout_root_fragment) => {
                    self.traverse_stacking_container(
                        &state.without_text_decorations(),
                        &layout_root_fragment.inner_box_fragment().with_style(),
                        true, /* is_block_level */
                        token,
                    );
                },
                Fragment::Image(image_fragment) => {
                    let containing_block =
                        PhysicalRect::new(state.origin, box_fragment.content_rect().size);
                    self.handler
                        .visit_image(state, containing_block, image_fragment);
                },
                Fragment::IFrame(iframe_fragment) => {
                    self.handler.visit_iframe(state, iframe_fragment);
                },
                Fragment::Box(box_fragment) => {
                    self.traverse_stacking_container(
                        &state.without_text_decorations(),
                        &box_fragment.with_style(),
                        true, /* is_block_level */
                        token,
                    );
                },
                _ => {},
            }
        }
    }

    fn handle_box(&mut self, state: &TraversalState, fragment: &BoxFragmentWithStyle<'_>) {
        if fragment.has_outline() {
            self.outlines
                .push((state.clone(), fragment.box_fragment.clone()));
        }
        self.handler.visit_box(state, fragment);
    }
}

pub(crate) trait PaintTraversalHandler {
    type StackingContextState;

    fn visit_stacking_context(
        &mut self,
        stacking_context: &StackingContext,
    ) -> Self::StackingContextState;
    fn leave_stacking_context(
        &mut self,
        state: &TraversalState,
        stacking_context_state: Self::StackingContextState,
    );

    fn visit_box(&mut self, state: &TraversalState, fragment: &BoxFragmentWithStyle<'_>);
    fn visit_iframe(&mut self, _state: &TraversalState, _fragment: &Arc<IFrameFragment>) {}
    fn visit_image(
        &mut self,
        _state: &TraversalState,
        _containing_block: PhysicalRect<Au>,
        _fragment: &Arc<ImageFragment>,
    ) {
    }
    fn visit_text(
        &mut self,
        state: &TraversalState,
        line_box_rect: PhysicalRect<Au>,
        fragment: &Arc<TextFragment>,
    );
    fn visit_positioning(&mut self, _state: &TraversalState, _fragment: &Arc<PositioningFragment>) {
    }

    fn visit_box_for_root_background(&mut self, _state: &TraversalState) {}
    fn visit_box_for_outline(&mut self, _state: &TraversalState, _fragment: &Arc<BoxFragment>) {}
    fn visit_box_for_collapsed_table_borders(
        &mut self,
        _state: &TraversalState,
        _fragment: &BoxFragmentWithStyle<'_>,
    ) {
    }
}

#[derive(Clone, Debug)]
pub(crate) struct TraversalState {
    pub spatial_id: ScrollTreeNodeId,
    pub clip_id: ClipId,
    pub origin: PhysicalPoint<Au>,
    pub text_decorations: Rc<Vec<FragmentTextDecoration>>,
    /// The product of the used opacity of the fragments visited.
    pub accumulated_opacity: f32,
    /// <https://www.w3.org/TR/paint-timing/#sec-modifications-dom>:
    ///
    /// The tag of the nearest ancestor box that determines the containing block of
    /// text, used to group text fragments for LCP.
    pub containing_element_tag: Option<Tag>,
    /// The Container Timing roots enclosing this point in the traversal, nearest first.
    /// Note that this does not include the box currently being visited, see
    /// [`Self::container_timing_roots_including`].
    pub container_timing_roots: ContainerTimingRoots,
    /// The `touch-action` restriction that applies to this fragment's children:
    /// the intersection of the values of the boxes above it, restarting at the
    /// nearest box that can be panned by touch.
    pub touch_action: TouchAction,
}

impl Default for TraversalState {
    fn default() -> Self {
        Self {
            spatial_id: Default::default(),
            clip_id: Default::default(),
            origin: Default::default(),
            text_decorations: Default::default(),
            accumulated_opacity: 1.0,
            containing_element_tag: Default::default(),
            container_timing_roots: Default::default(),
            touch_action: TouchAction::Auto,
        }
    }
}

impl TraversalState {
    pub(crate) fn push_box_fragment(
        &self,
        box_fragment: &BoxFragmentWithStyle<'_>,
        token: Option<&DisplayListBuilderToken>,
    ) -> Self {
        let style = if let Some(token) = token {
            box_fragment.style_for_displaylist_builder(token)
        } else {
            box_fragment.style()
        };

        // Text decorations are not propagated to atomic inline-level descendants.
        // From https://drafts.csswg.org/css2/#lining-striking-props:
        //
        // > Note that text decorations are not propagated to floating and absolutely
        // > positioned descendants, nor to the contents of atomic inline-level descendants
        // > such as inline blocks and inline tables.
        //
        // Also do not propagate text decorations to floats or replaced content.
        let mut propagated_text_decorations = self.text_decorations.clone();
        if box_fragment.is_atomic_inline_level() ||
            box_fragment.base.flags.contains(
                FragmentFlags::IS_OUTSIDE_LIST_ITEM_MARKER | FragmentFlags::IS_REPLACED,
            )
        {
            propagated_text_decorations = Default::default();
        }

        let text_decorations = match style.get_text_decoration_line() {
            &TextDecorationLine::NONE => propagated_text_decorations,
            line => {
                let mut new_vector = (*propagated_text_decorations).clone();
                new_vector.push(FragmentTextDecoration {
                    line: *line,
                    color: style.resolve_color(style.get_text_decoration_color()),
                    style: style.slow_clone_text_decoration_style(),
                    thickness: style.slow_clone_text_decoration_thickness(),
                    underline_offset: resolve_underline_offset(style),
                });
                Rc::new(new_vector)
            },
        };

        Self {
            origin: self.origin + box_fragment.content_rect().origin.to_vector(),
            spatial_id: box_fragment
                .generated_scroll_tree_node_id()
                .unwrap_or(self.spatial_id),
            clip_id: box_fragment.generated_clip_id().unwrap_or(self.clip_id),
            text_decorations,
            accumulated_opacity: self.accumulated_opacity * style.slow_clone_opacity(),
            container_timing_roots: self.container_timing_roots_including(box_fragment),
            touch_action: style.effective_touch_action(box_fragment.base.flags, self.touch_action),
            // From <https://www.w3.org/TR/paint-timing/#sec-modifications-dom>:
            // > Let element be the Element which determines the containing block of text.
            // > Append text to element’s set of owned text nodes.
            //
            // In the following cases this box establishes its own containing block,
            // so use its tag:
            // - Non-inline box
            // - Style establishes a containing block
            containing_element_tag: if !box_fragment.is_inline_box() ||
                style.establishes_containing_block_for_absolute_descendants(
                    box_fragment.base.flags,
                ) {
                box_fragment.base.tag.or(self.containing_element_tag)
            } else {
                self.containing_element_tag
            },
        }
    }

    /// The Container Timing roots that apply to the given box fragment, which is visited
    /// with this state, including the fragment itself if it is a root.
    pub(crate) fn container_timing_roots_including(
        &self,
        box_fragment: &BoxFragment,
    ) -> ContainerTimingRoots {
        ContainerTimingRootChain::for_contents_of(&self.container_timing_roots, &box_fragment.base)
    }

    pub(crate) fn without_text_decorations(&self) -> Self {
        Self {
            text_decorations: Default::default(),
            container_timing_roots: self.container_timing_roots.clone(),
            ..*self
        }
    }

    pub(crate) fn push_positioning_fragment(
        &self,
        positioning_fragment: &PositioningFragment,
    ) -> Self {
        Self {
            origin: self.origin + positioning_fragment.base.rect().origin.to_vector(),
            spatial_id: self.spatial_id,
            clip_id: self.clip_id,
            text_decorations: self.text_decorations.clone(),
            accumulated_opacity: self.accumulated_opacity *
                positioning_fragment.style.borrow().slow_clone_opacity(),
            containing_element_tag: self.containing_element_tag,
            container_timing_roots: self.container_timing_roots.clone(),
            touch_action: self.touch_action,
        }
    }

    pub(crate) fn push_stacking_context(
        &self,
        stacking_context: &StackingContext,
        token: Option<&DisplayListBuilderToken>,
    ) -> Self {
        Self {
            origin: stacking_context.containing_block_origin,
            spatial_id: stacking_context.scroll_tree_node_id,
            clip_id: stacking_context.clip_id,
            text_decorations: stacking_context.text_decorations.clone(),
            accumulated_opacity: self.accumulated_opacity *
                stacking_context.fragment().map_or(1.0, |fragment| {
                    if let Some(token) = token {
                        fragment
                            .style_for_displaylist_builder(token)
                            .slow_clone_opacity()
                    } else {
                        fragment.style().slow_clone_opacity()
                    }
                }),
            containing_element_tag: self.containing_element_tag,
            container_timing_roots: stacking_context.container_timing_roots.clone(),
            // Paint order differs from tree order, so this value was captured while
            // building the stacking context tree, which walks the box tree.
            touch_action: stacking_context.touch_action,
        }
    }
}
