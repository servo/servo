/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

#![cfg_attr(crown, allow(crown::jscontext_first_arg))]

use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender, after};
#[cfg(feature = "devtools")]
use devtools_traits::DevtoolScriptControlMsg;
use dom_struct::dom_struct;
use fonts::FontContext;
use js::context::JSContext;
use js::jsval::UndefinedValue;
use net_traits::CustomResponseMediator;
use net_traits::blob_url_store::UrlWithBlobClaim;
use net_traits::image_cache::ImageCache;
use net_traits::request::{CredentialsMode, Destination, InsecureRequestsPolicy, Referrer};
use rand::random;
use script_bindings::cell::DomRefCell;
use script_bindings::interfaces::HasOrigin;
use servo_base::generic_channel::{GenericReceiver, GenericSender, RoutedReceiver};
use servo_base::id::{
    BrowsingContextId, PipelineId, ScriptEventLoopId, ServiceWorkerId, ServiceWorkerRegistrationId,
    WebViewId,
};
use servo_config::pref;
use servo_constellation_traits::{
    ScopeThings, ServiceWorkerMsg, ServiceWorkerType, WorkerGlobalScopeInit, WorkerScriptLoadOrigin,
};
use servo_url::{MutableOrigin, ServoUrl};
use style::thread_state::{self, ThreadState};

use crate::dom::abstractworker::{MessageData, WorkerScriptMsg};
use crate::dom::abstractworkerglobalscope::{WorkerEventLoopMethods, run_worker_event_loop};
use crate::dom::bindings::codegen::Bindings::ClientBinding::FrameType;
use crate::dom::bindings::codegen::Bindings::ServiceWorkerGlobalScopeBinding;
use crate::dom::bindings::codegen::Bindings::ServiceWorkerGlobalScopeBinding::ServiceWorkerGlobalScopeMethods;
use crate::dom::bindings::codegen::Bindings::WorkerBinding::WorkerType;
use crate::dom::bindings::codegen::UnionTypes::ClientOrServiceWorkerOrMessagePort;
use crate::dom::bindings::inheritance::Castable;
use crate::dom::bindings::root::{DomRoot, MutNullableDom};
use crate::dom::bindings::str::DOMString;
use crate::dom::bindings::structuredclone;
use crate::dom::bindings::trace::{CustomTraceable, RootedTraceableBox};
use crate::dom::bindings::utils::define_all_exposed_interfaces;
use crate::dom::client::Client;
#[cfg(feature = "devtools")]
use crate::dom::debugger::debuggerglobalscope::DebuggerGlobalScope;
use crate::dom::dedicatedworkerglobalscope::{AutoWorkerReset, fetch_a_classic_worker_script};
use crate::dom::event::Event;
use crate::dom::eventtarget::EventTarget;
use crate::dom::extendableevent::ExtendableEvent;
use crate::dom::extendablemessageevent::ExtendableMessageEvent;
use crate::dom::globalscope::GlobalScope;
use crate::dom::html::htmlscriptelement::Script;
use crate::dom::serviceworker::installevent::InstallEvent;
use crate::dom::serviceworker::serviceworkerregistration::ServiceWorkerRegistration;
#[cfg(feature = "webgpu")]
use crate::dom::webgpu::identityhub::IdentityHub;
use crate::dom::worker::TrustedWorkerAddress;
use crate::dom::workers::workerglobalscope::{
    WorkerDebuggerGlobalScope, WorkerDevtoolsControlMsg, WorkerGlobalScope, interrupt_callback,
};
use crate::dom::{CookieStore, EventBubbles, EventCancelable};
use crate::messaging::{CommonScriptMsg, ScriptEventLoopSender};
use crate::realms::enter_auto_realm;
use crate::runtime::script_runtime::{IntroductionType, Runtime, ThreadSafeJSContext};
use crate::scripting::script_execution::RethrowErrors;
use crate::scripting::script_module::fetch_a_module_script_graph;
use crate::tasks::task_queue::{QueuedTask, QueuedTaskConversion, TaskQueue};

/// Messages used to control service worker event loop
#[derive(Debug, MallocSizeOf)]
pub(crate) enum ServiceWorkerScriptMsg {
    /// Message common to all workers
    CommonWorker(WorkerScriptMsg),
    /// Message to request a custom response by the service worker
    Response(CustomResponseMediator),
    /// Wake-up call from the task queue.
    WakeUp,
    /// Message to set online state on service worker
    SetNetworkOnlineState(bool),
    /// Fire the installevent on self
    InstallEvent,
    /// Fire the activateevent on self
    ActivateEvent,
}

