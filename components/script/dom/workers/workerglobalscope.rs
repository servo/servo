/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

#![cfg_attr(crown, allow(crown::jscontext_first_arg))]

use std::cell::{Cell, OnceCell, RefCell, RefMut};
use std::collections::HashSet;
use std::default::Default;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use bytes::{Bytes, BytesMut};
use content_security_policy::CspList;
#[cfg(feature = "devtools")]
use devtools_traits::DevtoolScriptControlMsg;
use dom_struct::dom_struct;
use encoding_rs::UTF_8;
use fonts::FontContext;
use headers::{HeaderMapExt, ReferrerPolicy as ReferrerPolicyHeader};
use js::context::JSContext;
#[cfg(feature = "devtools")]
use js::conversions::ToJSValConvertible;
use js::jsapi::{Heap, JSContext as RawJSContext, Value};
use js::realm::CurrentRealm;
use js::rust::{HandleValue, MutableHandleValue, ParentRuntime};
use mime::Mime;
use net_traits::policy_container::PolicyContainer;
use net_traits::request::{
    CredentialsMode, Destination, InsecureRequestsPolicy, ParserMetadata, RequestBuilder, RequestId,
};
use net_traits::{FetchMetadata, Metadata, NetworkError, ReferrerPolicy, ResourceFetchTiming};
use pixels::ImageCodec;
use profile_traits::mem::{ProcessReports, perform_memory_report};
use script_bindings::callback::RootedCallback;
use script_bindings::cell::{DomRefCell, Ref};
#[cfg(feature = "devtools")]
use script_bindings::conversions::root_from_handlevalue;
use script_bindings::domstring::TracedDOMString;
#[cfg(feature = "devtools")]
use script_bindings::reflector::DomObject;
#[cfg(feature = "devtools")]
use script_bindings::root::rooted_heap_handle;
use script_bindings::trace::CustomTraceable;
use servo_base::cross_process_instant::CrossProcessInstant;
use servo_base::generic_channel::{GenericSend, GenericSender, RoutedReceiver};
use servo_base::id::{BrowsingContextId, PipelineId, PipelineNamespace, WebViewId, WorkerId};
#[cfg(feature = "webgl")]
use servo_canvas_traits::webgl::WebGLChan;
use servo_constellation_traits::WorkerGlobalScopeInit;
use servo_url::{ImmutableOrigin, MutableOrigin, ServoUrl};
use style::Atom;
use timers::TimerScheduler;
use uuid::Uuid;

use crate::dom::Window;
use crate::dom::bindings::codegen::Bindings::ImageBitmapBinding::{
    ImageBitmapOptions, ImageBitmapSource,
};
use crate::dom::bindings::codegen::Bindings::MessagePortBinding::StructuredSerializeOptions;
use crate::dom::bindings::codegen::Bindings::ReportingObserverBinding::Report;
use crate::dom::bindings::codegen::Bindings::RequestBinding::RequestInit;
use crate::dom::bindings::codegen::Bindings::VoidFunctionBinding::VoidFunction;
use crate::dom::bindings::codegen::Bindings::WorkerBinding::WorkerType;
use crate::dom::bindings::codegen::Bindings::WorkerGlobalScopeBinding::WorkerGlobalScopeMethods;
use crate::dom::bindings::codegen::UnionTypes::{
    RequestOrUSVString, TrustedScriptOrString, TrustedScriptOrStringOrFunction,
    TrustedScriptURLOrUSVString,
};
use crate::dom::bindings::error::{Error, ErrorResult, Fallible};
use crate::dom::bindings::inheritance::Castable;
use crate::dom::bindings::refcounted::Trusted;
use crate::dom::bindings::root::{Dom, DomRoot, MutNullableDom};
use crate::dom::bindings::str::{DOMString, USVString};
use crate::dom::bindings::trace::HashMapTracedValues;
use crate::dom::bindings::utils::define_all_exposed_interfaces;
use crate::dom::crypto::Crypto;
use crate::dom::csp::{GlobalCspReporting, Violation, parse_csp_list_from_metadata};
use crate::dom::css::fontfaceset::FontFaceSet;
#[cfg(feature = "devtools")]
use crate::dom::debugger::debuggerglobalscope::DebuggerGlobalScope;
use crate::dom::dedicatedworkerglobalscope::DedicatedWorkerGlobalScope;
use crate::dom::globalscope::GlobalScope;
use crate::dom::htmlscriptelement::{SCRIPT_JS_MIMES, Script};
use crate::dom::idbfactory::IDBFactory;
use crate::dom::performance::performance::Performance;
use crate::dom::performance::performanceresourcetiming::InitiatorType;
use crate::dom::promise::RootedPromise;
use crate::dom::reporting::reportingendpoint::{ReportingEndpoint, SendReportsToEndpoints};
use crate::dom::reporting::reportingobserver::ReportingObserver;
use crate::dom::serviceworker::cachestorage::CacheStorage;
use crate::dom::serviceworkerglobalscope::ServiceWorkerGlobalScope;
use crate::dom::sharedworkerglobalscope::SharedWorkerGlobalScope;
use crate::dom::trustedtypes::trustedscripturl::TrustedScriptURL;
use crate::dom::trustedtypes::trustedtypepolicyfactory::TrustedTypePolicyFactory;
use crate::dom::types::{EventTarget, ImageBitmap};
#[cfg(feature = "webgpu")]
use crate::dom::webgpu::identityhub::IdentityHub;
use crate::dom::window::{base64_atob, base64_btoa};
use crate::dom::workerlocation::WorkerLocation;
use crate::dom::workernavigator::WorkerNavigator;
use crate::event_loop::timers::{IsInterval, OneshotTimers, TimerCallback};
use crate::fetch::fetch::{
    CspViolationsProcessor, Fetch, RequestWithGlobalScope, load_whole_resource,
};
use crate::fetch::network_listener::{
    FetchResponseListener, ResourceTimingListener, submit_timing,
};
use crate::messaging::{CommonScriptMsg, ScriptEventLoopReceiver, ScriptEventLoopSender};
use crate::realms::enter_auto_realm;
use crate::runtime::job_queue::{MicrotaskRunnable, UserMicrotask, job_queue_microtask_checkpoint};
use crate::runtime::script_runtime::{IntroductionType, Runtime, get_reports};
use crate::scripting::fetching_options::ScriptFetchOptions;
use crate::scripting::script_execution::{RethrowErrors, ScriptOptions};
use crate::scripting::script_module::{ModuleRequest, ModuleStatus};
use crate::sharedworker_host::{SharedWorkerContext, SharedWorkerThreadControl};
use crate::tasks::task::TaskCanceller;
use crate::tasks::task_manager::TaskManager;
use crate::url::ensure_blob_referenced_by_url_is_kept_alive;

