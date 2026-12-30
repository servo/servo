/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use dom_struct::dom_struct;
use js::context::JSContext;
use js::realm::CurrentRealm;
use script_bindings::reflector::{Reflector, reflect_dom_object};
use storage_traits::client_storage::connection::{
    Request, Response, StorageManagerRequest, StorageManagerResponse,
};

use crate::dom::RootedPromise;
use crate::dom::bindings::codegen::Bindings::PermissionStatusBinding::{
    PermissionName, PermissionState,
};
use crate::dom::bindings::codegen::Bindings::StorageManagerBinding::{
    StorageEstimate, StorageManagerMethods,
};
use crate::dom::bindings::error::Error;
use crate::dom::bindings::refcounted::TrustedPromise;
use crate::dom::bindings::reflector::DomGlobal;
use crate::dom::bindings::root::DomRoot;
use crate::dom::globalscope::GlobalScope;
use crate::dom::permissions::request_permission_to_use;
use crate::dom::promise::Promise;
use crate::tasks::task_source::SendableTaskSource;

#[dom_struct]
pub(crate) struct StorageManager {
    reflector_: Reflector,
}

impl StorageManager {
    fn new_inherited() -> StorageManager {
        StorageManager {
            reflector_: Reflector::new(),
        }
    }

    pub(crate) fn new(cx: &mut JSContext, global: &GlobalScope) -> DomRoot<StorageManager> {
        reflect_dom_object(cx, Box::new(StorageManager::new_inherited()), global)
    }

    fn type_error_from_string(message: String) -> Error {
        let message = std::ffi::CString::new(message)
            .unwrap_or_else(|_| c"Storage operation failed".to_owned());
        Error::Type(message)
    }
}

struct StorageManagerBooleanResponseHandler {
    trusted_promise: TrustedPromise,
    task_source: SendableTaskSource,
}

impl StorageManagerBooleanResponseHandler {
    fn new(trusted_promise: TrustedPromise, task_source: SendableTaskSource) -> Self {
        Self {
            trusted_promise,
            task_source,
        }
    }

    fn handle(self, result: Result<bool, String>) {
        let trusted_promise = self.trusted_promise;
        self.task_source
            .queue(task!(storage_manager_boolean_response: move |cx| {
                let promise = trusted_promise.root(cx);
                match result {
                    Ok(value) => promise.resolve_native(cx, &value),
                    Err(message) => promise.reject_error(cx, StorageManager::type_error_from_string(message)),
                }
            }));
    }
}

struct StorageManagerEstimateResponseHandler {
    trusted_promise: TrustedPromise,
    task_source: SendableTaskSource,
}

impl StorageManagerEstimateResponseHandler {
    fn new(trusted_promise: TrustedPromise, task_source: SendableTaskSource) -> Self {
        Self {
            trusted_promise,
            task_source,
        }
    }

    fn handle(self, result: Result<(u64, u64), String>) {
        let trusted_promise = self.trusted_promise;
        self.task_source
            .queue(task!(storage_manager_estimate_response: move |cx| {
                let promise = trusted_promise.root(cx);
                match result {
                    Ok((usage, quota)) => {
                        let mut estimate = StorageEstimate::empty();
                        estimate.usage = Some(usage);
                        estimate.quota = Some(quota);
                        promise.resolve_native(cx, &estimate);
                    },
                    Err(message) => {
                        promise.reject_error(cx, StorageManager::type_error_from_string(message));
                    },
                }
            }));
    }
}

impl StorageManagerMethods<crate::DomTypeHolder> for StorageManager {
    /// <https://storage.spec.whatwg.org/#dom-storagemanager-persisted>
    fn Persisted(&self, cx: &mut CurrentRealm) -> RootedPromise {
        // Step 1. Let promise be a new promise.
        let promise = Promise::new_in_realm(cx);
        // Step 2. Let global be this’s relevant global object.
        let global = self.global();

        // Step 3. Let shelf be the result of running obtain a local storage shelf with this’s relevant
        // settings object.
        // Step 4. If shelf is failure, then reject promise with a TypeError.
        let Some(connection) = global.client_storage_connection() else {
            promise.reject_error(cx, Error::Type(c"Cannot obtain a storage key.".to_owned()));
            return promise;
        };

        // Step 5. Otherwise, run these steps in parallel:
        // Step 5.1. Let persisted be true if shelf’s bucket map["default"]'s mode is "persistent";
        // otherwise false.
        // It will be false when there’s an internal error.
        // Step 5.2. Queue a storage task with global to resolve promise with persisted.
        let handler = StorageManagerBooleanResponseHandler::new(
            TrustedPromise::from(&promise),
            global.task_manager().storage_task_source().to_sendable(),
        );
        connection.send_request(
            Request::StorageManager(StorageManagerRequest::Persisted),
            move |response| {
                handler.handle(match response {
                    Ok(Response::StorageManager(StorageManagerResponse::Persisted(result))) => {
                        result
                    },
                    Ok(_) => Err("Unexpected storage response".to_owned()),
                    Err(error) => Err(error),
                })
            },
        );

        // Step 6. Return promise.
        promise
    }

