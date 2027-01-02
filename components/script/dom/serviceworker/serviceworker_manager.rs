/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! The service worker manager persists the descriptor of any registered service workers.
//! It also stores an active workers map, which holds descriptors of running service workers.
//! If an active service worker timeouts, then it removes the descriptor entry from its
//! active_workers map

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};

use crossbeam_channel::{SendError, Sender, select, unbounded};
use fonts::{FontContext, SystemFontServiceProxy};
use net_traits::image_cache::{ImageCache, ImageCacheFactory};
use net_traits::{CoreResourceMsg, CustomResponseMediator};
use paint_api::CrossProcessPaintApi;
use servo_base::generic_channel::{self, GenericCallback, GenericSender, RoutedReceiver};
use servo_base::id::{PipelineNamespace, ServiceWorkerId, ServiceWorkerRegistrationId};
use servo_config::pref;
use servo_constellation_traits::{
    DOMMessage, Job, JobError, JobResult, JobResultValue, JobType, SWManagerSenders, ScopeThings,
    ServiceWorkerAlgorithm, ServiceWorkerAlgorithmResult, ServiceWorkerManagerFactory,
    ServiceWorkerManagerMsg, ServiceWorkerMsg, ServiceWorkerRegistrationInfo, ServiceWorkerState,
};
use servo_url::{ImmutableOrigin, ServoUrl};
use storage_traits::client_storage::StorageKey;

use crate::dom::abstractworker::{MessageData, WorkerScriptMsg};
use crate::dom::serviceworkerglobalscope::{
    ServiceWorkerControlMsg, ServiceWorkerGlobalScope, ServiceWorkerScriptMsg,
};
use crate::dom::serviceworkerregistration::longest_prefix_match;
use crate::event_loop::svg_font::SvgFontResolver;
use crate::runtime::script_runtime::ThreadSafeJSContext;

enum Message {
    FromResource(CustomResponseMediator),
    FromConstellation(Box<ServiceWorkerMsg>),
}

/// <https://w3c.github.io/ServiceWorker/#dfn-service-worker>
#[derive(Clone)]
pub(crate) struct ServiceWorker {
    /// A unique identifer.
    pub(crate) id: ServiceWorkerId,
    /// <https://w3c.github.io/ServiceWorker/#dfn-script-url>
    pub(crate) script_url: ServoUrl,
    /// A sender to the running service worker scope.
    pub(crate) sender: Sender<ServiceWorkerScriptMsg>,
    /// <https://w3c.github.io/ServiceWorker/#dfn-state>
    pub(crate) state: ServiceWorkerState,
}

impl ServiceWorker {
    fn new(
        script_url: ServoUrl,
        sender: Sender<ServiceWorkerScriptMsg>,
        id: ServiceWorkerId,
    ) -> ServiceWorker {
        ServiceWorker {
            id,
            script_url,
            sender,
            state: ServiceWorkerState::Parsed,
        }
    }

    /// Forward a DOM message to the running service worker scope.
    fn forward_dom_message(&self, msg: DOMMessage) {
        let DOMMessage {
            origin,
            data,
            pipeline_id,
        } = msg;
        let _ = self.sender.send(ServiceWorkerScriptMsg::CommonWorker(
            WorkerScriptMsg::DOMMessage(MessageData {
                origin,
                pipeline_id,
                data: Box::new(data),
            }),
        ));
    }

    /// Send a message to the running service worker scope.
    fn send_message(
        &self,
        msg: ServiceWorkerScriptMsg,
    ) -> Result<(), SendError<ServiceWorkerScriptMsg>> {
        self.sender.send(msg)
    }
}

/// <https://w3c.github.io/ServiceWorker/#update-registration-state-algorithm>
/// target, a string (one of "installing", "waiting", and "active").
#[derive(Debug)]
enum RegistrationUpdateTarget {
    Installing,
    Waiting,
    Active,
}

impl Drop for ServiceWorkerRegistration {
    /// <https://html.spec.whatwg.org/multipage/#terminate-a-worker>
    fn drop(&mut self) {
        // Drop the channel to signal shutdown.
        if self
            .control_sender
            .take()
            .expect("No control sender to worker thread.")
            .send(ServiceWorkerControlMsg::Exit)
            .is_err()
        {
            warn!("Failed to send exit message to service worker scope.");
        }

        self.closing
            .take()
            .expect("No close flag for worker")
            .store(true, Ordering::SeqCst);
        self.context
            .take()
            .expect("No context to request interrupt.")
            .request_interrupt_callback();

        // TODO: Step 1, 2 and 3.
        if self
            .join_handle
            .take()
            .expect("No handle to join on worker.")
            .join()
            .is_err()
        {
            warn!("Failed to join on service worker thread.");
        }
    }
}

