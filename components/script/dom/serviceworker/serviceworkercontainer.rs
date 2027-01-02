/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::collections::VecDeque;
use std::default::Default;

use dom_struct::dom_struct;
use js::context::JSContext;
use js::jsval::UndefinedValue;
use js::realm::CurrentRealm;
use script_bindings::cell::DomRefCell;
use script_bindings::inheritance::Castable;
use script_bindings::reflector::reflect_dom_object;
use servo_base::generic_channel::GenericCallback;
use servo_constellation_traits::{
    Job, JobError, JobResult, JobResultValue, JobType, ScriptToConstellationMessage,
    ServiceWorkerAlgorithm, ServiceWorkerAlgorithmResult, ServiceWorkerRegistrationInfo,
};
use servo_url::ServoUrl;
use storage_traits::client_storage::StorageKey;

use crate::dom::bindings::codegen::Bindings::ServiceWorkerContainerBinding::{
    RegistrationOptions, ServiceWorkerContainerMethods,
};
use crate::dom::bindings::codegen::Bindings::ServiceWorkerRegistrationBinding::ServiceWorkerUpdateViaCache;
use crate::dom::bindings::codegen::Bindings::WorkerBinding::WorkerType;
use crate::dom::bindings::codegen::UnionTypes::TrustedScriptURLOrUSVString;
use crate::dom::bindings::error::{Error, Fallible};
use crate::dom::bindings::refcounted::Trusted;
use crate::dom::bindings::reflector::DomGlobal;
use crate::dom::bindings::root::{DomRoot, MutNullableDom};
use crate::dom::bindings::str::USVString;
use crate::dom::bindings::structuredclone;
use crate::dom::eventtarget::EventTarget;
use crate::dom::globalscope::GlobalScope;
use crate::dom::promise::Promise;
use crate::dom::serviceworker::ServiceWorker;
use crate::dom::serviceworkerregistration::ServiceWorkerRegistration;
use crate::dom::trustedtypes::trustedscripturl::TrustedScriptURL;
use crate::dom::types::MessageEvent;
use crate::dom::{RootedPromise, TracedPromise};

/// <https://w3c.github.io/ServiceWorker/#serviceworkercontainer>
#[dom_struct]
pub(crate) struct ServiceWorkerContainer {
    eventtarget: EventTarget,
    controller: MutNullableDom<ServiceWorker>,

    /// Pending results for
    /// <https://w3c.github.io/ServiceWorker/#algorithms>
    pending_algorithm_results: DomRefCell<VecDeque<TracedPromise>>,

    /// Handler of algorithm results.
    #[no_trace]
    callback: DomRefCell<Option<GenericCallback<ServiceWorkerAlgorithmResult>>>,
}

impl ServiceWorkerContainer {
    fn new_inherited() -> ServiceWorkerContainer {
        ServiceWorkerContainer {
            eventtarget: EventTarget::new_inherited(),
            controller: Default::default(),
            pending_algorithm_results: Default::default(),
            callback: Default::default(),
        }
    }

    pub(crate) fn new(cx: &mut JSContext, global: &GlobalScope) -> DomRoot<ServiceWorkerContainer> {
        reflect_dom_object(
            cx,
            Box::new(ServiceWorkerContainer::new_inherited()),
            global,
        )
    }