    /// <https://storage.spec.whatwg.org/#dom-storagemanager-persist>
    fn Persist(&self, cx: &mut CurrentRealm) -> RootedPromise {
        // Step 1. Let promise be a new promise.
        let promise = Promise::new_in_realm(cx);
        // Step 2. Let global be this’s relevant global object.
        let global = self.global();

        // Step 3. Let shelf be the result of running obtain a local storage shelf with this’s relevant
        // settings object.
        // Step 4. If shelf is failure, then reject promise with a TypeError.
        let Some(connection) = global.client_storage_connection() else {
            promise.reject_error(cx, Error::Type(c"Cannot obtain a storage key.".to_owned()));
            return promise;
        };

        // Step 5. Otherwise, run these steps in parallel:
        // Step 5.1. Let permission be the result of requesting permission to use
        // "persistent-storage".
        let permission = request_permission_to_use(PermissionName::Persistent_storage, &global);

        // Step 5.2. Let bucket be shelf’s bucket map["default"].
        // Step 5.3. Let persisted be true if bucket’s mode is "persistent"; otherwise false.
        // It will be false when there’s an internal error.
        // Step 5.4. If persisted is false and permission is "granted", then:
        // Step 5.4.1. Set bucket’s mode to "persistent".
        // Step 5.4.2. If there was no internal error, then set persisted to true.
        // Step 5.5. Queue a storage task with global to resolve promise with persisted.
        let handler = StorageManagerBooleanResponseHandler::new(
            TrustedPromise::from(&promise),
            global.task_manager().storage_task_source().to_sendable(),
        );
        connection.send_request(
            Request::StorageManager(StorageManagerRequest::Persist {
                permission_granted: permission == PermissionState::Granted,
            }),
            move |response| {
                handler.handle(match response {
                    Ok(Response::StorageManager(StorageManagerResponse::Persist(result))) => result,
                    Ok(_) => Err("Unexpected storage response".to_owned()),
                    Err(error) => Err(error),
                })
            },
        );

        // Step 6. Return promise.
        promise
    }

    /// <https://storage.spec.whatwg.org/#dom-storagemanager-estimate>
    fn Estimate(&self, cx: &mut CurrentRealm) -> RootedPromise {
        // Step 1. Let promise be a new promise.
        let promise = Promise::new_in_realm(cx);
        // Step 2. Let global be this’s relevant global object.
        let global = self.global();

        // Step 3. Let shelf be the result of running obtain a local storage shelf with this’s relevant
        // settings object.
        // Step 4. If shelf is failure, then reject promise with a TypeError.
        let Some(connection) = global.client_storage_connection() else {
            promise.reject_error(cx, Error::Type(c"Cannot obtain a storage key.".to_owned()));
            return promise;
        };

        // Step 5. Otherwise, run these steps in parallel:
        // Step 5.1. Let usage be storage usage for shelf.
        // Step 5.2. Let quota be storage quota for shelf.
        // Step 5.3. Let dictionary be a new StorageEstimate dictionary whose usage member is usage and quota
        // member is quota.
        // Step 5.4. If there was an internal error while obtaining usage and quota, then queue a storage
        // task with global to reject promise with a TypeError.
        // Step 5.5. Otherwise, queue a storage task with global to resolve promise with dictionary.
        let handler = StorageManagerEstimateResponseHandler::new(
            TrustedPromise::from(&promise),
            global.task_manager().storage_task_source().to_sendable(),
        );
        connection.send_request(
            Request::StorageManager(StorageManagerRequest::Estimate),
            move |response| {
                handler.handle(match response {
                    Ok(Response::StorageManager(StorageManagerResponse::Estimate(result))) => {
                        result
                    },
                    Ok(_) => Err("Unexpected storage response".to_owned()),
                    Err(error) => Err(error),
                })
            },
        );

        // Step 6. Return promise.
        promise
    }
}