/// <https://w3c.github.io/ServiceWorker/#service-worker-registration-concept>
struct ServiceWorkerRegistration {
    /// A unique identifer.
    id: ServiceWorkerRegistrationId,
    /// <https://w3c.github.io/ServiceWorker/#dfn-active-worker>
    active_worker: Option<ServiceWorker>,
    /// <https://w3c.github.io/ServiceWorker/#dfn-waiting-worker>
    waiting_worker: Option<ServiceWorker>,
    /// <https://w3c.github.io/ServiceWorker/#dfn-installing-worker>
    installing_worker: Option<ServiceWorker>,
    /// A channel to send control message to the worker
    control_sender: Option<Sender<ServiceWorkerControlMsg>>,
    /// A handle to join on the worker thread.
    join_handle: Option<JoinHandle<()>>,
    /// A context to request an interrupt.
    context: Option<ThreadSafeJSContext>,
    /// The closing flag for the worker.
    closing: Option<Arc<AtomicBool>>,
    /// <https://w3c.github.io/ServiceWorker/#serviceworkercontainer-service-worker-client>
    /// The client of the container to which this registration belongs.
    client: GenericCallback<ServiceWorkerAlgorithmResult>,
}

impl ServiceWorkerRegistration {
    pub(crate) fn new(
        client: GenericCallback<ServiceWorkerAlgorithmResult>,
    ) -> ServiceWorkerRegistration {
        ServiceWorkerRegistration {
            id: ServiceWorkerRegistrationId::new(),
            active_worker: None,
            waiting_worker: None,
            installing_worker: None,
            join_handle: None,
            control_sender: None,
            context: None,
            closing: None,
            client,
        }
    }

    fn note_worker_thread(
        &mut self,
        join_handle: JoinHandle<()>,
        control_sender: Sender<ServiceWorkerControlMsg>,
        context: ThreadSafeJSContext,
        closing: Arc<AtomicBool>,
    ) {
        assert!(self.join_handle.is_none());
        self.join_handle = Some(join_handle);

        assert!(self.control_sender.is_none());
        self.control_sender = Some(control_sender);

        assert!(self.context.is_none());
        self.context = Some(context);

        assert!(self.closing.is_none());
        self.closing = Some(closing);
    }

    /// <https://w3c.github.io/ServiceWorker/#get-newest-worker>
    fn get_newest_worker(&self) -> Option<ServiceWorker> {
        if let Some(worker) = self.active_worker.as_ref() {
            return Some(worker.clone());
        }
        if let Some(worker) = self.waiting_worker.as_ref() {
            return Some(worker.clone());
        }
        if let Some(worker) = self.installing_worker.as_ref() {
            return Some(worker.clone());
        }
        None
    }

    /// <https://w3c.github.io/ServiceWorker/#update-registration-state>
    fn update_registration_state(
        &mut self,
        target: RegistrationUpdateTarget,
        worker: Option<ServiceWorker>,
    ) {
        match target {
            RegistrationUpdateTarget::Active => {
                self.active_worker = worker;
            },
            RegistrationUpdateTarget::Waiting => {
                self.waiting_worker = worker;
            },
            RegistrationUpdateTarget::Installing => {
                self.installing_worker = worker;
            },
        }

        // TODO: queue registration update tasks.
    }

    /// <https://w3c.github.io/ServiceWorker/#activate>
    fn activate(&mut self, constellation_sender: GenericSender<ServiceWorkerManagerMsg>) {
        // Step 1: If registration’s waiting worker is null, abort these steps.
        if self.waiting_worker.is_none() {
            return;
        }

        // Step 2: If registration’s active worker is not null, then:
        if let Some(active_worker) = self.active_worker.as_mut() {
            // Step 2.1: Terminate registration’s active worker.
            // TODO: terminate.

            // Step 2.2: Run the Update Worker State algorithm passing registration’s active worker and "redundant" as the arguments.
            update_worker_state(
                active_worker,
                ServiceWorkerState::Redundant,
                constellation_sender.clone(),
            );
        }

        // Step 3: Run the Update Registration State algorithm passing registration,
        // "active"
        // and registration’s waiting worker as the arguments.
        let waiting_worker = self.waiting_worker.take();
        self.update_registration_state(RegistrationUpdateTarget::Active, waiting_worker);

        // Step 4: Run the Update Registration State algorithm passing registration,
        // "waiting"
        // and null as the arguments.
        self.update_registration_state(RegistrationUpdateTarget::Waiting, None);

        // Step 5: Run the Update Worker State algorithm
        // passing registration’s active worker
        // and "activating" as the arguments.
        if let Some(active_worker) = self.active_worker.as_mut() {
            update_worker_state(
                active_worker,
                ServiceWorkerState::Activating,
                constellation_sender.clone(),
            );
        }

        // Step 6: Let matchedClients be a list of service worker clients
        // whose creation URL matches registration’s storage key
        // and registration’s scope url.
        // TODO.

        // Step 7: For each client of matchedClients,
        // queue a task on client’s responsible event loop,
        // using the DOM manipulation task source,
        // to run the following substeps:
        // TODO.

        // Step 8: For each service worker client client who is using registration:
        // TODO.

        // Step 9: Let activeWorker be registration’s active worker.
        // TODO.

        // Step 10: If the result of running the Should Skip Event algorithm with activeWorker
        // and "activate" is false, then:
        // TODO.
        // Step 10.1. If the result of running the Run Service Worker algorithm
        // with activeWorker is not failure, then:
        // TODO.: Currently done in `handle_update_job` but should be done here as well.
        // It is roughly implemented in `update_serviceworker` but not fully spec-conforming
        // Step 10.1.1. Queue a task task on activeWorker’s event loop using
        // the DOM manipulation task source to run the following steps:
        if let Some(ref active_worker) = self.active_worker &&
            active_worker
                .send_message(ServiceWorkerScriptMsg::ActivateEvent)
                .is_err()
        {
            warn!("Failed to send activate event to service worker");
        }
        // Step 10.1.2. Wait for task to have executed or been discarded.
        // TODO
        // Step 10.1.3. Wait for the step labeled WaitForAsynchronousExtensions to complete.
        // TODO

        // Step 11: Run the Update Worker State algorithm passing registration’s active worker
        // and "activated" as the arguments.
        if let Some(active_worker) = self.active_worker.as_mut() {
            update_worker_state(
                active_worker,
                ServiceWorkerState::Activated,
                constellation_sender,
            );
        }
    }
}

