/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use bytes::Bytes;
use dom_struct::dom_struct;
use http::Method;
use js::context::JSContext;
use js::jsval::JSVal;
use js::realm::CurrentRealm;
use js::rust::HandleValue;
use net_traits::fetch::headers::get_decode_and_split_header_name;
use net_traits::request::{RequestBuilder, RequestId, ServiceWorkersMode};
use net_traits::response::{
    OpaqueResponseBody, Response as NetworkResponse, ResponseBody, ResponseType,
};
use net_traits::{FetchMetadata, FilteredMetadata, NetworkError, ResourceFetchTiming};
use parking_lot::Mutex;
use script_bindings::reflector::{Reflector, reflect_dom_object};
use script_bindings::root::{Dom, DomRoot};
use servo_base::generic_channel::GenericCallback;
use servo_url::ServoUrl;
use storage_traits::cache_storage::{
    CacheBatchError, CacheHandle, CacheOperation, CacheOperationResponse,
    CacheQueryOptions as StorageQueryOptions,
};

use crate::dom::abortsignal::{AbortAlgorithm, AbortSignal};
use crate::dom::bindings::codegen::Bindings::CacheBinding::CacheMethods;
use crate::dom::bindings::codegen::Bindings::RequestBinding::{RequestInit, RequestMethods};
use crate::dom::bindings::codegen::Bindings::ResponseBinding::ResponseMethods;
use crate::dom::bindings::codegen::GenericBindings::CacheBinding::CacheQueryOptions;
use crate::dom::bindings::codegen::UnionTypes::RequestOrUSVString;
use crate::dom::bindings::error::Error;
use crate::dom::bindings::inheritance::Castable;
use crate::dom::bindings::refcounted::{Trusted, TrustedPromise};
use crate::dom::bindings::reflector::DomGlobal;
use crate::dom::bindings::utils::to_frozen_array;
use crate::dom::csp::{GlobalCspReporting, Violation};
use crate::dom::fetch::request::Request;
use crate::dom::fetch::response::Response;
use crate::dom::globalscope::GlobalScope;
use crate::dom::performance::performanceresourcetiming::InitiatorType;
use crate::dom::promise::wait_for_all_promise;
use crate::dom::promisenativehandler::{Callback, PromiseNativeHandler};
use crate::dom::readablestream::ReadableStream;
use crate::dom::serviceworkerglobalscope::ServiceWorkerGlobalScope;
use crate::dom::{Promise, RootedPromise, TracedPromise};
use crate::fetch::body::BodyMixin;
use crate::fetch::network_listener::{self, FetchResponseListener, ResourceTimingListener};
use crate::realms::enter_auto_realm;

#[derive(MallocSizeOf)]
struct PendingCacheEntry {
    request: RequestBuilder,
    response: Option<NetworkResponse>,
}

type PendingEntries = Arc<Mutex<Vec<PendingCacheEntry>>>;

/// <https://w3c.github.io/ServiceWorker/#cache-addAll>
fn abort_fetches(global: &GlobalScope, entries: &PendingEntries) {
    // Step 5.2.1: For each fetchController of fetchControllers, abort fetchController.
    let mut group = global.fetch_group_mut();
    for entry in entries.lock().iter() {
        if let Some(controller) = group.fetch_controller(&entry.request.id) {
            controller.abort();
        }
    }
}

struct CacheAddAllFetch {
    entries: PendingEntries,
    index: usize,
    promise: Option<TrustedPromise>,
    signal: Trusted<AbortSignal>,
    response: Option<NetworkResponse>,
    body: Vec<u8>,
}

impl FetchResponseListener for CacheAddAllFetch {
    /// <https://fetch.spec.whatwg.org/#process-request-body>
    fn process_request_body(&mut self, _: &GlobalScope, _: RequestId) {}

