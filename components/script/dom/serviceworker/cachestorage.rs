/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

use dom_struct::dom_struct;
use js::context::JSContext;
use js::realm::CurrentRealm;
use js::rust::HandleValue;
use script_bindings::reflector::{Reflector, reflect_dom_object};
use script_bindings::root::{Dom, DomRoot};
use servo_base::generic_channel::{GenericCallback, GenericSend};
use servo_url::ImmutableOrigin;
use storage_traits::cache_storage::{
    CacheHandle, CacheHandles, CacheStorageThreadMessage, CacheStorageThreadResponse,
};
use storage_traits::client_storage::{StorageIdentifier, StorageProxyMap, StorageType};

use crate::dom::bindings::codegen::Bindings::CacheBinding::CacheMethods;
use crate::dom::bindings::codegen::Bindings::CacheStorageBinding::CacheStorageMethods;
use crate::dom::bindings::codegen::GenericBindings::CacheBinding::CacheQueryOptions;
use crate::dom::bindings::codegen::GenericBindings::CacheStorageBinding::MultiCacheQueryOptions;
use crate::dom::bindings::codegen::UnionTypes::RequestOrUSVString;
use crate::dom::bindings::error::Error;
use crate::dom::bindings::refcounted::{Trusted, TrustedPromise};
use crate::dom::bindings::reflector::DomGlobal;
use crate::dom::bindings::str::{DOMString, USVString};
use crate::dom::fetch::request::Request;
use crate::dom::globalscope::GlobalScope;
use crate::dom::promisenativehandler::{Callback, PromiseNativeHandler};
use crate::dom::serviceworker::cache::Cache;
use crate::dom::{Promise, RootedPromise, TracedPromise};
use crate::realms::enter_auto_realm;

#[derive(JSTraceable, MallocSizeOf)]
enum MatchRequest {
    Request(Trusted<Request>),
    USVString(USVString),
}

impl MatchRequest {
    /// <https://w3c.github.io/ServiceWorker/#cache-storage-match>
    fn match_cache(
        &self,
        cx: &mut CurrentRealm,
        global: &GlobalScope,
        handle: CacheHandle,
        options: &CacheQueryOptions,
    ) -> RootedPromise {
        let request = match self {
            Self::Request(request) => RequestOrUSVString::Request(request.root()),
            Self::USVString(url) => RequestOrUSVString::USVString(url.clone()),
        };
        Cache::new(cx, global, handle).Match(cx, request, options)
    }
}

#[derive(JSTraceable, MallocSizeOf)]
#[cfg_attr(crown, crown::unrooted_must_root_lint::must_root)]
struct CacheStorageMatchFulfillmentHandler {
    result: TracedPromise,
    global: Dom<GlobalScope>,
    #[no_trace]
    handle: CacheHandle,
    #[conditional_malloc_size_of]
    request: Rc<MatchRequest>,
    options: CacheQueryOptions,
}

impl Callback for CacheStorageMatchFulfillmentHandler {
    /// <https://w3c.github.io/ServiceWorker/#cache-storage-match>
    fn callback(&self, cx: &mut CurrentRealm, response: HandleValue) {
        // Step 2.2.1.1: If response is not undefined, return response.
        if !response.get().is_undefined() {
            self.result.resolve_native(cx, &response);
            return;
        }
        // Step 2.2.1.2: Return the result of running the algorithm specified in match(request,
        // options) method of Cache interface with request and options as the arguments (providing
        // cache as thisArgument to the \[[Call]] internal method of match(request, options).)
        let result = self
            .request
            .match_cache(cx, &self.global, self.handle.clone(), &self.options);
        self.result.resolve_native(cx, &result);
    }
}

#[derive(JSTraceable, MallocSizeOf)]
#[cfg_attr(crown, crown::unrooted_must_root_lint::must_root)]
struct CacheStorageMatchRejectionHandler(TracedPromise);

impl Callback for CacheStorageMatchRejectionHandler {
    /// <https://webidl.spec.whatwg.org/#dfn-perform-steps-once-promise-is-settled>
    fn callback(&self, cx: &mut CurrentRealm, reason: HandleValue) {
        // Step 3.2: Otherwise, let result be a promise rejected with reason.
        let result = Promise::new_rejected(cx, &self.0.global(), reason);
        self.0.resolve_native(cx, &result);
    }
}