    /// <https://w3c.github.io/ServiceWorker/#reject-job-promise>
    /// <https://w3c.github.io/ServiceWorker/#resolve-job-promise>
    fn handle_job_result(&self, cx: &mut JSContext, result: JobResult, promise: &RootedPromise) {
        let global = self.global();
        match result {
            // <https://w3c.github.io/ServiceWorker/#reject-job-promise>
            // Step 2.2: Queue a task, on equivalentJob’s client’s responsible event loop
            // using the DOM manipulation task source,
            // to reject equivalentJob’s job promise with a new exception with errorData,
            // in equivalentJob’s client’s Realm.
            // Note: we are in the task already.
            JobResult::RejectPromise(error) => match error {
                JobError::TypeError => {
                    promise.reject_error(
                        cx,
                        Error::Type(c"Failed to register a ServiceWorker".to_owned()),
                    );
                },
                JobError::SecurityError => {
                    promise.reject_error(cx, Error::Security(None));
                },
            },
            // <https://w3c.github.io/ServiceWorker/#resolve-job-promise>
            JobResult::ResolvePromise(value) => {
                match value {
                    JobResultValue::Unregister(success) => {
                        promise.resolve_native(cx, &success);
                    },
                    JobResultValue::Register(value) => {
                        let ServiceWorkerRegistrationInfo {
                            id,
                            installing_worker,
                            waiting_worker,
                            active_worker,
                            storage_key: _,
                            scope_url,
                            script_url,
                        } = value;
                        // Step 2.2: If equivalentJob’s job type is either register or update,
                        // set convertedValue to the result of getting the service worker registration object
                        // that represents value in equivalentJob’s client.
                        let registration = global.get_serviceworker_registration(
                            cx,
                            &script_url,
                            &scope_url,
                            id,
                            installing_worker,
                            waiting_worker,
                            active_worker,
                        );

                        // TODO Step 2.3: Else, set convertedValue to value, in equivalentJob’s client’s Realm.

                        // Step 2.4: Resolve equivalentJob’s job promise with convertedValue.
                        promise.resolve_native(cx, &*registration);
                    },
                }
            },
        }
    }

    /// Continuation of the parallel steps from
    /// <https://w3c.github.io/ServiceWorker/#dom-serviceworkercontainer-getregistration>
    fn handle_match_registration_result(
        &self,
        cx: &mut JSContext,
        registration_info: Option<ServiceWorkerRegistrationInfo>,
        promise: &RootedPromise,
    ) {
        // Step 8.1 Let registration be the result of running Match Service Worker Registration given storage key and clientURL.
        // Note: the `registration_info` argument is the result from the parallel algorithm run.

        // Step 8.2: If registration is null, resolve promise with undefined and abort these steps.
        let Some(info) = registration_info else {
            promise.resolve_native(cx, &());
            return;
        };

        // Step 8.3: Resolve promise with the result of getting the service worker registration object
        // that represents registration in promise’s relevant settings object.
        let registration = self.global().get_serviceworker_registration(
            cx,
            &info.script_url,
            &info.scope_url,
            info.id,
            info.installing_worker,
            info.waiting_worker,
            info.active_worker,
        );
        promise.resolve_native(cx, &*registration);
    }

    fn handle_algorithm_result(&self, cx: &mut JSContext, result: ServiceWorkerAlgorithmResult) {
        match result {
            ServiceWorkerAlgorithmResult::Job(job_result) => {
                let promise = self
                    .pending_algorithm_results
                    .borrow_mut()
                    .pop_front()
                    .map(|promise| promise.root(cx));
                let Some(promise) = promise else {
                    debug_assert!(false, "No pending algorithm result.");
                    return;
                };
                self.handle_job_result(cx, job_result, &promise);
            },
            ServiceWorkerAlgorithmResult::MatchServiceWorkerRegistration(registration_info) => {
                let promise = self
                    .pending_algorithm_results
                    .borrow_mut()
                    .pop_front()
                    .map(|promise| promise.root(cx));
                let Some(promise) = promise else {
                    debug_assert!(false, "No pending algorithm result.");
                    return;
                };
                self.handle_match_registration_result(cx, registration_info, &promise);
            },
            ServiceWorkerAlgorithmResult::MessageFromWorker {
                message,
                source,
                scope_url,
                script_url,
                origin,
            } => {
                // <https://w3c.github.io/ServiceWorker/#dom-client-postmessage-message-options>
                // Add a task that runs the following steps to destination’s client message queue:
                // Note: we are in the task.
                // Step 4.5.2: Let source be the result of getting the service worker object
                // that represents contextObject’s relevant global object’s service worker in targetClient.
                let global = self.global();

                // Note: spec uses a MesssageEvent, so it's unclear what to do with source.
                // Perhaps an ExtendableMessageEvent should be used instead.
                // See https://github.com/w3c/ServiceWorker/issues/1823
                let _source = global.get_serviceworker(cx, &script_url, &scope_url, source);

                // Step 4.5.4: Let messageClone be deserializeRecord.[[Deserialized]].
                // Step 4.5.5: Let newPorts be a new frozen array consisting of all MessagePort objects
                // in deserializeRecord.[[TransferredValues]], if any.
                rooted!(&in(cx) let mut message_val = UndefinedValue());
                if let Ok(ports) =
                    structuredclone::read(cx, &global, message, message_val.handle_mut())
                {
                    // Step 4.5.6: Dispatch an event named message at destination, using MessageEvent, with its origin initialized to origin,
                    // the source attribute initialized to source,
                    // the data attribute initialized to messageClone, and the ports attribute initialized to newPorts.
                    MessageEvent::dispatch_jsval(
                        cx,
                        self.upcast(),
                        &global,
                        message_val.handle(),
                        Some(origin.ascii_serialization()),
                        None,
                        ports,
                    );
                } else {
                    error!("Failed to deserialize message ports in message from service worker.");
                }
            },
        }
    }

