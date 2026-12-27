/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::cell::RefCell;
use std::collections::VecDeque;

use dom_struct::dom_struct;
use js::context::JSContext;
use script_bindings::reflector::{Reflector, reflect_dom_object};
use script_bindings::root::DomRoot;
use servo_base::generic_channel::{GenericCallback, GenericSend};
use servo_url::ImmutableOrigin;
use storage_traits::cache_storage::{CacheStorageThreadMessage, CacheStorageThreadResponse};
use storage_traits::client_storage::{StorageIdentifier, StorageProxyMap, StorageType};

use crate::dom::bindings::codegen::Bindings::CacheStorageBinding::CacheStorageMethods;
use crate::dom::bindings::error::Error;
use crate::dom::bindings::refcounted::Trusted;
use crate::dom::bindings::reflector::DomGlobal;
use crate::dom::bindings::str::{BorrowedDOMString, CodeUnits};
use crate::dom::globalscope::GlobalScope;
use crate::dom::serviceworker::cache::Cache;
use crate::dom::{Promise, RootedPromise, TracedPromise};
use crate::realms::enter_auto_realm;

const STORAGE_KEY_ERROR: &str = "Cannot obtain a storage key for CacheStorage.";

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
                let cache_keys: Vec<_> = cache_keys.into_iter().map(CodeUnits).collect();
                // Step 2.2: Resolve promise with cacheKeys.
                promise.resolve_native(cx, &cache_keys);
            },
        }
    }
}

/// <https://w3c.github.io/ServiceWorker/#relevant-name-to-cache-map>
fn relevant_name_to_cache_map(
    global: &GlobalScope,
) -> Result<(ImmutableOrigin, StorageProxyMap), Error> {
    // The relevant name to cache map for a CacheStorage object
    // is the name to cache map associated with the result of
    // running obtain a local storage bottle map with
    // the object’s relevant settings object and "caches".
    let origin = global
        .obtain_storage_key()
        .ok_or_else(|| Error::Security(Some(STORAGE_KEY_ERROR.to_owned())))?;
    let handle = global.storage_threads().client_storage_handle();
    let message = handle
        .obtain_a_storage_bottle_map(
            StorageType::Local,
            global.webview_id(),
            StorageIdentifier::Caches,
            origin.clone(),
        )
        .recv();
    let Ok(Ok(proxy_map)) = message else {
        return Err(Error::Operation(Some(
            "Could not obtain a local storage bottle map.".to_string(),
        )));
    };
    Ok((origin, proxy_map))
}

impl CacheStorageMethods<crate::DomTypeHolder> for CacheStorage {
    /// <https://w3c.github.io/ServiceWorker/#cache-storage-has>
    fn Has(&self, cx: &mut JSContext, cache_name: BorrowedDOMString<'_>) -> RootedPromise {
        let global = self.global();

        // Step 1: Let promise be a new promise.
        let promise = Promise::new(cx, &global);

        // Step 2: Run the following substeps in parallel:
        let (origin, proxy_map) = match relevant_name_to_cache_map(&global) {
            Ok(result) => result,
            Err(err) => {
                promise.reject_error(cx, err);
                return promise;
            },
        };
        if global
            .storage_threads()
            .send(CacheStorageThreadMessage::HasCache {
                cache_name: cache_name.to_code_units(cx),
                callback: self.get_or_setup_callback(),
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
    fn Open(&self, cx: &mut JSContext, cache_name: BorrowedDOMString<'_>) -> RootedPromise {
        // Step 1: Let promise be a new promise.
        let global = self.global();
        let promise = Promise::new(cx, &global);

        // Step 2: Run the following substeps in parallel:
        let (origin, proxy_map) = match relevant_name_to_cache_map(&global) {
            Ok(result) => result,
            Err(err) => {
                promise.reject_error(cx, err);
                return promise;
            },
        };
        if global
            .storage_threads()
            .send(CacheStorageThreadMessage::OpenCache {
                cache_name: cache_name.to_code_units(cx),
                callback: self.get_or_setup_callback(),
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
    fn Delete(&self, cx: &mut JSContext, cache_name: BorrowedDOMString<'_>) -> RootedPromise {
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
        let (origin, proxy_map) = match relevant_name_to_cache_map(&global) {
            Ok(result) => result,
            Err(err) => {
                promise.reject_error(cx, err);
                return promise;
            },
        };
        if global
            .storage_threads()
            .send(CacheStorageThreadMessage::DeleteCache {
                cache_name: cache_name.to_code_units(cx),
                callback: self.get_or_setup_callback(),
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
        let Some(origin) = global.obtain_storage_key() else {
            promise.reject_error(cx, Error::Security(Some(STORAGE_KEY_ERROR.to_owned())));
            return promise;
        };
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
