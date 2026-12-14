/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::cell::Cell;
use std::collections::hash_map::Entry;
use std::rc::Rc;
use std::time::Instant;

use crossbeam_channel::Sender;
use embedder_traits::{
    AnimationState, InputEvent, InputEventAndId, InputEventId, InputEventResult,
    PaintHitTestResult, Scroll, TouchEvent, TouchEventType, ViewportDetails, WebViewPoint,
    WheelEvent,
};
use euclid::{Box2D, Rect, Scale, Size2D, Vector2D};
use log::{debug, warn};
use malloc_size_of::MallocSizeOf;
use paint_api::display_list::ScrollType;
use paint_api::viewport_description::{
    DEFAULT_PAGE_ZOOM, MAX_PAGE_ZOOM, MIN_PAGE_ZOOM, ViewportDescription,
};
use paint_api::{PipelineExitSource, SendableFrameTree, WebViewTrait};
use rustc_hash::FxHashMap;
use servo_base::id::{PipelineId, WebViewId};
use servo_constellation_traits::{
    EmbedderToConstellationMessage, ScrollStateUpdate, WindowSizeType,
};
use servo_geometry::{DeviceIndependentPixel, FastLayoutTransform, au_rect_to_f32_rect};
use style_traits::CSSPixel;
use webrender::RenderApi;
use webrender_api::units::{
    Au, DevicePixel, DevicePoint, DeviceRect, DeviceVector2D, LayoutTransform, LayoutVector2D,
    RectExt,
};
use webrender_api::{DocumentId, ExternalScrollId, PropertyBindingKey, ScrollLocation};

use crate::paint::RepaintReason;
use crate::painter::Painter;
use crate::pinch_zoom::PinchZoom;
use crate::pipeline_details::PipelineDetails;
use crate::refresh_driver::BaseRefreshDriver;
use crate::smooth_scroll::{PROGRAMMATIC_SCROLL_PROFILE, SmoothScrollAnimation, SmoothScrollFrame};
use crate::touch::{
    MoveDispatch, PanPolicyInput, PendingTouchInputEvent, TouchHandler, TouchIdMoveTracking,
    TouchMoveAllowed, TouchSequenceState,
};

#[derive(Clone, Copy)]
pub(crate) struct ScrollEvent {
    /// Scroll by this offset, or to Start or End
    pub scroll: Scroll,
    /// Scroll the scroll node that is found at this point.
    pub point: DevicePoint,
    /// The kind of input that originated this scroll. `Touch` respects `touch-action`
    /// restrictions; `InputEvents` (mouse wheel, keyboard) does not.
    pub scroll_type: ScrollType,
}

#[derive(Clone, Copy)]
pub(crate) enum ScrollZoomEvent {
    /// A pinch zoom event that magnifies the view by the given factor from the given
    /// center point.
    PinchZoom(f32, DevicePoint),
    /// A scroll event that scrolls the scroll node at the given location by the
    /// given amount.
    Scroll(ScrollEvent),
}

#[derive(Clone, Debug)]
pub(crate) struct ScrollResult {
    pub hit_test_result: PaintHitTestResult,
    /// The [`ExternalScrollId`] of the node that was actually scrolled.
    ///
    /// Note that this is an inclusive ancestor of `external_scroll_id` in
    /// [`Self::hit_test_result`].
    pub external_scroll_id: ExternalScrollId,
    pub offset: LayoutVector2D,
}

#[derive(Debug, PartialEq)]
pub(crate) enum PinchZoomResult {
    DidPinchZoom,
    DidNotPinchZoom,
}

/// A renderer for a libservo `WebView`. This is essentially the [`ServoRenderer`]'s interface to a
/// libservo `WebView`, but the code here cannot depend on libservo in order to prevent circular
/// dependencies, which is why we store a `dyn WebViewTrait` here instead of the `WebView` itself.
pub(crate) struct WebViewRenderer {
    /// The [`WebViewId`] of the `WebView` associated with this [`WebViewDetails`].
    pub id: WebViewId,
    /// The renderer's view of the embedding layer `WebView` as a trait implementation,
    /// so that the renderer doesn't need to depend on the embedding layer. This avoids
    /// a dependency cycle.
    pub webview: Box<dyn WebViewTrait>,
    /// The root [`PipelineId`] of the currently displayed page in this WebView.
    pub root_pipeline_id: Option<PipelineId>,
    /// The rectangle of the [`WebView`] in device pixels, which is the viewport.
    pub rect: DeviceRect,
    /// Tracks details about each active pipeline that `Paint` knows about.
    pub pipelines: FxHashMap<PipelineId, PipelineDetails>,
    /// Pending scroll/zoom events.
    pending_scroll_zoom_events: Vec<ScrollZoomEvent>,
    /// A map of pending wheel events. These are events that have been sent to script,
    /// but are waiting for processing. When they are handled by script, they may trigger
    /// scroll events depending on whether `preventDefault()` was called on the event.
    pending_wheel_events: FxHashMap<InputEventId, WheelEvent>,
    /// Touch input state machine
    touch_handler: TouchHandler,
    /// "Desktop-style" zoom that resizes the viewport to fit the window.
    pub page_zoom: Scale<f32, CSSPixel, DeviceIndependentPixel>,
    /// "Mobile-style" zoom that does not reflow the page. When there is no [`PinchZoom`] a
    /// zoom factor of 1.0 is implied and the [`PinchZoom::transform`] will be the identity.
    pinch_zoom: PinchZoom,
    /// The HiDPI scale factor for the `WebView` associated with this renderer. This is controlled
    /// by the embedding layer.
    hidpi_scale_factor: Scale<f32, DeviceIndependentPixel, DevicePixel>,
    /// Whether or not this [`WebViewRenderer`] is hidden.
    hidden: bool,
    /// Whether or not this [`WebViewRenderer`] isn't throttled and has a pipeline with
    /// active animations or animation frame callbacks.
    animating: bool,
    /// A [`ViewportDescription`] for this [`WebViewRenderer`], which contains the limitations
    /// and initial values for zoom derived from the `viewport` meta tag in web content.
    viewport_description: ViewportDescription,
    /// The dimensions of the screen on which this WebView is rendering.
    screen_size: Size2D<f32, DevicePixel>,
    /// The [`PropertyBindingKey`] that this [`WebViewRenderer`] uses for pinch zoom.
    pinch_zoom_property_binding_key: PropertyBindingKey<LayoutTransform>,

    //
    // Data that is shared with the parent renderer.
    //
    /// The channel on which messages can be sent to the constellation.
    embedder_to_constellation_sender: Sender<EmbedderToConstellationMessage>,
    /// The [`BaseRefreshDriver`] which manages the painting of `WebView`s during animations.
    refresh_driver: Rc<BaseRefreshDriver>,
    /// The active webrender document.
    webrender_document: DocumentId,
}