    /// <https://w3c.github.io/ServiceWorker/#cache-addAll>
    fn process_response(
        &mut self,
        cx: &mut JSContext,
        global: &GlobalScope,
        _: RequestId,
        metadata: Result<FetchMetadata, NetworkError>,
    ) {
        if self.signal.root().aborted() {
            return;
        }
        let response = metadata.ok().map(|metadata| {
            let response = NetworkResponse::from_metadata(metadata.metadata());
            match metadata {
                FetchMetadata::Unfiltered(_) => response,
                FetchMetadata::Filtered { filtered, .. } => response.to_filtered(match filtered {
                    FilteredMetadata::Basic(_) => ResponseType::Basic,
                    FilteredMetadata::Cors(_) => ResponseType::Cors,
                    FilteredMetadata::Opaque => ResponseType::Opaque,
                    FilteredMetadata::OpaqueRedirect(_) => ResponseType::OpaqueRedirect,
                }),
            }
        });
        // Step 5.6.1 (processResponse): If response’s type is "error", or response’s status is not
        // an ok status or is 206, reject responsePromise with a TypeError.
        let Some(response) =
            response.filter(|r| r.status.is_success() && r.status.raw_code() != 206)
        else {
            if let Some(promise) = self.promise.take() {
                promise.root(cx).reject_error(
                    cx,
                    Error::Type(c"Cache.addAll requires an OK, non-partial response".to_owned()),
                );
            }
            return;
        };
        // Step 5.6.2.2.1 (processResponse): If fieldValue matches "*", then:
        if get_decode_and_split_header_name("vary", &response.headers)
            .is_some_and(|fields| fields.iter().any(|field| field == "*"))
        {
            if let Some(promise) = self.promise.take() {
                promise.root(cx).reject_error(
                    cx,
                    Error::Type(c"Cannot cache a response with Vary: *".to_owned()),
                );
            }
            abort_fetches(global, &self.entries);
            return;
        }
        self.response = Some(response);
    }

    /// <https://fetch.spec.whatwg.org/#body-incrementally-read>
    fn process_response_chunk(
        &mut self,
        _: &mut JSContext,
        _: &GlobalScope,
        _: RequestId,
        chunk: Bytes,
    ) {
        if self.response.is_some() {
            self.body.extend_from_slice(&chunk);
        }
    }

    /// <https://w3c.github.io/ServiceWorker/#cache-addAll>
    fn process_response_eof(
        self,
        cx: &mut JSContext,
        global: &GlobalScope,
        id: RequestId,
        result: Result<(), NetworkError>,
        timing: ResourceFetchTiming,
    ) {
        self.signal.root().remove(|algorithm| {
            matches!(algorithm, AbortAlgorithm::CacheAddAll(request_id, _) if *request_id == id)
        });
        network_listener::submit_timing(cx, global, &self, &result, &timing);
        let Some(promise) = self.promise else {
            return;
        };
        let promise = promise.root(cx);
        if !promise.is_pending() {
            return;
        }
        // Step 5.6.1 (processResponseEndOfBody): If response’s aborted flag is set, reject
        // responsePromise with an "AbortError" DOMException and abort these steps.
        if matches!(result, Err(NetworkError::LoadCancelled)) {
            promise.reject_error(
                cx,
                Error::Abort(Some("Cache.addAll response was aborted".into())),
            );
            return;
        }
        let (Ok(()), Some(response)) = (result, self.response) else {
            promise.reject_error(cx, Error::Type(c"Failed to read response body".to_owned()));
            return;
        };
        if !matches!(response.status.raw_code(), 204 | 205) {
            *response.actual_response().body.lock() = ResponseBody::Done(self.body);
        }
        // Step 5.6.2 (processResponseEndOfBody): Resolve responsePromise with response.
        self.entries.lock()[self.index].response = Some(response);
        promise.resolve_native(cx, &());
    }

    /// <https://w3c.github.io/webappsec-csp/#report-violation>
    fn process_csp_violations(
        &mut self,
        cx: &mut JSContext,
        global: &GlobalScope,
        _: RequestId,
        violations: Vec<Violation>,
    ) {
        global.report_csp_violations(cx, violations, None, None);
    }
}

