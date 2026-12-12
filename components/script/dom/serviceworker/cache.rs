/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::cell::Cell;
use std::rc::Rc;

use dom_struct::dom_struct;
use http::Method;
use js::context::JSContext;
use js::jsval::JSVal;
use js::realm::CurrentRealm;
use js::rust::HandleValue;
use js::rust::wrappers2::{GetArrayLength, IsArrayObject, JS_GetElement};
use net_traits::fetch::headers::get_decode_and_split_header_name;
use net_traits::request::RequestBuilder;
use net_traits::response::{OpaqueResponseBody, Response as NetworkResponse, ResponseBody};
use script_bindings::reflector::{Reflector, reflect_dom_object};
use script_bindings::root::{Dom, DomRoot};
use servo_base::generic_channel::GenericCallback;
use storage_traits::cache_storage::{
    CacheHandle, CacheMatchError, CacheOperation, CacheOperationResponse,
    CacheQueryOptions as StorageQueryOptions, CachedResponse,
};

use crate::dom::bindings::codegen::Bindings::CacheBinding::CacheMethods;
use crate::dom::bindings::codegen::Bindings::RequestBinding::RequestInit;
use crate::dom::bindings::codegen::Bindings::ResponseBinding::ResponseMethods;
use crate::dom::bindings::codegen::GenericBindings::CacheBinding::CacheQueryOptions;
use crate::dom::bindings::codegen::UnionTypes::RequestOrUSVString;
use crate::dom::bindings::error::{Error, ErrorToJsval};
use crate::dom::bindings::refcounted::{Trusted, TrustedPromise};
use crate::dom::bindings::reflector::DomGlobal;
use crate::dom::bindings::utils::to_frozen_array;
use crate::dom::fetch::request::Request;
use crate::dom::fetch::response::Response;
use crate::dom::globalscope::GlobalScope;
use crate::dom::promisenativehandler::{Callback, PromiseNativeHandler};
use crate::dom::readablestream::ReadableStream;
use crate::dom::{Promise, RootedPromise, TracedPromise};
use crate::fetch::body::BodyMixin;
use crate::realms::enter_auto_realm;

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
        let Some(callback) = Cache::response_callback(cx, promise, None) else {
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
    #[ignore_malloc_size_of = "IPC message"]
    operation: Cell<Option<PendingCachePut>>,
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
struct CacheMatchFulfillmentHandler(TracedPromise);

impl Callback for CacheMatchFulfillmentHandler {
    /// <https://w3c.github.io/ServiceWorker/#cache-match>
    #[expect(unsafe_code)]
    fn callback(&self, cx: &mut CurrentRealm, responses: HandleValue) {
        // Step 2.4: Else if p resolves with an array, responses, then:
        let mut is_array = false;
        if !unsafe { IsArrayObject(cx, responses, &mut is_array) } {
            self.0.reject_error(cx, Error::JSFailed);
            return;
        }
        if !is_array {
            return;
        }
        rooted!(&in(cx) let array = responses.to_object());
        let mut length = 0;
        if !unsafe { GetArrayLength(cx, array.handle(), &mut length) } {
            self.0.reject_error(cx, Error::JSFailed);
            return;
        }
        // Step 2.4.1: If responses is an empty array, then:
        if length == 0 {
            // Step 2.4.1.1: Resolve promise with undefined.
            self.0.resolve_native(cx, &());
            return;
        }
        // Step 2.4.2: Else:
        rooted!(&in(cx) let mut first: JSVal);
        if !unsafe { JS_GetElement(cx, array.handle(), 0, first.handle_mut()) } {
            self.0.reject_error(cx, Error::JSFailed);
            return;
        }
        // Step 2.4.2.1: Resolve promise with the first element of responses.
        self.0.resolve_native(cx, &first.handle());
    }
}

#[derive(JSTraceable, MallocSizeOf)]
#[cfg_attr(crown, crown::unrooted_must_root_lint::must_root)]
struct CachePutRejectionHandler(TracedPromise);

impl Callback for CachePutRejectionHandler {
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
    /// <https://webidl.spec.whatwg.org/#new>
    pub(crate) fn new(
        cx: &mut JSContext,
        global: &GlobalScope,
        handle: CacheHandle,
    ) -> DomRoot<Cache> {
        // Step 1: Return the result of internally creating a new object implementing interface,
        // with realm and undefined.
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
        match_realm: Option<&GlobalScope>,
    ) -> Option<GenericCallback<CacheOperationResponse>> {
        let task_source = promise
            .global()
            .task_manager()
            .dom_manipulation_task_source()
            .to_sendable();
        let mut trusted = Some((TrustedPromise::new(promise), match_realm.map(Trusted::new)));
        let callback = GenericCallback::new(move |message| {
            let Some((promise, match_realm)) = trusted.take() else {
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
            // <https://w3c.github.io/ServiceWorker/#cache-matchall>
            // Step 5.5: Queue a task, on promise’s relevant settings object’s responsible event
            // loop using the DOM manipulation task source, to perform the following steps:
            task_source.queue(task!(settle_cache_operation: move |cx| {
                let promise = promise.root(cx);
                match message {
                    Ok(response) => Self::handle_response(cx, &promise, response, match_realm),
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
        match_realm: Option<Trusted<GlobalScope>>,
    ) {
        match response {
            CacheOperationResponse::MatchResult(Ok(cached)) => {
                let global = match_realm.map_or_else(|| promise.global(), |realm| realm.root());
                Self::resolve_match_responses(cx, &global, promise, cached);
            },
            CacheOperationResponse::MatchResult(Err(
                CacheMatchError::CrossOriginResourcePolicy,
            )) => {
                promise.reject_error(
                    cx,
                    Error::Type(
                        c"Cross-Origin-Resource-Policy blocked the cached response".to_owned(),
                    ),
                );
            },
            // <https://w3c.github.io/ServiceWorker/#cache-put>
            // Step 19.2.3.1: If errorData is null, resolve cacheJobPromise with undefined.
            CacheOperationResponse::PutResult(Ok(())) => promise.resolve_native(cx, &()),
            // <https://w3c.github.io/ServiceWorker/#cache-put>
            // Step 19.2.3.2: Else, reject cacheJobPromise with a new exception with errorData, in
            // realm.
            CacheOperationResponse::PutResult(Err(error)) => {
                promise.reject_error(cx, Error::Operation(Some(error)));
            },
            CacheOperationResponse::KeysResult(Ok(requests)) => {
                Self::resolve_keys(cx, promise, requests)
            },
            CacheOperationResponse::MatchResult(Err(CacheMatchError::Storage(error))) |
            CacheOperationResponse::KeysResult(Err(error)) => {
                promise.reject_error(cx, Error::Operation(Some(error)));
            },
        }
    }

    /// <https://w3c.github.io/ServiceWorker/#cache-matchall>
    fn resolve_match_responses(
        cx: &mut JSContext,
        global: &GlobalScope,
        promise: &RootedPromise,
        cached_responses: Vec<CachedResponse>,
    ) {
        let mut realm = enter_auto_realm(cx, global);
        let cx = &mut realm.current_realm();
        // Step 5.5.1: Let responseList be a list.
        let mut responses = Vec::with_capacity(cached_responses.len());
        // Step 5.5.2: For each response of responses:
        for cached in cached_responses {
            // Step 5.5.2.1: Add a new Response object associated with response and a new Headers
            // object whose guard is "immutable" to responseList.
            match Response::from_cache(cx, global, *cached.response, cached.opaque_body) {
                Ok(response) => responses.push(response),
                Err(error) => {
                    promise.reject_error(cx, error);
                    return;
                },
            }
        }
        // Step 5.5.3: Resolve promise with a frozen array created from responseList, in realm.
        rooted!(&in(cx) let mut array: JSVal);
        to_frozen_array(cx, &responses, array.handle_mut());
        promise.resolve_native(cx, &array.handle());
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
    /// <https://w3c.github.io/ServiceWorker/#cache-match>
    fn Match(
        &self,
        cx: &mut CurrentRealm,
        request: RequestOrUSVString,
        options: &CacheQueryOptions,
    ) -> RootedPromise {
        // Step 1: Let promise be a new promise.
        let promise = Promise::new_in_realm(cx);

        // Step 2: Run these substeps in parallel:
        // Step 2.1: Let p be the result of running the algorithm specified in matchAll(request,
        // options) method with request and options.
        let p = self.MatchAll(cx, Some(request), options);
        // Step 2.2: Wait until p settles.
        // Step 2.3: If p rejects with an exception, then:
        // Step 2.3.1: Reject promise with that exception.
        let handler = PromiseNativeHandler::new(
            cx,
            &promise.global(),
            Some(Box::new(CacheMatchFulfillmentHandler(promise.to_traced()))),
            Some(Box::new(CachePutRejectionHandler(promise.to_traced()))),
        );
        p.append_native_handler(cx, &handler);

        // Step 3: Return promise.
        promise
    }

    /// <https://w3c.github.io/ServiceWorker/#cache-matchall>
    fn MatchAll(
        &self,
        cx: &mut CurrentRealm,
        request: Option<RequestOrUSVString>,
        options: &CacheQueryOptions,
    ) -> RootedPromise {
        let settings = GlobalScope::from_current_realm(cx);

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
                    return Promise::new_resolved(cx, &settings, Vec::<DomRoot<Response>>::new());
                }
                Some(request)
            },
            // Step 2.2: Else if request is a string, then:
            Some(input) => {
                // Step 2.2.1: Set r to the associated request of the result of invoking the initial
                // value of Request as constructor with request as its argument. If this throws an
                // exception, return a promise rejected with that exception.
                match Request::constructor(cx, &settings, None, input, &RequestInit::empty(), None)
                {
                    Ok(request) => Some(request),
                    Err(error) => {
                        rooted!(&in(cx) let mut reason: JSVal);
                        error.to_jsval(cx, &settings, reason.handle_mut());
                        return Promise::new_rejected(cx, &settings, reason.handle());
                    },
                }
            },
        };

        // Step 3: Let realm be this’s relevant realm.
        let global = self.global();
        // Step 4: Let promise be a new promise.
        let promise = Promise::new_in_realm(cx);
        // Step 5: Run these substeps in parallel:
        let Some(callback) = Self::response_callback(cx, &promise, Some(&global)) else {
            return promise;
        };
        if self
            .handle
            .send(CacheOperation::Match {
                request: request.map(|request| Box::new(request.for_cache(cx))),
                options: StorageQueryOptions {
                    ignore_method: options.ignoreMethod,
                    ignore_search: options.ignoreSearch,
                    ignore_vary: options.ignoreVary,
                },
                origin: settings.origin().immutable().clone(),
                client: Box::new(settings.request_client(None)),
                callback,
            })
            .is_err()
        {
            promise.reject_error(
                cx,
                Error::Operation(Some("Could not run the parallel steps.".to_owned())),
            );
        }

        // Step 6: Return promise.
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
                operation: Cell::new(Some(operation)),
                cloned_body: cloned_body.as_deref().map(Dom::from_ref),
                result: promise.to_traced(),
            })),
            Some(Box::new(CachePutRejectionHandler(promise.to_traced()))),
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
        let Some(callback) = Self::response_callback(cx, &promise, None) else {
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