impl WebViewRenderer {
    pub(crate) fn new(
        renderer_webview: Box<dyn WebViewTrait>,
        viewport_details: ViewportDetails,
        embedder_to_constellation_sender: Sender<EmbedderToConstellationMessage>,
        refresh_driver: Rc<BaseRefreshDriver>,
        webrender_document: DocumentId,
        pinch_zoom_property_binding_key: PropertyBindingKey<LayoutTransform>,
    ) -> Self {
        let hidpi_scale_factor = viewport_details.hidpi_scale_factor;
        let size = viewport_details.size * viewport_details.hidpi_scale_factor;
        let rect = DeviceRect::from_origin_and_size(DevicePoint::origin(), size);
        let webview_id = renderer_webview.id();
        Self {
            id: webview_id,
            webview: renderer_webview,
            root_pipeline_id: None,
            rect,
            pipelines: Default::default(),
            touch_handler: TouchHandler::new(webview_id),
            pending_scroll_zoom_events: Default::default(),
            pending_wheel_events: Default::default(),
            page_zoom: DEFAULT_PAGE_ZOOM,
            pinch_zoom: PinchZoom::new(rect),
            hidpi_scale_factor: Scale::new(hidpi_scale_factor.0),
            hidden: false,
            animating: false,
            viewport_description: Default::default(),
            screen_size: viewport_details.device_size,
            embedder_to_constellation_sender,
            refresh_driver,
            webrender_document,
            pinch_zoom_property_binding_key,
        }
    }

    fn hit_test(&self, webrender_api: &RenderApi, point: DevicePoint) -> Vec<PaintHitTestResult> {
        Painter::hit_test_at_point_with_api_and_document(
            webrender_api,
            self.webrender_document,
            point,
        )
    }

    pub(crate) fn animation_callbacks_running(&self) -> bool {
        self.pipelines
            .values()
            .any(PipelineDetails::animation_callbacks_running)
    }

    /// Whether this [`WebViewRenderer`] is animating. Note that hidden `WebView`s
    /// are never considered to be animating.
    pub(crate) fn animating(&self) -> bool {
        self.animating && !self.hidden()
    }

    /// Whether any pipeline has an active smooth scroll.
    pub(crate) fn has_smooth_scroll_animations(&self) -> bool {
        self.pipelines
            .values()
            .any(|details| !details.smooth_scroll_animations.is_empty())
    }

    pub(crate) fn hidden(&self) -> bool {
        self.hidden
    }

    /// Set whether this [`WebViewRenderer`] is in the hidden state or not. Return `true` if the
    /// value changed or `false` otherwise.
    pub(crate) fn set_hidden(&mut self, new_value: bool) -> bool {
        let old_value = std::mem::replace(&mut self.hidden, new_value);
        if new_value == old_value {
            return false;
        }

        let _ = self.embedder_to_constellation_sender.send(
            EmbedderToConstellationMessage::SetWebViewHidden(self.id, new_value),
        );
        self.update_animation_state();
        true
    }

    /// Returns the [`PipelineDetails`] for the given [`PipelineId`], creating it if needed.
    pub(crate) fn ensure_pipeline_details(
        &mut self,
        pipeline_id: PipelineId,
    ) -> &mut PipelineDetails {
        self.pipelines
            .entry(pipeline_id)
            .or_insert_with(PipelineDetails::new)
    }

    /// Record that `source` has reported `pipeline_id` as exited. Returns `true`
    /// once every source has done so and the pipeline details have been discarded,
    /// so that the caller can also drop the pipeline's scene state in WebRender.
    pub(crate) fn pipeline_exited(
        &mut self,
        pipeline_id: PipelineId,
        source: PipelineExitSource,
    ) -> bool {
        let pipeline = self.pipelines.entry(pipeline_id);
        let Entry::Occupied(mut pipeline) = pipeline else {
            return false;
        };

        pipeline.get_mut().exited.insert(source);

        // Do not remove pipeline details until both the Constellation and Script have
        // finished processing the pipeline shutdown. This prevents any followup messges
        // from re-adding the pipeline details and creating a zombie.
        if !pipeline.get().exited.is_all() {
            return false;
        }

        // Flush the LCP candidates when exiting pipeline.
        pipeline.get_mut().lcp_candidates.clear();

        pipeline.remove_entry();
        self.update_animation_state();
        true
    }

    pub(crate) fn set_frame_tree(&mut self, frame_tree: &SendableFrameTree) {
        let pipeline_id = frame_tree.pipeline.id;
        let old_pipeline_id = self.root_pipeline_id.replace(pipeline_id);

        if old_pipeline_id != self.root_pipeline_id {
            debug!(
                "Updating webview ({:?}) from pipeline {:?} to {:?}",
                3, old_pipeline_id, self.root_pipeline_id
            );
        }

        self.set_frame_tree_on_pipeline_details(frame_tree, None);
    }

    pub(crate) fn send_scroll_positions_to_layout_for_pipeline(
        &self,
        pipeline_id: PipelineId,
        scrolled_node: ExternalScrollId,
    ) {
        let Some(details) = self.pipelines.get(&pipeline_id) else {
            return;
        };

        let offsets = details.scroll_tree.scroll_offsets();

        // This might be true if we have not received a display list from the layout
        // associated with this pipeline yet. In that case, the layout is not ready to
        // receive scroll offsets anyway, so just save time and prevent other issues by
        // not sending them.
        if offsets.is_empty() {
            return;
        }

        let _ = self.embedder_to_constellation_sender.send(
            EmbedderToConstellationMessage::SetScrollStates(
                pipeline_id,
                ScrollStateUpdate {
                    scrolled_node,
                    offsets,
                },
            ),
        );
    }

    pub(crate) fn set_frame_tree_on_pipeline_details(
        &mut self,
        frame_tree: &SendableFrameTree,
        parent_pipeline_id: Option<PipelineId>,
    ) {
        let pipeline_id = frame_tree.pipeline.id;
        let pipeline_details = self.ensure_pipeline_details(pipeline_id);
        pipeline_details.pipeline = Some(frame_tree.pipeline.clone());
        pipeline_details.parent_pipeline_id = parent_pipeline_id;
        pipeline_details.children = frame_tree
            .children
            .iter()
            .map(|frame_tree| frame_tree.pipeline.id)
            .collect();

        for kid in &frame_tree.children {
            self.set_frame_tree_on_pipeline_details(kid, Some(pipeline_id));
        }
    }