impl QueuedTaskConversion for ServiceWorkerScriptMsg {
    fn pipeline_id(&self) -> Option<PipelineId> {
        // Workers always return None, since the pipeline_id is only used to check for document activity,
        // and this check does not apply to worker event-loops.
        None
    }

    fn into_queued_task(self) -> Option<QueuedTask> {
        let script_msg = match self {
            ServiceWorkerScriptMsg::CommonWorker(WorkerScriptMsg::Common(script_msg)) => script_msg,
            _ => return None,
        };
        let (event_category, task, pipeline_id, task_source) = match script_msg {
            CommonScriptMsg::Task(category, boxed, pipeline_id, task_source) => {
                (category, boxed, pipeline_id, task_source)
            },
            _ => return None,
        };
        Some(QueuedTask {
            worker: None,
            event_category,
            task,
            pipeline_id,
            task_source,
        })
    }

    fn from_queued_task(queued_task: QueuedTask) -> Self {
        let script_msg = CommonScriptMsg::Task(
            queued_task.event_category,
            queued_task.task,
            queued_task.pipeline_id,
            queued_task.task_source,
        );
        ServiceWorkerScriptMsg::CommonWorker(WorkerScriptMsg::Common(script_msg))
    }

    fn inactive_msg() -> Self {
        // Inactive is only relevant in the context of a browsing-context event-loop.
        panic!("Workers should never receive messages marked as inactive");
    }

    fn wake_up_msg() -> Self {
        ServiceWorkerScriptMsg::WakeUp
    }

    fn is_wake_up(&self) -> bool {
        matches!(self, ServiceWorkerScriptMsg::WakeUp)
    }
}

/// Messages sent from the owning registration.
pub(crate) enum ServiceWorkerControlMsg {
    ServiceWorkerUpdateFound(ServiceWorkerRegistrationId),
    /// Shutdown.
    Exit,
}

pub(crate) enum MixedMessage {
    ServiceWorker(ServiceWorkerScriptMsg),
    #[cfg(feature = "devtools")]
    Devtools(DevtoolScriptControlMsg),
    Control(ServiceWorkerControlMsg),
    Timer,
}

#[dom_struct]
pub(crate) struct ServiceWorkerGlobalScope {
    workerglobalscope: WorkerGlobalScope,

    #[no_trace]
    task_queue: TaskQueue<ServiceWorkerScriptMsg>,

    own_sender: Sender<ServiceWorkerScriptMsg>,

    /// A port on which a single "time-out" message can be received,
    /// indicating the sw should stop running,
    /// while still draining the task-queue
    // and running all enqueued, and not cancelled, tasks.
    #[no_trace]
    time_out_port: Receiver<Instant>,

    #[no_trace]
    swmanager_sender: GenericSender<ServiceWorkerMsg>,

    #[no_trace]
    scope_url: ServoUrl,

    #[ignore_malloc_size_of = "ImageCache"]
    #[no_trace]
    image_cache: Arc<dyn ImageCache>,

    /// A receiver of control messages,
    /// currently only used to signal shutdown.
    #[no_trace]
    control_receiver: Receiver<ServiceWorkerControlMsg>,

    #[no_trace]
    worker_id: ServiceWorkerId,

    /// Used to mimic the intent of
    /// <https://w3c.github.io/ServiceWorker/#dfn-containing-service-worker-registration>
    #[no_trace]
    registration_id: ServiceWorkerRegistrationId,

    /// <https://cookiestore.spec.whatwg.org/#globals>
    cookie_store: MutNullableDom<CookieStore>,

    #[no_trace]
    queued_worker_tasks: DomRefCell<Vec<MessageData>>,
}

impl WorkerEventLoopMethods for ServiceWorkerGlobalScope {
    type WorkerMsg = ServiceWorkerScriptMsg;
    type ControlMsg = ServiceWorkerControlMsg;
    type Event = MixedMessage;

    fn task_queue(&self) -> &TaskQueue<ServiceWorkerScriptMsg> {
        &self.task_queue
    }

    fn handle_event(&self, event: MixedMessage, cx: &mut JSContext) -> bool {
        self.handle_mixed_message(event, cx)
    }