/// A structure managing all registrations and workers for a given origin.
pub struct ServiceWorkerManager {
    /// <https://w3c.github.io/ServiceWorker/#dfn-scope-to-registration-map>
    registrations: HashMap<ServoUrl, ServiceWorkerRegistration>,
    // own sender to send messages here
    own_sender: GenericSender<ServiceWorkerMsg>,
    /// Sender of messages to the constellation.
    constellation_sender: GenericSender<ServiceWorkerManagerMsg>,
    // receiver to receive messages from constellation
    own_port: RoutedReceiver<ServiceWorkerMsg>,
    // to receive resource messages
    resource_receiver: RoutedReceiver<CustomResponseMediator>,
    /// A shared [`FontContext`] to use for all service workers spawned by this [`ServiceWorkerManager`].
    font_context: Arc<FontContext>,
    /// Image factory used to provide each service worker with their own image cache.
    image_cache_factory: Arc<dyn ImageCacheFactory>,
    /// A shared [`CrossProcessPaintApi`] to use for all service workers spawned by this [`ServiceWorkerManager`].
    paint_api: CrossProcessPaintApi,
}

impl ServiceWorkerManager {
    fn new(
        own_sender: GenericSender<ServiceWorkerMsg>,
        constellation_sender: GenericSender<ServiceWorkerManagerMsg>,
        from_constellation_receiver: RoutedReceiver<ServiceWorkerMsg>,
        resource_port: RoutedReceiver<CustomResponseMediator>,
        font_context: Arc<FontContext>,
        paint_api: CrossProcessPaintApi,
        image_cache_factory: Arc<dyn ImageCacheFactory>,
    ) -> ServiceWorkerManager {
        // Install a pipeline-namespace in the current thread.
        PipelineNamespace::auto_install();

        ServiceWorkerManager {
            registrations: HashMap::new(),
            own_sender,
            constellation_sender,
            own_port: from_constellation_receiver,
            resource_receiver: resource_port,
            font_context,
            paint_api,
            image_cache_factory,
        }
    }

    pub(crate) fn get_matching_scope(&self, load_url: &ServoUrl) -> Option<ServoUrl> {
        for scope in self.registrations.keys() {
            if longest_prefix_match(scope, load_url) {
                return Some(scope.clone());
            }
        }
        None
    }

    fn handle_message(&mut self) {
        while let Ok(message) = self.receive_message() {
            let should_continue = match message {
                Message::FromConstellation(msg) => self.handle_message_from_constellation(*msg),
                Message::FromResource(msg) => self.handle_message_from_resource(msg),
            };
            if !should_continue {
                for registration in self.registrations.drain() {
                    // Signal shut-down, and join on the thread.
                    drop(registration);
                }
                break;
            }
        }
    }

    fn handle_message_from_resource(&mut self, mediator: CustomResponseMediator) -> bool {
        if serviceworker_enabled() &&
            let Some(scope) = self.get_matching_scope(&mediator.load_url) &&
            let Some(registration) = self.registrations.get(&scope) &&
            let Some(ref worker) = registration.active_worker
        {
            if worker
                .send_message(ServiceWorkerScriptMsg::Response(mediator))
                .is_err()
            {
                warn!("Failed to forward response to service worker");
            }
            return true;
        }
        let _ = mediator.response_chan.send(None);
        true
    }

    fn receive_message(&mut self) -> generic_channel::ReceiveResult<Message> {
        select! {
            recv(self.own_port) -> result_msg => generic_channel::to_receive_result::<ServiceWorkerMsg>(result_msg).map(|msg| Message::FromConstellation(Box::new(msg))),
            recv(self.resource_receiver) -> result_msg => generic_channel::to_receive_result::<CustomResponseMediator>(result_msg).map(Message::FromResource),
        }
    }