#[cfg(feature = "devtools")]
pub(crate) type WorkerDevtoolsControlMsg = DevtoolScriptControlMsg;
#[cfg(not(feature = "devtools"))]
pub(crate) type WorkerDevtoolsControlMsg = ();

#[cfg(feature = "devtools")]
pub(crate) type WorkerDebuggerGlobalScope = DebuggerGlobalScope;
#[cfg(not(feature = "devtools"))]
pub(crate) type WorkerDebuggerGlobalScope = ();

/// <https://html.spec.whatwg.org/multipage/#animation-frames>
pub(crate) fn prepare_workerscope_init(
    global: &GlobalScope,
    caller_is_secure_context: bool,
    origin: ImmutableOrigin,
    #[cfg(feature = "devtools")] devtools_sender: Option<GenericSender<DevtoolScriptControlMsg>>,
    worker_id: Option<WorkerId>,
    #[cfg(feature = "webgl")] webgl_chan: Option<WebGLChan>,
) -> WorkerGlobalScopeInit {
    // An AnimationFrameProvider provider is considered supported if any of the following are true:
    // - provider is a Window.
    // - provider's owner set contains a Document object.
    // - Any of the DedicatedWorkerGlobalScope objects in provider's owner set are supported.
    let animation_frame_provider_supported = if global.downcast::<Window>().is_some() {
        true
    } else if let Some(dedicated) = global.downcast::<DedicatedWorkerGlobalScope>() {
        dedicated.animation_frame_provider_supported()
    } else {
        false
    };

    WorkerGlobalScopeInit {
        resource_threads: global.resource_threads().clone(),
        storage_threads: global.storage_threads().clone(),
        mem_profiler_chan: global.mem_profiler_chan().clone(),
        #[cfg(feature = "devtools")]
        to_devtools_sender: global.devtools_chan().cloned(),
        time_profiler_chan: global.time_profiler_chan().clone(),
        #[cfg(feature = "devtools")]
        from_devtools_sender: devtools_sender,
        script_to_constellation_chan: global.script_to_constellation_chan().sender,
        script_to_embedder_chan: global.script_to_embedder_chan().clone(),
        worker_id: worker_id.unwrap_or_else(|| WorkerId(Uuid::new_v4())),
        animation_frame_provider_supported,
        pipeline_id: global.pipeline_id(),
        origin,
        inherited_secure_context: Some(caller_is_secure_context),
        inherited_upgrade_insecure_navigations_set: global
            .upgrade_insecure_navigations_set()
            .clone(),
        unminify_js: global.unminify_javascript(),
        #[cfg(feature = "webgl")]
        webgl_chan,
        online: global.online(),
    }
}

pub(crate) struct ScriptFetchContext {
    response: Option<Metadata>,
    body_bytes: BytesMut,
    url: ServoUrl,
    policy_container: Arc<PolicyContainer>,
}

impl ScriptFetchContext {
    pub(crate) fn new(url: ServoUrl, policy_container: Arc<PolicyContainer>) -> ScriptFetchContext {
        ScriptFetchContext {
            response: None,
            body_bytes: BytesMut::new(),
            url,
            policy_container,
        }
    }
}

impl FetchResponseListener for ScriptFetchContext {
    fn process_request_body(&mut self, _: &GlobalScope, _request_id: RequestId) {}

    fn process_response(
        &mut self,
        _: &mut JSContext,
        _: &GlobalScope,
        _request_id: RequestId,
        metadata: Result<FetchMetadata, NetworkError>,
    ) {
        self.response = metadata.ok().map(Into::into);
    }

    fn process_response_chunk(
        &mut self,
        _: &mut JSContext,
        _: &GlobalScope,
        _: RequestId,
        chunk: Bytes,
    ) {
        self.body_bytes.extend_from_slice(&chunk);
    }

    fn process_response_eof(
        mut self,
        cx: &mut JSContext,
        global: &GlobalScope,
        _request_id: RequestId,
        response: Result<(), NetworkError>,
        timing: ResourceFetchTiming,
    ) {
        let scope = global
            .downcast::<WorkerGlobalScope>()
            .expect("Should always be a WorkerGlobalScope here");
        if response
            .as_ref()
            .inspect_err(|e| error!("error loading script {} ({:?})", self.url, e))
            .is_err() ||
            self.response.is_none()
        {
            scope.on_complete(cx, None);
            return;
        }
        let metadata = self.response.take().unwrap();

        // The processResponseConsumeBody steps defined inside
        // [run a worker](https://html.spec.whatwg.org/multipage/#run-a-worker)
        scope.process_response_for_workerscope(&metadata, &self.policy_container);

        // The processResponseConsumeBody steps defined inside
        // [fetch a classic worker script](https://html.spec.whatwg.org/multipage/#fetch-a-classic-worker-script)

        // Step 1 Set response to response's unsafe response. Done in process_response

        // Step 2 If any of the following are true: bodyBytes is null or failure; or response's status is not an ok status,
        if !metadata.status.is_success() {
            // then run onComplete given null, and abort these steps.
            scope.on_complete(cx, None);
            return;
        }

        // Step 3 If all of the following are true:
        // response's URL's scheme is an HTTP(S) scheme;
        let is_http_scheme = matches!(metadata.final_url.scheme(), "http" | "https");
        // and the result of extracting a MIME type from response's header list is not a JavaScript MIME type,
        let not_a_javascript_mime_type = !metadata.content_type.is_some_and(|ct| {
            let mime: Mime = ct.into_inner().into();
            SCRIPT_JS_MIMES.contains(&mime.essence_str())
        });

        if is_http_scheme && not_a_javascript_mime_type {
            // then run onComplete given null, and abort these steps.
            scope.on_complete(cx, None);
            return;
        }

        // Step 4 Let sourceText be the result of UTF-8 decoding bodyBytes.
        let (source, _) = UTF_8.decode_with_bom_removal(&self.body_bytes);

        // Step 5 Let script be the result of creating a classic script using
        // sourceText, settingsObject, response's URL, and the default script fetch options.
        let script = global.create_a_classic_script(
            cx,
            source,
            scope.worker_url.borrow().clone(),
            ScriptOptions::External,
            ScriptFetchOptions::default(),
            Some(IntroductionType::WORKER),
            1,
        );

        // Step 6 Run onComplete given script.
        scope.on_complete(cx, Some(Script::Classic(script)));

        submit_timing(cx, global, &self, &response, &timing);
    }

    fn process_csp_violations(
        &mut self,
        _cx: &mut JSContext,
        global: &GlobalScope,
        _request_id: RequestId,
        violations: Vec<content_security_policy::Violation>,
    ) {
        if let Some(worker_scope) = global.downcast::<DedicatedWorkerGlobalScope>() {
            worker_scope.report_csp_violations(violations);
        } else if let Some(worker_scope) = global.downcast::<SharedWorkerGlobalScope>() {
            worker_scope.report_csp_violations(violations);
        }
    }