    fn handle_worker_post_event(
        &self,
        _worker: &TrustedWorkerAddress,
    ) -> Option<AutoWorkerReset<'_>> {
        None
    }

    fn from_control_msg(msg: ServiceWorkerControlMsg) -> MixedMessage {
        MixedMessage::Control(msg)
    }

    fn from_worker_msg(msg: ServiceWorkerScriptMsg) -> MixedMessage {
        MixedMessage::ServiceWorker(msg)
    }

    #[cfg(feature = "devtools")]
    fn from_devtools_msg(msg: DevtoolScriptControlMsg) -> MixedMessage {
        MixedMessage::Devtools(msg)
    }

    fn from_timer_msg() -> MixedMessage {
        MixedMessage::Timer
    }

    fn control_receiver(&self) -> &Receiver<ServiceWorkerControlMsg> {
        &self.control_receiver
    }
}

impl ServiceWorkerGlobalScope {
    #[allow(clippy::too_many_arguments)]
    fn new_inherited(
        init: WorkerGlobalScopeInit,
        registration_id: ServiceWorkerRegistrationId,
        browsing_context_id: BrowsingContextId,
        webview_id: WebViewId,
        worker_url: ServoUrl,
        worker_type: WorkerType,
        from_devtools_receiver: Option<RoutedReceiver<WorkerDevtoolsControlMsg>>,
        runtime: Runtime,
        own_sender: Sender<ServiceWorkerScriptMsg>,
        receiver: Receiver<ServiceWorkerScriptMsg>,
        time_out_port: Receiver<Instant>,
        swmanager_sender: GenericSender<ServiceWorkerMsg>,
        scope_url: ServoUrl,
        control_receiver: Receiver<ServiceWorkerControlMsg>,
        closing: Arc<AtomicBool>,
        font_context: Arc<FontContext>,
        image_cache: Arc<dyn ImageCache>,
        worker_id: ServiceWorkerId,
    ) -> ServiceWorkerGlobalScope {
        ServiceWorkerGlobalScope {
            workerglobalscope: WorkerGlobalScope::new_inherited(
                init,
                webview_id,
                browsing_context_id,
                DOMString::new(),
                worker_type,
                worker_url,
                runtime,
                from_devtools_receiver,
                closing,
                #[cfg(feature = "webgpu")]
                Arc::new(IdentityHub::default()),
                // FIXME: investigate what environment this value comes from for service workers.
                InsecureRequestsPolicy::DoNotUpgrade,
                font_context,
                Some(ScriptEventLoopSender::ServiceWorker(own_sender.clone())),
                image_cache.codec(),
            ),
            task_queue: TaskQueue::new(receiver),
            own_sender,
            time_out_port,
            swmanager_sender,
            scope_url,
            control_receiver,
            worker_id,
            registration_id,
            image_cache,
            cookie_store: Default::default(),
            queued_worker_tasks: Default::default(),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        init: WorkerGlobalScopeInit,
        registration_id: ServiceWorkerRegistrationId,
        browsing_context_id: BrowsingContextId,
        webview_id: WebViewId,
        worker_url: ServoUrl,
        worker_type: WorkerType,
        from_devtools_receiver: Option<RoutedReceiver<WorkerDevtoolsControlMsg>>,
        runtime: Runtime,
        own_sender: Sender<ServiceWorkerScriptMsg>,
        receiver: Receiver<ServiceWorkerScriptMsg>,
        time_out_port: Receiver<Instant>,
        swmanager_sender: GenericSender<ServiceWorkerMsg>,
        scope_url: ServoUrl,
        control_receiver: Receiver<ServiceWorkerControlMsg>,
        closing: Arc<AtomicBool>,
        font_context: Arc<FontContext>,
        image_cache: Arc<dyn ImageCache>,
        debugger_global: Option<&WorkerDebuggerGlobalScope>,
        worker_id: ServiceWorkerId,
        cx: &mut JSContext,
    ) -> DomRoot<ServiceWorkerGlobalScope> {
        let scope = Box::new(ServiceWorkerGlobalScope::new_inherited(
            init,
            registration_id,
            browsing_context_id,
            webview_id,
            worker_url,
            worker_type,
            from_devtools_receiver,
            runtime,
            own_sender,
            receiver,
            time_out_port,
            swmanager_sender,
            scope_url,
            control_receiver,
            closing,
            font_context,
            image_cache,
            worker_id,
        ));
        let scope = ServiceWorkerGlobalScopeBinding::Wrap::<crate::DomTypeHolder>(
            cx,
            &scope.origin(),
            scope,
        );
        #[cfg(feature = "devtools")]
        scope
            .upcast::<WorkerGlobalScope>()
            .init_debugger_global(debugger_global, cx);

        scope
    }

    /// <https://w3c.github.io/ServiceWorker/#update>
    #[expect(unsafe_code)]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn create_and_run_serviceworker_scope(
        registration_id: ServiceWorkerRegistrationId,
        scope_things: ScopeThings,
        own_sender: Sender<ServiceWorkerScriptMsg>,
        receiver: Receiver<ServiceWorkerScriptMsg>,
        devtools_receiver: Option<GenericReceiver<WorkerDevtoolsControlMsg>>,
        swmanager_sender: GenericSender<ServiceWorkerMsg>,
        scope_url: ServoUrl,
        control_receiver: Receiver<ServiceWorkerControlMsg>,
        context_sender: Sender<ThreadSafeJSContext>,
        closing: Arc<AtomicBool>,
        font_context: Arc<FontContext>,
        image_cache: Arc<dyn ImageCache>,
        worker_id: ServiceWorkerId,
    ) -> JoinHandle<()> {
        let ScopeThings {
            script_url,
            init,
            worker_load_origin,
            browsing_context_id,
            webview_id,
            worker_type,
            request_client,
            ..
        } = scope_things;

        thread::Builder::new()
            .name(format!("SW:{}", script_url.debug_compact()))
            .spawn(move || {
                thread_state::initialize(ThreadState::SCRIPT | ThreadState::IN_WORKER);
                // There is no parent event loop to inherit from:
                // the service worker manager thread has none installed,
                // so each service worker gets its own, like shared workers do.
                ScriptEventLoopId::install(ScriptEventLoopId::new());
                let script_event_loop_sender =
                    ScriptEventLoopSender::ServiceWorker(own_sender.clone());
                let runtime = Runtime::new(Some(script_event_loop_sender.clone()));
                // SAFETY: We are in a new thread, so this first cx.
                // It is OK to have it separated of runtime here,
                // because it will never outlive it (runtime destruction happens at the end of this function
                let mut cx = unsafe { runtime.cx() };
                let cx = &mut cx;
                let context_for_interrupt = runtime.thread_safe_js_context();
                let _ = context_sender.send(context_for_interrupt);

                let worker_type = match worker_type {
                    ServiceWorkerType::Classic => WorkerType::Classic,
                    ServiceWorkerType::Module => WorkerType::Module,
                };

                let WorkerScriptLoadOrigin {
                    referrer_url,
                    pipeline_id,
                } = worker_load_origin;

                #[cfg(feature = "devtools")]
                let debugger_global = DebuggerGlobalScope::new_if_needed(
                    cx,
                    pipeline_id,
                    &init.to_devtools_sender,
                    &init.from_devtools_sender,
                    &init.mem_profiler_chan,
                    &init.time_profiler_chan,
                    &init.script_to_constellation_chan,
                    &init.script_to_embedder_chan,
                    &init.resource_threads,
                    &init.storage_threads,
                    #[cfg(feature = "webgpu")]
                    &Arc::new(IdentityHub::default()),
                );

                // Service workers are time limited
                // https://w3c.github.io/ServiceWorker/#service-worker-lifetime
                let sw_lifetime_timeout = pref!(dom_serviceworker_timeout_seconds) as u64;
                let time_out_port = after(Duration::new(sw_lifetime_timeout, 0));

                #[cfg(feature = "devtools")]
                let devtools_mpsc_port =
                    devtools_receiver.map(|receiver| receiver.route_preserving_errors());
                #[cfg(not(feature = "devtools"))]
                let devtools_mpsc_port = None;
                #[cfg(feature = "devtools")]
                let debugger_global_for_scope = debugger_global.as_deref();
                #[cfg(not(feature = "devtools"))]
                let debugger_global_for_scope: Option<&WorkerDebuggerGlobalScope> = None;

                #[cfg(feature = "devtools")]
                let devtools_enabled = init.to_devtools_sender.is_some();
                let service_worker_global_scope = ServiceWorkerGlobalScope::new(
                    init,
                    registration_id,
                    browsing_context_id,
                    webview_id,
                    script_url.clone(),
                    worker_type,
                    devtools_mpsc_port,
                    runtime,
                    own_sender,
                    receiver,
                    time_out_port,
                    swmanager_sender,
                    scope_url,
                    control_receiver,
                    closing,
                    font_context,
                    image_cache,
                    debugger_global_for_scope,
                    worker_id,
                    cx,
                );

                let worker_global_scope = service_worker_global_scope.upcast::<WorkerGlobalScope>();
                let global_scope = service_worker_global_scope.upcast::<GlobalScope>();

                #[cfg(feature = "devtools")]
                if devtools_enabled && let Some(debugger_global) = &debugger_global {
                    debugger_global.fire_add_debuggee(
                        cx,
                        global_scope,
                        pipeline_id,
                        Some(worker_global_scope.worker_id()),
                    );
                }

                let referrer = referrer_url
                    .map(Referrer::ReferrerUrl)
                    .unwrap_or_else(|| global_scope.get_referrer());
                let worker_url = UrlWithBlobClaim::for_url(script_url)
                    .expect("blob URLs are rejected during registration");

                // Step 7. Switching on job’s worker type, run these substeps with the following options:
                match worker_type {
                    // > Fetch a classic worker script given job’s serialized script url, job’s client,
                    // > "serviceworker", and the to-be-created environment settings object for this service worker.
                    WorkerType::Classic => fetch_a_classic_worker_script(
                        worker_global_scope,
                        worker_url,
                        request_client,
                        Destination::ServiceWorker,
                        Some(webview_id),
                        referrer,
                    ),
                    // > Fetch a module worker script graph given job’s serialized script url, job’s client,
                    // > "serviceworker", "same-origin", and the to-be-created environment settings object for this service worker.
                    WorkerType::Module => {
                        let this = service_worker_global_scope.clone();
                        fetch_a_module_script_graph(
                            cx,
                            global_scope,
                            worker_url,
                            request_client,
                            Destination::ServiceWorker,
                            referrer,
                            CredentialsMode::CredentialsSameOrigin,
                            Some(IntroductionType::WORKER),
                            move |cx, module_tree| {
                                let script = module_tree
                                    .map(|module| Script::Module(RootedTraceableBox::new(module)));
                                this.on_complete(cx, script);
                            },
                        );
                    },
                }

                let reporter_name = format!("service-worker-reporter-{}", random::<u64>());
                global_scope.mem_profiler_chan().run_with_memory_reporting(
                    || {
                        // https://w3c.github.io/ServiceWorker/#run-service-worker
                        // Step 9.9. Run the responsible event loop specified
                        // by settingsObject until it is destroyed.
                        // The worker processing model remains on this step
                        // until the event loop is destroyed,
                        // which happens after the closing flag is set to true,
                        // or until the worker has run beyond its allocated time.
                        while !worker_global_scope.is_closing() &&
                            !service_worker_global_scope.has_timed_out()
                        {
                            run_worker_event_loop(&*service_worker_global_scope, None, cx);
                        }
                    },
                    reporter_name,
                    script_event_loop_sender,
                    CommonScriptMsg::CollectReports,
                );

                global_scope.tear_down();
                worker_global_scope.clear_js_runtime();
            })
            .expect("Thread spawning failed")
    }