    fn handle_message_from_constellation(&mut self, msg: ServiceWorkerMsg) -> bool {
        match msg {
            ServiceWorkerMsg::Timeout(_scope) => {
                // TODO: https://w3c.github.io/ServiceWorker/#terminate-service-worker
            },
            ServiceWorkerMsg::ServiceWorkerUpdateFound(registration_id) => {
                for registration in self.registrations.values() {
                    if let Some(ref control_sender) = registration.control_sender &&
                        control_sender
                            .send(ServiceWorkerControlMsg::ServiceWorkerUpdateFound(
                                registration_id,
                            ))
                            .is_err()
                    {
                        warn!(
                            "Failed to forward service worker update found from script to worker."
                        );
                    }
                }
            },
            ServiceWorkerMsg::ForwardDOMMessage(msg, scope_url) => {
                if let Some(registration) = self.registrations.get_mut(&scope_url) {
                    if let Some(ref worker) = registration.active_worker {
                        worker.forward_dom_message(msg);
                    } else if let Some(ref worker) = registration.waiting_worker {
                        worker.forward_dom_message(msg);
                    } else if let Some(ref worker) = registration.installing_worker {
                        worker.forward_dom_message(msg);
                    }
                }
            },
            ServiceWorkerMsg::FinishInstall(worker_id) => {
                // Find the relevant worker in the registration map.
                let mut url = None;
                for (scope_url, registration) in self.registrations.iter() {
                    if let Some(worker) = &registration.installing_worker &&
                        worker.id == worker_id
                    {
                        url = Some(scope_url.clone());
                        break;
                    }
                }
                if let Some(url) = url {
                    // <https://w3c.github.io/ServiceWorker/#install>
                    // Now that the waiting condition of step 21 has been met,
                    // we can continue.
                    // Step 22: Invoke Try Activate with registration.
                    self.try_activate_registration(url);
                }
            },
            ServiceWorkerMsg::ForwardWorkerMessage {
                data,
                url,
                source,
                origin,
            } => {
                let Some(registration) = self.registrations.get(&url) else {
                    warn!("No registration found for scope URL when forwarding message to worker.");
                    return true;
                };
                let script_url = if let Some(worker) = registration.active_worker.as_ref() {
                    worker.script_url.clone()
                } else if let Some(worker) = registration.waiting_worker.as_ref() {
                    worker.script_url.clone()
                } else if let Some(worker) = registration.installing_worker.as_ref() {
                    worker.script_url.clone()
                } else {
                    warn!("No worker found for scope URL when forwarding message to worker.");
                    return true;
                };
                if registration
                    .client
                    .send(ServiceWorkerAlgorithmResult::MessageFromWorker {
                        message: data,
                        source,
                        scope_url: url,
                        script_url,
                        origin,
                    })
                    .is_err()
                {
                    warn!("Failed to forward message from worker to script.");
                }
            },
            ServiceWorkerMsg::HandleAlgorithm(algorithm) => match algorithm {
                ServiceWorkerAlgorithm::StartRegister(job) => {
                    self.handle_register_job(job);
                },
                ServiceWorkerAlgorithm::Unregister(job) => {
                    self.handle_unregister_job(job);
                },
                ServiceWorkerAlgorithm::MatchServiceWorkerRegistration {
                    storage_key,
                    client_url,
                    result_handler,
                } => {
                    self.handle_match_registration(storage_key, client_url, result_handler);
                },
            },
            ServiceWorkerMsg::Exit => return false,
            ServiceWorkerMsg::SetNetworkOnlineState(online) => {
                for registration in self.registrations.values() {
                    for worker in [
                        &registration.active_worker,
                        &registration.waiting_worker,
                        &registration.installing_worker,
                    ] {
                        let Some(worker) = worker else { continue };
                        if worker
                            .send_message(ServiceWorkerScriptMsg::SetNetworkOnlineState(online))
                            .is_err()
                        {
                            warn!("Failed to send network online state to service worker.");
                        }
                    }
                }
            },
        }
        true
    }

    /// <https://w3c.github.io/ServiceWorker/#try-activate>
    fn try_activate_registration(&mut self, url: ServoUrl) {
        if let Some(registration) = self.registrations.get_mut(&url) {
            // Step 1: If registration’s waiting worker is null, return.
            if registration.waiting_worker.is_none() {
                return;
            }

            // Step 2: If registration’s active worker is not null and registration’s active worker’s state is "activating", return.
            if let Some(active_worker) = registration.active_worker.as_ref() &&
                active_worker.state == ServiceWorkerState::Activating
            {
                return;
            }

            // Step 3: Invoke Activate with registration if either of the following is true:
            // - registration’s active worker is null.
            // - The result of running Service Worker Has No Pending Events with registration’s active worker is true,
            // and no service worker client is using registration
            // or registration’s waiting worker’s skip waiting flag is set.
            // Note: Has No Pending Events is not implemented yet,
            // for now only using the first condition.
            if registration.active_worker.is_none() {
                registration.activate(self.constellation_sender.clone());
            }
        }
    }

    /// <https://w3c.github.io/ServiceWorker/#unregister>
    fn handle_unregister_job(&mut self, job: Job) {
        // Step 1: Let registration be the result of running Get Registration given job’s storage key and job’s scope url.
        if self.registrations.remove(&job.scope_url).is_none() {
            // Step 2: If registration is null, then:
            // Step 2.1: Invoke Resolve Job Promise with job and false.
            if job
                .client
                .send(ServiceWorkerAlgorithmResult::Job(
                    JobResult::ResolvePromise(JobResultValue::Unregister(false)),
                ))
                .is_err()
            {
                warn!("Failed to send unregister result to script.");
            }
            // Step 2.2: Invoke Finish Job with job and abort these steps.
            // TODO: Finish Job.
            return;
        };

        // Step 3: Remove registration map[(registration’s storage key, job’s scope url)].
        // Note: done by removing the registration from the map above.

        // Step 4: Invoke Resolve Job Promise with job and true.
        if job
            .client
            .send(ServiceWorkerAlgorithmResult::Job(
                JobResult::ResolvePromise(JobResultValue::Unregister(true)),
            ))
            .is_err()
        {
            warn!("Failed to send unregister result to script.");
        }

        // Step 5: Invoke Try Clear Registration with registration.
        // TODO: Try Clear Registration.

        // Step 6: Invoke Finish Job with job.
        // TODO: Finish Job.
    }