    /// Sets or unsets the animations-running flag for the given pipeline. Returns
    /// true if the pipeline has started animating.
    pub(crate) fn change_pipeline_running_animations_state(
        &mut self,
        pipeline_id: PipelineId,
        animation_state: AnimationState,
    ) -> bool {
        let pipeline_details = self.ensure_pipeline_details(pipeline_id);
        let was_animating = pipeline_details.animating();
        match animation_state {
            AnimationState::AnimationsPresent => {
                pipeline_details.animations_running = true;
            },
            AnimationState::AnimationCallbacksPresent => {
                pipeline_details.animation_callbacks_running = true;
            },
            AnimationState::NoAnimationsPresent => {
                pipeline_details.animations_running = false;
            },
            AnimationState::AnimationCallbacksAbsent => {
                pipeline_details.animation_callbacks_running = false;
            },
        }
        let started_animating = !was_animating && pipeline_details.animating();

        self.update_animation_state();

        // It's important that an animation tick is triggered even if the
        // WebViewRenderer's overall animation state hasn't changed. It's possible that
        // the WebView was animating, but not producing new display lists. In that case,
        // no repaint will happen and thus no repaint will trigger the next animation tick.
        started_animating
    }

    /// Sets or unsets the throttled flag for the given pipeline. Returns
    /// true if the pipeline has started animating.
    pub(crate) fn set_throttled(&mut self, pipeline_id: PipelineId, throttled: bool) -> bool {
        let pipeline_details = self.ensure_pipeline_details(pipeline_id);
        let was_animating = pipeline_details.animating();
        pipeline_details.throttled = throttled;
        let started_animating = !was_animating && pipeline_details.animating();

        // Throttling a pipeline can cause it to be taken into the "not-animating" state.
        self.update_animation_state();

        // It's important that an animation tick is triggered even if the
        // WebViewRenderer's overall animation state hasn't changed. It's possible that
        // the WebView was animating, but not producing new display lists. In that case,
        // no repaint will happen and thus no repaint will trigger the next animation tick.
        started_animating
    }

    /// Starts (or replaces) a smooth scroll of `scroll_id` towards
    /// `target`. Requests to the same destination as a running animation are
    /// ignored.
    pub(crate) fn start_smooth_scroll(
        &mut self,
        pipeline_id: PipelineId,
        scroll_id: ExternalScrollId,
        target: LayoutVector2D,
    ) {
        let details = self.ensure_pipeline_details(pipeline_id);
        if details.has_ongoing_smooth_scroll(scroll_id) {
            if details
                .smooth_scroll_animations
                .get(&scroll_id)
                .is_some_and(|animation| animation.target == target)
            {
                return;
            }
        } else if details.scroll_tree.scroll_offset(scroll_id) == Some(target) {
            // No animation is running and the node is already at the target.
            return;
        }

        details.smooth_scroll_animations.insert(
            scroll_id,
            SmoothScrollAnimation::new(target, Instant::now(), PROGRAMMATIC_SCROLL_PROFILE),
        );

        self.update_animation_state();
    }

    /// Stops the smooth scroll for `scroll_id`, applying `target` if one was running.
    /// Returns the resulting offset when the target was applied.
    pub(crate) fn cancel_smooth_scroll(
        &mut self,
        pipeline_id: PipelineId,
        scroll_id: ExternalScrollId,
        target: Option<LayoutVector2D>,
    ) -> Option<LayoutVector2D> {
        let (canceled, offset) = {
            let details = self.pipelines.get_mut(&pipeline_id)?;
            let canceled = details
                .smooth_scroll_animations
                .remove(&scroll_id)
                .is_some();
            let offset = if canceled {
                target.and_then(|target| {
                    details
                        .scroll_tree
                        .set_scroll_offset_for_node_with_external_scroll_id(
                            scroll_id,
                            target,
                            ScrollType::Script,
                        )
                })
            } else {
                None
            };
            (canceled, offset)
        };

        if canceled {
            self.update_animation_state();
        }
        offset
    }

    /// Advances all smooth scrolls by one frame.
    pub(crate) fn advance_smooth_scroll_animations(&mut self, now: Instant) -> SmoothScrollFrame {
        let mut frame = SmoothScrollFrame {
            offsets: Vec::new(),
            notifications: Vec::new(),
        };
        let mut animation_state_changed = false;

        for (pipeline_id, details) in self.pipelines.iter_mut() {
            if details.smooth_scroll_animations.is_empty() {
                continue;
            }

            let animations = std::mem::take(&mut details.smooth_scroll_animations);
            let mut remaining = FxHashMap::default();

            for (scroll_id, mut animation) in animations {
                // If the scroll node does not exist yet, keep the animation
                // pending. It is armed on the first tick where the node exists.
                let Some(current_offset) = details.scroll_tree.scroll_offset(scroll_id) else {
                    if animation.is_pending_expired(now) {
                        warn!(
                            "Dropping smooth scroll for {scroll_id:?}: scroll node did not appear"
                        );
                        animation_state_changed = true;
                        continue;
                    }
                    remaining.insert(scroll_id, animation);
                    continue;
                };

                if animation.start_time.is_none() {
                    animation.start = current_offset;
                    animation.duration = animation
                        .profile
                        .duration_for_delta(animation.target - current_offset);
                    animation.start_time = Some(now);
                }

                // `start_time` is set above when it was missing.
                let start_time = animation.start_time.unwrap_or(now);
                let elapsed = now.saturating_duration_since(start_time);
                let progress = if animation.duration.is_zero() {
                    1.0
                } else {
                    (elapsed.as_secs_f64() / animation.duration.as_secs_f64()).min(1.0)
                };

                let position = if progress >= 1.0 {
                    animation.target
                } else {
                    let eased = animation.profile.ease(progress) as f32;
                    animation.start.lerp(animation.target, eased)
                };

                if let Some(offset) = details
                    .scroll_tree
                    .set_scroll_offset_for_node_with_external_scroll_id(
                        scroll_id,
                        position,
                        ScrollType::Script,
                    )
                {
                    frame.offsets.push((scroll_id, offset));
                    frame.notifications.push((*pipeline_id, scroll_id));
                    animation_state_changed = true;
                }

                if progress < 1.0 {
                    remaining.insert(scroll_id, animation);
                } else {
                    animation_state_changed = true;
                }
            }

            details.smooth_scroll_animations = remaining;
        }

        if animation_state_changed {
            self.update_animation_state();
        }

        frame
    }

    fn update_animation_state(&mut self) {
        self.animating = self.pipelines.values().any(PipelineDetails::animating);
        self.webview.set_animating(self.animating());
    }

    pub(crate) fn for_each_connected_pipeline(&self, callback: &mut impl FnMut(&PipelineDetails)) {
        if let Some(root_pipeline_id) = self.root_pipeline_id {
            self.for_each_connected_pipeline_internal(root_pipeline_id, callback);
        }
    }

    fn for_each_connected_pipeline_internal(
        &self,
        pipeline_id: PipelineId,
        callback: &mut impl FnMut(&PipelineDetails),
    ) {
        let Some(pipeline) = self.pipelines.get(&pipeline_id) else {
            return;
        };
        callback(pipeline);
        for child_pipeline_id in &pipeline.children {
            self.for_each_connected_pipeline_internal(*child_pipeline_id, callback);
        }
    }