/// <https://w3c.github.io/ServiceWorker/#cachestorage>
#[dom_struct]
pub(crate) struct CacheStorage {
    reflector_: Reflector,

    #[no_trace]
    callback: RefCell<Option<GenericCallback<CacheStorageThreadResponse>>>,

    // Dequeue of pending promises for backend operations.
    pending_promises: RefCell<VecDeque<TracedPromise>>,
}

impl CacheStorage {
    fn new_inherited() -> CacheStorage {
        CacheStorage {
            reflector_: Reflector::new(),
            callback: Default::default(),
            pending_promises: Default::default(),
        }
    }

    pub(crate) fn new(cx: &mut JSContext, global: &GlobalScope) -> DomRoot<CacheStorage> {
        reflect_dom_object(cx, Box::new(CacheStorage::new_inherited()), global)
    }

    /// <https://w3c.github.io/ServiceWorker/#cache-storage-match>
    fn caches_for_match(&self) -> Result<CacheHandles, String> {
        let global = self.global();
        let (callback, receiver) = GenericCallback::new_blocking().map_err(|e| e.to_string())?;
        global
            .storage_threads()
            .send(CacheStorageThreadMessage::CachesForMatch {
                origin: global.origin().immutable().clone(),
                cache_name: None,
                callback,
            })
            .map_err(|e| e.to_string())?;
        receiver.recv().map_err(|e| e.to_string())?
    }

    /// Setup the callback to the backend service, if this hasn't been done already.
    fn get_or_setup_callback(&self) -> GenericCallback<CacheStorageThreadResponse> {
        if let Some(cb) = self.callback.borrow().as_ref() {
            return cb.clone();
        }

        let global = self.global();
        let response_listener = Trusted::new(self);

        let task_source = global
            .task_manager()
            .dom_manipulation_task_source()
            .to_sendable();
        let callback = GenericCallback::new(move |message| {
            let response_listener = response_listener.clone();
            let response = match message {
                Ok(inner) => Some(inner),
                Err(err) => {
                    error!("Error in CacheStorage callback {:?}.", err);
                    None
                },
            };
            task_source.queue(task!(set_request_result_to_database: move |cx| {
                let cache_storage = response_listener.root();
                cache_storage.handle_response(cx, response)
            }));
        })
        .expect("Could not create CacheStorage callback");

        *self.callback.borrow_mut() = Some(callback.clone());

        callback
    }