impl ResourceTimingListener for CacheAddAllFetch {
    /// <https://fetch.spec.whatwg.org/#finalize-and-report-timing>
    fn resource_timing_information(&self) -> (InitiatorType, ServoUrl) {
        (
            InitiatorType::Fetch,
            self.entries.lock()[self.index].request.url.url(),
        )
    }
}

#[derive(JSTraceable, MallocSizeOf)]
#[cfg_attr(crown, crown::unrooted_must_root_lint::must_root)]
struct CacheAddFulfillmentHandler(TracedPromise);

impl Callback for CacheAddFulfillmentHandler {
    /// <https://w3c.github.io/ServiceWorker/#cache-add>
    fn callback(&self, cx: &mut CurrentRealm, _: HandleValue) {
        self.0.resolve_native(cx, &());
    }
}

#[derive(JSTraceable, MallocSizeOf)]
#[cfg_attr(crown, crown::unrooted_must_root_lint::must_root)]
struct CacheAddRejectionHandler(TracedPromise);

impl Callback for CacheAddRejectionHandler {
    /// <https://webidl.spec.whatwg.org/#dfn-perform-steps-once-promise-is-settled>
    fn callback(&self, cx: &mut CurrentRealm, reason: HandleValue) {
        // Step 3.2: Otherwise, let result be a promise rejected with reason.
        let result = Promise::new_rejected(cx, &self.0.global(), reason);
        self.0.resolve_native(cx, &result);
    }
}

#[derive(JSTraceable, MallocSizeOf)]
#[cfg_attr(crown, crown::unrooted_must_root_lint::must_root)]
struct CacheAddAllFulfillmentHandler {
    result: TracedPromise,
    #[no_trace]
    handle: CacheHandle,
    #[no_trace]
    #[conditional_malloc_size_of]
    entries: PendingEntries,
}

impl Callback for CacheAddAllFulfillmentHandler {
    /// <https://w3c.github.io/ServiceWorker/#cache-addAll>
    fn callback(&self, cx: &mut CurrentRealm, _: HandleValue) {
        // Step 7.3: For each response in responses:
        let entries = self
            .entries
            .lock()
            .drain(..)
            .map(|entry| {
                (
                    entry.request,
                    entry.response.expect("All response promises fulfilled"),
                )
            })
            .collect();
        // Step 7.5: Let cacheJobPromise be a new promise.
        let cache_job = Promise::new(cx, &self.result.global());
        self.result.resolve_native(cx, &cache_job);
        let Some(callback) = Cache::response_callback(cx, &cache_job) else {
            return;
        };
        // Step 7.6: Run the following substeps in parallel:
        if self
            .handle
            .send(CacheOperation::AddAll { entries, callback })
            .is_err()
        {
            cache_job.reject_error(
                cx,
                Error::Operation(Some("Could not run the parallel steps.".to_owned())),
            );
        }
    }
}

#[derive(MallocSizeOf)]
struct PendingCachePut {
    handle: CacheHandle,
    request: Box<RequestBuilder>,
    response: Box<NetworkResponse>,
    opaque_body: Option<OpaqueResponseBody>,
}

impl PendingCachePut {
    /// <https://w3c.github.io/ServiceWorker/#cache-put>
    fn send(self, cx: &mut JSContext, promise: &RootedPromise, bytes: Option<Vec<u8>>) {
        if let Some(bytes) = bytes {
            *self.response.actual_response().body.lock() = ResponseBody::Done(bytes);
        }
        let Some(callback) = Cache::response_callback(cx, promise) else {
            return;
        };
        // Step 19.2.2: Invoke Batch Cache Operations with operations. If this throws an exception,
        // set errorData to the exception.
        if self
            .handle
            .send(CacheOperation::Put {
                request: self.request,
                response: self.response,
                opaque_body: self.opaque_body,
                callback,
            })
            .is_err()
        {
            promise.reject_error(
                cx,
                Error::Operation(Some("Could not run the parallel steps.".to_owned())),
            );
        }
    }
}