    /// Steps 8-16 of <https://w3c.github.io/ServiceWorker/#update>
    pub(crate) fn on_complete(&self, cx: &mut JSContext, script: Option<Script>) {
        // Step 8. If script is null or Is Async Module with script’s record,
        // script’s base URL, and « » is true, then:
        // TODO: Check for async module
        let Some(script) = script else {
            // Step 8.1. Invoke Reject Job Promise with job and TypeError.
            // TODO
            // Step 8.2. If newestWorker is null,
            // then remove registration map[(registration’s storage key, serialized scopeURL)].
            // TODO
            // Step 8.3. Invoke Finish Job with job and abort these steps.
            // TODO: Invoke finish job
            return;
        };

        // Step 9. If hasUpdatedResources is false, then:
        // TODO

        // Step 10. Let worker be a new service worker.
        // TODO

        // Step 11. Set worker’s script url to job’s script url,
        // worker’s script resource to script, worker’s type to job’s worker type,
        // and worker’s script resource map to updatedResourceMap.
        // TODO

        // Step 12. Append url to worker’s set of used scripts.
        // TODO

        // Step 13. Set worker’s script resource’s policy container to policyContainer.
        // TODO: This is already done in `WorkerGlobalScope::process_response_for_workerscope`, but
        // should be done here instead.

        // Step 14. Let forceBypassCache be true if job’s force bypass cache flag is set, and false otherwise.
        // TODO

        // Step 15. Let runResult be the result of running the Run Service Worker algorithm with worker and forceBypassCache.
        self.run_serviceworker(cx, script);

        // Step 16. If runResult is failure or an abrupt completion, then:
        // TODO
    }