    /// Update touch-based animations (currently just fling) during a `RefreshDriver`-based
    /// frame tick. Returns `true` if we should continue observing frames (the fling is ongoing)
    /// or `false` if we should stop observing frames (the fling has finished).
    pub(crate) fn update_touch_handling_at_new_frame_start(&mut self) -> bool {
        let Some(fling_action) = self.touch_handler.notify_new_frame_start() else {
            return false;
        };

        self.on_scroll_window_event(
            Scroll::Delta((-fling_action.delta).into()),
            fling_action.cursor,
            // Fling is a continuation of a touch pan, so it must respect
            // `touch-action` like the originating touch gesture.
            ScrollType::Touch,
        );
        true
    }

    fn dispatch_input_event_with_hit_testing(
        &mut self,
        render_api: &RenderApi,
        event: InputEventAndId,
    ) -> bool {
        let event_point = event
            .event
            .point()
            .map(|point| point.as_device_point(self.device_pixels_per_page_pixel()));
        let is_touch_down = matches!(
            &event.event,
            InputEvent::Touch(TouchEvent {
                event_type: TouchEventType::Down,
                ..
            })
        );
        let hit_test_result = match event_point {
            Some(point) => {
                let hit_test_result = match event.event {
                    InputEvent::Touch(_) => self.touch_handler.get_hit_test_result_cache_value(),
                    _ => None,
                }
                .or_else(|| self.hit_test(render_api, point).into_iter().nth(0));
                if hit_test_result.is_none() {
                    warn!("Empty hit test result for input event, ignoring.");
                    return false;
                }
                hit_test_result
            },
            None => None,
        };

        // For touch-down, capture the hit node's `touch-action` and scrollable
        // axes from the scroll tree so the pan axis-lock policy can be decided
        // at pan-start.
        if is_touch_down && let Some(hit) = &hit_test_result {
            let policy_input = self
                .pipelines
                .get(&hit.pipeline_id)
                .and_then(|pipeline_details| {
                    pipeline_details
                        .scroll_tree
                        .touch_action_and_scrollable_axes_for(hit.external_scroll_id)
                })
                .map(
                    |(touch_action, scrollable_x, scrollable_y)| PanPolicyInput {
                        touch_action,
                        scrollable_x,
                        scrollable_y,
                    },
                );
            if let Some(input) = policy_input {
                self.touch_handler.set_pan_policy_input(input);
            }
        }

        if let Err(error) = self.embedder_to_constellation_sender.send(
            EmbedderToConstellationMessage::ForwardInputEvent(self.id, event, hit_test_result),
        ) {
            warn!("Sending event to constellation failed ({error:?}).");
            false
        } else {
            true
        }
    }

    pub(crate) fn notify_input_event(
        &mut self,
        render_api: &RenderApi,
        repaint_reason: &Cell<RepaintReason>,
        event_and_id: InputEventAndId,
    ) -> bool {
        if let InputEvent::Touch(touch_event) = event_and_id.event {
            return self.on_touch_event(render_api, repaint_reason, touch_event, event_and_id.id);
        }

        if let InputEvent::Wheel(wheel_event) = event_and_id.event {
            self.pending_wheel_events
                .insert(event_and_id.id, wheel_event);
        }

        self.dispatch_input_event_with_hit_testing(render_api, event_and_id)
    }

    fn send_touch_event(
        &mut self,
        render_api: &RenderApi,
        event: TouchEvent,
        id: InputEventId,
    ) -> bool {
        let cancelable = event.is_cancelable();
        let event_type = event.event_type;
        let suppressed = event.suppress_touchmove;

        let input_event_and_id = InputEventAndId {
            event: InputEvent::Touch(event),
            id,
        };

        let result = self.dispatch_input_event_with_hit_testing(render_api, input_event_and_id);

        // We only post-process events that are actually cancelable. Uncancelable ones
        // are processed immediately and can be ignored once they have been sent to the
        // Constellation. Moves within the slop are not post-processed either.
        if cancelable && !suppressed && result {
            self.touch_handler
                .add_pending_touch_input_event(id, event.touch_id, event_type);
        }

        result
    }

    pub(crate) fn on_touch_event(
        &mut self,
        render_api: &RenderApi,
        repaint_reason: &Cell<RepaintReason>,
        event: TouchEvent,
        id: InputEventId,
    ) -> bool {
        let result = match event.event_type {
            TouchEventType::Down => self.on_touch_down(render_api, event, id),
            TouchEventType::Move => self.on_touch_move(render_api, event, id),
            TouchEventType::Up => self.on_touch_up(render_api, event, id),
            TouchEventType::Cancel => self.on_touch_cancel(render_api, event, id),
        };

        self.touch_handler
            .add_touch_move_refresh_observer_if_necessary(
                self.refresh_driver.clone(),
                repaint_reason,
            );
        result
    }

    fn on_touch_down(
        &mut self,
        render_api: &RenderApi,
        event: TouchEvent,
        id: InputEventId,
    ) -> bool {
        let point = event
            .point
            .as_device_point(self.device_pixels_per_page_pixel());
        self.touch_handler.on_touch_down(event.touch_id, point);
        self.send_touch_event(render_api, event, id)
    }

    fn on_touch_move(
        &mut self,
        render_api: &RenderApi,
        mut event: TouchEvent,
        id: InputEventId,
    ) -> bool {
        let point = event
            .point
            .as_device_point(self.device_pixels_per_page_pixel());
        let action = self.touch_handler.on_touch_move(
            event.touch_id,
            point,
            self.device_pixels_per_page_pixel_not_including_pinch_zoom()
                .get(),
        );
        if let Some(action) = action {
            // if first move processed and allowed, we directly process the move event,
            // without waiting for the script handler.
            if self
                .touch_handler
                .move_allowed(self.touch_handler.current_sequence_id)
            {
                // https://w3c.github.io/touch-events/#cancelability
                event.disable_cancelable();
                self.pending_scroll_zoom_events.push(action);
            }
        }
        let mut reached_constellation = false;
        // When the event is touchmove, if the script thread is processing the touch
        // move event, we skip sending the event to the script thread.
        // This prevents the script thread from stacking up for a large amount of time.
        match self
            .touch_handler
            .move_dispatch(self.touch_handler.current_sequence_id, event.pointer_type)
        {
            MoveDispatch::Drop => return false,
            MoveDispatch::WithinSlop => event.suppress_touchmove = true,
            MoveDispatch::Dispatch => {},
        }
        if !self.touch_handler.is_handling_touch_move_for_touch_id(
            self.touch_handler.current_sequence_id,
            event.touch_id,
        ) {
            reached_constellation = self.send_touch_event(render_api, event, id);
            if reached_constellation && event.is_cancelable() && !event.suppress_touchmove {
                self.touch_handler.set_handling_touch_move_for_touch_id(
                    self.touch_handler.current_sequence_id,
                    event.touch_id,
                    TouchIdMoveTracking::Track,
                );
            }
        }
        reached_constellation
    }

