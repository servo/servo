/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use dom_struct::dom_struct;
use http::Method;
use js::context::JSContext;
use js::jsval::JSVal;
use net_traits::request::RequestBuilder;
use script_bindings::reflector::{Reflector, reflect_dom_object};
use script_bindings::root::DomRoot;
use servo_base::generic_channel::GenericCallback;
use storage_traits::cache_storage::{
    CacheHandle, CacheOperation, CacheOperationResponse, CacheQueryOptions as StorageQueryOptions,
};

use crate::dom::bindings::codegen::Bindings::CacheBinding::CacheMethods;
use crate::dom::bindings::codegen::Bindings::RequestBinding::RequestInit;
use crate::dom::bindings::codegen::GenericBindings::CacheBinding::CacheQueryOptions;
use crate::dom::bindings::codegen::UnionTypes::RequestOrUSVString;
use crate::dom::bindings::error::Error;
use crate::dom::bindings::refcounted::TrustedPromise;
use crate::dom::bindings::reflector::DomGlobal;
use crate::dom::bindings::utils::to_frozen_array;
use crate::dom::fetch::request::Request;
use crate::dom::globalscope::GlobalScope;
use crate::dom::{Promise, RootedPromise};
use crate::realms::enter_auto_realm;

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

    /// <https://w3c.github.io/ServiceWorker/#cache-keys>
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

    /// <https://w3c.github.io/ServiceWorker/#cache-keys>
    fn handle_response(
        cx: &mut JSContext,
        promise: &RootedPromise,
        response: CacheOperationResponse,
    ) {
        match response {
            CacheOperationResponse::KeysResult(Ok(requests)) => {
                Self::resolve_keys(cx, promise, requests)
            },
            CacheOperationResponse::KeysResult(Err(error)) => {
                // <https://webidl.spec.whatwg.org/#reject>
                // Step 1: Perform ! Call(p.[[Reject]], undefined, « r »).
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