    fn process_content_length(&mut self, _request_id: RequestId, size: usize) {
        self.body_bytes
            .reserve(size.saturating_sub(self.body_bytes.len()));
    }
}

impl ResourceTimingListener for ScriptFetchContext {
    fn resource_timing_information(&self) -> (InitiatorType, ServoUrl) {
        (InitiatorType::Other, self.url.clone())
    }
}

/// <https://html.spec.whatwg.org/multipage/#the-workerglobalscope-common-interface>
#[dom_struct]
pub(crate) struct WorkerGlobalScope {
    globalscope: GlobalScope,

    worker_name: TracedDOMString,
    worker_type: WorkerType,

    #[no_trace]
    webview_id: WebViewId,
    #[no_trace]
    browsing_context_id: BrowsingContextId,

    #[no_trace]
    worker_id: WorkerId,
    /// A handle for communicating messages to the WebGL thread, if available.
    #[no_trace]
    #[cfg(feature = "webgl")]
    webgl_chan: Option<WebGLChan>,
    #[no_trace]
    #[ignore_malloc_size_of = "Shared worker execution control"]
    shared_worker_control: DomRefCell<Option<SharedWorkerContext>>,
    #[no_trace]
    worker_url: DomRefCell<ServoUrl>,
    #[conditional_malloc_size_of]
    closing: Arc<AtomicBool>,
    execution_ready: AtomicBool,
    #[ignore_malloc_size_of = "Defined in js"]
    runtime: DomRefCell<Option<Runtime>>,
    location: MutNullableDom<WorkerLocation>,
    navigator: MutNullableDom<WorkerNavigator>,
    crypto: MutNullableDom<Crypto>,
    fonts: MutNullableDom<FontFaceSet>,
    #[no_trace]
    /// <https://html.spec.whatwg.org/multipage/#the-workerglobalscope-common-interface:policy-container>
    #[conditional_malloc_size_of]
    policy_container: DomRefCell<Arc<PolicyContainer>>,

    #[no_trace]
    /// A `Sender` for sending messages to devtools. This is unused but is stored here to
    /// keep the channel alive.
    #[cfg(feature = "devtools")]
    _devtools_sender: Option<GenericSender<DevtoolScriptControlMsg>>,

    #[no_trace]
    /// A `Receiver` for receiving messages from devtools.
    #[cfg(feature = "devtools")]
    devtools_receiver: Option<RoutedReceiver<DevtoolScriptControlMsg>>,

    #[no_trace]
    navigation_start: CrossProcessInstant,
    performance: MutNullableDom<Performance>,
    trusted_types: MutNullableDom<TrustedTypePolicyFactory>,

    /// A [`TimerScheduler`] used to schedule timers for this [`WorkerGlobalScope`].
    /// Timers are handled in the service worker event loop.
    #[no_trace]
    timer_scheduler: RefCell<TimerScheduler>,

    /// The mechanism by which time-outs and intervals are scheduled.
    /// <https://html.spec.whatwg.org/multipage/#timers>
    timers: OnceCell<OneshotTimers>,

    #[no_trace]
    insecure_requests_policy: InsecureRequestsPolicy,

    /// <https://w3c.github.io/reporting/#windoworworkerglobalscope-registered-reporting-observer-list>
    reporting_observer_list: DomRefCell<Vec<Dom<ReportingObserver>>>,

    /// <https://w3c.github.io/reporting/#windoworworkerglobalscope-reports>
    report_list: DomRefCell<Vec<Report>>,

    /// <https://w3c.github.io/reporting/#windoworworkerglobalscope-endpoints>
    #[no_trace]
    endpoints_list: DomRefCell<Vec<ReportingEndpoint>>,

    /// The debugger global object associated with this worker global.
    /// All traced members of DOM objects must be same-compartment with the
    /// realm being traced, so this is the debugger global object wrapped into
    /// this global's compartment.
    #[ignore_malloc_size_of = "Measured by the JS engine"]
    debugger_global: Heap<Value>,

    #[no_trace]
    pipeline_id: PipelineId,

    /// <https://w3c.github.io/ServiceWorker/#global-caches-attribute>
    caches: MutNullableDom<CacheStorage>,

    /// The [`TaskManager`] for this [`WorkerGlobalScope`].
    #[conditional_malloc_size_of]
    task_manager: Rc<TaskManager>,

    #[no_trace]
    origin: MutableOrigin,

    /// The [`FontContext`] for this worker, used by any offscreen canvas.
    #[conditional_malloc_size_of]
    #[no_trace]
    font_context: Arc<FontContext>,

    /// module map is used when importing JavaScript modules
    /// <https://html.spec.whatwg.org/multipage/#concept-settings-object-module-map>
    #[ignore_malloc_size_of = "mozjs"]
    module_map: DomRefCell<HashMapTracedValues<ModuleRequest, ModuleStatus>>,

    /// Whether the network is considered to be online as reported by the embedder.
    online: Cell<bool>,

    #[ignore_malloc_size_of = "Image Cache does not support mallocsizeof"]
    #[no_trace]
    image_codec: Arc<dyn ImageCodec>,
}