    /// <https://w3c.github.io/ServiceWorker/#run-service-worker>
    fn run_serviceworker(&self, cx: &mut JSContext, script: Script) {
        // Step 4. Let script be serviceWorker’s script resource.
        //
        // That's `script` passed as argument

        // Step 5. Assert: script is not null.
        //
        // `script` is already passed as non-null as argument

        // Step 6. Let startFailed be false.
        let mut start_failed = false;

        // Step 7. Let workerGlobalScope be serviceWorker’s global object.
        //
        // That's `self`

        // Step 8. If workerGlobalScope is null:
        //
        // Not possible, we always have `self`

        // Step 9. Obtain agent for workerGlobalScope’s realm execution context,
        // and run the following steps in that context:
        let worker_global_scope = self.upcast::<WorkerGlobalScope>();
        #[expect(unsafe_code)]
        'agent_context: {
            let mut realm = enter_auto_realm(cx, self);
            let cx = &mut realm.current_realm();
            define_all_exposed_interfaces(cx, self.upcast());

            // Step 9.1. Set workerGlobalScope’s force bypass cache for
            // import scripts flag if forceBypassCache is true.
            // TODO

            // Step 9.2. If serviceWorker is an active worker,
            // and there are any tasks queued in serviceWorker’s containing
            // service worker registration’s task queues,
            // queue them to serviceWorker’s event loop’s task queues
            // in the same order using their original task sources.
            // TODO

            // Step 9.3. Let evaluationStatus be null.
            // TODO

            unsafe {
                // Handle interrupt requests
                js::rust::wrappers2::JS_AddInterruptCallback(cx, Some(interrupt_callback));
            }

            let global_scope = self.upcast::<GlobalScope>();
            match script {
                // Step 9.4. If script is a classic script, then:
                Script::Classic(script) => {
                    // Step 9.4.1. Set evaluationStatus to the result of running the classic script script.
                    if global_scope
                        .run_a_classic_script(cx, script, RethrowErrors::No, None)
                        .is_err()
                    {
                        // Step 9.4.2. If evaluationStatus.[[Value]] is empty, this means the script was not evaluated.
                        // Set startFailed to true and abort these steps.
                        start_failed = true;
                        break 'agent_context;
                    }
                },
                // Step 9.5. Otherwise, if script is a module script, then:
                Script::Module(module_tree) => {
                    // Step 9.5.1. Let evaluationPromise be the result of
                    // running the module script script, with report errors set to false.
                    global_scope.run_a_module_script(cx, module_tree);

                    // Step 9.5.2. Assert: evaluationPromise.[[PromiseState]] is not "pending".
                    // TODO
                    // Step 9.5.3. If evaluationPromise.[[PromiseState]] is "rejected":
                    // TODO
                    // Step 9.5.3.1. Set evaluationStatus to ThrowCompletion(evaluationPromise.[[PromiseResult]]).
                    // TODO
                    // Step 9.5.4. Otherwise:
                    // TODO
                    // Step 9.5.4.1. Set evaluationStatus to NormalCompletion(undefined).
                    // TODO
                },
                _ => unreachable!(),
            }

            // Step 9.7. Set serviceWorker’s start status to evaluationStatus.
            // TODO

            // Step 9.8. If script’s has ever been evaluated flag is unset, then:
            // TODO

            // Step 9.9. Run the responsible event loop specified by settingsObject until it is destroyed.
            //
            // At the end of the thread spawn in `create_and_run_serviceworker_scope` we already start
            // the event loop, but now we mark it as ready to process tasks
            worker_global_scope.mark_execution_ready();

            // Step 9.10. Clear workerGlobalScope’s map of active timers.
            // TODO
        }