    /// Setup the callback to the backend service, if this hasn't been done already.
    fn get_or_setup_callback(
        &self,
        promise: &RootedPromise,
    ) -> GenericCallback<ServiceWorkerAlgorithmResult> {
        self.pending_algorithm_results
            .borrow_mut()
            .push_back(promise.to_traced());
        if let Some(cb) = self.callback.borrow_mut().as_ref() {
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
                Ok(inner) => inner,
                Err(err) => {
                    return error!(
                        "Error in Service worker algorithm result handlings {:?}.",
                        err
                    );
                },
            };
            task_source.queue(task!(set_request_result_to_database: move |cx| {
                let container = response_listener.root();
                container.handle_algorithm_result(cx, response)
            }));
        })
        .expect("Could not create callback");

        *self.callback.borrow_mut() = Some(callback.clone());

        callback
    }

    /// Continuation for
    /// <https://w3c.github.io/ServiceWorker/#dom-serviceworkerregistration-unregister>
    pub(crate) fn create_and_schedule_unregister_job(
        &self,
        cx: &mut JSContext,
        storage_key: StorageKey,
        scope: ServoUrl,
        script_url: ServoUrl,
        promise: &RootedPromise,
    ) {
        let global = self.global();
        let result_handler = self.get_or_setup_callback(promise);

        // Step 3: Let job be the result of running Create Job with unregister,
        // registration’s storage key, registration’s scope url, null, promise,
        // and this’s relevant settings object.
        let job = Job::create_job(
            JobType::Unregister,
            storage_key,
            scope,
            script_url,
            result_handler,
            global.creation_url(),
            None,
        );

        // Step 4: Invoke Schedule Job with job.
        if global
            .script_to_constellation_chan()
            .send(ScriptToConstellationMessage::ServiceWorkerAlgorithm(
                ServiceWorkerAlgorithm::Unregister(job),
            ))
            .is_err()
        {
            // Note: pop the promise we just pushed, since we will not get a result back to handle it.
            self.pending_algorithm_results.borrow_mut().pop_back();

            debug_assert!(
                false,
                "Failed to send Unregister algorithm message to the constellation."
            );
            self.handle_algorithm_result(
                cx,
                ServiceWorkerAlgorithmResult::Job(JobResult::RejectPromise(JobError::TypeError)),
            );
        }
    }

    /// <https://w3c.github.io/ServiceWorker/#validate-and-normalize-a-service-worker-url>
    fn validate_and_normalize_service_worker_url(url: Option<ServoUrl>) -> Result<ServoUrl, Error> {
        // Step 1. If url is failure, return failure.
        let Some(mut url) = url else {
            return Err(Error::Type(c"Failed to parse url".to_owned()));
        };

        // Step 2. Let normalizedURL be a copy of url.
        //
        // No need to copy here, as we take by value

        // Step 3. Set normalizedURL’s fragment to null.
        url.set_fragment(None);

        // Step 4. If normalizedURL’s scheme is not one of "http" and "https", return failure.
        if !matches!(url.scheme(), "https" | "http") {
            return Err(Error::Type(c"Only secure origins are allowed".to_owned()));
        }

        // Step 5. If any of the strings in normalizedURL’s path contains either
        // ASCII case-insensitive "%2f" or ASCII case-insensitive "%5c", return failure.
        let path = url.path().to_ascii_lowercase();
        if path.contains("%2f") || path.contains("%5c") {
            return Err(Error::Type(
                c"Script URL contains forbidden characters".to_owned(),
            ));
        }

        // Step 6. Return normalizedURL.
        Ok(url)
    }

    /// <https://w3c.github.io/ServiceWorker/#start-register>
    #[expect(clippy::too_many_arguments)]
    fn start_register(
        &self,
        realm: &mut CurrentRealm,
        client: &GlobalScope,
        scope_url: Option<ServoUrl>,
        script_url: Option<ServoUrl>,
        promise: &RootedPromise,
        referrer: ServoUrl,
        worker_type: WorkerType,
        _update_via_cache: ServiceWorkerUpdateViaCache,
    ) {
        // Step 1. Set scriptURL to the result of running
        // Validate and Normalize a Service Worker URL with scriptURL.
        let script_url = Self::validate_and_normalize_service_worker_url(script_url);

        let script_url = match script_url {
            Ok(script_url) => script_url,
            Err(error) => {
                // Step 2. If scriptURL is failure,
                // reject promise with a TypeError and abort these steps.
                promise.reject_error(realm, error);
                return;
            },
        };

        // Step 3. If scopeURL is null, set scopeURL to the result of
        // parsing the string "./" with scriptURL.
        let scope_url = scope_url.unwrap_or_else(|| script_url.join("./").unwrap());

        // Step 4. Set scopeURL to the result of running
        // Validate and Normalize a Service Worker URL with scopeURL.
        let scope_url = Self::validate_and_normalize_service_worker_url(Some(scope_url));

        let scope_url = match scope_url {
            Ok(scope_url) => scope_url,
            Err(error) => {
                // Step 5. If scopeURL is failure,
                // reject promise with a TypeError and abort these steps.
                promise.reject_error(realm, error);
                return;
            },
        };

        // Step 6. Let storage key be the result of running obtain a storage key given client.
        let Some(storage_key) = client.obtain_storage_key() else {
            promise.reject_error(
                realm,
                Error::Type(c"Failed to obtain a storage key".to_owned()),
            );
            // Note: pop the promise we just pushed,
            // since we will not get a result back to handle it.
            self.pending_algorithm_results.borrow_mut().pop_back();
            return;
        };

        // Step 7. Let job be the result of running Create Job with register,
        // storage key, scopeURL, scriptURL, promise, and client.
        let result_handler = self.get_or_setup_callback(promise);
        // Step 8. Set job’s worker type to workerType.
        let scope_things = ServiceWorkerRegistration::create_scope_things(
            Some(realm.no_gc()),
            client,
            script_url.clone(),
            worker_type,
        );
        let job = Job::create_job(
            JobType::Register,
            storage_key,
            scope_url,
            script_url,
            result_handler,
            // Step 10. Set job’s referrer to referrer.
            referrer,
            Some(scope_things),
        );

        // Step 9. Set job’s update via cache mode to updateViaCache.
        // TODO

        // Step 11. Invoke Schedule Job with job.
        if client
            .script_to_constellation_chan()
            .send(ScriptToConstellationMessage::ServiceWorkerAlgorithm(
                ServiceWorkerAlgorithm::StartRegister(job),
            ))
            .is_err()
        {
            // Note: pop the promise we just pushed,
            // since we will not get a result back to handle it.
            self.pending_algorithm_results.borrow_mut().pop_back();
            debug_assert!(
                false,
                "Failed to send StartRegister algorithm message to the constellation."
            );
            promise.reject_error(
                realm,
                Error::Type(c"Failed to register a ServiceWorker".to_owned()),
            );
        }
    }
}

