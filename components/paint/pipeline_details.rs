/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::collections::VecDeque;

use euclid::Scale;
use paint_api::display_list::{PaintTimingInfo, ScrollTree};
use paint_api::{CompositionPipeline, PipelineExitSource};
use rustc_hash::FxHashMap;
use servo_base::Epoch;
use servo_base::id::{ContainerTimingID, LCPCandidateID, PipelineId, ScrollTreeNodeId};
use style_traits::CSSPixel;
use webrender_api::units::{DevicePixel, LayoutRect};
use webrender_api::{Epoch as WebRenderEpoch, ExternalScrollId, PipelineId as WebRenderPipelineId};

use crate::painter::PaintMetricState;
use crate::smooth_scroll::SmoothScrollAnimation;
use crate::web_content_animation::PipelineAnimations;

pub(crate) struct PipelineDetails {
    /// The pipeline associated with this PipelineDetails object.
    pub pipeline: Option<CompositionPipeline>,

    /// The id of the parent pipeline, if any.
    pub parent_pipeline_id: Option<PipelineId>,

    /// The ids of the child pipelines for this pipeline.
    pub children: Vec<PipelineId>,

    /// A map of `<iframe>` [`PipelineId`]s to their rectangle and containing [`ScrollTreeNodeId`].
    /// This can be used to translate from coordinates within an `<iframe>` to root WebView
    /// coordinates.
    pub iframes: FxHashMap<WebRenderPipelineId, (ScrollTreeNodeId, LayoutRect)>,

    /// Whether animations are running
    pub animations_running: bool,

    /// Whether there are animation callbacks
    pub animation_callbacks_running: bool,

    /// Whether to use less resources by stopping animations.
    pub throttled: bool,

    /// The `Paint`-side [ScrollTree]. This is used to allow finding and scrolling
    /// nodes in `Paint` before forwarding new offsets to WebRender.
    pub scroll_tree: ScrollTree,

    /// The paint metric status of the first paint.
    pub first_paint_metric: PaintMetricState,

    /// The paint metric status of the first contentful paint.
    pub first_contentful_paint_metric: PaintMetricState,

    /// LCP candidates waiting to be presented, in order by [WebRenderEpoch]
    pub lcp_candidates: VecDeque<(WebRenderEpoch, (LCPCandidateID, usize), PaintTimingInfo)>,

    /// Container Timing updates waiting to be presented, in order by [WebRenderEpoch].
    pub container_timing_candidates: VecDeque<(WebRenderEpoch, Vec<ContainerTimingID>)>,

    /// The CSS pixel to device pixel scale of the viewport of this pipeline, including
    /// page zoom, but not including any pinch zoom amount. This is used to detect
    /// situations where the current display list is for an old scale.
    pub viewport_scale: Option<Scale<f32, CSSPixel, DevicePixel>>,

    /// Which parts of Servo have reported that this `Pipeline` has exited. Only when all
    /// have done so will it be discarded.
    pub exited: PipelineExitSource,

    /// The [`Epoch`] of the latest display list received for this `Pipeline` or `None` if no
    /// display list has been received.
    pub display_list_epoch: Option<Epoch>,

    /// Paint-driven animations associated with this [`PipelineDetails`]. Currently only text caret
    /// is handled this way.
    ///
    /// Note: This does not manage animations and transitions from CSS or for user input
    /// interaction.
    pub animations: PipelineAnimations,

    /// Active smooth scroll animations, keyed by external scroll id.
    pub smooth_scroll_animations: FxHashMap<ExternalScrollId, SmoothScrollAnimation>,
}

impl PipelineDetails {
    pub(crate) fn animation_callbacks_running(&self) -> bool {
        self.animation_callbacks_running
    }

    pub(crate) fn animating(&self) -> bool {
        !self.throttled &&
            (self.animation_callbacks_running ||
                self.animations_running ||
                !self.smooth_scroll_animations.is_empty())
    }

    /// Whether this pipeline has an ongoing smooth scroll for `scroll_id`.
    pub(crate) fn has_ongoing_smooth_scroll(&self, scroll_id: ExternalScrollId) -> bool {
        self.smooth_scroll_animations.contains_key(&scroll_id)
    }
}

impl PipelineDetails {
    pub(crate) fn new() -> PipelineDetails {
        PipelineDetails {
            pipeline: None,
            parent_pipeline_id: None,
            children: Default::default(),
            iframes: Default::default(),
            viewport_scale: None,
            animations_running: false,
            animation_callbacks_running: false,
            throttled: false,
            scroll_tree: ScrollTree::default(),
            first_paint_metric: PaintMetricState::Waiting,
            first_contentful_paint_metric: PaintMetricState::Waiting,
            lcp_candidates: VecDeque::new(),
            container_timing_candidates: VecDeque::new(),
            exited: PipelineExitSource::empty(),
            display_list_epoch: None,
            animations: Default::default(),
            smooth_scroll_animations: Default::default(),
        }
    }

    pub(crate) fn install_new_scroll_tree_and_iframes(
        &mut self,
        new_scroll_tree: ScrollTree,
        iframes: FxHashMap<WebRenderPipelineId, (ScrollTreeNodeId, LayoutRect)>,
    ) {
        let old_scroll_offsets = self.scroll_tree.scroll_offsets();
        self.scroll_tree = new_scroll_tree;
        self.scroll_tree.set_all_scroll_offsets(&old_scroll_offsets);
        self.iframes = iframes;
    }
}