#[derive(JSTraceable, MallocSizeOf)]
#[cfg_attr(crown, crown::unrooted_must_root_lint::must_root)]
struct CachePutFulfillmentHandler {
    result: TracedPromise,
    cloned_body: Option<Dom<ReadableStream>>,
    #[no_trace]
    operation: RefCell<Option<PendingCachePut>>,
}

impl Callback for CachePutFulfillmentHandler {
    /// <https://w3c.github.io/ServiceWorker/#cache-put>
    fn callback(&self, cx: &mut CurrentRealm, _: HandleValue) {
        // Step 19.1: Let cacheJobPromise be a new promise.
        let cache_job = Promise::new(cx, &self.result.global());

        // Step 19.2: Return cacheJobPromise and run these steps in parallel:
        self.result.resolve_native(cx, &cache_job);
        let operation = self
            .operation
            .take()
            .expect("The fulfillment handler runs once");
        let Some(body) = &self.cloned_body else {
            operation.send(cx, &cache_job, None);
            return;
        };
        let reader = match body.acquire_default_reader(cx) {
            Ok(reader) => reader,
            Err(error) => {
                cache_job.reject_error(cx, error);
                return;
            },
        };
        let operation = Cell::new(Some(operation));
        let on_error = cache_job.clone();
        reader.read_all_bytes(
            cx,
            Rc::new(move |cx, bytes| {
                let operation = operation.take().expect("The cloned body is read once");
                operation.send(cx, &cache_job, Some(bytes));
            }),
            Rc::new(move |cx, reason| on_error.reject_native(cx, &reason)),
        );
    }
}

#[derive(JSTraceable, MallocSizeOf)]
#[cfg_attr(crown, crown::unrooted_must_root_lint::must_root)]
struct CacheRejectionHandler(TracedPromise);

impl Callback for CacheRejectionHandler {
    /// <https://webidl.spec.whatwg.org/#reject>
    fn callback(&self, cx: &mut CurrentRealm, reason: HandleValue) {
        // Step 1: Perform ! Call(p.[[Reject]], undefined, « r »).
        self.0.reject_native(cx, &reason);
    }
}

/// <https://w3c.github.io/ServiceWorker/#cache>
#[dom_struct]
pub(crate) struct Cache {
    reflector_: Reflector,

    /// <https://w3c.github.io/ServiceWorker/#dfn-relevant-request-response-list>
    #[no_trace]
    handle: CacheHandle,
}

impl Cache {
    /// <https://w3c.github.io/ServiceWorker/#cache-storage-open>
    pub(crate) fn new(
        cx: &mut JSContext,
        global: &GlobalScope,
        handle: CacheHandle,
    ) -> DomRoot<Cache> {
        reflect_dom_object(
            cx,
            Box::new(Self {
                reflector_: Reflector::new(),
                handle,
            }),
            global,
        )
    }

    /// <https://w3c.github.io/ServiceWorker/#cache-interface>
    fn response_callback(
        cx: &mut JSContext,
        promise: &RootedPromise,
    ) -> Option<GenericCallback<CacheOperationResponse>> {
        let task_source = promise
            .global()
            .task_manager()
            .dom_manipulation_task_source()
            .to_sendable();
        let mut trusted = Some(TrustedPromise::new(promise));
        let callback = GenericCallback::new(move |message| {
            let Some(promise) = trusted.take() else {
                return;
            };
            // <https://w3c.github.io/ServiceWorker/#cache-put>
            // Step 19.2.3: Queue a task, on cacheJobPromise’s relevant settings object’s
            // responsible event loop using the DOM manipulation task source, to perform the
            // following substeps:
            // <https://w3c.github.io/ServiceWorker/#cache-keys>
            // Step 5.4: Queue a task,
            // on promise’s relevant settings object’s responsible event loop using the DOM manipulation task source,
            // to perform the following steps:
            task_source.queue(task!(settle_cache_operation: move |cx| {
                // Note: we are inside the task.
                let promise = promise.root(cx);
                match message {
                    Ok(response) => Self::handle_response(cx, &promise, response),
                    Err(error) => promise.reject_error(cx, Error::Operation(Some(error.to_string()))),
                }
            }));
        });
        match callback {
            Ok(callback) => Some(callback),
            Err(error) => {
                promise.reject_error(cx, Error::Operation(Some(error.to_string())));
                None
            },
        }
    }