    fn on_touch_up(
        &mut self,
        render_api: &RenderApi,
        mut event: TouchEvent,
        id: InputEventId,
    ) -> bool {
        let point = event
            .point
            .as_device_point(self.device_pixels_per_page_pixel());
        // Tag taps so script can generate the compatibility mouse events.
        if self.touch_handler.on_touch_up(event.touch_id, point) {
            event.can_synthesize_mouse_events = true;
        }
        self.send_touch_event(render_api, event, id)
    }

    fn on_touch_cancel(
        &mut self,
        render_api: &RenderApi,
        event: TouchEvent,
        id: InputEventId,
    ) -> bool {
        let point = event
            .point
            .as_device_point(self.device_pixels_per_page_pixel());
        self.touch_handler.on_touch_cancel(event.touch_id, point);
        self.send_touch_event(render_api, event, id)
    }

    fn on_touch_event_processed(
        &mut self,
        pending_touch_input_event: PendingTouchInputEvent,
        result: InputEventResult,
    ) {
        let PendingTouchInputEvent {
            sequence_id,
            event_type,
            touch_id,
        } = pending_touch_input_event;

        // A touch is left to the paint side only if neither script nor a
        // user agent widget processed it.
        if result.intersects(InputEventResult::DefaultPrevented | InputEventResult::Consumed) {
            debug!(
                "Touch event {:?} in sequence {:?} prevented or consumed",
                event_type, sequence_id
            );
            match event_type {
                TouchEventType::Down => {
                    // prevents both click and move
                    self.touch_handler.prevent_click(sequence_id);
                    self.touch_handler.prevent_move(sequence_id);
                    self.touch_handler
                        .remove_pending_touch_move_actions(sequence_id);
                },
                TouchEventType::Move => {
                    // script thread processed the touch move event, mark this false.
                    if let Some(info) = self.touch_handler.get_touch_sequence_mut(sequence_id) {
                        info.prevent_move = TouchMoveAllowed::Prevented;
                        if let TouchSequenceState::PendingFling { .. } = info.state {
                            info.state = TouchSequenceState::Finished;
                        }
                        self.touch_handler.set_handling_touch_move_for_touch_id(
                            self.touch_handler.current_sequence_id,
                            touch_id,
                            TouchIdMoveTracking::Remove,
                        );
                        self.touch_handler
                            .remove_pending_touch_move_actions(sequence_id);
                    }
                },
                TouchEventType::Up => {
                    // Note: We don't have to consider PendingFling here, since we handle that
                    // in the DefaultAllowed case of the touch_move event.
                    // Note: Removing can and should fail, if we still have an active Fling,
                    let Some(info) = &mut self.touch_handler.get_touch_sequence_mut(sequence_id)
                    else {
                        // The sequence ID could already be removed, e.g. if Fling finished,
                        // before the touch_up event was handled (since fling can start
                        // immediately if move was previously allowed, and clicks are anyway not
                        // happening from fling).
                        return;
                    };
                    match info.state {
                        TouchSequenceState::PendingClick => {
                            info.state = TouchSequenceState::Finished;
                            self.touch_handler.remove_touch_sequence(sequence_id);
                        },
                        TouchSequenceState::Flinging { .. } => {
                            // We can't remove the touch sequence yet
                        },
                        TouchSequenceState::Finished => {
                            self.touch_handler.remove_touch_sequence(sequence_id);
                        },
                        TouchSequenceState::Touching |
                        TouchSequenceState::Panning { .. } |
                        TouchSequenceState::Pinching |
                        TouchSequenceState::MultiTouch |
                        TouchSequenceState::PendingFling { .. } => {
                            // It's possible to transition from Pinch to pan, Which means that
                            // a touch_up event for a pinch might have arrived here, but we
                            // already transitioned to pan or even PendingFling.
                            // We don't need to do anything in these cases though.
                        },
                    }
                },
                TouchEventType::Cancel => {
                    // We could still have pending event handlers, so we remove the pending
                    // actions, and try to remove the touch sequence.
                    self.touch_handler
                        .remove_pending_touch_move_actions(sequence_id);
                    self.touch_handler.try_remove_touch_sequence(sequence_id);
                },
            }
        } else {
            debug!(
                "Touch event {:?} in sequence {:?} allowed",
                event_type, sequence_id
            );
            match event_type {
                TouchEventType::Down => {},
                TouchEventType::Move => {
                    self.pending_scroll_zoom_events.extend(
                        self.touch_handler
                            .take_pending_touch_move_actions(sequence_id),
                    );
                    self.touch_handler.set_handling_touch_move_for_touch_id(
                        self.touch_handler.current_sequence_id,
                        touch_id,
                        TouchIdMoveTracking::Remove,
                    );
                    if let Some(info) = self.touch_handler.get_touch_sequence_mut(sequence_id) &&
                        info.prevent_move == TouchMoveAllowed::Pending
                    {
                        info.prevent_move = TouchMoveAllowed::Allowed;
                        if let TouchSequenceState::PendingFling { velocity, point } = info.state {
                            info.state = TouchSequenceState::Flinging { velocity, point }
                        }
                    }
                },
                TouchEventType::Up => {
                    let Some(info) = self.touch_handler.get_touch_sequence_mut(sequence_id) else {
                        // The sequence was already removed because there is no default action.
                        return;
                    };
                    match info.state {
                        TouchSequenceState::PendingClick => {
                            info.state = TouchSequenceState::Finished;
                            self.touch_handler.remove_touch_sequence(sequence_id);
                        },
                        TouchSequenceState::Flinging { .. } => {
                            // We can't remove the touch sequence yet
                        },
                        TouchSequenceState::Finished => {
                            self.touch_handler.remove_touch_sequence(sequence_id);
                        },
                        TouchSequenceState::Panning { .. } |
                        TouchSequenceState::Pinching |
                        TouchSequenceState::PendingFling { .. } => {
                            // It's possible to transition from Pinch to pan, Which means that
                            // a touch_up event for a pinch might have arrived here, but we
                            // already transitioned to pan or even PendingFling.
                            // We don't need to do anything in these cases though.
                        },
                        TouchSequenceState::MultiTouch | TouchSequenceState::Touching => {
                            // We transitioned to touching from multi-touch or pinching.
                        },
                    }
                },
                TouchEventType::Cancel => {
                    self.touch_handler
                        .remove_pending_touch_move_actions(sequence_id);
                    self.touch_handler.try_remove_touch_sequence(sequence_id);
                },
            }
        }
    }

    pub(crate) fn notify_scroll_event(&mut self, scroll: Scroll, point: WebViewPoint) {
        let point = point.as_device_point(self.device_pixels_per_page_pixel());
        self.on_scroll_window_event(scroll, point, ScrollType::InputEvents);
    }