impl WorkerGlobalScope {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new_inherited(
        init: WorkerGlobalScopeInit,
        webview_id: WebViewId,
        browsing_context_id: BrowsingContextId,
        worker_name: DOMString,
        worker_type: WorkerType,
        worker_url: ServoUrl,
        runtime: Runtime,
        devtools_receiver: Option<RoutedReceiver<WorkerDevtoolsControlMsg>>,
        closing: Arc<AtomicBool>,
        #[cfg(feature = "webgpu")] gpu_id_hub: Arc<IdentityHub>,
        insecure_requests_policy: InsecureRequestsPolicy,
        font_context: Arc<FontContext>,
        event_loop_sender: Option<ScriptEventLoopSender>,
        image_codec: Arc<dyn ImageCodec>,
    ) -> Self {
        // Install a pipeline-namespace in the current thread.
        PipelineNamespace::auto_install();

        #[cfg(feature = "devtools")]
        let devtools_receiver = init.from_devtools_sender.as_ref().and(devtools_receiver);

        Self {
            globalscope: GlobalScope::new_inherited(
                #[cfg(feature = "devtools")]
                init.to_devtools_sender,
                init.mem_profiler_chan,
                init.time_profiler_chan,
                init.script_to_constellation_chan,
                init.script_to_embedder_chan,
                init.resource_threads,
                init.storage_threads,
                worker_url.clone(),
                None,
                #[cfg(feature = "webgpu")]
                gpu_id_hub,
                init.inherited_secure_context,
                init.inherited_upgrade_insecure_navigations_set,
                init.unminify_js,
            ),
            caches: Default::default(),
            worker_id: init.worker_id,
            webview_id,
            browsing_context_id,
            #[cfg(feature = "webgl")]
            webgl_chan: init.webgl_chan,
            shared_worker_control: Default::default(),
            worker_name: worker_name.traced(),
            worker_type,
            worker_url: DomRefCell::new(worker_url),
            closing: closing.clone(),
            execution_ready: AtomicBool::new(false),
            runtime: DomRefCell::new(Some(runtime)),
            location: Default::default(),
            navigator: Default::default(),
            crypto: Default::default(),
            fonts: Default::default(),
            policy_container: Default::default(),
            #[cfg(feature = "devtools")]
            devtools_receiver,
            #[cfg(feature = "devtools")]
            _devtools_sender: init.from_devtools_sender,
            navigation_start: CrossProcessInstant::now(),
            performance: Default::default(),
            timer_scheduler: RefCell::default(),
            timers: Default::default(),
            insecure_requests_policy,
            trusted_types: Default::default(),
            reporting_observer_list: Default::default(),
            report_list: Default::default(),
            endpoints_list: Default::default(),
            debugger_global: Default::default(),
            pipeline_id: init.pipeline_id,
            task_manager: Rc::new(TaskManager::new(
                event_loop_sender,
                init.pipeline_id,
                Some(TaskCanceller { cancelled: closing }),
            )),
            origin: MutableOrigin::new(init.origin),
            font_context,
            module_map: Default::default(),
            online: init.online.into(),
            image_codec,
        }
    }

    pub(crate) fn online(&self) -> bool {
        self.online.get()
    }

    #[cfg(feature = "webgl")]
    pub(crate) fn webgl_chan(&self) -> Option<WebGLChan> {
        self.webgl_chan.clone()
    }

    pub(crate) fn module_map(
        &self,
    ) -> &DomRefCell<HashMapTracedValues<ModuleRequest, ModuleStatus>> {
        &self.module_map
    }

    pub(crate) fn font_context(&self) -> Arc<FontContext> {
        self.font_context.clone()
    }

    pub(crate) fn timers(&self) -> &OneshotTimers {
        self.timers
            .get_or_init(|| OneshotTimers::new(self.upcast()))
    }

    pub(crate) fn enqueue_microtask(&self, cx: &JSContext, job: Box<dyn MicrotaskRunnable>) {
        crate::runtime::job_queue::enqueue(cx, job);
    }

    /// Perform a microtask checkpoint.
    pub(crate) fn perform_a_microtask_checkpoint(&self, cx: &mut JSContext) {
        // Only perform the checkpoint if we're not shutting down.
        if !self.is_closing() {
            job_queue_microtask_checkpoint(cx, vec![DomRoot::from_ref(&self.globalscope)]);
        }
    }

    /// Returns a policy value that should be used by fetches initiated by this worker.
    pub(crate) fn insecure_requests_policy(&self) -> InsecureRequestsPolicy {
        self.insecure_requests_policy
    }

    /// Clear various items when the worker event-loop shuts-down.
    pub(crate) fn clear_js_runtime(&self) {
        self.shared_worker_control.borrow_mut().take();
        self.upcast::<GlobalScope>()
            .remove_web_messaging_and_dedicated_workers_infra();

        // Drop the runtime.
        let runtime = self.runtime.borrow_mut().take();
        drop(runtime);
    }

    pub(crate) fn set_shared_worker_control(&self, control: Arc<SharedWorkerThreadControl>) {
        let runtime = self.runtime.borrow();
        let context = runtime
            .as_ref()
            .expect("worker runtime exists")
            .thread_safe_js_context();
        *self.shared_worker_control.borrow_mut() =
            Some(control.register_context(self.worker_id, context));
    }

    pub(crate) fn shared_worker_control(&self) -> Option<Arc<SharedWorkerThreadControl>> {
        self.shared_worker_control
            .borrow()
            .as_ref()
            .map(|context| context.control.clone())
    }

    pub(crate) fn lifetime_wake_receiver(&self) -> crossbeam_channel::Receiver<()> {
        self.shared_worker_control
            .borrow()
            .as_ref()
            .map(|context| context.wakeups.clone())
            .unwrap_or_else(crossbeam_channel::never)
    }

    /// <https://html.spec.whatwg.org/multipage/#run-a-worker>
    pub(crate) fn wait_until_resumed(&self) -> bool {
        let Some(control) = self.shared_worker_control() else {
            return !self.is_closing();
        };
        if !control.wait_until_resumed(&self.closing, self.timers.get()) {
            self.close();
            return false;
        }
        true
    }

    pub(crate) fn runtime_handle(&self) -> ParentRuntime {
        self.runtime
            .borrow()
            .as_ref()
            .unwrap()
            .prepare_for_new_child()
    }

    #[cfg(feature = "devtools")]
    pub(crate) fn devtools_receiver(&self) -> Option<&RoutedReceiver<DevtoolScriptControlMsg>> {
        self.devtools_receiver.as_ref()
    }

    pub(crate) fn is_closing(&self) -> bool {
        self.closing.load(Ordering::SeqCst)
    }

    pub(crate) fn is_execution_ready(&self) -> bool {
        self.execution_ready.load(Ordering::Relaxed)
    }

    pub(crate) fn mark_execution_ready(&self) {
        self.execution_ready.store(true, Ordering::Relaxed);
    }

