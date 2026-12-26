/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use dom_struct::dom_struct;
use js::context::{JSContext, NoGC};
use layout_api::LCPCandidate;
use paint_api::display_list::PaintTimingInfo;
use script_bindings::domstring::TracedDOMString;
use script_bindings::reflector::reflect_dom_object;
use servo_base::cross_process_instant::CrossProcessInstant;
use time::Duration;

use super::performanceentry::{EntryType, PerformanceEntry};
use crate::dom::bindings::codegen::Bindings::ElementBinding::ElementMethods;
use crate::dom::bindings::codegen::Bindings::LargestContentfulPaintBinding::LargestContentfulPaintMethods;
use crate::dom::bindings::codegen::Bindings::PerformanceBinding::DOMHighResTimeStamp;
use crate::dom::bindings::inheritance::Castable;
use crate::dom::bindings::reflector::DomGlobal;
use crate::dom::bindings::root::{Dom, DomRoot};
use crate::dom::bindings::str::DOMString;
use crate::dom::element::Element;
use crate::dom::globalscope::GlobalScope;
use crate::dom::node::Node;

#[dom_struct]
pub(crate) struct LargestContentfulPaint {
    entry: PerformanceEntry,
    #[no_trace]
    load_time: Option<CrossProcessInstant>,
    size: usize,
    url: TracedDOMString,
    element: Option<Dom<Element>>,
    /// <https://www.w3.org/TR/paint-timing/#paint-timing-info>
    #[no_trace]
    paint_timing_info: PaintTimingInfo,
}

impl LargestContentfulPaint {
    pub(crate) fn new_inherited(
        candidate: &LCPCandidate,
        element: Option<&Element>,
        load_time: Option<CrossProcessInstant>,
        paint_timing_info: PaintTimingInfo,
    ) -> LargestContentfulPaint {
        // The PerformanceEntry/startTime attribute must return the value of
        // this's PaintTimingMixin/renderTime, which is the default paint
        // timestamp given this's paint timing info.
        let render_time = paint_timing_info
            .implementation_defined_presentation_time
            .unwrap_or(paint_timing_info.rendering_update_end_time);
        LargestContentfulPaint {
            entry: PerformanceEntry::new_inherited(
                DOMString::new().into(),
                EntryType::LargestContentfulPaint,
                Some(render_time),
                Duration::ZERO,
            ),
            load_time,
            size: candidate.size,
            url: candidate
                .url
                .as_ref()
                .map(|url| DOMString::from(url.as_str()))
                .unwrap_or_default()
                .traced(),
            element: element.map(Dom::from_ref),
            paint_timing_info,
        }
    }

    pub(crate) fn new(
        cx: &mut JSContext,
        global: &GlobalScope,
        candidate: &LCPCandidate,
        element: Option<&Element>,
        load_time: Option<CrossProcessInstant>,
        paint_timing_info: PaintTimingInfo,
    ) -> DomRoot<LargestContentfulPaint> {
        reflect_dom_object(
            cx,
            Box::new(LargestContentfulPaint::new_inherited(
                candidate,
                element,
                load_time,
                paint_timing_info,
            )),
            global,
        )
    }
}

impl LargestContentfulPaintMethods<crate::DomTypeHolder> for LargestContentfulPaint {
    /// <https://www.w3.org/TR/largest-contentful-paint/#dom-largestcontentfulpaint-loadtime>
    fn LoadTime(&self, cx: &mut JSContext) -> DOMHighResTimeStamp {
        self.global()
            .performance(cx)
            .maybe_to_dom_high_res_time_stamp(self.load_time)
    }

    /// <https://www.w3.org/TR/paint-timing/#dom-painttimingmixin-rendertime>
    fn RenderTime(&self, cx: &mut JSContext) -> DOMHighResTimeStamp {
        let paint_timing_info = self.paint_timing_info;
        let render_time = paint_timing_info
            .implementation_defined_presentation_time
            .unwrap_or(paint_timing_info.rendering_update_end_time);
        self.global()
            .performance(cx)
            .to_dom_high_res_time_stamp(render_time)
    }

    /// <https://www.w3.org/TR/largest-contentful-paint/#dom-largestcontentfulpaint-size>
    fn Size(&self) -> u32 {
        self.size as u32
    }

    /// <https://www.w3.org/TR/largest-contentful-paint/#dom-largestcontentfulpaint-url>
    fn Url(&self) -> DOMString {
        self.url.clone().root()
    }

    /// <https://www.w3.org/TR/largest-contentful-paint/#dom-largestcontentfulpaint-id>
    fn Id(&self, no_gc: &NoGC) -> DOMString {
        self.GetElement(no_gc)
            .map(|element| element.Id())
            .unwrap_or_default()
    }

    /// <https://www.w3.org/TR/largest-contentful-paint/#dom-largestcontentfulpaint-element>
    fn GetElement(&self, no_gc: &NoGC) -> Option<DomRoot<Element>> {
        self.element
            .as_ref()
            .filter(|element| {
                element
                    .upcast::<Node>()
                    .is_connected_with_browsing_context(no_gc)
            })
            .map(|element| element.as_rooted())
    }

    /// <https://www.w3.org/TR/paint-timing/#dom-painttimingmixin-painttime>
    fn PaintTime(&self, cx: &mut JSContext) -> DOMHighResTimeStamp {
        self.global()
            .performance(cx)
            .to_dom_high_res_time_stamp(self.paint_timing_info.rendering_update_end_time)
    }

    /// <https://www.w3.org/TR/paint-timing/#dom-painttimingmixin-presentationtime>
    fn GetPresentationTime(&self, cx: &mut JSContext) -> Option<DOMHighResTimeStamp> {
        let presentation_time = self
            .paint_timing_info
            .implementation_defined_presentation_time?;
        Some(
            self.global()
                .performance(cx)
                .to_dom_high_res_time_stamp(presentation_time),
        )
    }
}