    /// <https://w3c.github.io/ServiceWorker/#cache-interface>
    fn handle_response(
        cx: &mut JSContext,
        promise: &RootedPromise,
        response: CacheOperationResponse,
    ) {
        match response {
            // <https://w3c.github.io/ServiceWorker/#cache-addAll>
            // Step 7.6.3.1: If errorData is null, resolve cacheJobPromise with undefined.
            CacheOperationResponse::AddAllResult(Ok(())) => promise.resolve_native(cx, &()),
            // Step 7.6.3.2: Else, reject cacheJobPromise with a new exception with errorData,
            // in realm.
            CacheOperationResponse::AddAllResult(Err(error)) => {
                let error = match error {
                    CacheBatchError::InvalidState => Error::InvalidState(Some(
                        "Cache.addAll cannot store duplicate requests".into(),
                    )),
                    CacheBatchError::Type => {
                        Error::Type(c"Cache.addAll requires HTTP(S) GET requests".to_owned())
                    },
                    CacheBatchError::Internal(message) => Error::Operation(Some(message)),
                };
                promise.reject_error(cx, error);
            },
            // <https://w3c.github.io/ServiceWorker/#cache-put>
            // Step 19.2.3.1: If errorData is null, resolve cacheJobPromise with undefined.
            CacheOperationResponse::PutResult(Ok(())) => promise.resolve_native(cx, &()),
            CacheOperationResponse::KeysResult(Ok(requests)) => {
                Self::resolve_keys(cx, promise, requests)
            },
            // <https://w3c.github.io/ServiceWorker/#cache-put>
            // Step 19.2.3.2: Else, reject cacheJobPromise with a new exception with errorData, in
            // realm.
            CacheOperationResponse::PutResult(Err(error)) |
            CacheOperationResponse::KeysResult(Err(error)) => {
                promise.reject_error(cx, Error::Operation(Some(error)));
            },
        }
    }

    /// <https://w3c.github.io/ServiceWorker/#cache-keys>
    fn resolve_keys(cx: &mut JSContext, promise: &RootedPromise, requests: Vec<RequestBuilder>) {
        let global = promise.global();
        let mut realm = enter_auto_realm(cx, &*global);
        let cx = &mut realm.current_realm();

        // Step 5.4.1: Let requestList be a list.
        // Step 5.4.2: For each request of requests:
        // Step 5.4.2.1: Add a new Request object associated with request
        // and a new associated Headers object whose guard is "immutable" to requestList.
        let request_list: Vec<_> = requests
            .into_iter()
            .map(|request| Request::from_cache(cx, &global, request))
            .collect();

        // Step 5.4.3: Resolve promise with a frozen array created from requestList, in realm.
        rooted!(&in(cx) let mut array: JSVal);
        to_frozen_array(cx, &request_list, array.handle_mut());
        promise.resolve(cx, array.handle());
    }
}

impl CacheMethods<crate::DomTypeHolder> for Cache {
    /// <https://w3c.github.io/ServiceWorker/#cache-add>
    fn Add(&self, cx: &mut JSContext, request: RequestOrUSVString) -> RootedPromise {
        // Step 1: Let requests be an array containing only request.
        let requests = vec![request];

        // Step 2: Let responseArrayPromise be the result of running the algorithm specified in
        // addAll(requests) passing requests as the argument.
        let response_array_promise = self.AddAll(cx, requests);

        // Step 3: Return the result of reacting to responseArrayPromise with a fulfillment
        // handler that returns undefined.
        let global = self.global();
        let mut realm = enter_auto_realm(cx, &*global);
        let cx = &mut realm.current_realm();
        let promise = Promise::new_in_realm(cx);
        let handler = PromiseNativeHandler::new(
            cx,
            &global,
            Some(Box::new(CacheAddFulfillmentHandler(promise.to_traced()))),
            Some(Box::new(CacheAddRejectionHandler(promise.to_traced()))),
        );
        response_array_promise.append_native_handler(cx, &handler);
        promise
    }