        // Step 10. Wait for serviceWorker to be running, or for startFailed to be true.
        // TODO: Notify back to the activate algorithm in the serviceworker manager that
        // it should continue with this job. This requires implementation of the job queue.

        // Step 11. If startFailed is true, then return failure.
        if start_failed {
            warn!("Failed to start service worker");
            return;
        }

        // Step 12. Return serviceWorker’s start status.
        //
        // We don't return the start status, but we do need to flush
        // all queued tasks onto the event loop
        self.fire_queued_messages(cx);
    }

    fn handle_mixed_message(&self, msg: MixedMessage, cx: &mut JSContext) -> bool {
        match msg {
            #[cfg(feature = "devtools")]
            MixedMessage::Devtools(msg) => self
                .upcast::<WorkerGlobalScope>()
                .handle_devtools_message(msg, cx),
            MixedMessage::ServiceWorker(msg) => {
                self.handle_script_event(cx, msg);
            },
            MixedMessage::Control(ServiceWorkerControlMsg::Exit) => {
                return false;
            },
            MixedMessage::Control(ServiceWorkerControlMsg::ServiceWorkerUpdateFound(
                registration_id,
            )) => {
                self.upcast::<GlobalScope>()
                    .fire_update_found(cx, registration_id);
            },
            MixedMessage::Timer => {},
        }
        true
    }

    fn has_timed_out(&self) -> bool {
        // TODO: https://w3c.github.io/ServiceWorker/#service-worker-lifetime
        false
    }

    fn fire_queued_messages(&self, cx: &mut JSContext) {
        // TODO: Remove this when we properly wait for the event loop to have started
        // before we proceed with the activate process
        self.dispatch_install_event(cx);
        self.dispatch_activate_event(cx);

        let queue: Vec<_> = self.queued_worker_tasks.borrow_mut().drain(..).collect();
        for msg in queue {
            if self.upcast::<WorkerGlobalScope>().is_closing() {
                return;
            }
            self.handle_message_event(cx, msg);
        }
    }

    fn handle_script_event(&self, cx: &mut JSContext, msg: ServiceWorkerScriptMsg) {
        match msg {
            ServiceWorkerScriptMsg::CommonWorker(WorkerScriptMsg::DOMMessage(msg)) => {
                if !self.upcast::<WorkerGlobalScope>().is_execution_ready() {
                    self.queued_worker_tasks.borrow_mut().push(msg);
                } else {
                    self.handle_message_event(cx, msg);
                }
            },
            ServiceWorkerScriptMsg::CommonWorker(WorkerScriptMsg::Common(msg)) => {
                self.upcast::<WorkerGlobalScope>().process_event(msg, cx);
            },
            ServiceWorkerScriptMsg::Response(mediator) => {
                // TODO XXXcreativcoder This will eventually use a FetchEvent interface to fire event
                // when we have the Request and Response dom api's implemented
                // https://w3c.github.io/ServiceWorker/#fetchevent-interface
                self.upcast::<EventTarget>().fire_event(cx, atom!("fetch"));
                let _ = mediator.response_chan.send(None);
            },
            ServiceWorkerScriptMsg::WakeUp => {},
            ServiceWorkerScriptMsg::SetNetworkOnlineState(online) => {
                self.upcast::<WorkerGlobalScope>()
                    .set_network_online_state(online);
            },
            ServiceWorkerScriptMsg::InstallEvent => {
                // TODO: Change this to assert it is execution ready when we properly wait
                // for the event loop to have started before we proceed with the activate process
                if self.upcast::<WorkerGlobalScope>().is_execution_ready() {
                    self.dispatch_install_event(cx);
                }
            },
            ServiceWorkerScriptMsg::ActivateEvent => {
                // TODO: Change this to assert it is execution ready when we properly wait
                // for the event loop to have started before we proceed with the activate process
                if self.upcast::<WorkerGlobalScope>().is_execution_ready() {
                    self.dispatch_activate_event(cx);
                }
            },
        }
    }

    fn handle_message_event(&self, cx: &mut JSContext, msg: MessageData) {
        let scope = self.upcast::<WorkerGlobalScope>();
        let target = self.upcast();

        let mut realm = enter_auto_realm(cx, scope);
        let cx = &mut realm.current_realm();

        rooted!(&in(cx) let mut message = UndefinedValue());
        let client = Client::new(
            cx,
            scope.upcast(),
            self.swmanager_sender.clone(),
            self.scope_url.clone(),
            FrameType::None,
            self.worker_id,
        );
        if let Ok(ports) =
            structuredclone::read(cx, scope.upcast(), *msg.data, message.handle_mut())
        {
            ExtendableMessageEvent::dispatch_jsval(
                cx,
                target,
                scope.upcast(),
                message.handle(),
                Some(&ClientOrServiceWorkerOrMessagePort::Client(client)),
                ports,
            );
        } else {
            ExtendableMessageEvent::dispatch_error(cx, target, scope.upcast());
        }
    }

    /// Step 10.3.1 of <https://www.w3.org/TR/service-workers/#install>
    fn dispatch_install_event(&self, cx: &mut JSContext) {
        // Step 10.3.1.1. Let e be the result of creating an event with InstallEvent.
        // Step 10.3.1.2. Initialize e’s type attribute to install.
        let event = InstallEvent::new(
            cx,
            self,
            atom!("install"),
            EventBubbles::DoesNotBubble,
            EventCancelable::NotCancelable,
        );
        // Step 10.3.1.3. Dispatch e at installingWorker’s global object.
        event.upcast::<Event>().dispatch(cx, self.upcast(), false);
        // Step 10.3.1.4. WaitForAsynchronousExtensions: Run the following substeps in parallel:
        // TODO
    }

    /// Step 10.1.1 of <https://w3c.github.io/ServiceWorker/#activate>
    fn dispatch_activate_event(&self, cx: &mut JSContext) {
        // Step 10.1.1.1. Let e be the result of creating an event with ExtendableEvent.
        // Step 10.1.1.2. Initialize e’s type attribute to activate.
        let event = ExtendableEvent::new(cx, self, atom!("activate"), false, false);
        // Step 10.1.1.3. Dispatch e at activeWorker’s global object.
        event.upcast::<Event>().dispatch(cx, self.upcast(), false);
        // Step 10.1.1.4. WaitForAsynchronousExtensions: Wait, in parallel, until e is not active.
        // TODO
    }

    pub(crate) fn event_loop_sender(&self) -> ScriptEventLoopSender {
        ScriptEventLoopSender::ServiceWorker(self.own_sender.clone())
    }

    pub(crate) fn scope_url(&self) -> ServoUrl {
        self.scope_url.clone()
    }

    pub(crate) fn image_cache(&self) -> Arc<dyn ImageCache> {
        self.image_cache.clone()
    }
}