    /// <https://w3c.github.io/ServiceWorker/#cachestorage-interface>
    fn handle_response(&self, cx: &mut JSContext, response: Option<CacheStorageThreadResponse>) {
        let response = match response {
            Some(response) => response,
            None => {
                let Some(promise) = self
                    .pending_promises
                    .borrow_mut()
                    .pop_front()
                    .map(|promise| promise.root(cx))
                else {
                    error!("No pending promise for CacheStorage response.");
                    return;
                };
                promise.reject_error(
                    cx,
                    Error::Operation(Some("No response from CacheStorage backend.".to_string())),
                );
                return;
            },
        };
        match response {
            // <https://w3c.github.io/ServiceWorker/#cache-storage-has>
            // the steps resolving the promise with the result.
            // Note: spec forgets to queue a task see <https://github.com/w3c/ServiceWorker/issues/1831>
            CacheStorageThreadResponse::HasCacheResult(result) => {
                let Some(promise) = self
                    .pending_promises
                    .borrow_mut()
                    .pop_front()
                    .map(|promise| promise.root(cx))
                else {
                    debug_assert!(false, "No pending promise for HasCacheResult response.");
                    return;
                };
                let Ok(has_cache) = result else {
                    promise.reject_error(
                        cx,
                        Error::Operation(Some(
                            result
                                .err()
                                .unwrap_or_else(|| "HasCacheResult error".to_string()),
                        )),
                    );
                    return;
                };
                // Step 2.1:For each key → value of the relevant name to cache map:
                // Step 2.1.1: If cacheName matches key, resolve promise with true and abort these steps.
                // Step 2.2: Resolve promise with false.
                // Note: promise resolved with the result obtained in parallel.
                promise.resolve_native(cx, &has_cache);
            },
            // <https://w3c.github.io/ServiceWorker/#cache-storage-open>
            // the steps resolving the promise with the result.
            CacheStorageThreadResponse::OpenCacheResult(result) => {
                let Some(promise) = self
                    .pending_promises
                    .borrow_mut()
                    .pop_front()
                    .map(|promise| promise.root(cx))
                else {
                    debug_assert!(false, "No pending promise for OpenCacheResult response.");
                    return;
                };
                let handle = match result {
                    Ok(handle) => handle,
                    Err(error) => {
                        promise.reject_error(cx, Error::Operation(Some(error)));
                        return;
                    },
                };
                let global = promise.global();
                let mut realm = enter_auto_realm(cx, &*global);
                let cx = &mut realm.current_realm();
                let cache = Cache::new(cx, &global, handle);
                // Step 2.1.1.1: Resolve promise with a new Cache object that represents value.
                // Step 2.4: Resolve promise with a new Cache object that represents cache.
                promise.resolve_native(cx, &cache);
            },
            // <https://w3c.github.io/ServiceWorker/#dom-cachestorage-delete>
            CacheStorageThreadResponse::DeleteCacheResult(result) => {
                let Some(promise) = self
                    .pending_promises
                    .borrow_mut()
                    .pop_front()
                    .map(|promise| promise.root(cx))
                else {
                    debug_assert!(false, "No pending promise for DeleteCacheResult response.");
                    return;
                };
                let Ok(deleted) = result else {
                    promise.reject_error(
                        cx,
                        Error::Operation(Some(
                            result
                                .err()
                                .unwrap_or_else(|| "DeleteCacheResult error".to_string()),
                        )),
                    );
                    return;
                };
                // Step 2.1.1: Return false.
                // Step 2.3.2: Resolve cacheJobPromise with true.
                promise.resolve_native(cx, &deleted);
            },
            // <https://w3c.github.io/ServiceWorker/#cache-storage-keys>
            CacheStorageThreadResponse::CacheNames(cache_keys) => {
                let Some(promise) = self
                    .pending_promises
                    .borrow_mut()
                    .pop_front()
                    .map(|promise| promise.root(cx))
                else {
                    debug_assert!(false, "No pending promise for CacheNames response.");
                    return;
                };
                // Step 2.2: Resolve promise with cacheKeys.
                promise.resolve_native(cx, &cache_keys);
            },
        }
    }
}

/// <https://w3c.github.io/ServiceWorker/#relevant-name-to-cache-map>
fn relevant_name_to_cache_map(
    global: &GlobalScope,
    origin: ImmutableOrigin,
) -> Result<StorageProxyMap, Error> {
    // The relevant name to cache map for a CacheStorage object
    // is the name to cache map associated with the result of
    // running obtain a local storage bottle map with
    // the object’s relevant settings object and "caches".
    let handle = global.storage_threads().client_storage_handle();
    let message = handle
        .obtain_a_storage_bottle_map(
            StorageType::Local,
            global.webview_id(),
            StorageIdentifier::Caches,
            origin,
        )
        .recv();
    let Ok(response) = message else {
        return Err(Error::Operation(Some(
            "Could not obtain a local storage bottle map.".to_string(),
        )));
    };
    let Ok(proxy_map) = response else {
        return Err(Error::Operation(Some(
            "Could not obtain a local storage bottle map.".to_string(),
        )));
    };
    Ok(proxy_map)
}