impl ServiceWorkerContainerMethods<crate::DomTypeHolder> for ServiceWorkerContainer {
    /// <https://w3c.github.io/ServiceWorker/#service-worker-container-controller-attribute>
    fn GetController(&self) -> Option<DomRoot<ServiceWorker>> {
        None
    }

    /// <https://w3c.github.io/ServiceWorker/#dom-serviceworkercontainer-register>
    fn Register(
        &self,
        realm: &mut CurrentRealm,
        script_url: TrustedScriptURLOrUSVString,
        options: &RegistrationOptions,
    ) -> Fallible<RootedPromise> {
        // Step 1. Let p be a promise.
        let promise = Promise::new_in_realm(realm);

        // Step 3. Let client be this’s service worker client.
        let global = self.global();

        // Step 2. Set scriptURL to the result of invoking
        // Get Trusted Type compliant string with TrustedScriptURL,
        // this’s relevant global object, scriptURL,
        // "ServiceWorkerContainer register", and "script".
        let script_url = TrustedScriptURL::get_trusted_type_compliant_string(
            realm,
            &global,
            script_url,
            "ServiceWorkerContainer register",
        )?;

        // Step 4. Let scriptURL be the result of parsing scriptURL
        // with this’s relevant settings object’s API base URL.
        let api_base_url = global.api_base_url();
        let script_url = api_base_url.join(&script_url.str()).ok();

        // Step 5. Let scopeURL be null.
        // Step 6. If options["scope"] exists, set scopeURL to the result of
        // parsing options["scope"] with this’s relevant settings object’s API base URL.
        let scope_url = options
            .scope
            .as_ref()
            .and_then(|USVString(inner_scope)| api_base_url.join(inner_scope).ok());

        // Step 7. Invoke Start Register with scopeURL, scriptURL, p, client,
        // client’s creation URL, options["type"], and options["updateViaCache"].
        self.start_register(
            realm,
            &global,
            scope_url,
            script_url,
            &promise,
            global.creation_url(),
            options.type_,
            options.updateViaCache,
        );

        // Step 8. Return p.
        Ok(promise)
    }