    /// <https://w3c.github.io/ServiceWorker/#cache-addAll>
    fn AddAll(&self, cx: &mut JSContext, requests: Vec<RequestOrUSVString>) -> RootedPromise {
        let global = self.global();
        let promise = Promise::new(cx, &global);
        // Step 1: Let responsePromises be an empty list.
        let mut response_promises = Vec::with_capacity(requests.len());
        // Step 2: Let requestList be an empty list.
        let entries = Arc::new(Mutex::new(Vec::with_capacity(requests.len())));

        // Step 3: For each request whose type is Request in requests:
        for request in &requests {
            let RequestOrUSVString::Request(request) = request else {
                continue;
            };
            let r = request.request();
            // Step 3.2: If r’s url’s scheme is not one of "http" and "https", or r’s method is
            // not `GET`, return a promise rejected with a TypeError.
            if !matches!(r.url().scheme(), "http" | "https") || r.method != Method::GET {
                promise.reject_error(
                    cx,
                    Error::Type(c"Cache.addAll requires HTTP(S) GET requests".to_owned()),
                );
                return promise;
            }
        }

        // Step 5: For each request in requests:
        for (index, input) in requests.into_iter().enumerate() {
            // Step 5.1: Let r be the associated request of the result of invoking the initial value
            // of Request as constructor with request as its argument. If this throws an exception,
            // return a promise rejected with that exception.
            let request =
                match Request::constructor(cx, &global, None, input, &RequestInit::empty(), None) {
                    Ok(request) => request,
                    Err(error) => {
                        promise.reject_error(cx, error);
                        return promise;
                    },
                };
            let mut r = request.for_cache(cx);
            // Step 5.2: If r’s url’s scheme is not one of "http" and "https", then:
            if !matches!(r.url.scheme(), "http" | "https") {
                abort_fetches(&global, &entries);
                promise.reject_error(
                    cx,
                    Error::Type(c"Cache.addAll requires an HTTP(S) URL".to_owned()),
                );
                return promise;
            }
            // Step 5.3: If r’s client’s global object is a ServiceWorkerGlobalScope object, set
            // request’s service-workers mode to "none".
            if global.is::<ServiceWorkerGlobalScope>() {
                r.service_workers_mode = ServiceWorkersMode::None;
            }
            // Step 5.4: Add r to requestList.
            entries.lock().push(PendingCacheEntry {
                request: r.clone(),
                response: None,
            });
            // Step 5.5: Let responsePromise be a new promise.
            let response_promise = Promise::new(cx, &global);
            response_promise.set_promise_is_handled(cx);
            let signal = request.Signal();
            if signal.aborted() {
                response_promise.reject_error(
                    cx,
                    Error::Abort(Some("Cache.addAll request was already aborted".into())),
                );
            } else {
                signal.add(&AbortAlgorithm::CacheAddAll(
                    r.id,
                    response_promise.to_traced(),
                ));
                r.retain_response_for_cache = true;
                // Step 5.6: Run the following substeps in parallel:
                global.fetch(
                    r.client(global.request_client(None)),
                    CacheAddAllFetch {
                        entries: entries.clone(),
                        index,
                        promise: Some(TrustedPromise::new(&response_promise)),
                        signal: Trusted::new(&*signal),
                        response: None,
                        body: Vec::new(),
                    },
                    global.task_manager().networking_task_source().to_sendable(),
                );
            }
            // Step 5.7: Add responsePromise to responsePromises.
            response_promises.push(response_promise);
        }

        let mut realm = enter_auto_realm(cx, &*global);
        let cx = &mut realm.current_realm();
        // Step 6: Let p be the result of getting a promise to wait for all of responsePromises.
        let all = wait_for_all_promise(cx, &global, response_promises);
        // Step 7: Return the result of reacting to p with a fulfillment handler that, when called
        // with argument responses, performs the following substeps:
        let handler = PromiseNativeHandler::new(
            cx,
            &global,
            Some(Box::new(CacheAddAllFulfillmentHandler {
                result: promise.to_traced(),
                handle: self.handle.clone(),
                entries,
            })),
            Some(Box::new(CacheAddRejectionHandler(promise.to_traced()))),
        );
        all.append_native_handler(cx, &handler);
        promise
    }