impl CacheStorageMethods<crate::DomTypeHolder> for CacheStorage {
    /// <https://w3c.github.io/ServiceWorker/#cache-storage-match>
    fn Match(
        &self,
        cx: &mut CurrentRealm,
        request: RequestOrUSVString,
        options: &MultiCacheQueryOptions,
    ) -> RootedPromise {
        let request = match request {
            RequestOrUSVString::Request(request) => MatchRequest::Request(Trusted::new(&*request)),
            RequestOrUSVString::USVString(url) => MatchRequest::USVString(url),
        };
        let global = self.global();

        // Step 1: If options["cacheName"] exists, then:
        if let Some(cache_name) = &options.cacheName {
            // Step 1.1: Return a new promise promise and run the following substeps in parallel:
            let promise = Promise::new_in_realm(cx);
            let task_source = promise
                .global()
                .task_manager()
                .dom_manipulation_task_source()
                .to_sendable();
            let mut pending = Some((
                TrustedPromise::new(&promise),
                Trusted::new(&*global),
                request,
            ));
            let options = options.parent;
            let callback = GenericCallback::<Result<CacheHandles, String>>::new(move |message| {
                let Some((promise, global, request)) = pending.take() else {
                    return;
                };
                task_source.queue(task!(cache_storage_match: move |cx| {
                    let promise = promise.root(cx);
                    let caches = match message.map_err(|error| error.to_string()).flatten() {
                        Ok(caches) => caches,
                        Err(error) => {
                            promise.reject_error(cx, Error::Operation(Some(error)));
                            return;
                        },
                    };
                    if let Some(handle) = caches.iter().next() {
                        let mut realm = enter_auto_realm(cx, &*promise.global());
                        let cx = &mut realm.current_realm();
                        // Step 1.1.1.1.1: Resolve promise with the result of running the algorithm
                        // specified in match(request, options) method of Cache interface with request
                        // and options (providing cache as thisArgument to the \[[Call]] internal
                        // method of match(request, options).)
                        let result = request.match_cache(cx, &global.root(), handle, &options);
                        promise.resolve_native(cx, &result);
                        // Step 1.1.1.1.2: Abort these steps.
                        return;
                    }
                    // Step 1.1.2: Resolve promise with undefined.
                    promise.resolve_native(cx, &());
                }));
            });
            if let Err(error) = callback.and_then(|callback| {
                global
                    .storage_threads()
                    .send(CacheStorageThreadMessage::CachesForMatch {
                        origin: global.origin().immutable().clone(),
                        cache_name: Some(cache_name.to_string()),
                        callback,
                    })
            }) {
                promise.reject_error(cx, Error::Operation(Some(error.to_string())));
            }
            return promise;
        }

        // Step 2: Else:
        // Step 2.1: Let promise be a promise resolved with undefined.
        let settings = GlobalScope::from_current_realm(cx);
        let mut promise = Promise::new_resolved(cx, &settings, ());
        let caches = match self.caches_for_match() {
            Ok(caches) => caches,
            Err(error) => {
                let promise = Promise::new_in_realm(cx);
                promise.reject_error(cx, Error::Operation(Some(error)));
                return promise;
            },
        };
        let request = Rc::new(request);
        // Step 2.2: For each cacheName → cache of the relevant name to cache map:
        for handle in caches.iter() {
            // Step 2.2.1: Set promise to the result of reacting to itself with a fulfillment
            // handler that, when called with argument response, performs the following substeps:
            let next = Promise::new_in_realm(cx);
            let handler = PromiseNativeHandler::new(
                cx,
                &settings,
                Some(Box::new(CacheStorageMatchFulfillmentHandler {
                    result: next.to_traced(),
                    global: Dom::from_ref(&global),
                    handle,
                    request: Rc::clone(&request),
                    options: options.parent,
                })),
                Some(Box::new(CacheStorageMatchRejectionHandler(
                    next.to_traced(),
                ))),
            );
            promise.append_native_handler(cx, &handler);
            promise = next;
        }
        // Step 2.3: Return promise.
        promise
    }

    /// <https://w3c.github.io/ServiceWorker/#cache-storage-has>
    fn Has(&self, cx: &mut JSContext, cache_name: DOMString) -> RootedPromise {
        let global = self.global();

        // Step 1: Let promise be a new promise.
        let promise = Promise::new(cx, &global);

        // Step 2: Run the following substeps in parallel:
        let callback = self.get_or_setup_callback();
        let origin = global.origin().immutable().clone();
        let proxy_map = match relevant_name_to_cache_map(&global, origin.clone()) {
            Ok(proxy_map) => proxy_map,
            Err(err) => {
                promise.reject_error(cx, err);
                return promise;
            },
        };
        if global
            .storage_threads()
            .send(CacheStorageThreadMessage::HasCache {
                cache_name: cache_name.to_string(),
                callback,
                proxy: proxy_map,
                origin,
            })
            .is_err()
        {
            promise.reject_error(
                cx,
                Error::Operation(Some("Could not run the parallel steps.".to_string())),
            );
            return promise;
        }

        self.pending_promises
            .borrow_mut()
            .push_back(promise.to_traced());

        promise
    }