    fn on_scroll_window_event(
        &mut self,
        scroll: Scroll,
        cursor: DevicePoint,
        scroll_type: ScrollType,
    ) {
        self.pending_scroll_zoom_events
            .push(ScrollZoomEvent::Scroll(ScrollEvent {
                scroll,
                point: cursor,
                scroll_type,
            }));
    }

    /// Process pending scroll events for this [`WebViewRenderer`]. Returns a tuple containing:
    ///
    ///  - A boolean that is true if a zoom occurred.
    ///  - An optional [`ScrollResult`] if a scroll occurred.
    ///
    /// It is up to the caller to ensure that these events update the rendering appropriately.
    pub(crate) fn process_pending_scroll_and_pinch_zoom_events(
        &mut self,
        render_api: &RenderApi,
    ) -> (PinchZoomResult, Option<ScrollResult>) {
        if self.pending_scroll_zoom_events.is_empty() {
            return (PinchZoomResult::DidNotPinchZoom, None);
        }

        // Batch up all scroll events and changes to pinch zoom into a single change, or
        // else we'll do way too much painting.
        let mut combined_scroll_event: Option<ScrollEvent> = None;
        let mut new_pinch_zoom = self.pinch_zoom;
        let device_pixels_per_page_pixel = self.device_pixels_per_page_pixel();

        for scroll_event in self.pending_scroll_zoom_events.drain(..) {
            match scroll_event {
                ScrollZoomEvent::PinchZoom(magnification, center) => {
                    let new_factor = self
                        .viewport_description
                        .clamp_zoom(self.pinch_zoom.zoom_factor().0 * magnification);
                    new_pinch_zoom.set_zoom(new_factor, center);
                },
                ScrollZoomEvent::Scroll(scroll_event_info) => {
                    let combined_event = match combined_scroll_event.as_mut() {
                        None => {
                            combined_scroll_event = Some(scroll_event_info);
                            continue;
                        },
                        Some(combined_event) => combined_event,
                    };

                    match (combined_event.scroll, scroll_event_info.scroll) {
                        (Scroll::Delta(old_delta), Scroll::Delta(new_delta)) => {
                            let old_delta =
                                old_delta.as_device_vector(device_pixels_per_page_pixel);
                            let new_delta =
                                new_delta.as_device_vector(device_pixels_per_page_pixel);
                            combined_event.scroll = Scroll::Delta((old_delta + new_delta).into());
                        },
                        (Scroll::Start, _) | (Scroll::End, _) => {
                            // Once we see Start or End, we shouldn't process any more events.
                            break;
                        },
                        (_, Scroll::Start) | (_, Scroll::End) => {
                            // If this is an event which is scrolling to the start or end of the page,
                            // disregard other pending events and exit the loop.
                            *combined_event = scroll_event_info;
                            break;
                        },
                    }
                },
            }
        }

        // When zoomed in via pinch zoom, first try to move the center of the zoom and use the rest
        // of the delta for scrolling. This allows moving the zoomed into viewport around in the
        // unzoomed viewport before actually scrolling the underlying layers.
        if let Some(combined_scroll_event) = combined_scroll_event.as_mut() {
            new_pinch_zoom.pan(
                &mut combined_scroll_event.scroll,
                self.device_pixels_per_page_pixel(),
            )
        }

        let scroll_result = combined_scroll_event.and_then(|combined_event| {
            self.scroll_node_at_device_point(
                render_api,
                combined_event.point.to_f32(),
                combined_event.scroll,
                combined_event.scroll_type,
            )
        });
        if let Some(ref scroll_result) = scroll_result {
            self.send_scroll_positions_to_layout_for_pipeline(
                scroll_result.hit_test_result.pipeline_id,
                scroll_result.external_scroll_id,
            );
        } else {
            self.touch_handler.stop_fling_if_needed();
        }

        // Additionally notify pinch zoom update to the script.
        let pinch_zoom_result = self.set_pinch_zoom(new_pinch_zoom);
        if pinch_zoom_result == PinchZoomResult::DidPinchZoom {
            self.send_pinch_zoom_infos_to_script();
            // Pinch zoom changes the viewport transform without touching the pipeline, so no reflow
            // will occur. Notify the embedding layer so it can refresh the accessibility root node,
            // whose transform scales by the pinch zoom.
            self.webview.notify_viewport_updated();
        }

        (pinch_zoom_result, scroll_result)
    }

    /// Perform a hit test at the given [`DevicePoint`] and apply the [`Scroll`]
    /// scrolling to the applicable scroll node under that point. If a scroll was
    /// performed, returns the hit test result contains [`PipelineId`] of the node
    /// scrolled, the id, and the final scroll delta.
    fn scroll_node_at_device_point(
        &mut self,
        render_api: &RenderApi,
        cursor: DevicePoint,
        scroll: Scroll,
        scroll_type: ScrollType,
    ) -> Option<ScrollResult> {
        let scroll_location = match scroll {
            Scroll::Delta(delta) => {
                let device_pixels_per_page = self.device_pixels_per_page_pixel();
                let calculate_delta =
                    delta.as_device_vector(device_pixels_per_page) / device_pixels_per_page;
                ScrollLocation::Delta(calculate_delta.cast_unit())
            },
            Scroll::Start => ScrollLocation::Start,
            Scroll::End => ScrollLocation::End,
        };

        let hit_test_results: Vec<_> = self
            .touch_handler
            .get_hit_test_result_cache_value()
            .map(|result| vec![result])
            .unwrap_or_else(|| self.hit_test(render_api, cursor));

        // Iterate through all hit test results, processing only the first node of each pipeline.
        // This is needed to propagate the scroll events from a pipeline representing an iframe to
        // its ancestor pipelines.
        let mut previous_pipeline_id = None;
        for hit_test_result in hit_test_results {
            let (scroll_result, canceled_smooth_scroll) = {
                let pipeline_details = self.pipelines.get_mut(&hit_test_result.pipeline_id)?;
                if previous_pipeline_id.replace(hit_test_result.pipeline_id) !=
                    Some(hit_test_result.pipeline_id)
                {
                    let scroll_result = pipeline_details.scroll_tree.scroll_node_or_ancestor(
                        hit_test_result.external_scroll_id,
                        scroll_location,
                        scroll_type,
                    );
                    // A user/input scroll that actually moves a node aborts that
                    // node's smooth scroll. Do this before returning so
                    // the next animation tick cannot overwrite the input.
                    let canceled_smooth_scroll = scroll_result.is_some_and(|(scroll_id, _)| {
                        pipeline_details
                            .smooth_scroll_animations
                            .remove(&scroll_id)
                            .is_some()
                    });
                    (scroll_result, canceled_smooth_scroll)
                } else {
                    (None, false)
                }
            };

            if canceled_smooth_scroll {
                self.update_animation_state();
            }

            if let Some((external_scroll_id, offset)) = scroll_result {
                // We would like to cache the hit test for the node that that actually scrolls
                // while panning, which we don't know until right now (as some nodes
                // might be at the end of their scroll area). In particular, directionality of
                // scroll matters. That's why this is done here and not as soon as the touch
                // starts.
                self.touch_handler.set_hit_test_result_cache_value(
                    hit_test_result.clone(),
                    self.device_pixels_per_page_pixel(),
                );
                return Some(ScrollResult {
                    hit_test_result,
                    external_scroll_id,
                    offset,
                });
            }
        }
        None
    }