    /// <https://w3c.github.io/ServiceWorker/#cache-put>
    fn Put(
        &self,
        cx: &mut JSContext,
        request: RequestOrUSVString,
        response: &Response,
    ) -> RootedPromise {
        // Step 18: Let realm be this’s relevant realm.
        let global = self.global();
        let promise = Promise::new(cx, &global);

        // Step 1: Let innerRequest be null.
        let request = match request {
            // Step 2: If request is a Request object, then set innerRequest to request’s request.
            RequestOrUSVString::Request(request) => request,
            // Step 3: Else:
            input => {
                // Step 3.1: Let requestObj be the result of invoking Request’s constructor with
                // request as its argument. If this throws an exception, return a promise rejected
                // with exception.
                match Request::constructor(cx, &global, None, input, &RequestInit::empty(), None) {
                    // Step 3.2: Set innerRequest to requestObj’s request.
                    Ok(request) => request,
                    Err(error) => {
                        promise.reject_error(cx, error);
                        return promise;
                    },
                }
            },
        };
        // Step 4: If innerRequest’s url’s scheme is not one of "http" and "https", or
        // innerRequest’s method is not `GET`, return a promise rejected with a TypeError.
        if !matches!(request.request().url().scheme(), "http" | "https") ||
            request.request().method != Method::GET
        {
            promise.reject_error(
                cx,
                Error::Type(c"Cache.put requires an HTTP(S) GET request".to_owned()),
            );
            return promise;
        }
        // Step 5: Let innerResponse be response’s response.
        // Step 6: If innerResponse’s status is 206, return a promise rejected with a TypeError.
        if response.Status() == 206 {
            promise.reject_error(
                cx,
                Error::Type(c"Cannot cache a partial response".to_owned()),
            );
            return promise;
        }
        // Step 7: If innerResponse’s header list contains a header named `Vary`, then:
        // Step 7.1: Let fieldValues be the list containing the items corresponding to the Vary
        // header’s field-values.
        // Step 7.2: For each fieldValue in fieldValues:
        // Step 7.2.1: If fieldValue matches "*", return a promise rejected with a TypeError.
        if get_decode_and_split_header_name("vary", &response.Headers(cx).get_headers_list())
            .is_some_and(|fields| fields.iter().any(|field| field == "*"))
        {
            promise.reject_error(
                cx,
                Error::Type(c"Cannot cache a response with Vary: *".to_owned()),
            );
            return promise;
        }
        // Step 8: If innerResponse’s body is disturbed or locked, return a promise rejected with a
        // TypeError.
        if response.is_unusable() {
            promise.reject_error(
                cx,
                Error::Type(c"Response body is disturbed or locked".to_owned()),
            );
            return promise;
        }

        // Step 9: Let clonedResponse be a clone of innerResponse.
        let (snapshot, cloned_body, opaque_body) = match response.for_cache(cx) {
            Ok(snapshot) => snapshot,
            Err(error) => {
                promise.reject_error(cx, error);
                return promise;
            },
        };
        // Step 11: If innerResponse’s body is non-null, run these substeps:
        // Step 11.1: Let stream be innerResponse’s body’s stream.
        let body_read = if let Some(stream) = response.body() {
            // Step 11.2: Let reader be the result of getting a reader for stream.
            let reader = match stream.acquire_default_reader(cx) {
                Ok(reader) => reader,
                Err(error) => {
                    promise.reject_error(cx, error);
                    return promise;
                },
            };
            let body_read = Promise::new(cx, &global);
            let on_success = body_read.clone();
            let on_error = body_read.clone();
            // Step 11.3: Set bodyReadPromise to the result of reading all bytes from reader.
            reader.read_all_bytes(
                cx,
                Rc::new(move |cx, _| on_success.resolve_native(cx, &())),
                Rc::new(move |cx, reason| on_error.reject_native(cx, &reason)),
            );
            body_read
        } else {
            // TODO: Read the internal response body for opaque responses.
            // <https://github.com/w3c/ServiceWorker/issues/1617>
            // Step 10: Let bodyReadPromise be a promise resolved with undefined.
            Promise::new_resolved(cx, &global, ())
        };

        // Step 13: Let operation be a cache batch operation.
        // Step 14: Set operation’s type to "put".
        let operation = PendingCachePut {
            handle: self.handle.clone(),
            // Step 15: Set operation’s request to innerRequest.
            request: Box::new(request.for_cache(cx)),
            // Step 16: Set operation’s response to clonedResponse.
            response: Box::new(snapshot),
            opaque_body,
        };

        let handler = PromiseNativeHandler::new(
            cx,
            &global,
            Some(Box::new(CachePutFulfillmentHandler {
                // Step 12: Let operations be an empty list.
                // Step 17: Append operation to operations.
                operation: RefCell::new(Some(operation)),
                cloned_body: cloned_body.as_deref().map(Dom::from_ref),
                result: promise.to_traced(),
            })),
            Some(Box::new(CacheRejectionHandler(promise.to_traced()))),
        );
        let mut realm = enter_auto_realm(cx, &*global);
        // Step 19: Return the result of the fulfillment of bodyReadPromise:
        body_read.append_native_handler(&mut realm.current_realm(), &handler);
        promise
    }