    /// <https://w3c.github.io/ServiceWorker/#dom-cachestorage-open>
    fn Open(&self, cx: &mut JSContext, cache_name: DOMString) -> RootedPromise {
        // Step 1: Let promise be a new promise.
        let global = self.global();
        let promise = Promise::new(cx, &global);

        // Step 2: Run the following substeps in parallel:
        let callback = self.get_or_setup_callback();
        let origin = global.origin().immutable().clone();
        let proxy_map = match relevant_name_to_cache_map(&global, origin.clone()) {
            Ok(proxy_map) => proxy_map,
            Err(err) => {
                promise.reject_error(cx, err);
                return promise;
            },
        };
        if global
            .storage_threads()
            .send(CacheStorageThreadMessage::OpenCache {
                cache_name: cache_name.to_string(),
                callback,
                proxy: proxy_map,
                origin,
            })
            .is_err()
        {
            promise.reject_error(
                cx,
                Error::Operation(Some("Could not run the parallel steps.".to_string())),
            );
            return promise;
        }

        self.pending_promises
            .borrow_mut()
            .push_back(promise.to_traced());

        // Step 3: Return promise.
        promise
    }

    /// <https://w3c.github.io/ServiceWorker/#dom-cachestorage-delete>
    fn Delete(&self, cx: &mut JSContext, cache_name: DOMString) -> RootedPromise {
        // Step 1: Let promise be the result of running the algorithm specified in has(cacheName) method with cacheName.
        // Step 2: Return the result of reacting to promise with a fulfillment handler that,
        // when called with argument cacheExists, performs the following substeps:
        // Step 2.1: If cacheExists is false, then
        // Step 2.1.1: Return false.
        // Note: we skip the promise, and will run the equivalent steps directly in the backend.

        // Step 2.2: Let cacheJobPromise be a new promise.
        let global = self.global();
        let promise = Promise::new(cx, &global);

        // Step 3: Run the following substeps in parallel:
        let callback = self.get_or_setup_callback();
        let origin = global.origin().immutable().clone();
        let proxy_map = match relevant_name_to_cache_map(&global, origin.clone()) {
            Ok(proxy_map) => proxy_map,
            Err(err) => {
                promise.reject_error(cx, err);
                return promise;
            },
        };
        if global
            .storage_threads()
            .send(CacheStorageThreadMessage::DeleteCache {
                cache_name: cache_name.to_string(),
                callback,
                proxy: proxy_map,
                origin,
            })
            .is_err()
        {
            promise.reject_error(
                cx,
                Error::Operation(Some("Could not run the parallel steps.".to_string())),
            );
            return promise;
        }

        self.pending_promises
            .borrow_mut()
            .push_back(promise.to_traced());

        // Step 4: Return cacheJobPromise.
        promise
    }

    /// <https://w3c.github.io/ServiceWorker/#cache-storage-keys>
    fn Keys(&self, cx: &mut JSContext) -> RootedPromise {
        let global = self.global();

        // Step 1: Let promise be a new promise.
        let promise = Promise::new(cx, &global);

        // Step 2: Run the following substeps in parallel:
        let origin = global.origin().immutable().clone();
        let callback = self.get_or_setup_callback();
        if global
            .storage_threads()
            .send(CacheStorageThreadMessage::CacheNames { origin, callback })
            .is_err()
        {
            promise.reject_error(
                cx,
                Error::Operation(Some("Could not run the parallel steps.".to_string())),
            );
            return promise;
        }

        self.pending_promises
            .borrow_mut()
            .push_back(promise.to_traced());

        // Step 3: Return promise.
        promise
    }
}