    pub(crate) fn get_url(&self) -> Ref<'_, ServoUrl> {
        self.worker_url.borrow()
    }

    pub(crate) fn set_url(&self, url: ServoUrl) {
        *self.worker_url.borrow_mut() = url;
    }

    pub(crate) fn worker_name(&self) -> DOMString {
        self.worker_name.clone().root()
    }

    pub(crate) fn worker_id(&self) -> WorkerId {
        self.worker_id
    }

    pub(crate) fn webview_id(&self) -> WebViewId {
        self.webview_id
    }

    pub(crate) fn browsing_context_id(&self) -> BrowsingContextId {
        self.browsing_context_id
    }

    /// The debugger global for this worker, if devtools created one.
    #[cfg(feature = "devtools")]
    pub(crate) fn debugger_global(
        &self,
        cx: &mut JSContext,
    ) -> Option<DomRoot<DebuggerGlobalScope>> {
        let debugger_global_handle = rooted_heap_handle(self, |this| &this.debugger_global);
        root_from_handlevalue::<DebuggerGlobalScope>(cx, debugger_global_handle).ok()
    }

    pub(crate) fn pipeline_id(&self) -> PipelineId {
        self.pipeline_id
    }

    pub(crate) fn task_manager(&self) -> Rc<TaskManager> {
        self.task_manager.clone()
    }

    pub(crate) fn policy_container(&self) -> Ref<'_, Arc<PolicyContainer>> {
        self.policy_container.borrow()
    }

    pub(crate) fn set_csp_list(&self, csp_list: Option<CspList>) {
        Arc::make_mut(&mut *self.policy_container.borrow_mut()).set_csp_list(csp_list);
    }

    pub(crate) fn set_referrer_policy(&self, referrer_policy: ReferrerPolicy) {
        Arc::make_mut(&mut *self.policy_container.borrow_mut())
            .set_referrer_policy(referrer_policy);
    }

    pub(crate) fn append_reporting_observer(&self, reporting_observer: &ReportingObserver) {
        self.reporting_observer_list
            .borrow_mut()
            .push(Dom::from_ref(reporting_observer));
    }

    pub(crate) fn remove_reporting_observer(&self, reporting_observer: &ReportingObserver) {
        if let Some(index) = self
            .reporting_observer_list
            .borrow()
            .iter()
            .position(|observer| &**observer == reporting_observer)
        {
            self.reporting_observer_list.borrow_mut().remove(index);
        }
    }

    pub(crate) fn registered_reporting_observers(&self) -> Vec<DomRoot<ReportingObserver>> {
        self.reporting_observer_list
            .borrow()
            .iter()
            .map(|observer| DomRoot::from_ref(&**observer))
            .collect()
    }

    pub(crate) fn append_report(&self, report: Report) {
        self.report_list.borrow_mut().push(report);
        let trusted_worker = Trusted::new(self);
        self.upcast::<GlobalScope>()
            .task_manager()
            .dom_manipulation_task_source()
            .queue(task!(send_to_reporting_endpoints: move || {
                let worker = trusted_worker.root();
                let reports = std::mem::take(&mut *worker.report_list.borrow_mut());
                worker.upcast::<GlobalScope>().send_reports_to_endpoints(
                    reports,
                    worker.endpoints_list.borrow().clone(),
                );
            }));
    }

    pub(crate) fn buffered_reports(&self) -> Vec<Report> {
        self.report_list.borrow().clone()
    }

    pub(crate) fn set_endpoints_list(&self, endpoints: Option<Vec<ReportingEndpoint>>) {
        if let Some(endpoints) = endpoints {
            *self.endpoints_list.borrow_mut() = endpoints;
        }
    }

    /// Get a mutable reference to the [`TimerScheduler`] for this [`ServiceWorkerGlobalScope`].
    pub(crate) fn timer_scheduler(&self) -> RefMut<'_, TimerScheduler> {
        self.timer_scheduler.borrow_mut()
    }

    /// <https://html.spec.whatwg.org/multipage/#initialize-worker-policy-container> and
    /// <https://html.spec.whatwg.org/multipage/#creating-a-policy-container-from-a-fetch-response>
    fn initialize_policy_container_for_worker_global_scope(
        &self,
        metadata: &Metadata,
        parent_policy_container: &PolicyContainer,
    ) {
        // Step 1. If workerGlobalScope's url is local but its scheme is not "blob":
        //
        // Note that we also allow for blob here, as the parent_policy_container is in both cases
        // the container that we need to clone.
        if metadata.final_url.is_local_scheme() {
            // Step 1.2. Set workerGlobalScope's policy container to a clone of workerGlobalScope's
            // owner set[0]'s relevant settings object's policy container.
            //
            // Step 1. If response's URL's scheme is "blob", then return a clone of response's URL's
            // blob URL entry's environment's policy container.
            self.set_csp_list(parent_policy_container.csp_list.clone());
            self.set_referrer_policy(parent_policy_container.get_referrer_policy());
            return;
        }
        // Step 3. Set result's CSP list to the result of parsing a response's Content Security Policies given response.
        self.set_csp_list(parse_csp_list_from_metadata(&metadata.headers));
        // Step 5. Set result's referrer policy to the result of parsing the `Referrer-Policy`
        // header given response. [REFERRERPOLICY]
        let referrer_policy = metadata
            .headers
            .as_ref()
            .and_then(|headers| headers.typed_get::<ReferrerPolicyHeader>())
            .into();
        self.set_referrer_policy(referrer_policy);
    }

    /// onComplete algorithm defined inside <https://html.spec.whatwg.org/multipage/#run-a-worker>
    #[expect(unsafe_code)]
    pub(crate) fn on_complete(&self, cx: &mut JSContext, script: Option<Script>) {
        if let Some(serviceworker) = self.downcast::<ServiceWorkerGlobalScope>() {
            serviceworker.on_complete(cx, script);
            return;
        }

        // Step 1. If script is null or if script's error to rethrow is non-null, then:
        let script = match script {
            Some(Script::Classic(script)) if !script.has_rethrow_error() => Script::Classic(script),
            Some(Script::Module(module)) if !module.has_rethrow_error() => Script::Module(module),
            _ => {
                // Step 1.1. Queue a global task on the DOM manipulation task source given
                // worker's relevant global object to fire an event named error at worker.
                if let Some(dedicated) = self.downcast::<DedicatedWorkerGlobalScope>() {
                    dedicated.forward_simple_error_at_worker();
                } else if let Some(shared) = self.downcast::<SharedWorkerGlobalScope>() {
                    shared.forward_simple_error_at_worker();
                    self.close();
                }

                // TODO Step 1.2. Run the environment discarding steps for inside settings.
                // Step 1.3 Abort these steps.
                return;
            },
        };

        unsafe {
            // Handle interrupt requests
            js::rust::wrappers2::JS_AddInterruptCallback(cx, Some(interrupt_callback));
        }

        if !self.wait_until_resumed() {
            return;
        }

        {
            let mut realm = enter_auto_realm(cx, self);
            let cx = &mut realm.current_realm();
            define_all_exposed_interfaces(cx, self.upcast());
            // Step 9. Set inside settings's execution ready flag.
            self.execution_ready.store(true, Ordering::Relaxed);
            match script {
                Script::Classic(script) => {
                    _ = self.globalscope.run_a_classic_script(
                        cx,
                        script,
                        RethrowErrors::No,
                        None, // return_value
                    );
                },
                Script::Module(module_tree) => {
                    self.globalscope.run_a_module_script(cx, module_tree);
                },
                _ => unreachable!(),
            }
            if let Some(dedicated) = self.downcast::<DedicatedWorkerGlobalScope>() {
                dedicated.fire_queued_messages(cx);
            } else if let Some(shared) = self.downcast::<SharedWorkerGlobalScope>() {
                // Step 11. Enable outside port's port message queue.
                shared.enable_outside_port_message_queue();
                // Step 13. If is shared is true, then queue a global task on the DOM manipulation task source given worker global scope to fire an event named connect at worker global scope, using MessageEvent, with the data attribute initialized to the empty string, the ports attribute initialized to a new frozen array containing inside port, and the source attribute initialized to inside port.
                shared.queue_pending_connect_events();
            }
        }
    }

    // The processResponseConsumeBody steps defined inside
    // [run a worker](https://html.spec.whatwg.org/multipage/#run-a-worker)
    pub(crate) fn process_response_for_workerscope(
        &self,
        metadata: &Metadata,
        policy_container: &PolicyContainer,
    ) {
        // Step 1. Set worker global scope's url to response's url.
        self.set_url(metadata.final_url.clone());

        // Step 2. Set inside settings's creation URL to response's url.
        self.globalscope
            .set_creation_url(metadata.final_url.clone());

        // Step 3. Initialize worker global scope's policy container given worker global scope, response, and inside settings.
        self.initialize_policy_container_for_worker_global_scope(metadata, policy_container);
        self.set_endpoints_list(ReportingEndpoint::parse_reporting_endpoints_header(
            &metadata.final_url,
            &metadata.headers,
        ));
    }

    pub(crate) fn origin(&self) -> MutableOrigin {
        self.origin.clone()
    }

    /// Set the network online state of this worker, returning `true` if anything changed
    /// and `false` otherwise.
    pub(crate) fn set_network_online_state(&self, online: bool) -> bool {
        let previously_online = self.online.replace(online);
        if previously_online == online {
            return false;
        }

        let event_name = Atom::from(if online { "online" } else { "offline" });
        self.globalscope
            .task_manager()
            .networking_task_source()
            .queue_simple_event(self.globalscope.upcast::<EventTarget>(), event_name);
        true
    }
}