impl ServiceWorkerGlobalScopeMethods<crate::DomTypeHolder> for ServiceWorkerGlobalScope {
    // https://w3c.github.io/ServiceWorker/#dom-serviceworkerglobalscope-onmessage
    event_handler!(message, GetOnmessage, SetOnmessage);

    // https://w3c.github.io/ServiceWorker/#dom-serviceworkerglobalscope-onmessageerror
    event_handler!(messageerror, GetOnmessageerror, SetOnmessageerror);

    /// <https://w3c.github.io/ServiceWorker/#dom-serviceworkerglobalscope-registration>
    fn Registration(&self, cx: &mut JSContext) -> DomRoot<ServiceWorkerRegistration> {
        // > The registration getter steps are to return the result of
        // > getting the service worker registration object representing
        // > this’s service worker’s containing service worker registration
        // > in this’s relevant settings object.
        let scope_url = self.scope_url();
        self.upcast::<GlobalScope>().get_serviceworker_registration(
            cx,
            &scope_url, // Pass in dummy value as `script_url` which is actually unused
            &scope_url,
            self.registration_id,
            None,
            None,
            None,
        )
    }

    /// <https://cookiestore.spec.whatwg.org/#ServiceWorkerGlobalScope>
    fn CookieStore(&self, cx: &mut JSContext) -> DomRoot<CookieStore> {
        self.cookie_store
            .or_init(|| CookieStore::new(cx, self.upcast::<GlobalScope>()))
    }

    // https://cookiestore.spec.whatwg.org/#dom-serviceworkerglobalscope-oncookiechange
    event_handler!(cookiechange, GetOncookiechange, SetOncookiechange);

    // https://www.w3.org/TR/service-workers/#dom-serviceworkerglobalscope-oninstall
    event_handler!(install, GetOninstall, SetOninstall);

    // https://www.w3.org/TR/service-workers/#dom-serviceworkerglobalscope-onactivate
    event_handler!(activate, GetOnactivate, SetOnactivate);
}

impl HasOrigin for ServiceWorkerGlobalScope {
    fn origin(&self) -> MutableOrigin {
        self.upcast::<WorkerGlobalScope>().origin()
    }
}
