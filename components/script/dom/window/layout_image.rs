/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! Infrastructure to initiate network requests for images needed by layout. The script thread needs
//! to be responsible for them because there's no guarantee that the responsible nodes will still
//! exist in the future if layout holds on to them during asynchronous operations.

use std::sync::Arc;

use bytes::Bytes;
use net_traits::image_cache::{ImageCache, PendingImageId};
use net_traits::request::{Destination, InternalRequest, RequestBuilder, RequestId};
use net_traits::{FetchMetadata, FetchResponseMsg, NetworkError, ResourceFetchTiming};
use servo_url::ServoUrl;

use crate::dom::bindings::refcounted::Trusted;
use crate::dom::csp::{GlobalCspReporting, Violation};
use crate::dom::document::Document;
use crate::dom::globalscope::GlobalScope;
use crate::dom::node::{Node, NodeTraits};
use crate::dom::performance::performanceresourcetiming::InitiatorType;
use crate::event_loop::document_loader::LoadType;
use crate::fetch::fetch::RequestWithGlobalScope;
use crate::fetch::network_listener::{self, FetchResponseListener, ResourceTimingListener};
use crate::url::ensure_blob_referenced_by_url_is_kept_alive;

struct LayoutImageContext {
    id: PendingImageId,
    cache: Arc<dyn ImageCache>,
    doc: Trusted<Document>,
    url: ServoUrl,
    is_internal_request: InternalRequest,
}

impl FetchResponseListener for LayoutImageContext {
    fn process_request_body(&mut self, _: &GlobalScope, _: RequestId) {}
    fn process_response(
        &mut self,
        _: &mut js::context::JSContext,
        _: &GlobalScope,
        request_id: RequestId,
        metadata: Result<FetchMetadata, NetworkError>,
    ) {
        self.cache.notify_pending_response(
            self.id,
            FetchResponseMsg::ProcessResponse(request_id, metadata),
        );
    }

    fn process_response_chunk(
        &mut self,
        _: &mut js::context::JSContext,
        _: &GlobalScope,
        request_id: RequestId,
        payload: Bytes,
    ) {
        self.cache.notify_pending_response(
            self.id,
            FetchResponseMsg::ProcessResponseChunk(request_id, payload),
        );
    }

    fn process_response_eof(
        self,
        cx: &mut js::context::JSContext,
        global: &GlobalScope,
        request_id: RequestId,
        response: Result<(), NetworkError>,
        timing: ResourceFetchTiming,
    ) {
        self.cache.notify_pending_response(
            self.id,
            FetchResponseMsg::ProcessResponseEOF(request_id, response.clone(), timing.clone()),
        );
        if self.is_internal_request == InternalRequest::No {
            network_listener::submit_timing(cx, global, &self, &response, &timing);
        }
        self.doc.root().finish_load(LoadType::Image(self.url), cx);
    }

    fn process_csp_violations(
        &mut self,
        cx: &mut js::context::JSContext,
        global: &GlobalScope,
        _request_id: RequestId,
        violations: Vec<Violation>,
    ) {
        global.report_csp_violations(cx, violations, None, None);
    }

    fn process_content_length(&mut self, request_id: RequestId, size: usize) {
        self.cache.notify_pending_response(
            self.id,
            FetchResponseMsg::ProcessContentLength(request_id, size),
        );
    }
}

impl ResourceTimingListener for LayoutImageContext {
    fn resource_timing_information(&self) -> (InitiatorType, ServoUrl) {
        (InitiatorType::Css, self.url.clone())
    }
}

pub(crate) fn fetch_image_for_layout(
    url: ServoUrl,
    node: &Node,
    id: PendingImageId,
    is_internal_request: InternalRequest,
    cache: Arc<dyn ImageCache>,
) {
    let is_internal_request =
        if is_internal_request == InternalRequest::Yes || node.is_in_ua_widget() {
            InternalRequest::Yes
        } else {
            InternalRequest::No
        };
    let document = node.owner_document();
    let context = LayoutImageContext {
        id,
        cache,
        doc: Trusted::new(&document),
        url: url.clone(),
        is_internal_request,
    };

    let global = node.owner_global();
    let url_with_claim = ensure_blob_referenced_by_url_is_kept_alive(&global, url.clone());
    let request = RequestBuilder::new(
        Some(document.webview_id()),
        url_with_claim,
        global.get_referrer(),
    )
    .destination(Destination::Image)
    .is_internal_request(is_internal_request)
    .with_global_scope(&global);

    // Even though https://github.com/w3c/csswg-drafts/issues/1088 has not been resolved,
    // if we don't make this blocking we experience a lot of flakiness in WPT tests. These
    // tests generally assume that `background-image` loads block the document load event.
    // Hence we match other browsers behavior and make all of such fetches blocking.
    document.fetch_blocking(LoadType::Image(url), request, context);
}