    /// <https://w3c.github.io/ServiceWorker/#match-service-worker-registration>
    fn handle_match_registration(
        &self,
        storage_key: StorageKey,
        client_url: ServoUrl,
        result_handler: GenericCallback<ServiceWorkerAlgorithmResult>,
    ) {
        // Step 1: Run the following steps atomically.
        // Note: done using the channel from which this message was received.

        // Step 2: Let clientURLString be serialized clientURL.
        let client_url_string = client_url.as_str();

        // Step 3: Let matchingScopeString be the empty string.
        let mut matching_scope_string = String::new();

        // Step 4: Let scopeStringSet be an empty list.
        let mut scope_string_set = Vec::new();

        // Step 5: For each (entry storage key, entry scope) of registration map’s keys:
        for (entry_origin, entry_scope) in self.registrations.keys().map(|k| (k.origin(), k)) {
            // Step 5.1. If storage key equals entry storage key, then append entry scope to the end of scopeStringSet.
            if storage_key.origin() == &entry_origin {
                scope_string_set.push(entry_scope.as_str());
            }
        }

        // Step 6: Set matchingScopeString to the longest value in scopeStringSet which the value of clientURLString starts with, if it exists.
        for scope in scope_string_set {
            if client_url_string.starts_with(scope) && scope.len() > matching_scope_string.len() {
                matching_scope_string = scope.to_owned();
            }
        }

        // Step 7: Let matchingScope be null.
        let mut matching_scope = None;

        // Step 8: If matchingScopeString is not the empty string, then:
        if !matching_scope_string.is_empty() {
            // Step 8.1. Set matchingScope to the result of parsing matchingScopeString.
            let Ok(parsed_matching_scope) = ServoUrl::parse(&matching_scope_string) else {
                error!("Failed to parse matching scope string as URL.");
                if result_handler
                    .send(ServiceWorkerAlgorithmResult::MatchServiceWorkerRegistration(None))
                    .is_err()
                {
                    warn!("Failed to send match registration result to script.");
                }
                return;
            };
            matching_scope = Some(parsed_matching_scope);

            // Step 8.2: Assert: matchingScope’s origin and clientURL’s origin are same origin.
            debug_assert_eq!(
                matching_scope.as_ref().unwrap().origin(),
                client_url.origin()
            );
        }

        let Some(matching_scope) = matching_scope else {
            if result_handler
                .send(ServiceWorkerAlgorithmResult::MatchServiceWorkerRegistration(None))
                .is_err()
            {
                warn!("Failed to send match registration result to script.");
            }
            return;
        };

        // Step 9: Return the result of running Get Registration given storage key and matchingScope.
        let registration = self.registrations.get(&matching_scope);
        let info = registration
            .as_ref()
            .map(|registration| ServiceWorkerRegistrationInfo {
                scope_url: matching_scope,
                script_url: registration
                    .get_newest_worker()
                    .expect("Registration should have a worker.")
                    .script_url,
                storage_key,
                id: registration.id,
                installing_worker: registration
                    .installing_worker
                    .as_ref()
                    .map(|worker| worker.id),
                waiting_worker: registration.waiting_worker.as_ref().map(|worker| worker.id),
                active_worker: registration.active_worker.as_ref().map(|worker| worker.id),
            });
        if result_handler
            .send(ServiceWorkerAlgorithmResult::MatchServiceWorkerRegistration(info))
            .is_err()
        {
            warn!("Failed to send match registration result to script.");
        }
    }