    /// Scroll the viewport (root pipeline, root scroll node) of this WebView, but first
    /// attempting to pan the pinch zoom viewport. This is called when processing
    /// key-based scrolling from script.
    pub(crate) fn scroll_viewport_by_delta(
        &mut self,
        delta: LayoutVector2D,
    ) -> (PinchZoomResult, Vec<ScrollResult>) {
        let device_pixels_per_page_pixel = self.device_pixels_per_page_pixel();
        let delta_in_device_pixels = delta.cast_unit() * device_pixels_per_page_pixel;
        let remaining = self.pinch_zoom.pan_with_device_scroll(
            Scroll::Delta(delta_in_device_pixels.into()),
            device_pixels_per_page_pixel,
        );

        let pinch_zoom_result = match remaining == delta_in_device_pixels {
            true => PinchZoomResult::DidNotPinchZoom,
            false => PinchZoomResult::DidPinchZoom,
        };

        let Some(root_pipeline_id) = self.root_pipeline_id else {
            return (pinch_zoom_result, vec![]);
        };
        let root_scroll_id = ExternalScrollId(0, root_pipeline_id.into());

        // A keyboard scroll of the viewport aborts any smooth scroll of it, even
        // when the requested delta is at a scroll limit and moves nothing (or is
        // entirely consumed by pinch zoom).
        let canceled_smooth_scroll =
            self.pipelines
                .get_mut(&root_pipeline_id)
                .is_some_and(|root_pipeline| {
                    root_pipeline
                        .smooth_scroll_animations
                        .remove(&root_scroll_id)
                        .is_some()
                });
        if canceled_smooth_scroll {
            self.update_animation_state();
        }

        if remaining == Vector2D::zero() {
            return (pinch_zoom_result, vec![]);
        }

        let remaining = remaining / device_pixels_per_page_pixel;
        let Some(root_pipeline) = self.pipelines.get_mut(&root_pipeline_id) else {
            return (pinch_zoom_result, vec![]);
        };
        let Some((external_scroll_id, offset)) = root_pipeline.scroll_tree.scroll_node_or_ancestor(
            root_scroll_id,
            ScrollLocation::Delta(remaining.cast_unit()),
            // These are initiated only by keyboard events currently.
            ScrollType::InputEvents,
        ) else {
            return (pinch_zoom_result, vec![]);
        };

        let hit_test_result = PaintHitTestResult {
            pipeline_id: root_pipeline_id,
            // It's difficult to get a good value for this as it needs to be piped
            // all the way through script and back here.
            point_in_viewport: Default::default(),
            external_scroll_id,
        };

        self.send_scroll_positions_to_layout_for_pipeline(root_pipeline_id, external_scroll_id);

        if pinch_zoom_result == PinchZoomResult::DidPinchZoom {
            self.send_pinch_zoom_infos_to_script();
        }

        let scroll_result = ScrollResult {
            hit_test_result,
            external_scroll_id,
            offset,
        };
        (pinch_zoom_result, vec![scroll_result])
    }

    /// Send [`PinchZoom`] update to the script's root pipeline.
    fn send_pinch_zoom_infos_to_script(&self) {
        // Pinch-zoom is applicable only to the root pipeline.
        let Some(pipeline_id) = self.root_pipeline_id else {
            return;
        };

        let pinch_zoom_infos = self.pinch_zoom.get_pinch_zoom_infos_for_script(
            self.device_pixels_per_page_pixel_not_including_pinch_zoom(),
        );

        let _ = self.embedder_to_constellation_sender.send(
            EmbedderToConstellationMessage::UpdatePinchZoomInfos(pipeline_id, pinch_zoom_infos),
        );
    }

    pub(crate) fn pinch_zoom(&self) -> PinchZoom {
        self.pinch_zoom
    }

    fn set_pinch_zoom(&mut self, requested_pinch_zoom: PinchZoom) -> PinchZoomResult {
        if requested_pinch_zoom == self.pinch_zoom {
            return PinchZoomResult::DidNotPinchZoom;
        }

        self.pinch_zoom = requested_pinch_zoom;
        PinchZoomResult::DidPinchZoom
    }

    pub(crate) fn pinch_zoom_property_binding_key(&self) -> PropertyBindingKey<LayoutTransform> {
        self.pinch_zoom_property_binding_key
    }

    /// Set the page zoom for this renderer, returning `true` if the value actually changed.
    pub(crate) fn set_page_zoom(
        &mut self,
        new_page_zoom: Scale<f32, CSSPixel, DeviceIndependentPixel>,
    ) -> bool {
        let new_page_zoom = new_page_zoom.clamp(MIN_PAGE_ZOOM, MAX_PAGE_ZOOM);
        let old_zoom = std::mem::replace(&mut self.page_zoom, new_page_zoom);
        if old_zoom == self.page_zoom {
            return false;
        }
        self.send_window_size_message();
        true
    }

    /// The scale to use when displaying this [`WebViewRenderer`] in WebRender
    /// including both viewport scale (page zoom and hidpi scale) as well as any
    /// pinch zoom applied. This is based on the latest display list received,
    /// as page zoom changes are applied asynchronously and the rendered view
    /// should reflect the latest display list.
    pub(crate) fn device_pixels_per_page_pixel(&self) -> Scale<f32, CSSPixel, DevicePixel> {
        let viewport_scale = self
            .root_pipeline_id
            .and_then(|pipeline_id| self.pipelines.get(&pipeline_id))
            .and_then(|pipeline| pipeline.viewport_scale)
            .unwrap_or_else(|| self.page_zoom * self.hidpi_scale_factor);
        viewport_scale * self.pinch_zoom.zoom_factor()
    }

    /// The current viewport scale (hidpi scale and page zoom and not pinch
    /// zoom) based on the current setting of the WebView. Note that this may
    /// not be the rendered viewport zoom as that is based on the latest display
    /// list and zoom changes are applied asynchronously.
    pub(crate) fn device_pixels_per_page_pixel_not_including_pinch_zoom(
        &self,
    ) -> Scale<f32, CSSPixel, DevicePixel> {
        self.page_zoom * self.hidpi_scale_factor
    }

    /// Adjust the pinch zoom of the [`WebView`] by the given zoom delta.
    pub(crate) fn adjust_pinch_zoom(&mut self, magnification: f32, center: DevicePoint) {
        if magnification == 1.0 {
            return;
        }

        self.pending_scroll_zoom_events
            .push(ScrollZoomEvent::PinchZoom(magnification, center));
    }