    /// <https://w3c.github.io/ServiceWorker/#dom-cache-keys>
    fn Keys(
        &self,
        cx: &mut JSContext,
        request: Option<RequestOrUSVString>,
        options: &CacheQueryOptions,
    ) -> RootedPromise {
        // Step 3: Let realm be this’s relevant realm.
        // Note: the global is used as the realm; step re-ordered to make it available in Step 2.
        let global = self.global();

        // Step 4: Let promise be a new promise.
        // Note: step re-ordered to make it available in Step 2.
        let promise = Promise::new(cx, &global);

        // Step 1: Let r be null.
        // Step 2: If the optional argument request is not omitted, then:
        let request = match request {
            None => None,
            // Step 2.1: If request is a Request object, then:
            Some(RequestOrUSVString::Request(request)) => {
                // Step 2.1.1: Set r to request’s request.
                // Step 2.1.2: If r’s method is not `GET` and options.ignoreMethod is false, return
                // a promise resolved with an empty array.
                if request.request().method != Method::GET && !options.ignoreMethod {
                    Self::resolve_keys(cx, &promise, Vec::new());
                    return promise;
                }
                Some(request.for_cache(cx))
            },
            // Step 2.2: Else if request is a string, then:
            Some(input) => {
                // Step 2.2.1: Set r to the associated request of the result of
                // invoking the initial value of Request as
                // constructor with request as its argument.
                match Request::constructor(cx, &global, None, input, &RequestInit::empty(), None) {
                    Ok(request) => Some(request.for_cache(cx)),
                    Err(error) => {
                        // If this throws an exception, return a promise rejected with that exception.
                        promise.reject_error(cx, error);
                        return promise;
                    },
                }
            },
        };

        // Step 5: Run these substeps in parallel:
        let Some(callback) = Self::response_callback(cx, &promise) else {
            return promise;
        };
        if self
            .handle
            .send(CacheOperation::Keys {
                request: request.map(Box::new),
                options: StorageQueryOptions {
                    ignore_method: options.ignoreMethod,
                    ignore_search: options.ignoreSearch,
                    ignore_vary: options.ignoreVary,
                },
                callback,
            })
            .is_err()
        {
            promise.reject_error(
                cx,
                Error::Operation(Some("Could not run the parallel steps.".to_string())),
            );
        }

        // Step 6: Return promise.
        promise
    }
}