    /// <https://w3c.github.io/ServiceWorker/#register-algorithm>
    fn handle_register_job(&mut self, mut job: Job) {
        // Step 1: If the result of running potentially trustworthy origin with the origin of job’s script url as the argument is Not Trusted, then:
        if !job.script_url.origin().is_potentially_trustworthy() {
            // Step 1.1: Invoke Reject Job Promise with job and "SecurityError" DOMException.
            if job
                .client
                .send(ServiceWorkerAlgorithmResult::Job(JobResult::RejectPromise(
                    JobError::SecurityError,
                )))
                .is_err()
            {
                warn!("Failed to send reject job promise result to script.");
            }

            // TODO Step 1.2: Invoke Finish Job with job and abort these steps.
            // TODO: Finish Job.
            return;
        }

        // Step 2: If job’s script url’s origin and job’s referrer’s origin are not same origin, then:
        // Step 3: If job’s scope url’s origin and job’s referrer’s origin are not same origin, then:
        // Note: both steps done in one conditional.
        if job.script_url.origin() != job.referrer.origin() ||
            job.scope_url.origin() != job.referrer.origin()
        {
            // Step 2.1: Invoke Reject Job Promise with job and "SecurityError" DOMException
            if job
                .client
                .send(ServiceWorkerAlgorithmResult::Job(JobResult::RejectPromise(
                    JobError::SecurityError,
                )))
                .is_err()
            {
                warn!("Failed to send reject job promise result to script.");
            }

            // TODO Step 2.2: Invoke Finish Job with job and abort these steps.
            return;
        }

        // Step 4: Let registration be the result of running Get Registration given job’s storage key and job’s scope url.
        if let Some(registration) = self.registrations.get(&job.scope_url) {
            // Step 5: If registration is not null, then:

            // Step 5.1: Let newestWorker be the result of running the Get Newest Worker algorithm passing registration as the argument.
            let newest_worker = registration.get_newest_worker();

            // step 5.2: If newestWorker is not null,
            // job’s script url equals newestWorker’s script url,
            // job’s worker type equals newestWorker’s type,
            // and job’s update via cache mode’s value equals registration’s update via cache mode, then:
            if newest_worker.is_some() &&
                newest_worker.as_ref().unwrap().script_url == job.script_url
            {
                // TODO: Check worker type and cache mode.

                // Step 5.2.1: Invoke Resolve Job Promise with job and registration.
                let client = job.client.clone();
                let _ = client.send(ServiceWorkerAlgorithmResult::Job(
                    JobResult::ResolvePromise(JobResultValue::Register(
                        ServiceWorkerRegistrationInfo {
                            scope_url: job.scope_url.clone(),
                            script_url: job.script_url.clone(),
                            storage_key: job.storage_key.clone(),
                            id: registration.id,
                            installing_worker: registration
                                .installing_worker
                                .as_ref()
                                .map(|worker| worker.id),
                            waiting_worker: registration
                                .waiting_worker
                                .as_ref()
                                .map(|worker| worker.id),
                            active_worker: registration
                                .active_worker
                                .as_ref()
                                .map(|worker| worker.id),
                        },
                    )),
                ));

                // Step 5.2.2: Invoke Finish Job with job and abort these steps.
                // TODO: Finish Job.
                return;
            }
        } else {
            // Step 6: Else
            // Step 6.1: Invoke Set Registration algorithm with job’s storage key, job’s scope url, and job’s update via cache mode.
            let new_registration = ServiceWorkerRegistration::new(job.client.clone());
            self.registrations
                .insert(job.scope_url.clone(), new_registration);
        }
        // Step 7: Invoke Update algorithm passing job as the argument.
        job.job_type = JobType::Update;
        self.handle_update_job(job);
    }