impl WorkerGlobalScopeMethods<crate::DomTypeHolder> for WorkerGlobalScope {
    /// <https://html.spec.whatwg.org/multipage/#dom-workerglobalscope-self>
    fn Self_(&self) -> DomRoot<WorkerGlobalScope> {
        DomRoot::from_ref(self)
    }

    /// <https://w3c.github.io/IndexedDB/#factory-interface>
    fn IndexedDB(&self, cx: &mut JSContext) -> DomRoot<IDBFactory> {
        self.upcast::<GlobalScope>().ensure_indexeddb_factory(cx)
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-workerglobalscope-location>
    fn Location(&self, cx: &mut JSContext) -> DomRoot<WorkerLocation> {
        self.location
            .or_init(|| WorkerLocation::new(cx, self, self.worker_url.borrow().clone()))
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-workerglobalscope-importscripts>
    fn ImportScripts(
        &self,
        cx: &mut JSContext,
        url_strings: Vec<TrustedScriptURLOrUSVString>,
    ) -> ErrorResult {
        // https://html.spec.whatwg.org/multipage/#import-scripts-into-worker-global-scope
        // Step 1: If worker global scope's type is "module", throw a TypeError exception.
        if self.worker_type == WorkerType::Module {
            return Err(Error::Type(
                c"importScripts() is not allowed in module workers".to_owned(),
            ));
        }

        // Step 4: Let urlStrings be « ».
        let mut urls = Vec::with_capacity(url_strings.len());
        // Step 5: For each url of urls:
        for url in url_strings {
            // Step 3: Append the result of invoking the Get Trusted Type compliant string algorithm
            // with TrustedScriptURL, this's relevant global object, url, "WorkerGlobalScope importScripts",
            // and "script" to urlStrings.
            let global_scope = self.upcast::<GlobalScope>();
            let url = TrustedScriptURL::get_trusted_type_compliant_string(
                cx,
                global_scope,
                url,
                "WorkerGlobalScope importScripts",
            )?;
            let url = self.worker_url.borrow().join(&url.str());
            let url = match url {
                Ok(url) => ensure_blob_referenced_by_url_is_kept_alive(global_scope, url),
                Err(_) => return Err(Error::Syntax(None)),
            };
            urls.push(url);
        }

        for url in urls {
            let global_scope = self.upcast::<GlobalScope>();
            let request =
                RequestBuilder::new(global_scope.webview_id(), url, global_scope.get_referrer())
                    .destination(Destination::Script)
                    .credentials_mode(CredentialsMode::Include)
                    .parser_metadata(ParserMetadata::NotParserInserted)
                    .use_url_credentials(true)
                    .with_global_scope(global_scope);

            // https://html.spec.whatwg.org/multipage/#fetch-a-classic-worker-imported-script
            let (url, bytes, muted_errors) = match load_whole_resource(
                request,
                &global_scope.resource_threads().sender(),
                global_scope,
                &WorkerCspProcessor {
                    global_scope: DomRoot::from_ref(global_scope),
                },
                cx,
            ) {
                Err(_) => return Err(Error::Network(None)),
                Ok((metadata, bytes, muted_errors)) => {
                    // Step 7: Check if response status is not an ok status
                    if !metadata.status.is_success() {
                        return Err(Error::Network(None));
                    }

                    // Step 7: Check if the MIME type is not a JavaScript MIME type
                    let not_a_javascript_mime_type =
                        !metadata.content_type.is_some_and(|content_type| {
                            let mime: Mime = content_type.into_inner().into();
                            SCRIPT_JS_MIMES.contains(&mime.essence_str())
                        });
                    if not_a_javascript_mime_type {
                        return Err(Error::Network(None));
                    }

                    (metadata.final_url, bytes, muted_errors)
                },
            };

            // Step 8. Let sourceText be the result of UTF-8 decoding bodyBytes.
            let (source, _) = UTF_8.decode_with_bom_removal(&bytes);

            // Step 9. Let mutedErrors be true if response was CORS-cross-origin, and false otherwise.
            // Note: done inside load_whole_resource

            // Step 10. Let script be the result of creating a classic script
            // given sourceText, settingsObject, response's URL, the default script fetch options, and mutedErrors.
            let mut script_options = ScriptOptions::External;
            script_options.set(ScriptOptions::MutedErrors, muted_errors);
            let script = self.globalscope.create_a_classic_script(
                cx,
                source,
                url,
                script_options,
                ScriptFetchOptions::default(),
                Some(IntroductionType::WORKER),
                1,
            );

            // Run the classic script script, with rethrow errors set to true.
            let result = self.globalscope.run_a_classic_script(
                cx,
                script,
                RethrowErrors::Yes,
                None, // return_value
            );

            if let Err(error) = result {
                if self.is_closing() {
                    // Don't return JSFailed as we might not have
                    // any pending exceptions.
                    error!("evaluate_script failed (terminated)");
                } else {
                    error!("evaluate_script failed");
                    return Err(error);
                }
            }
        }

        Ok(())
    }

    // https://html.spec.whatwg.org/multipage/#handler-workerglobalscope-onerror
    error_event_handler!(error, GetOnerror, SetOnerror);

    // https://html.spec.whatwg.org/multipage/#handler-workerglobalscope-onlanguagechange
    event_handler!(languagechange, GetOnlanguagechange, SetOnlanguagechange);

    // https://html.spec.whatwg.org/multipage/#handler-workerglobalscope-onoffline
    event_handler!(offline, GetOnoffline, SetOnoffline);

    // https://html.spec.whatwg.org/multipage/#handler-workerglobalscope-ononline
    event_handler!(online, GetOnonline, SetOnonline);

    // https://html.spec.whatwg.org/multipage/#handler-workerglobalscope-onrejectionhandled
    event_handler!(
        rejectionhandled,
        GetOnrejectionhandled,
        SetOnrejectionhandled
    );

    // https://html.spec.whatwg.org/multipage/#handler-workerglobalscope-onunhandledrejection
    event_handler!(
        unhandledrejection,
        GetOnunhandledrejection,
        SetOnunhandledrejection
    );

    /// <https://html.spec.whatwg.org/multipage/#dom-worker-navigator>
    fn Navigator(&self, cx: &mut JSContext) -> DomRoot<WorkerNavigator> {
        self.navigator.or_init(|| WorkerNavigator::new(cx, self))
    }

    /// <https://drafts.csswg.org/css-font-loading/#font-face-source>
    fn Fonts(&self, cx: &mut JSContext) -> DomRoot<FontFaceSet> {
        self.fonts.or_init(|| {
            let fonts = FontFaceSet::new(cx, self.upcast(), None);
            // A worker's font source starts out empty, so there is nothing to wait for.
            fonts.maybe_switch_worker_set_to_loaded(cx);
            fonts
        })
    }

    /// <https://html.spec.whatwg.org/multipage/#dfn-Crypto>
    fn Crypto(&self, cx: &mut JSContext) -> DomRoot<Crypto> {
        self.crypto
            .or_init(|| Crypto::new(cx, self.upcast::<GlobalScope>()))
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-reporterror>
    fn ReportError(&self, cx: &mut JSContext, error: HandleValue) {
        self.upcast::<GlobalScope>().report_an_exception(cx, error);
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-windowbase64-btoa>
    fn Btoa(&self, btoa: DOMString) -> Fallible<DOMString> {
        base64_btoa(btoa)
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-windowbase64-atob>
    fn Atob(&self, atob: DOMString) -> Fallible<DOMString> {
        base64_atob(atob)
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-windowtimers-settimeout>
    fn SetTimeout(
        &self,
        cx: &mut JSContext,
        callback: TrustedScriptOrStringOrFunction,
        timeout: i32,
        args: Vec<HandleValue>,
    ) -> Fallible<i32> {
        let callback = match callback {
            TrustedScriptOrStringOrFunction::String(i) => {
                TimerCallback::StringTimerCallback(TrustedScriptOrString::String(i))
            },
            TrustedScriptOrStringOrFunction::TrustedScript(i) => {
                TimerCallback::StringTimerCallback(TrustedScriptOrString::TrustedScript(i))
            },
            TrustedScriptOrStringOrFunction::Function(i) => TimerCallback::FunctionTimerCallback(i),
        };
        self.upcast::<GlobalScope>().set_timeout_or_interval(
            cx,
            callback,
            args,
            Duration::from_millis(timeout.max(0) as u64),
            IsInterval::NonInterval,
        )
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-windowtimers-cleartimeout>
    fn ClearTimeout(&self, handle: i32) {
        self.upcast::<GlobalScope>()
            .clear_timeout_or_interval(handle);
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-windowtimers-setinterval>
    fn SetInterval(
        &self,
        cx: &mut JSContext,
        callback: TrustedScriptOrStringOrFunction,
        timeout: i32,
        args: Vec<HandleValue>,
    ) -> Fallible<i32> {
        let callback = match callback {
            TrustedScriptOrStringOrFunction::String(i) => {
                TimerCallback::StringTimerCallback(TrustedScriptOrString::String(i))
            },
            TrustedScriptOrStringOrFunction::TrustedScript(i) => {
                TimerCallback::StringTimerCallback(TrustedScriptOrString::TrustedScript(i))
            },
            TrustedScriptOrStringOrFunction::Function(i) => TimerCallback::FunctionTimerCallback(i),
        };
        self.upcast::<GlobalScope>().set_timeout_or_interval(
            cx,
            callback,
            args,
            Duration::from_millis(timeout.max(0) as u64),
            IsInterval::Interval,
        )
    }

    /// <https://w3c.github.io/ServiceWorker/#global-caches-attribute>
    fn Caches(&self, cx: &mut JSContext) -> DomRoot<CacheStorage> {
        self.caches
            .or_init(|| CacheStorage::new(cx, self.upcast::<GlobalScope>()))
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-windowtimers-clearinterval>
    fn ClearInterval(&self, handle: i32) {
        self.ClearTimeout(handle);
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-queuemicrotask>
    fn QueueMicrotask(&self, cx: &mut JSContext, callback: RootedCallback<VoidFunction>) {
        self.enqueue_microtask(
            cx,
            Box::new(UserMicrotask {
                callback: callback.to_traced(),
                global: Dom::from_ref(&self.globalscope),
            }),
        );
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-createimagebitmap>
    fn CreateImageBitmap(
        &self,
        realm: &mut CurrentRealm,
        image: ImageBitmapSource,
        options: &ImageBitmapOptions,
    ) -> RootedPromise {
        ImageBitmap::create_image_bitmap(
            self.upcast(),
            image,
            0,
            0,
            None,
            None,
            options,
            realm,
            |buffer| self.image_codec.decode_image(buffer),
        )
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-createimagebitmap>
    fn CreateImageBitmap_(
        &self,
        realm: &mut CurrentRealm,
        image: ImageBitmapSource,
        sx: i32,
        sy: i32,
        sw: i32,
        sh: i32,
        options: &ImageBitmapOptions,
    ) -> RootedPromise {
        ImageBitmap::create_image_bitmap(
            self.upcast(),
            image,
            sx,
            sy,
            Some(sw),
            Some(sh),
            options,
            realm,
            |buffer| self.image_codec.decode_image(buffer),
        )
    }

    /// <https://fetch.spec.whatwg.org/#dom-global-fetch>
    fn Fetch(
        &self,
        realm: &mut CurrentRealm,
        input: RequestOrUSVString,
        init: &RequestInit,
    ) -> RootedPromise {
        Fetch(self.upcast(), input, init, realm)
    }

    /// <https://w3c.github.io/hr-time/#the-performance-attribute>
    fn Performance(&self, cx: &mut JSContext) -> DomRoot<Performance> {
        self.performance.or_init(|| {
            let global_scope = self.upcast::<GlobalScope>();
            Performance::new(cx, global_scope, self.navigation_start)
        })
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-origin>
    fn Origin(&self) -> USVString {
        USVString(
            self.upcast::<GlobalScope>()
                .origin()
                .immutable()
                .ascii_serialization()
                .into_owned(),
        )
    }

    /// <https://w3c.github.io/webappsec-secure-contexts/#dom-windoworworkerglobalscope-issecurecontext>
    fn IsSecureContext(&self) -> bool {
        self.upcast::<GlobalScope>().is_secure_context()
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-structuredclone>
    fn StructuredClone(
        &self,
        cx: &mut JSContext,
        value: HandleValue,
        options: &StructuredSerializeOptions,
        retval: MutableHandleValue,
    ) -> Fallible<()> {
        self.upcast::<GlobalScope>()
            .structured_clone(cx, value, options, retval)
    }

    /// <https://www.w3.org/TR/trusted-types/#dom-windoworworkerglobalscope-trustedtypes>
    fn TrustedTypes(&self, cx: &mut JSContext) -> DomRoot<TrustedTypePolicyFactory> {
        self.trusted_types.or_init(|| {
            let global_scope = self.upcast::<GlobalScope>();
            TrustedTypePolicyFactory::new(cx, global_scope)
        })
    }
}

impl WorkerGlobalScope {
    pub(crate) fn new_script_pair(&self) -> (ScriptEventLoopSender, ScriptEventLoopReceiver) {
        let dedicated = self.downcast::<DedicatedWorkerGlobalScope>();
        if let Some(dedicated) = dedicated {
            dedicated.new_script_pair()
        } else if let Some(shared) = self.downcast::<SharedWorkerGlobalScope>() {
            shared.new_script_pair()
        } else {
            panic!("need to implement a sender for ServiceWorker")
        }
    }

    /// Process a single event as if it were the next event
    /// in the queue for this worker event-loop.
    /// Returns a boolean indicating whether further events should be processed.
    pub(crate) fn process_event(&self, msg: CommonScriptMsg, cx: &mut JSContext) -> bool {
        if !self.wait_until_resumed() {
            return false;
        }

        let mut realm = enter_auto_realm(cx, self);
        let cx = &mut realm;

        match msg {
            CommonScriptMsg::Task(_, task, _, _) => task.run_box(cx),
            CommonScriptMsg::CollectReports(reports_chan) => {
                perform_memory_report(|ops| {
                    let reports =
                        get_reports(cx, format!("url({})", self.get_url()), ops, HashSet::new());
                    reports_chan.send(ProcessReports::new(reports));
                });
            },
            CommonScriptMsg::ReportCspViolations(_, violations) => {
                self.upcast::<GlobalScope>()
                    .report_csp_violations(cx, violations, None, None);
            },
        }
        true
    }

    /// <https://html.spec.whatwg.org/multipage/#close-a-worker>
    pub(crate) fn close(&self) {
        // Step 1. Discard any tasks that have been added to workerGlobal's relevant
        // agent's event loop's task queues.
        //
        // Worker rAF callbacks are stored outside the task queues.
        if let Some(dedicated) = self.downcast::<DedicatedWorkerGlobalScope>() {
            dedicated.clear_animation_frame_callbacks_and_unregister();
        }

        // Step 2. Set workerGlobal's closing flag to true. (This prevents any
        // further tasks from being queued.)
        if !self.closing.swap(true, Ordering::SeqCst) &&
            let Some(shared) = self.downcast::<SharedWorkerGlobalScope>()
        {
            shared.notify_closing();
        }
        if let Some(control) = self.shared_worker_control() {
            control.wake_waiters();
        }
        self.upcast::<GlobalScope>()
            .task_manager()
            .cancel_all_tasks_and_ignore_future_tasks();

        // From <https://w3c.github.io/IndexedDB/#database-connection>
        // > The connection can be closed through several means. If the execution context where
        // > the connection was created is destroyed (for example due to the user navigating away
        // > from that page), the connection is closed.
        if let Some(factory) = self.upcast::<GlobalScope>().indexeddb_factory() {
            factory.abort_pending_upgrades_and_close_databases();
        }

        // Last, so that the teardown steps above can still use the connection.
        self.upcast::<GlobalScope>()
            .close_client_storage_connection();
    }
}

#[cfg(feature = "devtools")]
impl WorkerGlobalScope {
    pub(crate) fn init_debugger_global(
        &self,
        debugger_global: Option<&DebuggerGlobalScope>,
        cx: &mut JSContext,
    ) {
        let Some(debugger_global) = debugger_global else {
            return;
        };

        let mut realm = enter_auto_realm(cx, self);
        let cx = &mut realm.current_realm();

        // Convert the debugger global’s reflector to a Value, wrapping it from its originating realm (debugger realm)
        // into the active realm (debuggee realm) so that it can be passed across compartments.
        rooted!(&in(cx) let mut wrapped_global: Value);
        debugger_global
            .reflector()
            .to_jsval(cx, wrapped_global.handle_mut());
        self.debugger_global.set(*wrapped_global);
    }

    pub(crate) fn handle_devtools_message(&self, msg: DevtoolScriptControlMsg, cx: &mut JSContext) {
        match msg {
            DevtoolScriptControlMsg::WantsLiveNotifications(_pipe_id, _wants_updates) => {},
            DevtoolScriptControlMsg::Eval(code, id, frame_actor_id, eager, reply) => {
                let debugger_global_handle = rooted_heap_handle(self, |this| &this.debugger_global);
                let debugger_global =
                    root_from_handlevalue::<DebuggerGlobalScope>(cx, debugger_global_handle)
                        .expect("must be a debugger global scope");

                debugger_global.fire_eval(
                    cx,
                    code.into(),
                    id,
                    Some(self.worker_id()),
                    frame_actor_id,
                    eager,
                    reply,
                );
            },
            _ => debug!("got an unusable devtools control message inside the worker!"),
        }
    }
}

#[expect(unsafe_code)]
pub(crate) unsafe extern "C" fn interrupt_callback(cx: *mut RawJSContext) -> bool {
    // SAFETY: it is safe to construct a JSContext from engine hook.
    let mut cx = unsafe { JSContext::from_ptr(std::ptr::NonNull::new(cx).unwrap()) };
    let mut realm = CurrentRealm::assert(&mut cx);

    let global = GlobalScope::from_current_realm(&mut realm);

    // If we are running the debugger script, just exit immediately.
    let Some(worker) = global.downcast::<WorkerGlobalScope>() else {
        return false;
    };

    // A false response causes the script to terminate.
    worker.wait_until_resumed()
}

struct WorkerCspProcessor {
    global_scope: DomRoot<GlobalScope>,
}

impl CspViolationsProcessor for WorkerCspProcessor {
    fn process_csp_violations(&self, cx: &mut JSContext, violations: Vec<Violation>) {
        self.global_scope
            .report_csp_violations(cx, violations, None, None);
    }
}