    fn send_window_size_message(&self) {
        // The device pixel ratio used by the style system should include the scale from page pixels
        // to device pixels, but not including any pinch zoom.
        let device_pixel_ratio = self.device_pixels_per_page_pixel_not_including_pinch_zoom();
        // From <https://www.w3.org/TR/css-viewport-1/#actual-viewport>:
        // This is the viewport you get after processing the viewport <meta> tag.
        let layout_viewport = self.rect.size().to_f32() /
            (device_pixel_ratio * Scale::new(self.viewport_description.initial_scale.get()));
        let _ = self.embedder_to_constellation_sender.send(
            EmbedderToConstellationMessage::ChangeViewportDetails(
                self.id,
                ViewportDetails {
                    hidpi_scale_factor: device_pixel_ratio,
                    size: layout_viewport,
                    device_size: self.screen_size,
                },
                WindowSizeType::Resize,
            ),
        );
    }

    /// Set the `hidpi_scale_factor` for this renderer, returning `true` if the value actually changed.
    pub(crate) fn set_hidpi_scale_factor(
        &mut self,
        new_scale: Scale<f32, DeviceIndependentPixel, DevicePixel>,
    ) -> bool {
        let old_scale_factor = std::mem::replace(&mut self.hidpi_scale_factor, new_scale);
        if self.hidpi_scale_factor == old_scale_factor {
            return false;
        }

        self.send_window_size_message();
        true
    }

    /// Set the `screen_size` for this renderer, returning `true` if the value actually changed.
    pub(crate) fn set_screen_size(&mut self, new_size: Size2D<f32, DevicePixel>) -> bool {
        if self.screen_size == new_size {
            return false;
        }
        self.screen_size = new_size;

        self.send_window_size_message();
        true
    }

    /// Set the `rect` for this renderer, returning `true` if the value actually changed.
    pub(crate) fn set_rect(&mut self, new_rect: DeviceRect) -> bool {
        let old_rect = std::mem::replace(&mut self.rect, new_rect);
        if old_rect.size() != self.rect.size() {
            self.send_window_size_message();
            self.pinch_zoom.resize_unscaled_viewport(new_rect);
            self.send_pinch_zoom_infos_to_script();
        }
        old_rect != self.rect
    }

    pub fn set_viewport_description(&mut self, viewport_description: ViewportDescription) {
        self.viewport_description = viewport_description;
        self.send_window_size_message();
        self.adjust_pinch_zoom(
            self.viewport_description.initial_scale.get(),
            DevicePoint::origin(),
        );
    }

    pub(crate) fn scroll_trees_memory_usage(
        &self,
        ops: &mut malloc_size_of::MallocSizeOfOps,
    ) -> usize {
        self.pipelines
            .values()
            .map(|pipeline| pipeline.scroll_tree.size_of(ops))
            .sum::<usize>()
    }

    pub(crate) fn notify_input_event_handled(
        &mut self,
        repaint_reason: &Cell<RepaintReason>,
        id: InputEventId,
        result: InputEventResult,
    ) {
        if let Some(pending_touch_input_event) =
            self.touch_handler.take_pending_touch_input_event(id)
        {
            self.on_touch_event_processed(pending_touch_input_event, result);
            self.touch_handler
                .add_touch_move_refresh_observer_if_necessary(
                    self.refresh_driver.clone(),
                    repaint_reason,
                );
        }

        if let Some(wheel_event) = self.pending_wheel_events.remove(&id) &&
            !result.contains(InputEventResult::DefaultPrevented)
        {
            // A scroll delta for a wheel event is the inverse of the wheel delta.
            let scroll_delta =
                DeviceVector2D::new(-wheel_event.delta.x as f32, -wheel_event.delta.y as f32);
            self.notify_scroll_event(Scroll::Delta(scroll_delta.into()), wheel_event.point);
        }
    }

    /// Get the transform applied for pinch zooming of this [`WebViewRenderer`].
    pub(crate) fn pinch_zoom_transform(&self) -> LayoutTransform {
        LayoutTransform::from_untyped(&self.pinch_zoom.transform().to_untyped().to_3d())
    }

    pub(crate) fn root_transform(&self) -> LayoutTransform {
        let pinch_zoom_transform = self.pinch_zoom.transform().to_untyped();
        let device_pixels_per_page_pixel_not_including_pinch_zoom = self
            .device_pixels_per_page_pixel_not_including_pinch_zoom()
            .get();

        LayoutTransform::scale(
            device_pixels_per_page_pixel_not_including_pinch_zoom,
            device_pixels_per_page_pixel_not_including_pinch_zoom,
            1.0,
        )
        .then(&LayoutTransform::from_untyped(
            &pinch_zoom_transform.to_3d(),
        ))
    }

    /// If the pipeline is in the current frame tree, find its parent [`PipelineId`] and
    /// [`PipelineDetails`]. If it is not in the current frame tree return `None`.
    pub(crate) fn parent_pipeline(
        &self,
        pipeline_id: PipelineId,
    ) -> Option<(PipelineId, &PipelineDetails)> {
        let parent_id = self.pipelines.get(&pipeline_id)?.parent_pipeline_id?;
        let parent = self.pipelines.get(&parent_id)?;
        parent
            .children
            .contains(&pipeline_id)
            .then_some((parent_id, parent))
    }

    /// Map a rectangle in pipeline viewport coordinates in the pipeline specified by the given
    /// [`PipelineId`] into device coordinates relative to the WebView origin.
    pub(crate) fn map_rect_to_device_pixel(
        &self,
        mut pipeline_id: PipelineId,
        rect: Rect<Au, CSSPixel>,
    ) -> DeviceRect {
        let mut transform = FastLayoutTransform::identity();
        while Some(pipeline_id) != self.root_pipeline_id {
            let Some((parent_pipeline_id, parent_details)) = self.parent_pipeline(pipeline_id)
            else {
                break;
            };
            let Some((iframe_spatial_node, iframe_rect)) =
                parent_details.iframes.get(&(pipeline_id.into()))
            else {
                break;
            };

            let pipeline_transform = &parent_details
                .scroll_tree
                .cumulative_node_to_root_transform(*iframe_spatial_node);
            transform = transform
                .then_translate(iframe_rect.top_left().to_vector())
                .then(pipeline_transform);

            pipeline_id = parent_pipeline_id;
        }

        let transform = transform.to_transform().then(&self.root_transform());
        let rect = transform
            .outer_transformed_rect(&au_rect_to_f32_rect(rect.cast_unit()))
            .unwrap_or_default()
            .to_box2d()
            .cast_unit();
        let webview_max_point = DevicePoint::zero() + self.rect.size().to_vector();
        Box2D::new(
            rect.min.clamp(DevicePoint::zero(), webview_max_point),
            rect.max.clamp(DevicePoint::zero(), webview_max_point),
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UnknownWebView(pub WebViewId);