    /// <https://www.w3.org/TR/service-workers/#install>
    fn install(&mut self, job: Job, mut new_worker: ServiceWorker) {
        // Step 1. Let installFailed be false.
        let mut install_failed = false;

        // Step 2. Let newestWorker be the result of running
        // Get Newest Worker algorithm passing registration as its argument.
        //
        // We only need to check if it exists later, so store as bool instead
        let newest_worker = self
            .registrations
            .get(&job.scope_url)
            .is_some_and(|registration| registration.get_newest_worker().is_some());

        // Step 3. Set registration’s update via cache mode to job’s update via cache mode.
        // TODO

        // Step 5: Run the Update Worker State algorithm
        // passing registration’s installing worker and "installing" as the arguments.
        // Note: running now so that the worker passed to the registration below is in the right state.
        // TODO: review how workers are passed around and mutated in this module.
        update_worker_state(
            &mut new_worker,
            ServiceWorkerState::Installing,
            self.constellation_sender.clone(),
        );

        let (registration_id, installing_worker_id, waiting_worker_id, active_worker_id) = {
            let Some(registration) = self.registrations.get_mut(&job.scope_url) else {
                error!("Registration should exist when installing a worker.");
                return;
            };

            // Step 4: Run the Update Registration State algorithm passing registration, "installing" and worker as the arguments.
            registration.update_registration_state(
                RegistrationUpdateTarget::Installing,
                Some(new_worker.clone()),
            );
            (
                registration.id,
                registration
                    .installing_worker
                    .as_ref()
                    .map(|worker| worker.id),
                registration.waiting_worker.as_ref().map(|worker| worker.id),
                registration.active_worker.as_ref().map(|worker| worker.id),
            )
        };

        // Step 6. Invoke Resolve Job Promise with job and registration
        let client = job.client.clone();
        if client
            .send(ServiceWorkerAlgorithmResult::Job(
                JobResult::ResolvePromise(JobResultValue::Register(
                    ServiceWorkerRegistrationInfo {
                        scope_url: job.scope_url.clone(),
                        storage_key: job.storage_key.clone(),
                        script_url: job.script_url.clone(),
                        id: registration_id,
                        installing_worker: installing_worker_id,
                        waiting_worker: waiting_worker_id,
                        active_worker: active_worker_id,
                    },
                )),
            ))
            .is_err()
        {
            warn!("Failed to send resolve job promise result to script.");
        }

        // Step 7. Let settingsObjects be all environment settings
        // objects whose origin is registration’s scope url’s origin.
        // Step 8. For each settingsObject of settingsObjects,
        // queue a task on settingsObject’s responsible event loop in the
        // DOM manipulation task source to run the following steps:
        if self
            .constellation_sender
            .send(ServiceWorkerManagerMsg::UpdateFound {
                registration_id,
                origin: new_worker.script_url.origin(),
            })
            .is_err()
        {
            error!("Failed to send UpdateFound message to constellation.");
        }

        // Step 9. Let installingWorker be registration’s installing worker.
        //
        // That's set to new_worker instead.

        // Step 10. If the result of running the Should Skip Event algorithm
        // with installingWorker and "install" is false, then:
        // TODO
        // Step 10.1. Let forceBypassCache be true if job’s
        // force bypass cache flag is set, and false otherwise.
        // TODO
        // Step 10.2. If the result of running the Run Service Worker algorithm
        // with installingWorker and forceBypassCache is failure, then:
        // TODO
        // Step 10.3. Else:
        // Step 10.3.1. Queue a task task on installingWorker’s event loop
        // using the DOM manipulation task source to run the following steps:
        // If task is discarded, set installFailed to true.
        if new_worker
            .send_message(ServiceWorkerScriptMsg::InstallEvent)
            .is_err()
        {
            install_failed = true;
        }

        // Step 10.3.2. Wait for task to have executed or been discarded.
        // TODO
        // Step 10.3.3. Wait for the step labeled WaitForAsynchronousExtensions to complete.
        // TODO

        // Step 11. If installFailed is true, then:
        if install_failed {
            // Step 11.1. Run the Update Worker State algorithm passing registration’s
            // installing worker and "redundant" as the arguments.
            update_worker_state(
                &mut new_worker,
                ServiceWorkerState::Redundant,
                self.constellation_sender.clone(),
            );

            // Step 11.2. Run the Update Registration State algorithm passing registration,
            // "installing" and null as the arguments.
            {
                let Some(registration) = self.registrations.get_mut(&job.scope_url) else {
                    error!("Registration should exist when installing a worker.");
                    return;
                };
                registration.update_registration_state(RegistrationUpdateTarget::Installing, None);
            }

            // Step 11.3. If newestWorker is null, then remove registration
            // map[(registration’s storage key, serialized registration’s scope url)].
            if !newest_worker {
                self.registrations.remove(&job.scope_url);
            }

            // Step 11.4. Invoke Finish Job with job and abort these steps.
            return;
        }

        // Step 19: Run the Update Worker State algorithm
        // passing registration’s waiting worker and "installed" as the arguments.
        // Note: running here so the worker passed to the registration below is in the right state.
        update_worker_state(
            &mut new_worker,
            ServiceWorkerState::Installed,
            self.constellation_sender.clone(),
        );

        let Some(registration) = self.registrations.get_mut(&job.scope_url) else {
            error!("Registration should exist when installing a worker.");
            return;
        };

        // Step 17: Run the Update Registration State algorithm passing registration,
        // "waiting" and registration’s installing worker as the arguments.
        registration.update_registration_state(RegistrationUpdateTarget::Waiting, Some(new_worker));

        // Step 18: Run the Update Registration State algorithm passing registration, "installing" and null as the arguments.
        // TODO: registration.update_registration_state(RegistrationUpdateTarget::Installing, None);
        // Note: commenting out for now, because it causes errors in tests,
        // probably because we are still lacking functionality elsewhere.

        // Step 20: Wait for all the tasks queued by Update Worker State invoked in this algorithm to have executed.
        // Note: the algorithm will continue in the handler for the ServiceWorkerMsg::FinishInstall message.

        // Step 21. Invoke Try Activate with registration.
        self.try_activate_registration(job.scope_url);
    }

    /// <https://w3c.github.io/ServiceWorker/#update>
    fn handle_update_job(&mut self, job: Job) {
        // Step 1: Get registation
        let (job, new_worker) =
            if let Some(registration) = self.registrations.get_mut(&job.scope_url) {
                // Step 3.
                let newest_worker = registration.get_newest_worker();

                // Step 4.
                if let Some(worker) = newest_worker &&
                    worker.script_url != job.script_url
                {
                    let _ = job.client.send(ServiceWorkerAlgorithmResult::Job(
                        JobResult::RejectPromise(JobError::TypeError),
                    ));
                    return;
                }

                let scope_things = job
                    .scope_things
                    .clone()
                    .expect("Update job should have scope things.");

                let image_cache = self.image_cache_factory.create(
                    scope_things.webview_id,
                    scope_things.init.pipeline_id,
                    &self.paint_api,
                    Arc::new(SvgFontResolver::new(self.font_context.clone())),
                );

                // Very roughly steps 5 to 18.
                // TODO: implement all steps precisely.
                let (new_worker, join_handle, control_sender, context, closing) =
                    update_serviceworker(
                        registration.id,
                        self.own_sender.clone(),
                        job.scope_url.clone(),
                        scope_things,
                        self.font_context.clone(),
                        image_cache,
                    );

                // Since we've just started the worker thread, ensure we can shut it down later.
                registration.note_worker_thread(join_handle, control_sender, context, closing);

                (job, new_worker)
            } else {
                // Step 2
                let _ =
                    job.client
                        .send(ServiceWorkerAlgorithmResult::Job(JobResult::RejectPromise(
                            JobError::TypeError,
                        )));
                return;
            };
        // Step 17: Else, invoke Install algorithm with job, worker, and registration as its arguments.
        self.install(job, new_worker);
    }
}