    /// <https://w3c.github.io/ServiceWorker/#navigator-service-worker-getRegistration>
    fn GetRegistration(&self, realm: &mut CurrentRealm, client_url: USVString) -> RootedPromise {
        // Step 1: Let client be this’s service worker client.
        let global = self.global();

        // Step 7: Let promise be a new promise.
        // Note: done here so it can be used to handle failure of the below steps.
        let promise = Promise::new_in_realm(realm);

        // Step 2: Let client storage key be the result of running obtain a storage key given client.
        let Some(storage_key) = global.obtain_storage_key() else {
            promise.reject_error(
                realm,
                Error::Type(c"Failed to obtain a storage key".to_owned()),
            );
            return promise;
        };

        // Step 3: Let clientURL be the result of parsing clientURL with this’s relevant settings object’s API base URL.
        let mut client_url = match global.api_base_url().join(&client_url.0) {
            Ok(url) => url,
            Err(_) => {
                // Step 4: If clientURL is failure, return a promise rejected with a TypeError.
                promise.reject_error(realm, Error::Type(c"Failed to parse clientURL".to_owned()));
                return promise;
            },
        };

        // Step 5: Set clientURL’s fragment to null.
        client_url.set_fragment(None);

        // Step 6: If the origin of clientURL is not client’s origin, return a promise rejected with a "SecurityError" DOMException.
        if &client_url.origin() != global.origin().immutable() {
            promise.reject_error(realm, Error::Security(None));
            return promise;
        }

        let result_handler = self.get_or_setup_callback(&promise);

        // Step 8: Run the following substeps in parallel:
        // Note: continues in parallel in the service worker manager,
        // by way of the constellation.
        if global
            .script_to_constellation_chan()
            .send(ScriptToConstellationMessage::ServiceWorkerAlgorithm(
                ServiceWorkerAlgorithm::MatchServiceWorkerRegistration {
                    client_url,
                    storage_key,
                    result_handler,
                },
            ))
            .is_err()
        {
            // Note: pop the promise we just pushed, since we will not get a result back to handle it.
            self.pending_algorithm_results.borrow_mut().pop_back();
            promise.reject_error(
                realm,
                Error::Type(c"Failed to send MatchServiceWorkerRegistration algorithm".to_owned()),
            );
        }

        // Step 9: Return promise.
        promise
    }

    // <https://w3c.github.io/ServiceWorker/#dom-serviceworkercontainer-onmessage>
    event_handler!(message, GetOnmessage, SetOnmessage);

    // <https://w3c.github.io/ServiceWorker/#dom-serviceworkercontainer-onmessageerror>
    event_handler!(messageerror, GetOnmessageerror, SetOnmessageerror);
}