/// <https://w3c.github.io/ServiceWorker/#update-worker-state>
fn update_worker_state(
    worker: &mut ServiceWorker,
    state: ServiceWorkerState,
    constellation_sender: GenericSender<ServiceWorkerManagerMsg>,
) {
    // Step 1: Assert: state is not "parsed".
    debug_assert!(!matches!(state, ServiceWorkerState::Parsed));

    // Step 2: Set worker’s state to state.
    worker.state = state.clone();

    // Step 3: Let settingsObjects be all environment settings objects whose origin is worker’s script url’s origin.
    // Step 4: For each settingsObject of settingsObjects, queue a task on settingsObject’s responsible event loop.
    // Note: task will be queued to all pipelines for the script origin by the constellation.
    let origin = worker.script_url.origin();
    if constellation_sender
        .send(ServiceWorkerManagerMsg::UpdateWorkerState {
            worker_id: worker.id,
            state,
            origin,
        })
        .is_err()
    {
        error!("Failed to send UpdateWorkerState message to constellation.");
    }
}

/// <https://w3c.github.io/ServiceWorker/#update>
fn update_serviceworker(
    registration_id: ServiceWorkerRegistrationId,
    own_sender: GenericSender<ServiceWorkerMsg>,
    scope_url: ServoUrl,
    mut scope_things: ScopeThings,
    font_context: Arc<FontContext>,
    image_cache: Arc<dyn ImageCache>,
) -> (
    ServiceWorker,
    JoinHandle<()>,
    Sender<ServiceWorkerControlMsg>,
    ThreadSafeJSContext,
    Arc<AtomicBool>,
) {
    let (sender, receiver) = unbounded();
    #[cfg(feature = "devtools")]
    let devtools_receiver = {
        use devtools_traits::{DevtoolsPageInfo, ScriptToDevtoolsControlMsg};

        let (devtools_sender, devtools_receiver) = generic_channel::channel().unwrap();

        scope_things.init.from_devtools_sender = Some(devtools_sender);

        if let Some(ref chan) = scope_things.devtools_chan &&
            let Some(ref sender) = scope_things.init.from_devtools_sender
        {
            let page_info = DevtoolsPageInfo {
                title: format!("Service Worker for {}", scope_things.script_url),
                url: scope_things.script_url.clone(),
                is_top_level_global: false,
                is_service_worker: true,
            };
            let _ = chan.send(ScriptToDevtoolsControlMsg::NewGlobal(
                (
                    scope_things.browsing_context_id,
                    scope_things.init.pipeline_id,
                    Some(scope_things.worker_id),
                    scope_things.webview_id,
                ),
                sender.clone(),
                page_info,
            ));
        }

        Some(devtools_receiver)
    };

    #[cfg(not(feature = "devtools"))]
    let devtools_receiver = None;

    let worker_id = ServiceWorkerId::new();

    let (control_sender, control_receiver) = unbounded();
    let (context_sender, context_receiver) = unbounded();
    let closing = Arc::new(AtomicBool::new(false));

    let join_handle = ServiceWorkerGlobalScope::create_and_run_serviceworker_scope(
        registration_id,
        scope_things.clone(),
        sender.clone(),
        receiver,
        devtools_receiver,
        own_sender,
        scope_url,
        control_receiver,
        context_sender,
        closing.clone(),
        font_context,
        image_cache,
        worker_id,
    );

    let context = context_receiver
        .recv()
        .expect("Couldn't receive a context for worker.");

    (
        ServiceWorker::new(scope_things.script_url, sender, worker_id),
        join_handle,
        control_sender,
        context,
        closing,
    )
}

impl ServiceWorkerManagerFactory for ServiceWorkerManager {
    fn create(
        sw_senders: SWManagerSenders,
        origin: ImmutableOrigin,
        image_cache_factory: Arc<dyn ImageCacheFactory>,
    ) {
        let (resource_chan, resource_port) = generic_channel::channel().unwrap();

        let SWManagerSenders {
            constellation_sender,
            resource_threads,
            own_sender,
            receiver,
            system_font_service_sender,
            paint_api,
        } = sw_senders;

        let from_constellation = receiver.route_preserving_errors();
        let resource_port = resource_port.route_preserving_errors();
        let _ = resource_threads
            .core_thread
            .send(CoreResourceMsg::NetworkMediator(resource_chan, origin));

        let font_context = Arc::new(FontContext::new(
            SystemFontServiceProxy::new(&system_font_service_sender),
            paint_api.clone(),
            resource_threads,
        ));

        let swmanager_thread = move || {
            ServiceWorkerManager::new(
                own_sender,
                constellation_sender,
                from_constellation,
                resource_port,
                font_context,
                paint_api,
                image_cache_factory,
            )
            .handle_message()
        };
        if thread::Builder::new()
            .name("SvcWorkerManager".to_owned())
            .spawn(swmanager_thread)
            .is_err()
        {
            warn!("ServiceWorkerManager thread spawning failed");
        }
    }
}

pub(crate) fn serviceworker_enabled() -> bool {
    pref!(dom_serviceworker_enabled)
}
