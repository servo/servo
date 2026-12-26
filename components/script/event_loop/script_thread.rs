/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! The script thread is the thread that owns the DOM in memory, runs JavaScript, and triggers
//! layout. It's in charge of processing events for all same-origin pages in a frame
//! tree, and manages the entire lifetime of pages in the frame tree from initial request to
//! teardown.
//!
//! Page loads follow a two-step process. When a request for a new page load is received, the
//! network request is initiated and the relevant data pertaining to the new page is stashed.
//! While the non-blocking request is ongoing, the script thread is free to process further events,
//! noting when they pertain to ongoing loads (such as resizes/viewport adjustments). When the
//! initial response is received for an ongoing load, the second phase starts - the frame tree
//! entry is created, along with the Window and Document objects, and the appropriate parser
//! takes over the response body. Once parsing is complete, the document lifecycle for loading
//! a page runs its course and the script thread returns to processing events in the main event
//! loop.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::default::Default;
use std::ops::ControlFlow;
use std::option::Option;
use std::rc::{Rc, Weak};
use std::result::Result;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime};

use background_hang_monitor_api::{
    BackgroundHangMonitor, BackgroundHangMonitorExitSignal, BackgroundHangMonitorRegister,
    HangAnnotation, MonitoredComponentId, MonitoredComponentType,
};
use bytes::Bytes;
use crossbeam_channel::unbounded;
use data_url::mime::Mime;
#[cfg(feature = "devtools")]
use devtools_traits::{
    CSSError, DevtoolScriptControlMsg, DevtoolsPageInfo, NavigationState,
    ScriptToDevtoolsControlMsg,
};
use embedder_traits::user_contents::{UserContentManagerId, UserContents, UserScript};
use embedder_traits::{
    EmbedderControlId, EmbedderControlResponse, EmbedderMsg, FocusSequenceNumber,
    InputEventOutcome, JavaScriptEvaluationError, JavaScriptEvaluationId, MediaSessionActionType,
    ViewportDetails, WebDriverScriptCommand,
};
use encoding_rs::Encoding;
use fonts::{FontContext, SystemFontServiceProxy, WebFontLoadEvent};
use headers::{HeaderMapExt, LastModified, ReferrerPolicy as ReferrerPolicyHeader};
use http::header::REFRESH;
use hyper_serde::Serde;
use jiff::ZonedDateTime;
use js::context::{JSContext, NoGC};
use js::glue::GetWindowProxyClass;
use js::jsapi::{GCReason, JSContext as UnsafeJSContext};
use js::jsval::UndefinedValue;
use js::rust::ParentRuntime;
use js::rust::wrappers2::{JS_AddInterruptCallback, JS_GC, SetWindowProxyClass};
use layout_api::{LayoutConfig, LayoutFactory, RestyleReason, ScriptThreadFactory};
use media::WindowGLContext;
use metrics::MAX_TASK_NS;
use net_traits::blob_url_store::UrlWithBlobClaim;
use net_traits::fetch::fetch_controller::FetchController;
use net_traits::image_cache::{ImageCache, ImageCacheFactory, ImageCacheResponseMessage};
use net_traits::pub_domains::is_same_site;
use net_traits::request::{Referrer, RequestId, UpgradeInsecureNavigations};
use net_traits::response::ResponseInit;
use net_traits::{
    FetchMetadata, FetchResponseMsg, Metadata, NetworkError, ResourceFetchTiming, ResourceThreads,
    ResourceTimingType,
};
use paint_api::{CrossProcessPaintApi, PinchZoomInfos, PipelineExitSource};
use percent_encoding::percent_decode;
use profile_traits::mem::{ProcessReports, ReportsChan, perform_memory_report};
use profile_traits::time::ProfilerCategory;
use profile_traits::time_profile;
use rand::TryRng;
use rand::rngs::SysRng;
use rustc_hash::{FxHashMap, FxHashSet};
use script_bindings::cell::DomRefCell;
use script_bindings::codegen::GenericBindings::ElementBinding::PointerLockOptions;
use script_bindings::codegen::GenericBindings::NodeBinding::{GetRootNodeOptions, NodeMethods};
use script_bindings::error::Error;
use script_traits::{
    ConstellationInputEvent, DiscardBrowsingContext, DocumentActivity, InitialScriptState,
    NewPipelineInfo, Painter, ScriptThreadMessage, UpdatePipelineIdReason, WebViewState,
};
use servo_arc::Arc as ServoArc;
use servo_base::cross_process_instant::CrossProcessInstant;
use servo_base::generic_channel::GenericSender;
use servo_base::id::{
    BrowsingContextId, HistoryStateId, PipelineId, PipelineNamespace, ScriptEventLoopId,
    ServiceWorkerId, ServiceWorkerRegistrationId, WebViewId, WorkerId,
};
use servo_base::threadboost::{BoostAffinity, ThreadPriority};
use servo_base::{Epoch, generic_channel};
#[cfg(feature = "webgl")]
use servo_canvas_traits::webgl::WebGLPipeline;
use servo_config::opts::{self, DiagnosticsLoggingOption};
use servo_config::{pref, prefs};
#[cfg(feature = "devtools")]
use servo_constellation_traits::{
    HistoryTraversalSource, SessionHistoryTraversalRequest, TraversalDirection,
};
use servo_constellation_traits::{
    LoadData, LoadOrigin, NavigationHistoryBehavior, PaintMetricEvent, RemoteFocusOperation,
    ScreenshotReadinessResponse, ScriptToConstellationChan, ScriptToConstellationMessage,
    ScrollStateUpdate, ServiceWorkerState, StructuredSerializedData, TargetSnapshotParams,
    WindowSizeType,
};
use servo_url::{ImmutableOrigin, MutableOrigin, OriginSnapshot, ServoUrl};
use smallvec::SmallVec;
use storage_traits::StorageThreads;
use storage_traits::webstorage_thread::WebStorageType;
use style::context::QuirksMode;
use style::error_reporting::RustLogReporter;
use style::media_queries::MediaList;
use style::shared_lock::SharedRwLock;
use style::stylesheets::{AllowImportRules, DocumentStyleSheet, Origin, Stylesheet};
use style::thread_state::{self, ThreadState};
use stylo_atoms::Atom;
use timers::{TimerEventRequest, TimerId, TimerScheduler};
use url::Position;
#[cfg(feature = "webgpu")]
use webgpu_traits::{WebGPUDevice, WebGPUMsg};

use crate::dom::bindings::codegen::Bindings::DocumentBinding::DocumentMethods;
use crate::dom::bindings::codegen::Bindings::NavigatorBinding::NavigatorMethods;
use crate::dom::bindings::codegen::Bindings::WindowBinding::WindowMethods;
use crate::dom::bindings::conversions::{
    ConversionResult, FromJSValConvertible, StringificationBehavior,
};
use crate::dom::bindings::inheritance::Castable;
use crate::dom::bindings::refcounted::{LivePromiseReferences, Trusted};
use crate::dom::bindings::reflector::DomGlobal;
use crate::dom::bindings::root::{Dom, DomRoot};
use crate::dom::bindings::str::DOMString;
use crate::dom::bindings::trace::HashMapTracedValues;
use crate::dom::csp::{CspReporting, GlobalCspReporting, Violation};
use crate::dom::customelementregistry::{
    CallbackReaction, CustomElementDefinition, CustomElementReactionStack,
};
use crate::dom::document::focus::FocusableArea;
use crate::dom::document::{AbortReason, Document, HasBrowsingContext, IsHTMLDocument};
use crate::dom::element::Element;
use crate::dom::eventtarget::EventTarget;
use crate::dom::globalscope::GlobalScope;
use crate::dom::html::htmliframeelement::{HTMLIFrameElement, IframeContext, ProcessingMode};
use crate::dom::node::focus::FocusTrigger;
use crate::dom::node::{Node, NodeTraits};
use crate::dom::pointerlock::{PointerLockRequest, PointerLockState};
use crate::dom::servoparser::{ParserContext, ServoParser};
#[cfg(feature = "devtools")]
use crate::dom::types::DebuggerGlobalScope;
#[cfg(feature = "webgpu")]
use crate::dom::webgpu::identityhub::IdentityHub;
use crate::dom::window::Window;
use crate::dom::windowproxy::{CreatorBrowsingContextInfo, WindowProxy};
#[cfg(feature = "devtools")]
use crate::event_loop::devtools::{self, DevtoolsState};
use crate::event_loop::document_collection::DocumentCollection;
use crate::event_loop::document_loader::DocumentLoader;
use crate::event_loop::script_mutation_observers::ScriptMutationObservers;
use crate::event_loop::script_window_proxies::ScriptWindowProxies;
use crate::event_loop::svg_font::SvgFontResolver;
use crate::event_loop::webdriver_handlers::{self, jsval_to_webdriver};
use crate::fetch::network_listener::submit_timing;
use crate::messaging::{
    CommonScriptMsg, MainThreadScriptMsg, MixedMessage, ScriptEventLoopSender,
    ScriptThreadReceivers, ScriptThreadSenders,
};
use crate::mime::{APPLICATION, CHARSET, MimeExt, TEXT, XML};
use crate::navigation::{InProgressLoad, NavigationListener};
use crate::realms::enter_auto_realm;
use crate::runtime::job_queue::{MicrotaskRunnable, job_queue_microtask_checkpoint};
use crate::runtime::script_runtime::{
    IntroductionType, Runtime, ScriptThreadEventCategory, ThreadSafeJSContext, get_reports,
};
use crate::scripting::fetching_options::ScriptFetchOptions;
use crate::scripting::script_execution::{RethrowErrors, ScriptOptions};
use crate::tasks::task_queue::TaskQueue;

pub(crate) struct RealmPrerequisites {
    pub(crate) user_scripts: Rc<Vec<UserScript>>,
    pub(crate) layout_config: LayoutConfig,
    pub(crate) image_cache: Arc<dyn ImageCache>,
}

thread_local!(static SCRIPT_THREAD_ROOT: Cell<Option<*const ScriptThread>> = const { Cell::new(None) });

fn with_optional_script_thread<R>(f: impl FnOnce(Option<&ScriptThread>) -> R) -> R {
    SCRIPT_THREAD_ROOT.with(|root| {
        f(root
            .get()
            .and_then(|script_thread| unsafe { script_thread.as_ref() }))
    })
}

pub(crate) fn with_script_thread<R: Default>(f: impl FnOnce(&ScriptThread) -> R) -> R {
    with_optional_script_thread(|script_thread| script_thread.map(f).unwrap_or_default())
}

// We borrow the incomplete parser contexts mutably during parsing,
// which is fine except that parsing can trigger evaluation,
// which can trigger GC, and so we can end up tracing the script
// thread during parsing. For this reason, we don't trace the
// incomplete parser contexts during GC.
pub(crate) struct IncompleteParserContexts(RefCell<Vec<(PipelineId, ParserContext)>>);

unsafe_no_jsmanaged_fields!(TaskQueue<MainThreadScriptMsg>);

type NodeIdSet = HashSet<String>;

/// A simple guard structure that restore the user interacting state when dropped
#[derive(Default)]
pub(crate) struct ScriptUserInteractingGuard {
    was_interacting: bool,
    user_interaction_cell: Rc<Cell<bool>>,
}

impl ScriptUserInteractingGuard {
    fn new(user_interaction_cell: Rc<Cell<bool>>) -> Self {
        let was_interacting = user_interaction_cell.get();
        user_interaction_cell.set(true);
        Self {
            was_interacting,
            user_interaction_cell,
        }
    }
}

impl Drop for ScriptUserInteractingGuard {
    fn drop(&mut self) {
        self.user_interaction_cell.set(self.was_interacting)
    }
}

/// This is the `ScriptThread`'s version of [`UserContents`] with the difference that user
/// stylesheets are represented as parsed `DocumentStyleSheet`s instead of simple source strings.
struct ScriptThreadUserContents {
    user_scripts: Rc<Vec<UserScript>>,
    user_stylesheets: Rc<Vec<DocumentStyleSheet>>,
}

impl ScriptThreadUserContents {
    fn new(user_contents: UserContents, shared_locks: &SharedRwLocks) -> Self {
        let user_stylesheets = user_contents
            .stylesheets
            .iter()
            .map(|user_stylesheet| {
                DocumentStyleSheet(ServoArc::new(Stylesheet::from_str(
                    user_stylesheet.source(),
                    user_stylesheet.url().into(),
                    Origin::User,
                    ServoArc::new(shared_locks.ua_or_user.wrap(MediaList::empty())),
                    shared_locks.ua_or_user.clone(),
                    None,
                    Some(&RustLogReporter),
                    QuirksMode::NoQuirks,
                    AllowImportRules::Yes,
                )))
            })
            .collect();
        Self {
            user_scripts: Rc::new(user_contents.scripts),
            user_stylesheets: Rc::new(user_stylesheets),
        }
    }
}

#[derive(Clone, MallocSizeOf)]
pub struct SharedRwLocks {
    pub author: SharedRwLock,
    pub ua_or_user: SharedRwLock,
}

impl Default for SharedRwLocks {
    fn default() -> Self {
        Self {
            author: SharedRwLock::new(),
            ua_or_user: SharedRwLock::new(),
        }
    }
}

#[derive(JSTraceable)]
#[cfg_attr(crown, crown::unrooted_must_root_lint::must_root)]
#[cfg_attr(crown, crown::unrooted_must_root_lint::allow_unrooted_in_rc)]
pub struct ScriptThread {
    /// A reference to the currently operating `ScriptThread`. This should always be
    /// upgradable to an `Rc` as long as the `ScriptThread` is running.
    #[no_trace]
    this: Weak<ScriptThread>,

    /// <https://html.spec.whatwg.org/multipage/#last-render-opportunity-time>
    last_render_opportunity_time: Cell<Option<Instant>>,
    /// State that is common to `WebView`s to be shared with all of their `Pipeline`s. Each
    /// is stored as a `Weak` and pruned lazily so that there does not need to be any
    /// management when `WebView`s are closed.

    #[no_trace]
    webview_states: RefCell<FxHashMap<WebViewId, Weak<WebViewState>>>,

    /// The documents for pipelines managed by this thread
    documents: DomRefCell<DocumentCollection>,

    /// The window proxies known by this thread
    window_proxies: Rc<ScriptWindowProxies>,

    /// A list of data pertaining to loads that have not yet received a network response
    incomplete_loads: DomRefCell<Vec<InProgressLoad>>,

    /// A vector containing parser contexts which have not yet been fully processed
    incomplete_parser_contexts: IncompleteParserContexts,

    /// An [`ImageCacheFactory`] to use for creating [`ImageCache`]s for all of the
    /// child `Pipeline`s.
    #[no_trace]
    image_cache_factory: Arc<dyn ImageCacheFactory>,

    /// A [`ScriptThreadReceivers`] holding all of the incoming `Receiver`s for messages
    /// to this [`ScriptThread`].
    receivers: ScriptThreadReceivers,

    /// A [`ScriptThreadSenders`] that holds all outgoing sending channels necessary to communicate
    /// to other parts of Servo.
    senders: ScriptThreadSenders,

    /// A handle to the resource thread. This is an `Arc` to avoid running out of file descriptors if
    /// there are many iframes.
    #[no_trace]
    resource_threads: ResourceThreads,

    #[no_trace]
    storage_threads: StorageThreads,

    /// A queue of tasks to be executed in this script-thread.
    task_queue: TaskQueue<MainThreadScriptMsg>,

    /// The dedicated means of communication with the background-hang-monitor for this script-thread.
    #[no_trace]
    background_hang_monitor: Box<dyn BackgroundHangMonitor>,
    /// A flag set to `true` by the BHM on exit, and checked from within the interrupt handler.
    closing: Arc<AtomicBool>,

    /// A [`TimerScheduler`] used to schedule timers for this [`ScriptThread`]. Timers are handled
    /// in the [`ScriptThread`] event loop.
    #[no_trace]
    timer_scheduler: RefCell<TimerScheduler>,

    /// A proxy to the `SystemFontService` to use for accessing system font lists.
    #[no_trace]
    system_font_service: Arc<SystemFontServiceProxy>,

    /// The JavaScript runtime.
    js_runtime: Rc<Runtime>,

    mutation_observers: Rc<ScriptMutationObservers>,

    /// A handle to the WebGL thread
    #[no_trace]
    #[cfg(feature = "webgl")]
    webgl_chan: Option<WebGLPipeline>,

    /// The WebXR device registry
    #[no_trace]
    #[cfg(feature = "webxr")]
    webxr_registry: Option<webxr_api::Registry>,

    /// <https://html.spec.whatwg.org/multipage/#custom-element-reactions-stack>
    custom_element_reaction_stack: Rc<CustomElementReactionStack>,

    /// Cross-process access to `Paint`'s API.
    #[no_trace]
    paint_api: CrossProcessPaintApi,

    /// Periodically print out on which events script threads spend their processing time.
    profile_script_events: bool,

    /// Unminify Javascript.
    unminify_js: bool,

    /// A directory with local script source overrides. This allows the embedder to override the
    /// contents of scripts with one from the local disk.
    local_script_source_override: Option<String>,

    /// Unminify Css.
    unminify_css: bool,

    /// The [`SharedRwLocks`] that are used by all Stylo operations in this ScriptThread.
    #[no_trace]
    shared_style_locks: SharedRwLocks,

    /// A map from [`UserContentManagerId`] to its [`UserContents`]. This is initialized
    /// with a copy of the map in constellation (via the `InitialScriptState`). After that,
    /// the constellation forwards any mutations to this `ScriptThread` using messages.
    #[no_trace]
    user_contents_for_manager_id:
        RefCell<FxHashMap<UserContentManagerId, ScriptThreadUserContents>>,

    /// Application window's GL Context for Media player
    #[no_trace]
    player_context: WindowGLContext,

    /// A map from pipelines to all owned nodes ever created in this script thread
    #[no_trace]
    pipeline_to_node_ids: DomRefCell<FxHashMap<PipelineId, NodeIdSet>>,

    /// Code is running as a consequence of a user interaction
    is_user_interacting: Rc<Cell<bool>>,

    /// Identity manager for WebGPU resources
    #[no_trace]
    #[cfg(feature = "webgpu")]
    gpu_id_hub: Arc<IdentityHub>,

    /// A factory for making new layouts. This allows layout to depend on script.
    #[no_trace]
    layout_factory: Arc<dyn LayoutFactory>,

    /// The [`TimerId`] of a ScriptThread-scheduled "update the rendering" call, if any.
    /// The ScriptThread schedules calls to "update the rendering," but the renderer can
    /// also do this when animating. Renderer-based calls always take precedence.
    #[no_trace]
    scheduled_update_the_rendering: RefCell<Option<TimerId>>,

    /// Whether an animation tick or ScriptThread-triggered rendering update is pending. This might
    /// either be because the Servo renderer is managing animations and the [`ScriptThread`] has
    /// received a [`ScriptThreadMessage::TickAllAnimations`] message, because the [`ScriptThread`]
    /// itself is managing animations the timer fired triggering a [`ScriptThread`]-based
    /// animation tick, or if there are no animations running and the [`ScriptThread`] has noticed a
    /// change that requires a rendering update.
    needs_rendering_update: Arc<AtomicBool>,

    #[cfg(feature = "devtools")]
    debugger_global: Option<Dom<DebuggerGlobalScope>>,

    debugger_paused: Cell<bool>,

    /// A list of URLs that can access privileged internal APIs.
    #[no_trace]
    privileged_urls: Vec<ServoUrl>,

    #[cfg(feature = "devtools")]
    devtools_state: DevtoolsState,

    /// Whether the network is considered to be online as reported by the embedder.
    online: Cell<bool>,

    /// Tracks pointer lock states per-webview
    pointer_lock_states: DomRefCell<HashMapTracedValues<WebViewId, PointerLockState>>,
}

struct BHMExitSignal {
    closing: Arc<AtomicBool>,
    js_context: ThreadSafeJSContext,
}

impl BackgroundHangMonitorExitSignal for BHMExitSignal {
    fn signal_to_exit(&self) {
        self.closing.store(true, Ordering::SeqCst);
        self.js_context.request_interrupt_callback();
    }
}

#[expect(unsafe_code)]
unsafe extern "C" fn interrupt_callback(_cx: *mut UnsafeJSContext) -> bool {
    let res = ScriptThread::can_continue_running();
    if !res {
        ScriptThread::prepare_for_shutdown();
    }
    res
}

/// In the event of thread panic, all data on the stack runs its destructor. However, there
/// are no reachable, owning pointers to the DOM memory, so it never gets freed by default
/// when the script thread fails. The ScriptMemoryFailsafe uses the destructor bomb pattern
/// to forcibly tear down the JS realms for pages associated with the failing ScriptThread.
struct ScriptMemoryFailsafe<'a> {
    owner: Option<&'a ScriptThread>,
}

impl<'a> ScriptMemoryFailsafe<'a> {
    fn neuter(&mut self) {
        self.owner = None;
    }

    fn new(owner: &'a ScriptThread) -> ScriptMemoryFailsafe<'a> {
        ScriptMemoryFailsafe { owner: Some(owner) }
    }
}

impl Drop for ScriptMemoryFailsafe<'_> {
    fn drop(&mut self) {
        if let Some(owner) = self.owner {
            for (_, document) in owner.documents.borrow().iter() {
                document.window().clear_js_runtime_for_script_deallocation();
            }
        }
    }
}

impl ScriptThreadFactory for ScriptThread {
    fn create_shared_worker_manager(
        senders: servo_constellation_traits::SharedWorkerManagerSenders,
        origin: ImmutableOrigin,
        image_cache_factory: Arc<dyn ImageCacheFactory>,
    ) -> JoinHandle<()> {
        crate::sharedworker_manager::SharedWorkerManager::create(
            senders,
            origin,
            image_cache_factory,
        )
    }

    fn create(
        state: InitialScriptState,
        layout_factory: Arc<dyn LayoutFactory>,
        image_cache_factory: Arc<dyn ImageCacheFactory>,
        background_hang_monitor_register: Box<dyn BackgroundHangMonitorRegister>,
    ) -> JoinHandle<()> {
        // Setup pipeline-namespace-installing for all threads in this process.
        // Idempotent in single-process mode.
        PipelineNamespace::set_installer_sender(state.namespace_request_sender.clone());

        let script_thread_id = state.id;
        thread::Builder::new()
            .name(format!("Script#{script_thread_id}"))
            .stack_size(8 * 1024 * 1024) // 8 MiB stack to be consistent with other browsers.
            .spawn(move || {
                profile_traits::debug_event!(
                    "ScriptThread::spawned",
                    script_thread_id = script_thread_id.to_string()
                );
                thread_state::initialize(ThreadState::SCRIPT);
                PipelineNamespace::install(state.pipeline_namespace_id);
                ScriptEventLoopId::install(state.id);
                let memory_profiler_sender = state.memory_profiler_sender.clone();
                let reporter_name = format!("script-reporter-{script_thread_id:?}");
                let (script_thread, mut cx) = ScriptThread::new(
                    state,
                    layout_factory,
                    image_cache_factory,
                    background_hang_monitor_register,
                );
                SCRIPT_THREAD_ROOT.with(|root| {
                    root.set(Some(Rc::as_ptr(&script_thread)));
                });
                servo_base::threadboost::boost_thread(
                    ThreadPriority::Critical,
                    BoostAffinity::Boost,
                );
                let mut failsafe = ScriptMemoryFailsafe::new(&script_thread);

                memory_profiler_sender.run_with_memory_reporting(
                    || script_thread.start(&mut cx),
                    reporter_name,
                    ScriptEventLoopSender::MainThread(script_thread.senders.self_sender.clone()),
                    CommonScriptMsg::CollectReports,
                );

                // This must always be the very last operation performed before the thread completes
                failsafe.neuter();
            })
            .expect("Thread spawning failed")
    }
}

#[servo_tracing::instrument_all(skip_all)]
impl ScriptThread {
    /// Convert the provided [`WebViewState`] into a version shared with all
    /// [`Window`]s that have the same `WebView` in this [`ScriptThread`], creating
    /// it if this is the first time the `WebView` has been encountered.
    fn shared_webview_state(&self, shared_state: &WebViewState) -> Rc<WebViewState> {
        let mut webview_states = self.webview_states.borrow_mut();

        // Prune any states that are no longer used by active pipelines.
        webview_states.retain(|_, state| state.upgrade().is_some());

        if let Some(existing_shared_state) =
            webview_states.get(&shared_state.id).and_then(Weak::upgrade)
        {
            return existing_shared_state;
        }

        let shared_state = Rc::new(shared_state.clone());
        webview_states.insert(shared_state.id, Rc::downgrade(&shared_state));
        shared_state
    }

    pub(crate) fn runtime_handle() -> ParentRuntime {
        with_optional_script_thread(|script_thread| {
            script_thread.unwrap().js_runtime.prepare_for_new_child()
        })
    }

    pub(crate) fn can_continue_running() -> bool {
        with_script_thread(|script_thread| script_thread.can_continue_running_inner())
    }

    pub(crate) fn prepare_for_shutdown() {
        with_script_thread(|script_thread| {
            script_thread.prepare_for_shutdown_inner();
        })
    }

    pub(crate) fn mutation_observers() -> Rc<ScriptMutationObservers> {
        with_script_thread(|script_thread| script_thread.mutation_observers.clone())
    }

    pub(crate) fn shared_style_locks(&self) -> &SharedRwLocks {
        &self.shared_style_locks
    }

    /// Process a single event as if it were the next event
    /// in the queue for this window event-loop.
    /// Returns a boolean indicating whether further events should be processed.
    pub(crate) fn process_event(cx: &mut JSContext, msg: CommonScriptMsg) -> bool {
        with_script_thread(|script_thread| {
            if !script_thread.can_continue_running_inner() {
                return false;
            }
            script_thread.handle_msg_from_script(cx, MainThreadScriptMsg::Common(msg));
            true
        })
    }

    /// Schedule a [`TimerEventRequest`] on this [`ScriptThread`]'s [`TimerScheduler`].
    pub(crate) fn schedule_timer(&self, request: TimerEventRequest) -> TimerId {
        self.timer_scheduler.borrow_mut().schedule_timer(request)
    }

    /// Cancel a the [`TimerEventRequest`] for the given [`TimerId`] on this
    /// [`ScriptThread`]'s [`TimerScheduler`].
    pub(crate) fn cancel_timer(&self, timer_id: TimerId) {
        self.timer_scheduler.borrow_mut().cancel_timer(timer_id)
    }

    /// <https://html.spec.whatwg.org/multipage/#await-a-stable-state>
    pub(crate) fn await_stable_state(cx: &JSContext, task: Box<dyn MicrotaskRunnable>) {
        crate::runtime::job_queue::enqueue(cx, task);
    }

    /// Check that two origins are "similar enough",
    /// for now only used to prevent cross-origin JS url evaluation.
    ///
    /// <https://github.com/whatwg/html/issues/2591>
    fn check_load_origin(source: &LoadOrigin, target: &OriginSnapshot) -> bool {
        match source {
            LoadOrigin::Constellation | LoadOrigin::WebDriver => {
                // Always allow loads initiated by the constellation or webdriver.
                true
            },
            LoadOrigin::Script(source_origin) => source_origin.same_origin_domain(target),
        }
    }

    /// Inform the `ScriptThread` that it should make a call to
    /// [`ScriptThread::update_the_rendering`] as soon as possible, as the rendering
    /// update timer has fired or the renderer has asked us for a new rendering update.
    pub(crate) fn set_needs_rendering_update(&self) {
        self.needs_rendering_update.store(true, Ordering::Relaxed);
    }

    /// <https://html.spec.whatwg.org/multipage/#navigate-to-a-javascript:-url>
    pub(crate) fn can_navigate_to_javascript_url(
        cx: &mut JSContext,
        initiator_global: &GlobalScope,
        target_global: &GlobalScope,
        load_data: &mut LoadData,
        container: Option<&Element>,
    ) -> bool {
        // Step 3. If initiatorOrigin is not same origin-domain with targetNavigable's active document's origin, then return.
        //
        // Important re security. See https://github.com/servo/servo/issues/23373
        if !Self::check_load_origin(&load_data.load_origin, &target_global.origin().snapshot()) {
            return false;
        }

        // Step 5: If the result of should navigation request of type be blocked by
        // Content Security Policy? given request and cspNavigationType is "Blocked", then return. [CSP]
        if initiator_global.call_on_csp_list(|csp_list| {
            csp_list.should_navigation_request_be_blocked(
                cx,
                initiator_global,
                load_data,
                container,
            )
        }) {
            return false;
        }

        true
    }

    /// Attempt to navigate a global to a javascript: URL. Returns true if a new document is created.
    /// <https://html.spec.whatwg.org/multipage/#navigate-to-a-javascript:-url>
    pub(crate) fn navigate_to_javascript_url(
        cx: &mut JSContext,
        initiator_global: &GlobalScope,
        target_global: &GlobalScope,
        load_data: &mut LoadData,
        container: Option<&Element>,
        initial_insertion: Option<bool>,
    ) -> bool {
        // Step 6. If the result of should navigation request of type be blocked by Content
        // Security Policy? given request and cspNavigationType is "Blocked", then return.
        if !Self::can_navigate_to_javascript_url(
            cx,
            initiator_global,
            target_global,
            load_data,
            container,
        ) {
            return false;
        }

        // Step 7. Let newDocument be the result of evaluating a javascript: URL given targetNavigable,
        // url, initiatorOrigin, and userInvolvement.
        if !Self::evaluate_a_javascript_url(cx, target_global, load_data) {
            // Step 8. If newDocument is null:
            let window_proxy = target_global.as_window().window_proxy();
            if let Some(frame_element) = window_proxy
                .frame_element()
                .and_then(Castable::downcast::<HTMLIFrameElement>)
            {
                // Step 8.1 If initialInsertion is true and targetNavigable's active document's
                // is initial about:blank is true, then run the iframe load event steps given
                // targetNavigable's container.
                if initial_insertion == Some(true) && frame_element.is_initial_blank_document() {
                    frame_element.run_iframe_load_event_steps(cx);
                }
            }
            // Step 8.2. Return.
            return false;
        }

        true
    }

    pub(crate) fn get_top_level_for_browsing_context(
        sender_webview_id: WebViewId,
        sender_pipeline_id: PipelineId,
        browsing_context_id: BrowsingContextId,
    ) -> Option<WebViewId> {
        with_script_thread(|script_thread| {
            script_thread.ask_constellation_for_top_level_info(
                sender_webview_id,
                sender_pipeline_id,
                browsing_context_id,
            )
        })
    }

    pub(crate) fn find_window(id: PipelineId) -> Option<DomRoot<Window>> {
        with_script_thread(|script_thread| script_thread.documents.borrow().find_window(id))
    }

    pub(crate) fn find_document(id: PipelineId) -> Option<DomRoot<Document>> {
        with_script_thread(|script_thread| script_thread.documents.borrow().find_document(id))
    }

    /// Creates a guard that sets user_is_interacting to true and returns the
    /// state of user_is_interacting on drop of the guard.
    /// Notice that you need to use `let _guard = ...` as `let _ = ...` is not enough
    #[must_use]
    pub(crate) fn user_interacting_guard() -> ScriptUserInteractingGuard {
        with_script_thread(|script_thread| {
            ScriptUserInteractingGuard::new(script_thread.is_user_interacting.clone())
        })
    }

    pub(crate) fn is_user_interacting() -> bool {
        with_script_thread(|script_thread| script_thread.is_user_interacting.get())
    }

    pub(crate) fn get_fully_active_document_ids(&self) -> FxHashSet<PipelineId> {
        self.documents
            .borrow()
            .iter()
            .filter_map(|(id, document)| {
                if document.is_fully_active() {
                    Some(id)
                } else {
                    None
                }
            })
            .fold(FxHashSet::default(), |mut set, id| {
                let _ = set.insert(id);
                set
            })
    }

    pub(crate) fn window_proxies() -> Rc<ScriptWindowProxies> {
        with_script_thread(|script_thread| script_thread.window_proxies.clone())
    }

    fn handle_register_paint_worklet(
        &self,
        pipeline_id: PipelineId,
        name: Atom,
        properties: Vec<Atom>,
        painter: Box<dyn Painter>,
    ) {
        let Some(window) = self.documents.borrow().find_window(pipeline_id) else {
            warn!("Paint worklet registered after pipeline {pipeline_id} closed.");
            return;
        };

        window
            .layout_mut()
            .register_paint_worklet_modules(name, properties, painter);
    }

    pub(crate) fn custom_element_reaction_stack() -> Rc<CustomElementReactionStack> {
        with_optional_script_thread(|script_thread| {
            script_thread
                .as_ref()
                .unwrap()
                .custom_element_reaction_stack
                .clone()
        })
    }

    pub(crate) fn enqueue_callback_reaction(
        cx: &mut JSContext,
        element: &Element,
        reaction: CallbackReaction,
        definition: Option<Rc<CustomElementDefinition>>,
    ) {
        with_script_thread(|script_thread| {
            script_thread
                .custom_element_reaction_stack
                .enqueue_callback_reaction(cx, element, reaction, definition);
        })
    }

    pub(crate) fn enqueue_upgrade_reaction(
        cx: &js::context::JSContext,
        element: &Element,
        definition: Rc<CustomElementDefinition>,
    ) {
        with_script_thread(|script_thread| {
            script_thread
                .custom_element_reaction_stack
                .enqueue_upgrade_reaction(cx, element, definition);
        })
    }

    pub(crate) fn invoke_backup_element_queue(cx: &mut JSContext) {
        with_script_thread(|script_thread| {
            script_thread
                .custom_element_reaction_stack
                .invoke_backup_element_queue(cx);
        })
    }

    pub(crate) fn save_node_id(pipeline: PipelineId, node_id: String) {
        with_script_thread(|script_thread| {
            script_thread
                .pipeline_to_node_ids
                .borrow_mut()
                .entry(pipeline)
                .or_default()
                .insert(node_id);
        })
    }

    pub(crate) fn has_node_id(pipeline: PipelineId, node_id: &str) -> bool {
        with_script_thread(|script_thread| {
            script_thread
                .pipeline_to_node_ids
                .borrow()
                .get(&pipeline)
                .is_some_and(|node_ids| node_ids.contains(node_id))
        })
    }

    /// Creates a new script thread.
    #[servo_tracing::instrument(name = "ScripThread::new", level = "debug", skip_all)]
    pub(crate) fn new(
        state: InitialScriptState,
        layout_factory: Arc<dyn LayoutFactory>,
        image_cache_factory: Arc<dyn ImageCacheFactory>,
        background_hang_monitor_register: Box<dyn BackgroundHangMonitorRegister>,
    ) -> (Rc<ScriptThread>, js::context::JSContext) {
        let (self_sender, self_receiver) = unbounded();
        let mut runtime =
            Runtime::new(Some(ScriptEventLoopSender::MainThread(self_sender.clone())));

        // SAFETY: We ensure that only one JSContext exists in this thread.
        // This is the first one and the only one
        let mut cx = unsafe { runtime.cx() };

        unsafe {
            SetWindowProxyClass(&cx, GetWindowProxyClass());
            JS_AddInterruptCallback(&cx, Some(interrupt_callback));
        }

        let constellation_receiver = state
            .constellation_to_script_receiver
            .route_preserving_errors();

        // Ask the router to proxy IPC messages from the devtools to us.
        #[cfg(feature = "devtools")]
        let (devtools_server_sender, ipc_devtools_sender, devtools_server_receiver) = {
            let (ipc_devtools_sender, ipc_devtools_receiver) = generic_channel::channel().unwrap();
            (
                state.devtools_server_sender,
                ipc_devtools_sender,
                ipc_devtools_receiver.route_preserving_errors(),
            )
        };

        let task_queue = TaskQueue::new(self_receiver);

        let closing = Arc::new(AtomicBool::new(false));
        let background_hang_monitor_exit_signal = BHMExitSignal {
            closing: closing.clone(),
            js_context: runtime.thread_safe_js_context(),
        };

        let background_hang_monitor = background_hang_monitor_register.register_component(
            // TODO: We shouldn't rely on this PipelineId as a ScriptThread can have multiple
            // Pipelines and any of them might disappear at any time.
            MonitoredComponentId(state.id, MonitoredComponentType::Script),
            Duration::from_millis(1000),
            Duration::from_millis(5000),
            Box::new(background_hang_monitor_exit_signal),
        );

        let (image_cache_sender, image_cache_receiver) = unbounded();

        let receivers = ScriptThreadReceivers {
            constellation_receiver,
            image_cache_receiver,
            #[cfg(feature = "devtools")]
            devtools_server_receiver,
            // Initialized to `never` until WebGPU is initialized.
            #[cfg(feature = "webgpu")]
            webgpu_receiver: RefCell::new(crossbeam_channel::never()),
        };

        let opts = opts::get();
        let senders = ScriptThreadSenders {
            self_sender,
            #[cfg(feature = "bluetooth")]
            bluetooth_sender: state.bluetooth_sender,
            constellation_sender: state.constellation_to_script_sender,
            pipeline_to_constellation_sender: state.script_to_constellation_sender,
            pipeline_to_embedder_sender: state.script_to_embedder_sender.clone(),
            image_cache_sender,
            time_profiler_sender: state.time_profiler_sender,
            memory_profiler_sender: state.memory_profiler_sender,
            #[cfg(feature = "devtools")]
            devtools_server_sender,
            #[cfg(feature = "devtools")]
            devtools_client_to_script_thread_sender: ipc_devtools_sender,
        };

        #[cfg(feature = "webgpu")]
        let gpu_id_hub = Arc::new(IdentityHub::default());

        #[cfg(feature = "devtools")]
        let devtools_client_to_script_thread_sender = if pref!(devtools_server_enabled) {
            Some(&senders.devtools_client_to_script_thread_sender)
        } else {
            None
        }
        .cloned();

        #[cfg(feature = "devtools")]
        let debugger_global = DebuggerGlobalScope::new_if_needed(
            &mut cx,
            PipelineId::new(),
            &senders.devtools_server_sender,
            &devtools_client_to_script_thread_sender,
            &senders.memory_profiler_sender,
            &senders.time_profiler_sender,
            &senders.pipeline_to_constellation_sender,
            &senders.pipeline_to_embedder_sender,
            &state.resource_threads,
            &state.storage_threads,
            #[cfg(feature = "webgpu")]
            &gpu_id_hub,
        );

        let shared_style_locks = Default::default();
        let user_contents_for_manager_id =
            FxHashMap::from_iter(state.user_contents_for_manager_id.into_iter().map(
                |(user_content_manager_id, user_contents)| {
                    (
                        user_content_manager_id,
                        ScriptThreadUserContents::new(user_contents, &shared_style_locks),
                    )
                },
            ));

        (
            Rc::new_cyclic(|weak_script_thread| {
                runtime.set_script_thread(weak_script_thread.clone());
                Self {
                    webview_states: Default::default(),
                    documents: DomRefCell::new(DocumentCollection::default()),
                    last_render_opportunity_time: Default::default(),
                    window_proxies: Default::default(),
                    incomplete_loads: DomRefCell::new(vec![]),
                    incomplete_parser_contexts: IncompleteParserContexts(RefCell::new(vec![])),
                    senders,
                    receivers,
                    image_cache_factory,
                    resource_threads: state.resource_threads,
                    storage_threads: state.storage_threads,
                    task_queue,
                    background_hang_monitor,
                    closing,
                    timer_scheduler: Default::default(),
                    js_runtime: Rc::new(runtime),
                    mutation_observers: Default::default(),
                    system_font_service: SystemFontServiceProxy::new(&state.system_font_service),
                    #[cfg(feature = "webgl")]
                    webgl_chan: state.webgl_chan,
                    #[cfg(feature = "webxr")]
                    webxr_registry: state.webxr_registry,
                    custom_element_reaction_stack: Rc::new(CustomElementReactionStack::new()),
                    paint_api: state.cross_process_paint_api,
                    profile_script_events: opts
                        .debug
                        .is_enabled(DiagnosticsLoggingOption::ProfileScriptEvents),
                    unminify_js: opts.unminify_js,
                    local_script_source_override: opts.local_script_source_override.clone(),
                    unminify_css: opts.unminify_css,
                    shared_style_locks,
                    user_contents_for_manager_id: RefCell::new(user_contents_for_manager_id),
                    player_context: state.player_context,
                    pipeline_to_node_ids: Default::default(),
                    is_user_interacting: Rc::new(Cell::new(false)),
                    #[cfg(feature = "webgpu")]
                    gpu_id_hub,
                    layout_factory,
                    scheduled_update_the_rendering: Default::default(),
                    needs_rendering_update: Arc::new(AtomicBool::new(false)),
                    #[cfg(feature = "devtools")]
                    debugger_global: debugger_global
                        .map(|debugger_global| debugger_global.as_traced()),
                    debugger_paused: Cell::new(false),
                    privileged_urls: state.privileged_urls,
                    this: weak_script_thread.clone(),
                    #[cfg(feature = "devtools")]
                    devtools_state: Default::default(),
                    online: state.online.into(),
                    pointer_lock_states: Default::default(),
                }
            }),
            cx,
        )
    }

    /// Check if we are closing.
    fn can_continue_running_inner(&self) -> bool {
        if self.closing.load(Ordering::SeqCst) {
            return false;
        }
        true
    }

    /// We are closing, ensure no script can run and potentially hang.
    fn prepare_for_shutdown_inner(&self) {
        let docs = self.documents.borrow();
        for (_, document) in docs.iter() {
            document
                .owner_global()
                .task_manager()
                .cancel_all_tasks_and_ignore_future_tasks();
        }
    }

    /// Starts the script thread. After calling this method, the script thread will loop receiving
    /// messages on its port.
    pub(crate) fn start(&self, cx: &mut JSContext) {
        debug!("Starting script thread.");
        while self.handle_messages(cx).is_continue() {
            // Go on...
            debug!("Running script thread.");
        }
        debug!("Stopped script thread.");
    }

    /// Process input events as part of a "update the rendering task".
    fn process_pending_input_events(&self, cx: &mut JSContext, pipeline_id: PipelineId) {
        let Some(document) = self.documents.borrow().find_document(pipeline_id) else {
            warn!("Processing pending input events for closed pipeline {pipeline_id}.");
            return;
        };
        // Do not handle events if the BC has been, or is being, discarded
        if document.window().Closed() {
            warn!("Input event sent to a pipeline with a closed window {pipeline_id}.");
            return;
        }
        if !document.event_handler().has_pending_input_events() {
            return;
        }

        let _guard = ScriptUserInteractingGuard::new(self.is_user_interacting.clone());
        document.event_handler().handle_pending_input_events(cx);
    }

    fn cancel_scheduled_update_the_rendering(&self) {
        if let Some(timer_id) = self.scheduled_update_the_rendering.borrow_mut().take() {
            self.timer_scheduler.borrow_mut().cancel_timer(timer_id);
        }
    }

    fn schedule_update_the_rendering_timer_if_necessary(&self, delay: Duration) {
        if self.scheduled_update_the_rendering.borrow().is_some() {
            return;
        }

        debug!("Scheduling ScriptThread animation frame.");
        let trigger_script_thread_animation = self.needs_rendering_update.clone();
        let timer_id = self.schedule_timer(TimerEventRequest {
            callback: Box::new(move || {
                trigger_script_thread_animation.store(true, Ordering::Relaxed);
            }),
            duration: delay,
        });

        *self.scheduled_update_the_rendering.borrow_mut() = Some(timer_id);
    }

    /// <https://html.spec.whatwg.org/multipage/#update-the-rendering>
    ///
    /// Attempt to update the rendering and then do a microtask checkpoint if rendering was
    /// actually updated.
    ///
    /// Returns true if any reflows produced a new display list.
    pub(crate) fn update_the_rendering(&self, cx: &mut JSContext) -> bool {
        self.last_render_opportunity_time.set(Some(Instant::now()));
        self.cancel_scheduled_update_the_rendering();
        self.needs_rendering_update.store(false, Ordering::Relaxed);

        if !self.can_continue_running_inner() {
            return false;
        }

        // TODO(#31242): the filtering of docs is extended to not exclude the ones that
        // has pending initial observation targets
        // https://w3c.github.io/IntersectionObserver/#pending-initial-observation

        // > 2. Let docs be all fully active Document objects whose relevant agent's event loop
        // > is eventLoop, sorted arbitrarily except that the following conditions must be
        // > met:
        //
        // > Any Document B whose container document is A must be listed after A in the
        // > list.
        //
        // > If there are two documents A and B that both have the same non-null container
        // > document C, then the order of A and B in the list must match the
        // > shadow-including tree order of their respective navigable containers in C's
        // > node tree.
        //
        // > In the steps below that iterate over docs, each Document must be processed in
        // > the order it is found in the list.
        let documents_in_order = self.documents.borrow().documents_in_order();

        // TODO: The specification reads: "for doc in docs" at each step whereas this runs all
        // steps per doc in docs. Currently `<iframe>` resizing depends on a parent being able to
        // queue resize events on a child and have those run in the same call to this method, so
        // that needs to be sorted out to fix this.
        let mut painters_generating_frames = FxHashSet::default();
        for pipeline_id in documents_in_order.iter() {
            let Some(document) = self.documents.borrow().find_document(*pipeline_id) else {
                continue;
            };

            if !document.is_fully_active() {
                if !document.is_active() {
                    document
                        .event_handler()
                        .clear_pending_events_and_notify_embedder(cx.no_gc());
                }
                continue;
            }

            if document.waiting_on_canvas_image_updates() {
                continue;
            }

            // Step 3. Filter non-renderable documents:
            // Remove from docs any Document object doc for which any of the following are true:
            if
            // doc is render-blocked;
            document.is_render_blocked()
            // doc's visibility state is "hidden";
            // TODO: Currently, this would mean that the script thread does nothing, since
            // documents aren't currently correctly set to the visible state when navigating

            // doc's rendering is suppressed for view transitions; or
            // TODO

            // doc's node navigable doesn't currently have a rendering opportunity.
            //
            // This is implicitly the case when we call this method
            {
                continue;
            }

            // Clear this as early as possible so that any callbacks that
            // trigger new reasons for updating the rendering don't get lost.
            document.clear_rendering_update_reasons();

            // TODO(#31581): The steps in the "Revealing the document" section need to be implemented
            // `process_pending_input_events` handles the focusing steps as well as other events
            // from `Paint`.

            // TODO: Should this be broken and to match the specification more closely? For instance see
            // https://html.spec.whatwg.org/multipage/#flush-autofocus-candidates.
            self.process_pending_input_events(cx, *pipeline_id);

            // > 8. For each doc of docs, run the resize steps for doc. [CSSOMVIEW]
            let resized = document.window().run_the_resize_steps(cx);

            // > 9. For each doc of docs, run the scroll steps for doc.
            document.run_the_scroll_steps(cx);

            // > 10. For each doc of docs, evaluate media queries and report changes for doc.
            //
            // Resize is the most common cause, but media queries can also change because
            // of the platform theme (`prefers-color-scheme`) or other media features.
            // The window tracks those via `pending_media_query_evaluation`, so we only
            // pay the cost when something has actually changed.
            let media_features_changed = document.window().take_pending_media_query_evaluation();
            if resized || media_features_changed {
                document
                    .window()
                    .evaluate_media_queries_and_report_changes(cx);
            }
            if resized {
                // https://html.spec.whatwg.org/multipage/#img-environment-changes
                // As per the spec, this can be run at any time.
                document.react_to_environment_changes(cx);
            }

            let mut realm = enter_auto_realm(cx, &*document);
            let cx = &mut realm.current_realm();

            // Do not update animations or run rAFs if a Document is throttled.
            if !document.window().throttled() {
                // > 11. For each doc of docs, update animations and send events for doc, passing
                // > in relative high resolution time given frameTimestamp and doc's relevant
                // > global object as the timestamp [WEBANIMATIONS]
                document.update_animations_and_send_events(cx);

                // > 12. For each doc of docs, run the fullscreen steps for doc.
                document.overlay_handler().run_the_fullscreen_steps(cx);

                // TODO(#31868): Implement the "context lost steps" from
                // https://html.spec.whatwg.org/multipage/#context-lost-steps.

                // > 14. For each doc of docs, run the animation frame callbacks for doc, passing
                // > in the relative high resolution time given frameTimestamp and doc's
                // > relevant global object as the timestamp.
                document.run_the_animation_frame_callbacks(cx);
            }

            // Run the resize observer steps. Note that this can cause a reflow
            // of the Document.
            // Step 16. For each doc of docs:
            //  (the resize observer substeps are contained within this step)
            document.run_the_resize_observer_steps(cx);

            // <https://html.spec.whatwg.org/multipage/#focus-fixup-rule>
            // > For each doc of docs, if the focused area of doc is not a focusable area, then run the
            // > focusing steps for doc's viewport, and set doc's relevant global object's navigation API's
            // > focus changed during ongoing navigation to false.
            document.focus_handler().perform_focus_fixup_rule(cx);

            // TODO: Perform pending transition operations from
            // https://drafts.csswg.org/css-view-transitions/#perform-pending-transition-operations.

            // > 19. For each doc of docs, run the update intersection observations steps for doc,
            // > passing in the relative high resolution time given now and
            // > doc's relevant global object as the timestamp. [INTERSECTIONOBSERVER]
            // TODO(stevennovaryo): The time attribute should be relative to the time origin of the global object
            document.update_intersection_observer_steps(cx, CrossProcessInstant::now());

            // See <https://github.com/whatwg/html/issues/12704>.
            // Unspecified, but necessary: Any of the previous callbacks may have put the
            // document into a render-blocked state. If that's the case, then abort the
            // rendering process now.
            if document.is_render_blocked() {
                continue;
            }

            // > 21. For each doc of docs, mark paint timing for doc.
            // Note: Implemented inside `Document::update_the_rendering`

            // > Step 22: For each doc of docs, update the rendering or user interface of
            // > doc and its node navigable to reflect the current state.
            if document.update_the_rendering(cx).0.needs_frame() {
                painters_generating_frames.insert(document.webview_id().into());
            }

            // > 23. For each doc of docs, process top layer removals given doc.
            document.overlay_handler().process_top_layer_removals(cx);
        }

        let should_generate_frame = !painters_generating_frames.is_empty();
        if should_generate_frame {
            self.paint_api
                .generate_frame(painters_generating_frames.into_iter().collect());
        }

        // Perform a microtask checkpoint as the specifications says that *update the rendering*
        // should be run in a task and a microtask checkpoint is always done when running tasks.
        self.perform_a_microtask_checkpoint(cx);
        should_generate_frame
    }

    /// Schedule a rendering update ("update the rendering"), if necessary. This
    /// can be necessary for a couple reasons. For instance, when the DOM
    /// changes a scheduled rendering update becomes necessary if one isn't
    /// scheduled already. Another example is if rAFs are running but no display
    /// lists are being produced. In that case the [`ScriptThread`] is
    /// responsible for scheduling animation ticks.
    fn maybe_schedule_rendering_opportunity_after_ipc_message(
        &self,
        no_gc: &NoGC,
        built_any_display_lists: bool,
    ) {
        let needs_rendering_update = self
            .documents
            .borrow()
            .iter()
            .any(|(_, document)| document.needs_rendering_update(no_gc));
        let running_animations = self.documents.borrow().iter().any(|(_, document)| {
            document.is_fully_active() &&
                !document.window().throttled() &&
                (document.animation_manager().running_animation_count() != 0 ||
                    document.has_active_request_animation_frame_callbacks())
        });

        // If we are not running animations and no rendering update is
        // necessary, just exit early and schedule the next rendering update
        // when it becomes necessary.
        if !needs_rendering_update && !running_animations {
            return;
        }

        // If animations are running and a reflow in this event loop iteration
        // produced a display list, rely on the renderer to inform us of the
        // next animation tick / rendering opportunity.
        if running_animations && built_any_display_lists {
            return;
        }

        // There are two possibilities: rendering needs to be updated or we are
        // scheduling a new animation tick because animations are running, but
        // not changing the DOM. In the later case we can wait a bit longer
        // until the next "update the rendering" call as it's more efficient to
        // slow down rAFs that don't change the DOM.
        //
        // TODO: Should either of these delays be reduced to also reduce update latency?
        let animation_delay = if running_animations && !needs_rendering_update {
            // 30 milliseconds (33 FPS) is used here as the rendering isn't changing
            // so it isn't a problem to slow down rAF callback calls. In addition, this allows
            // renderer-based ticks to arrive first.
            Duration::from_millis(30)
        } else {
            // 20 milliseconds (50 FPS) is used here in order to allow any renderer-based
            // animation ticks to arrive first.
            Duration::from_millis(20)
        };

        let time_since_last_rendering_opportunity = self
            .last_render_opportunity_time
            .get()
            .map(|last_render_opportunity_time| Instant::now() - last_render_opportunity_time)
            .unwrap_or(Duration::MAX)
            .min(animation_delay);
        self.schedule_update_the_rendering_timer_if_necessary(
            animation_delay - time_since_last_rendering_opportunity,
        );
    }

    /// Fulfill the possibly-pending pending `document.fonts.ready` promise if
    /// all web fonts have loaded.
    fn maybe_fulfill_font_ready_promises(&self, cx: &mut JSContext) {
        let mut sent_message = false;
        for (_, document) in self.documents.borrow().iter() {
            sent_message = document.maybe_fulfill_font_ready_promise(cx) || sent_message;
        }

        if sent_message {
            self.perform_a_microtask_checkpoint(cx);
        }
    }

    /// If any `Pipeline`s are waiting to become ready for the purpose of taking a
    /// screenshot, check to see if the `Pipeline` is now ready and send a message to the
    /// Constellation, if so.
    fn maybe_resolve_pending_screenshot_readiness_requests(&self, cx: &mut JSContext) {
        for (_, document) in self.documents.borrow().iter() {
            document
                .window()
                .maybe_resolve_pending_screenshot_readiness_requests(cx);
        }
    }

    /// Handle incoming messages from other tasks and the task queue.
    fn handle_messages(&self, cx: &mut JSContext) -> ControlFlow<()> {
        // Prioritize rendering tasks and others, and gather all other events as `sequential`.
        let mut sequential: SmallVec<[MixedMessage; 10]> = SmallVec::new();

        // Notify the background-hang-monitor we are waiting for an event.
        self.background_hang_monitor.notify_wait();

        // Receive at least one message so we don't spinloop.
        debug!("Waiting for event.");
        let fully_active = self.get_fully_active_document_ids();
        let mut event = self.receivers.recv(
            &self.task_queue,
            &self.timer_scheduler.borrow(),
            &fully_active,
        );

        loop {
            debug!("Handling event: {event:?}");

            // Dispatch any completed timers, so that their tasks can be run below.
            self.timer_scheduler
                .borrow_mut()
                .dispatch_completed_timers();

            // https://html.spec.whatwg.org/multipage/#event-loop-processing-model step 7
            match event {
                // This has to be handled before the ResizeMsg below,
                // otherwise the page may not have been added to the
                // child list yet, causing the find() to fail.
                MixedMessage::FromConstellation(ScriptThreadMessage::SpawnPipeline(
                    new_pipeline_info,
                )) => {
                    self.spawn_pipeline(cx, new_pipeline_info);
                },
                MixedMessage::FromScript(MainThreadScriptMsg::Inactive) => {
                    // An event came-in from a document that is not fully-active, it has been stored by the task-queue.
                    // Continue without adding it to "sequential".
                },
                _ => {
                    sequential.push(event);
                },
            }

            // If any of our input sources has an event pending, we'll perform another
            // iteration and check for events. If there are no events pending, we'll move
            // on and execute the sequential events.
            match self.receivers.try_recv(&self.task_queue, &fully_active) {
                Some(new_event) => event = new_event,
                None => break,
            }
        }

        debug!("Processing {} messages", sequential.len());
        for message in sequential.drain(..) {
            let result = match message
                .pipeline_id()
                .and_then(|id| self.documents.borrow().find_global(id))
            {
                Some(global) => {
                    let mut realm = enter_auto_realm(cx, &*global);
                    let cx = &mut realm.current_realm();
                    self.handle_message(cx, message)
                },
                None => self.handle_message(cx, message),
            };

            if result.is_break() {
                return result;
            }
        }
        debug!("Done processing messages");

        for (_, doc) in self.documents.borrow().iter() {
            let window = doc.window();
            window
                .upcast::<GlobalScope>()
                .perform_a_dom_garbage_collection_checkpoint();
        }

        let built_any_display_lists =
            self.needs_rendering_update.load(Ordering::Relaxed) && self.update_the_rendering(cx);

        self.maybe_fulfill_font_ready_promises(cx);
        self.maybe_resolve_pending_screenshot_readiness_requests(cx);

        // This must happen last to detect if any change above makes a rendering update necessary.
        self.maybe_schedule_rendering_opportunity_after_ipc_message(
            cx.no_gc(),
            built_any_display_lists,
        );

        ControlFlow::Continue(())
    }

    fn handle_message(&self, cx: &mut JSContext, message: MixedMessage) -> ControlFlow<()> {
        debug!("Processing: {message:?}");

        // If we've received the closed signal from the BHM, only handle exit messages.
        if self.closing.load(Ordering::SeqCst) {
            match message {
                MixedMessage::FromConstellation(ScriptThreadMessage::ExitScriptThread) => {
                    self.handle_exit_script_thread_msg(cx);
                    return ControlFlow::Break(());
                },
                MixedMessage::FromConstellation(ScriptThreadMessage::ExitPipeline(
                    webview_id,
                    pipeline_id,
                    discard_browsing_context,
                )) => {
                    self.handle_exit_pipeline_msg(
                        cx,
                        webview_id,
                        pipeline_id,
                        discard_browsing_context,
                    );
                    return ControlFlow::Continue(());
                },
                _ => return ControlFlow::Continue(()),
            }
        }

        let category = self.categorize_msg(&message);
        let result = self.profile_event(category, message.pipeline_id(), || {
            match message {
                MixedMessage::FromConstellation(ScriptThreadMessage::ExitScriptThread) => {
                    self.handle_exit_script_thread_msg(cx);
                    return ControlFlow::Break(());
                },
                MixedMessage::FromConstellation(inner) => {
                    self.handle_msg_from_constellation(cx, inner)
                },
                MixedMessage::FromScript(inner) => self.handle_msg_from_script(cx, inner),
                #[cfg(feature = "devtools")]
                MixedMessage::FromDevtools(inner) => self.handle_msg_from_devtools(cx, *inner),
                MixedMessage::FromImageCache(inner) => self.handle_msg_from_image_cache(cx, inner),
                #[cfg(feature = "webgpu")]
                MixedMessage::FromWebGPUServer(inner) => {
                    self.handle_msg_from_webgpu_server(cx, inner)
                },
                MixedMessage::TimerFired => {},
            }

            ControlFlow::Continue(())
        });

        // https://html.spec.whatwg.org/multipage/#event-loop-processing-model step 6
        // TODO(#32003): A microtask checkpoint is only supposed to be performed after running a task.
        if !result.is_break() {
            self.perform_a_microtask_checkpoint(cx);
        }

        result
    }

    fn categorize_msg(&self, msg: &MixedMessage) -> ScriptThreadEventCategory {
        match *msg {
            MixedMessage::FromConstellation(ref inner_msg) => match *inner_msg {
                ScriptThreadMessage::SendInputEvent(..) => ScriptThreadEventCategory::InputEvent,
                ScriptThreadMessage::ExitFullScreen(..) => {
                    ScriptThreadEventCategory::ExitFullscreen
                },
                _ => ScriptThreadEventCategory::ConstellationMsg,
            },
            #[cfg(feature = "devtools")]
            MixedMessage::FromDevtools(_) => ScriptThreadEventCategory::DevtoolsMsg,
            MixedMessage::FromImageCache(_) => ScriptThreadEventCategory::ImageCacheMsg,
            MixedMessage::FromScript(ref inner_msg) => match *inner_msg {
                MainThreadScriptMsg::Common(CommonScriptMsg::Task(category, ..)) => category,
                MainThreadScriptMsg::RegisterPaintWorklet { .. } => {
                    ScriptThreadEventCategory::WorkletEvent
                },
                _ => ScriptThreadEventCategory::ScriptEvent,
            },
            #[cfg(feature = "webgpu")]
            MixedMessage::FromWebGPUServer(_) => ScriptThreadEventCategory::WebGPUMsg,
            MixedMessage::TimerFired => ScriptThreadEventCategory::TimerEvent,
        }
    }

    fn profile_event<F, R>(
        &self,
        category: ScriptThreadEventCategory,
        pipeline_id: Option<PipelineId>,
        f: F,
    ) -> R
    where
        F: FnOnce() -> R,
    {
        self.background_hang_monitor
            .notify_activity(HangAnnotation::Script(category.into()));
        let start = Instant::now();
        let value = if self.profile_script_events {
            let profiler_chan = self.senders.time_profiler_sender.clone();
            match category {
                ScriptThreadEventCategory::SpawnPipeline => {
                    time_profile!(
                        ProfilerCategory::ScriptSpawnPipeline,
                        None,
                        profiler_chan,
                        f
                    )
                },
                ScriptThreadEventCategory::ConstellationMsg => time_profile!(
                    ProfilerCategory::ScriptConstellationMsg,
                    None,
                    profiler_chan,
                    f
                ),
                ScriptThreadEventCategory::DatabaseAccessEvent => time_profile!(
                    ProfilerCategory::ScriptDatabaseAccessEvent,
                    None,
                    profiler_chan,
                    f
                ),
                ScriptThreadEventCategory::DevtoolsMsg => {
                    time_profile!(ProfilerCategory::ScriptDevtoolsMsg, None, profiler_chan, f)
                },
                ScriptThreadEventCategory::DocumentEvent => time_profile!(
                    ProfilerCategory::ScriptDocumentEvent,
                    None,
                    profiler_chan,
                    f
                ),
                ScriptThreadEventCategory::InputEvent => {
                    time_profile!(ProfilerCategory::ScriptInputEvent, None, profiler_chan, f)
                },
                ScriptThreadEventCategory::FileRead => {
                    time_profile!(ProfilerCategory::ScriptFileRead, None, profiler_chan, f)
                },
                ScriptThreadEventCategory::FontLoading => {
                    time_profile!(ProfilerCategory::ScriptFontLoading, None, profiler_chan, f)
                },
                ScriptThreadEventCategory::Functional => {
                    time_profile!(ProfilerCategory::ScriptFunctional, None, profiler_chan, f)
                },
                ScriptThreadEventCategory::FormPlannedNavigation => time_profile!(
                    ProfilerCategory::ScriptPlannedNavigation,
                    None,
                    profiler_chan,
                    f
                ),
                ScriptThreadEventCategory::GeolocationEvent => {
                    time_profile!(
                        ProfilerCategory::ScriptGeolocationEvent,
                        None,
                        profiler_chan,
                        f
                    )
                },
                ScriptThreadEventCategory::NavigationAndTraversalEvent => {
                    time_profile!(
                        ProfilerCategory::ScriptNavigationAndTraversalEvent,
                        None,
                        profiler_chan,
                        f
                    )
                },
                ScriptThreadEventCategory::ImageCacheMsg => time_profile!(
                    ProfilerCategory::ScriptImageCacheMsg,
                    None,
                    profiler_chan,
                    f
                ),
                ScriptThreadEventCategory::NetworkEvent => {
                    time_profile!(ProfilerCategory::ScriptNetworkEvent, None, profiler_chan, f)
                },
                ScriptThreadEventCategory::PortMessage => {
                    time_profile!(ProfilerCategory::ScriptPortMessage, None, profiler_chan, f)
                },
                ScriptThreadEventCategory::Resize => {
                    time_profile!(ProfilerCategory::ScriptResize, None, profiler_chan, f)
                },
                ScriptThreadEventCategory::ScriptEvent => {
                    time_profile!(ProfilerCategory::ScriptEvent, None, profiler_chan, f)
                },
                ScriptThreadEventCategory::SetScrollState => time_profile!(
                    ProfilerCategory::ScriptSetScrollState,
                    None,
                    profiler_chan,
                    f
                ),
                ScriptThreadEventCategory::UpdateReplacedElement => time_profile!(
                    ProfilerCategory::ScriptUpdateReplacedElement,
                    None,
                    profiler_chan,
                    f
                ),
                ScriptThreadEventCategory::StylesheetLoad => time_profile!(
                    ProfilerCategory::ScriptStylesheetLoad,
                    None,
                    profiler_chan,
                    f
                ),
                ScriptThreadEventCategory::SetViewport => {
                    time_profile!(ProfilerCategory::ScriptSetViewport, None, profiler_chan, f)
                },
                ScriptThreadEventCategory::TimerEvent => {
                    time_profile!(ProfilerCategory::ScriptTimerEvent, None, profiler_chan, f)
                },
                ScriptThreadEventCategory::WebSocketEvent => time_profile!(
                    ProfilerCategory::ScriptWebSocketEvent,
                    None,
                    profiler_chan,
                    f
                ),
                ScriptThreadEventCategory::WorkerEvent => {
                    time_profile!(ProfilerCategory::ScriptWorkerEvent, None, profiler_chan, f)
                },
                ScriptThreadEventCategory::WorkletEvent => {
                    time_profile!(ProfilerCategory::ScriptWorkletEvent, None, profiler_chan, f)
                },
                ScriptThreadEventCategory::ServiceWorkerEvent => time_profile!(
                    ProfilerCategory::ScriptServiceWorkerEvent,
                    None,
                    profiler_chan,
                    f
                ),
                ScriptThreadEventCategory::EnterFullscreen => time_profile!(
                    ProfilerCategory::ScriptEnterFullscreen,
                    None,
                    profiler_chan,
                    f
                ),
                ScriptThreadEventCategory::ExitFullscreen => time_profile!(
                    ProfilerCategory::ScriptExitFullscreen,
                    None,
                    profiler_chan,
                    f
                ),
                ScriptThreadEventCategory::PerformanceTimelineTask => time_profile!(
                    ProfilerCategory::ScriptPerformanceEvent,
                    None,
                    profiler_chan,
                    f
                ),
                ScriptThreadEventCategory::Rendering => {
                    time_profile!(ProfilerCategory::ScriptRendering, None, profiler_chan, f)
                },
                #[cfg(feature = "webgpu")]
                ScriptThreadEventCategory::WebGPUMsg => {
                    time_profile!(ProfilerCategory::ScriptWebGPUMsg, None, profiler_chan, f)
                },
            }
        } else {
            f()
        };
        let task_duration = start.elapsed();
        for (doc_id, doc) in self.documents.borrow().iter() {
            if let Some(pipeline_id) = pipeline_id &&
                pipeline_id == doc_id &&
                task_duration.as_nanos() > MAX_TASK_NS
            {
                if opts::get()
                    .debug
                    .is_enabled(DiagnosticsLoggingOption::ProgressiveWebMetrics)
                {
                    println!(
                        "Task took longer than max allowed ({category:?}) {:?}",
                        task_duration.as_nanos()
                    );
                }
                doc.start_tti();
            }
            doc.record_tti_if_necessary();
        }
        value
    }

    /// <https://w3c.github.io/ServiceWorker/#update-state-algorithm>
    fn handle_update_service_worker_state(
        &self,
        pipeline_id: PipelineId,
        state: ServiceWorkerState,
        worker_id: ServiceWorkerId,
    ) {
        let Some(global) = self.documents.borrow().find_global(pipeline_id) else {
            log::warn!(
                "Received update sw worker state for unknown pipeline: {:?}",
                pipeline_id
            );
            return;
        };

        let trusted_global = Trusted::new(&*global);

        // Step 4: For each settingsObject of settingsObjects queue a task on settingsObject’s responsible event loop
        // in the DOM manipulation task source to run the following steps.
        let task = task!(update_sw_state: move |cx| {
            trusted_global.root().update_service_worker_state(cx, state, worker_id);
        });
        global
            .task_manager()
            .dom_manipulation_task_source()
            .queue(task);
    }

    /// <https://w3c.github.io/ServiceWorker/#install>
    fn handle_service_worker_update_found(
        &self,
        pipeline_id: PipelineId,
        registration_id: ServiceWorkerRegistrationId,
    ) {
        let Some(global) = self.documents.borrow().find_global(pipeline_id) else {
            log::warn!(
                "Received update sw worker state for unknown pipeline: {:?}",
                pipeline_id
            );
            return;
        };

        let trusted_global = Trusted::new(&*global);

        // Step 4. For each settingsObject of settingsObjects,
        // queue a task on settingsObject’s responsible event loop in the
        // DOM manipulation task source to run the following steps:
        let task = task!(fire_update_found: move |cx| {
            trusted_global.root().fire_update_found(cx, registration_id);
        });
        global
            .task_manager()
            .dom_manipulation_task_source()
            .queue(task);
    }

    fn handle_msg_from_constellation(&self, cx: &mut JSContext, msg: ScriptThreadMessage) {
        match msg {
            ScriptThreadMessage::ServiceWorkerUpdateFound {
                pipeline_id,
                registration_id,
            } => {
                self.handle_service_worker_update_found(pipeline_id, registration_id);
            },
            ScriptThreadMessage::UpdateServiceWorkerState {
                pipeline_id,
                state,
                worker_id,
            } => {
                self.handle_update_service_worker_state(pipeline_id, state, worker_id);
            },
            ScriptThreadMessage::StopDelayingLoadEventsMode(pipeline_id) => {
                self.handle_stop_delaying_load_events_mode(pipeline_id)
            },
            ScriptThreadMessage::NavigateIframe(
                parent_pipeline_id,
                browsing_context_id,
                load_data,
                history_handling,
                target_snapshot_params,
            ) => self.handle_navigate_iframe(
                cx,
                parent_pipeline_id,
                browsing_context_id,
                load_data,
                history_handling,
                target_snapshot_params,
            ),
            ScriptThreadMessage::UnloadDocument(pipeline_id) => {
                self.handle_unload_document(cx, pipeline_id)
            },
            ScriptThreadMessage::ResizeInactive(id, new_size) => {
                self.handle_resize_inactive_msg(id, new_size)
            },
            ScriptThreadMessage::UpdateWebViewState(state) => {
                self.handle_update_webview_state(cx, state);
            },
            ScriptThreadMessage::GetDocumentOrigin(pipeline_id, result_sender) => {
                self.handle_get_document_origin(pipeline_id, result_sender);
            },
            ScriptThreadMessage::GetDocumentOriginDetails(pipeline_id, result_sender) => {
                self.handle_get_origin_details(pipeline_id, result_sender);
            },
            ScriptThreadMessage::GetTitle(pipeline_id) => self.handle_get_title_msg(pipeline_id),
            ScriptThreadMessage::SetDocumentActivity(pipeline_id, activity) => {
                self.handle_set_document_activity_msg(cx, pipeline_id, activity)
            },
            ScriptThreadMessage::SetThrottled(pipeline_id, throttled) => {
                self.handle_set_throttled_msg(pipeline_id, throttled)
            },
            ScriptThreadMessage::PostMessage {
                target: target_pipeline_id,
                source_webview,
                source_with_ancestry,
                target_origin: origin,
                source_origin,
                data,
            } => self.handle_post_message_msg(
                cx,
                target_pipeline_id,
                source_webview,
                source_with_ancestry,
                origin,
                source_origin,
                *data,
            ),
            ScriptThreadMessage::UpdatePipelineId(
                parent_pipeline_id,
                browsing_context_id,
                webview_id,
                new_pipeline_id,
                reason,
            ) => self.handle_update_pipeline_id(
                cx,
                parent_pipeline_id,
                browsing_context_id,
                webview_id,
                new_pipeline_id,
                reason,
            ),
            ScriptThreadMessage::UpdateHistoryState(pipeline_id, history_state_id, url) => {
                self.handle_update_history_state_msg(cx, pipeline_id, history_state_id, url)
            },
            ScriptThreadMessage::RemoveHistoryStates(pipeline_id, history_states) => {
                self.handle_remove_history_states(cx, pipeline_id, history_states)
            },
            ScriptThreadMessage::FocusDocumentAsPartOfFocusingSteps(
                pipeline_id,
                sequence,
                iframe_browsing_context_id,
            ) => self.handle_focus_document_as_part_of_focusing_steps(
                cx,
                pipeline_id,
                sequence,
                iframe_browsing_context_id,
            ),
            ScriptThreadMessage::UnfocusDocumentAsPartOfFocusingSteps(pipeline_id, sequence) => {
                self.handle_unfocus_document_as_part_of_focusing_steps(cx, pipeline_id, sequence);
            },
            ScriptThreadMessage::FocusDocument(pipeline_id, remote_focus_operation) => {
                self.handle_focus_document(cx, pipeline_id, remote_focus_operation);
            },
            ScriptThreadMessage::WebDriverScriptCommand(pipeline_id, msg) => {
                self.handle_webdriver_msg(cx, pipeline_id, msg)
            },
            ScriptThreadMessage::WebFontLoadFinished(pipeline_id, event) => {
                self.handle_finished_web_font_loads(cx, pipeline_id);

                // If the font load did not succeed then this message only serves to bump the script thread
                // so it attempts to resolve the document.fonts.ready promise. This happens as a result
                // of processing this message, so there's nothing more to do.
                if event == WebFontLoadEvent::LoadedSuccessfully {
                    self.handle_web_font_loaded(cx.no_gc(), pipeline_id)
                }
            },
            ScriptThreadMessage::IFrameLoadFinished {
                target: browsing_context_id,
                parent: parent_id,
                child: child_id,
                aborted,
                initial_about_blank,
            } => self.handle_iframe_finished_loading(
                cx,
                parent_id,
                browsing_context_id,
                child_id,
                aborted,
                initial_about_blank,
            ),
            ScriptThreadMessage::DispatchStorageEvent(
                pipeline_id,
                storage,
                url,
                key,
                old_value,
                new_value,
            ) => {
                self.handle_storage_event(cx, pipeline_id, storage, url, key, old_value, new_value)
            },
            #[cfg(feature = "devtools")]
            ScriptThreadMessage::ReportCSSError(pipeline_id, filename, line, column, msg) => {
                self.handle_css_error_reporting(pipeline_id, filename, line, column, msg)
            },
            ScriptThreadMessage::Reload(pipeline_id) => self.handle_reload(cx, pipeline_id),
            ScriptThreadMessage::Stop(pipeline_id) => self.handle_stop(cx, pipeline_id),
            ScriptThreadMessage::Resize(id, size, size_type) => {
                self.handle_resize_message(id, size, size_type);
            },
            ScriptThreadMessage::ExitPipeline(
                webview_id,
                pipeline_id,
                discard_browsing_context,
            ) => {
                self.handle_exit_pipeline_msg(cx, webview_id, pipeline_id, discard_browsing_context)
            },
            ScriptThreadMessage::PaintMetric(pipeline_id, event) => {
                self.handle_paint_metric(cx, pipeline_id, event)
            },
            ScriptThreadMessage::ExitFullScreen(pipeline_id) => {
                self.handle_exit_fullscreen(cx, pipeline_id)
            },
            ScriptThreadMessage::MediaSessionAction(pipeline_id, action) => {
                self.handle_media_session_action(cx, pipeline_id, action)
            },
            ScriptThreadMessage::SendInputEvent(webview_id, id, event) => {
                self.handle_input_event(webview_id, id, event)
            },
            #[cfg(feature = "webgpu")]
            ScriptThreadMessage::SetWebGPUPort(port) => {
                *self.receivers.webgpu_receiver.borrow_mut() = port.route_preserving_errors();
            },
            ScriptThreadMessage::TickAllAnimations(_webviews) => {
                self.set_needs_rendering_update();
            },
            ScriptThreadMessage::NoLongerWaitingOnAsychronousImageUpdates(pipeline_id) => {
                if let Some(document) = self.documents.borrow().find_document(pipeline_id) {
                    document.handle_no_longer_waiting_on_asynchronous_image_updates();
                }
            },
            msg @ ScriptThreadMessage::SpawnPipeline(..) |
            msg @ ScriptThreadMessage::ExitScriptThread => {
                panic!("should have handled {:?} already", msg)
            },
            ScriptThreadMessage::SetScrollStates(pipeline_id, scroll_states) => {
                self.handle_set_scroll_states(pipeline_id, scroll_states)
            },
            ScriptThreadMessage::EvaluateJavaScript(
                webview_id,
                pipeline_id,
                evaluation_id,
                script,
            ) => {
                self.handle_evaluate_javascript(cx, webview_id, pipeline_id, evaluation_id, script);
            },
            ScriptThreadMessage::SendImageKeysBatch(pipeline_id, image_keys) => {
                if let Some(window) = self.documents.borrow().find_window(pipeline_id) {
                    window
                        .image_cache()
                        .dispatch_fill_key_cache_with_batch_of_keys(image_keys);
                } else {
                    warn!(
                        "Could not find window corresponding to an image cache to send image keys to pipeline {:?}",
                        pipeline_id
                    );
                }
            },
            ScriptThreadMessage::RefreshCursor(pipeline_id) => {
                self.handle_refresh_cursor(cx, pipeline_id);
            },
            ScriptThreadMessage::PreferencesUpdated(updates) => {
                let mut current_preferences = prefs::get().clone();
                for (name, value) in updates {
                    current_preferences.set_value(&name, value);
                }
                prefs::set(current_preferences);
            },
            ScriptThreadMessage::ForwardKeyboardScroll(pipeline_id, scroll) => {
                if let Some(document) = self.documents.borrow().find_document(pipeline_id) {
                    document.event_handler().do_keyboard_scroll(cx, scroll);
                }
            },
            ScriptThreadMessage::RequestScreenshotReadiness(webview_id, pipeline_id) => {
                self.handle_request_screenshot_readiness(cx, webview_id, pipeline_id);
            },
            ScriptThreadMessage::EmbedderControlResponse(id, response) => {
                self.handle_embedder_control_response(cx, id, response);
            },
            ScriptThreadMessage::SetUserContents(user_content_manager_id, user_contents) => {
                self.user_contents_for_manager_id.borrow_mut().insert(
                    user_content_manager_id,
                    ScriptThreadUserContents::new(user_contents, &self.shared_style_locks),
                );
            },
            ScriptThreadMessage::DestroyUserContentManager(user_content_manager_id) => {
                self.user_contents_for_manager_id
                    .borrow_mut()
                    .remove(&user_content_manager_id);
            },
            ScriptThreadMessage::UpdatePinchZoomInfos(id, pinch_zoom_infos) => {
                self.handle_update_pinch_zoom_infos(cx, id, pinch_zoom_infos);
            },
            ScriptThreadMessage::SetAccessibilityActive(pipeline_id, active, embedder_epoch) => {
                self.set_accessibility_active(pipeline_id, active, embedder_epoch);
            },
            ScriptThreadMessage::ForwardAccessibilityAction(pipeline_id, action_request) => {
                self.forward_accessibility_action(pipeline_id, action_request);
            },
            ScriptThreadMessage::TriggerGarbageCollection => unsafe {
                JS_GC(cx, GCReason::API);
            },
            ScriptThreadMessage::SetNetworkOnlineState(online) => {
                self.handle_set_network_online_state(online);
            },
            ScriptThreadMessage::RequestPointerLockResult(webview_id, succeeded) => {
                self.handle_request_pointer_lock_response(webview_id, succeeded);
            },
            ScriptThreadMessage::ExitPointerLockResult(webview_id, succeeded) => {
                self.handle_exit_pointer_lock_response(webview_id, succeeded);
            },
        }
    }

    fn handle_set_scroll_states(&self, pipeline_id: PipelineId, scroll_states: ScrollStateUpdate) {
        let Some(window) = self.documents.borrow().find_window(pipeline_id) else {
            warn!("Received scroll states for closed pipeline {pipeline_id}");
            return;
        };

        self.profile_event(
            ScriptThreadEventCategory::SetScrollState,
            Some(pipeline_id),
            || {
                window
                    .layout_mut()
                    .set_scroll_offsets_from_renderer(&scroll_states.offsets);
            },
        );

        // From <https://www.w3.org/TR/largest-contentful-paint/#sec-modifications-DOM>
        // > Right after step 1, we add the following step:
        // > > If target’s relevant global object is a Window object, event’s
        // > > type is scroll and its isTrusted is true, set target’s relevant
        // > > global object’s has dispatched scroll event to true.
        //
        // Refer <https://github.com/w3c/largest-contentful-paint/issues/105>
        // Refer <https://github.com/w3c/largest-contentful-paint/issues/150>
        // This issue is still open and states that only user scrolls should halt LCP.
        window.mark_has_dispatched_scroll_event();

        window
            .Document()
            .event_handler()
            .handle_embedder_scroll_event(scroll_states.scrolled_node);
    }

    #[cfg(feature = "webgpu")]
    fn handle_msg_from_webgpu_server(&self, cx: &mut JSContext, msg: WebGPUMsg) {
        match msg {
            WebGPUMsg::FreeAdapter(id) => self.gpu_id_hub.free_adapter_id(id),
            WebGPUMsg::FreeDevice {
                device_id,
                pipeline_id,
            } => {
                self.gpu_id_hub.free_device_id(device_id);
                if let Some(global) = self.documents.borrow().find_global(pipeline_id) {
                    global.remove_gpu_device(WebGPUDevice(device_id));
                } // page can already be destroyed
            },
            WebGPUMsg::FreeBuffer(id) => self.gpu_id_hub.free_buffer_id(id),
            WebGPUMsg::FreePipelineLayout(id) => self.gpu_id_hub.free_pipeline_layout_id(id),
            WebGPUMsg::FreeComputePipeline(id) => self.gpu_id_hub.free_compute_pipeline_id(id),
            WebGPUMsg::FreeBindGroup(id) => self.gpu_id_hub.free_bind_group_id(id),
            WebGPUMsg::FreeBindGroupLayout(id) => self.gpu_id_hub.free_bind_group_layout_id(id),
            WebGPUMsg::FreeCommandBuffer(id) => self.gpu_id_hub.free_command_buffer_id(id),
            WebGPUMsg::FreeSampler(id) => self.gpu_id_hub.free_sampler_id(id),
            WebGPUMsg::FreeShaderModule(id) => self.gpu_id_hub.free_shader_module_id(id),
            WebGPUMsg::FreeRenderBundle(id) => self.gpu_id_hub.free_render_bundle_id(id),
            WebGPUMsg::FreeRenderPipeline(id) => self.gpu_id_hub.free_render_pipeline_id(id),
            WebGPUMsg::FreeTexture(id) => self.gpu_id_hub.free_texture_id(id),
            WebGPUMsg::FreeTextureView(id) => self.gpu_id_hub.free_texture_view_id(id),
            WebGPUMsg::FreeComputePass(id) => self.gpu_id_hub.free_compute_pass_id(id),
            WebGPUMsg::FreeRenderPass(id) => self.gpu_id_hub.free_render_pass_id(id),
            WebGPUMsg::Exit => {
                *self.receivers.webgpu_receiver.borrow_mut() = crossbeam_channel::never()
            },
            WebGPUMsg::DeviceLost {
                pipeline_id,
                device,
                reason,
                msg,
            } => {
                if let Some(global) = self.documents.borrow().find_global(pipeline_id) {
                    let _ac = enter_auto_realm(cx, &*global);
                    global.gpu_device_lost(device, reason, msg);
                } // page can already be destroyed
            },
            WebGPUMsg::UncapturedError {
                device,
                pipeline_id,
                error,
            } => {
                if let Some(global) = self.documents.borrow().find_global(pipeline_id) {
                    let _ac = enter_auto_realm(cx, &*global);
                    global.handle_uncaptured_gpu_error(device, error);
                } // page can already be destroyed
            },
            _ => {},
        }
    }

    fn handle_msg_from_script(&self, cx: &mut JSContext, msg: MainThreadScriptMsg) {
        match msg {
            MainThreadScriptMsg::Common(CommonScriptMsg::Task(_, task, pipeline_id, _)) => {
                let global_scope =
                    pipeline_id.and_then(|id| self.documents.borrow().find_global(id));
                TaskQueue::<MainThreadScriptMsg>::run_task(cx, pipeline_id, global_scope, task);
            },
            MainThreadScriptMsg::Common(CommonScriptMsg::CollectReports(chan)) => {
                self.collect_reports(cx, chan)
            },
            MainThreadScriptMsg::Common(CommonScriptMsg::ReportCspViolations(
                pipeline_id,
                violations,
            )) => {
                if let Some(global) = self.documents.borrow().find_global(pipeline_id) {
                    let mut realm = enter_auto_realm(cx, &*global);
                    let cx = &mut realm.current_realm();
                    global.run_worker_csp_violation_report_tasks(violations, cx);
                }
            },
            MainThreadScriptMsg::NavigationResponse {
                pipeline_id,
                message,
            } => {
                self.handle_navigation_response(cx, pipeline_id, *message);
            },
            MainThreadScriptMsg::WorkletLoaded(pipeline_id) => {
                self.handle_worklet_loaded(pipeline_id)
            },
            MainThreadScriptMsg::RegisterPaintWorklet {
                pipeline_id,
                name,
                properties,
                painter,
            } => self.handle_register_paint_worklet(pipeline_id, name, properties, painter),
            MainThreadScriptMsg::Inactive => {},
            MainThreadScriptMsg::WakeUp => {},
            MainThreadScriptMsg::ForwardEmbedderControlResponseFromFileManager(
                control_id,
                response,
            ) => {
                self.handle_embedder_control_response(cx, control_id, response);
            },
        }
    }

    #[cfg(feature = "devtools")]
    fn handle_msg_from_devtools(&self, cx: &mut JSContext, msg: DevtoolScriptControlMsg) {
        let documents = self.documents.borrow();
        match msg {
            DevtoolScriptControlMsg::GetEventListenerInfo(id, node, reply) => {
                devtools::handle_get_event_listener_info(&self.devtools_state, id, &node, reply)
            },
            DevtoolScriptControlMsg::GetRootNode(id, reply) => {
                devtools::handle_get_root_node(cx, &self.devtools_state, &documents, id, reply)
            },
            DevtoolScriptControlMsg::GetDocumentElement(id, reply) => {
                devtools::handle_get_document_element(
                    cx,
                    &self.devtools_state,
                    &documents,
                    id,
                    reply,
                )
            },
            DevtoolScriptControlMsg::GetStyleSheets(id, reply) => {
                devtools::handle_get_stylesheets(cx, &documents, id, reply);
            },
            DevtoolScriptControlMsg::GetStyleSheetText(id, index, reply) => {
                devtools::handle_get_stylesheet_text(cx, &documents, id, index, reply);
            },
            DevtoolScriptControlMsg::GetChildren(id, node_id, reply) => {
                devtools::handle_get_children(cx, &self.devtools_state, id, &node_id, reply)
            },
            DevtoolScriptControlMsg::QuerySelector(id, node_id, selector, reply) => {
                devtools::handle_query_selector(
                    cx,
                    &self.devtools_state,
                    id,
                    &node_id,
                    selector,
                    reply,
                )
            },
            DevtoolScriptControlMsg::GetAttributeStyle(id, node_id, reply) => {
                devtools::handle_get_attribute_style(cx, &self.devtools_state, id, &node_id, reply)
            },
            DevtoolScriptControlMsg::GetStylesheetStyle(id, node_id, matched_rule, reply) => {
                devtools::handle_get_stylesheet_style(
                    cx,
                    &self.devtools_state,
                    &documents,
                    id,
                    &node_id,
                    matched_rule,
                    reply,
                )
            },
            DevtoolScriptControlMsg::GetSelectors(id, node_id, reply) => {
                devtools::handle_get_selectors(
                    cx,
                    &self.devtools_state,
                    &documents,
                    id,
                    &node_id,
                    reply,
                )
            },
            DevtoolScriptControlMsg::GetComputedStyle(id, node_id, reply) => {
                devtools::handle_get_computed_style(cx, &self.devtools_state, id, &node_id, reply)
            },
            DevtoolScriptControlMsg::GetLayout(id, node_id, reply) => {
                devtools::handle_get_layout(cx, &self.devtools_state, id, &node_id, reply)
            },
            DevtoolScriptControlMsg::GetXPath(id, node_id, reply) => {
                devtools::handle_get_xpath(&self.devtools_state, id, &node_id, reply)
            },
            DevtoolScriptControlMsg::GetUniqueSelector(id, node_id, reply) => {
                devtools::handle_get_unique_selector(cx, &self.devtools_state, id, &node_id, reply)
            },
            DevtoolScriptControlMsg::GetBackgroundColor(id, node_id, reply) => {
                devtools::handle_get_background_color(cx, &self.devtools_state, id, &node_id, reply)
            },
            DevtoolScriptControlMsg::GetInnerOrOuterHTML(id, node_id, reply, html_type) => {
                devtools::handle_get_inner_or_outer_html(
                    cx,
                    &self.devtools_state,
                    id,
                    &node_id,
                    reply,
                    html_type,
                )
            },
            DevtoolScriptControlMsg::ModifyAttribute(id, node_id, modifications) => {
                devtools::handle_modify_attribute(
                    cx,
                    &self.devtools_state,
                    &documents,
                    id,
                    &node_id,
                    modifications,
                )
            },
            DevtoolScriptControlMsg::ModifyRule(id, node_id, modifications) => {
                devtools::handle_modify_rule(
                    cx,
                    &self.devtools_state,
                    &documents,
                    id,
                    &node_id,
                    modifications,
                )
            },
            DevtoolScriptControlMsg::WantsLiveNotifications(id, to_send) => {
                match documents.find_window(id) {
                    Some(window) => {
                        window.set_devtools_wants_updates(to_send);
                    },
                    None => warn!("Message sent to closed pipeline {}.", id),
                }
            },
            DevtoolScriptControlMsg::SetTimelineMarkers(id, marker_types, reply) => {
                devtools::handle_set_timeline_markers(&documents, id, marker_types, reply)
            },
            DevtoolScriptControlMsg::DropTimelineMarkers(id, marker_types) => {
                devtools::handle_drop_timeline_markers(&documents, id, marker_types)
            },
            DevtoolScriptControlMsg::RequestAnimationFrame(id, name) => {
                devtools::handle_request_animation_frame(&documents, id, name)
            },
            DevtoolScriptControlMsg::NavigateTo(pipeline_id, url) => {
                self.handle_navigate_to(pipeline_id, url)
            },
            DevtoolScriptControlMsg::GoBack(pipeline_id) => {
                self.handle_traverse_history(pipeline_id, TraversalDirection::Back(1))
            },
            DevtoolScriptControlMsg::GoForward(pipeline_id) => {
                self.handle_traverse_history(pipeline_id, TraversalDirection::Forward(1))
            },
            DevtoolScriptControlMsg::Reload(id) => self.handle_reload(cx, id),
            DevtoolScriptControlMsg::GetFavicon(id, reply) => {
                devtools::handle_get_favicon(&documents, id, reply)
            },
            DevtoolScriptControlMsg::GetCssDatabase(reply) => {
                devtools::handle_get_css_database(reply)
            },
            DevtoolScriptControlMsg::SimulateColorScheme(id, theme) => {
                let Some(document) = documents.find_document(id) else {
                    return warn!("Message sent to closed pipeline {id}.");
                };
                // TODO: This override is supposed to apply to the entire WebView, so ideally this
                // message would go immediately to the constellation and the override would be set
                // there and then broadcast to all EventLoops.
                document.set_theme_override(theme);
            },
            DevtoolScriptControlMsg::HighlightDomNode(id, node_id) => {
                devtools::handle_highlight_dom_node(
                    &self.devtools_state,
                    &documents,
                    id,
                    node_id.as_deref(),
                )
            },
            DevtoolScriptControlMsg::Eval(code, id, frame_actor_id, eager, reply) => {
                if let Some(debugger_global) = &self.debugger_global {
                    debugger_global.fire_eval(
                        cx,
                        code.into(),
                        id,
                        None,
                        frame_actor_id,
                        eager,
                        reply,
                    );
                }
            },
            DevtoolScriptControlMsg::GetPossibleBreakpoints(spidermonkey_id, result_sender) => {
                if let Some(debugger_global) = &self.debugger_global {
                    debugger_global.fire_get_possible_breakpoints(
                        cx,
                        spidermonkey_id,
                        result_sender,
                    );
                }
            },
            DevtoolScriptControlMsg::SetBreakpoint(spidermonkey_id, script_id, offset) => {
                if let Some(debugger_global) = &self.debugger_global {
                    debugger_global.fire_set_breakpoint(cx, spidermonkey_id, script_id, offset);
                }
            },
            DevtoolScriptControlMsg::ClearBreakpoint(spidermonkey_id, script_id, offset) => {
                if let Some(debugger_global) = &self.debugger_global {
                    debugger_global.fire_clear_breakpoint(cx, spidermonkey_id, script_id, offset);
                }
            },
            DevtoolScriptControlMsg::Interrupt => {
                if let Some(debugger_global) = &self.debugger_global {
                    debugger_global.fire_interrupt(cx);
                }
            },
            DevtoolScriptControlMsg::ListFrames(pipeline_id, start, count, result_sender) => {
                if let Some(debugger_global) = &self.debugger_global {
                    debugger_global.fire_list_frames(cx, pipeline_id, start, count, result_sender);
                }
            },
            DevtoolScriptControlMsg::GetEnvironment(request, result_sender) => {
                if let Some(debugger_global) = &self.debugger_global {
                    debugger_global.fire_get_environment(cx, request, result_sender);
                }
            },
            DevtoolScriptControlMsg::Resume(resume_limit_type, frame_actor_id) => {
                if let Some(debugger_global) = &self.debugger_global {
                    debugger_global.fire_resume(cx, resume_limit_type, frame_actor_id);
                    self.debugger_paused.set(false);
                }
            },
            DevtoolScriptControlMsg::Blackbox(spidermonkey_id, coverage) => {
                if let Some(debugger_global) = &self.debugger_global {
                    debugger_global.fire_blackbox(cx, spidermonkey_id, coverage);
                }
            },
            DevtoolScriptControlMsg::Unblackbox(spidermonkey_id, coverage) => {
                if let Some(debugger_global) = &self.debugger_global {
                    debugger_global.fire_unblackbox(cx, spidermonkey_id, coverage);
                }
            },
        }
    }

    #[cfg(feature = "devtools")]
    pub(crate) fn debugger_global(&self) -> Option<DomRoot<DebuggerGlobalScope>> {
        self.debugger_global.as_ref().map(Dom::as_rooted)
    }

    /// Enter a nested event loop for debugger pause.
    /// TODO: This should also be called when manual pause is triggered.
    #[cfg(feature = "devtools")]
    pub(crate) fn enter_debugger_pause_loop(&self) {
        self.debugger_paused.set(true);

        #[allow(unsafe_code)]
        let mut cx = unsafe { js::context::JSContext::from_ptr(js::rust::Runtime::get().unwrap()) };

        while self.debugger_paused.get() {
            match self.receivers.devtools_server_receiver.recv() {
                Ok(Ok(msg)) => self.handle_msg_from_devtools(&mut cx, msg),
                _ => {
                    self.debugger_paused.set(false);
                    break;
                },
            }
        }
    }

    fn handle_msg_from_image_cache(&self, cx: &mut JSContext, response: ImageCacheResponseMessage) {
        match response {
            ImageCacheResponseMessage::NotifyPendingImageLoadStatus(pending_image_response) => {
                let window = self
                    .documents
                    .borrow()
                    .find_window(pending_image_response.pipeline_id);
                if let Some(ref window) = window {
                    window.pending_image_notification(pending_image_response, cx);
                }
            },
            ImageCacheResponseMessage::VectorImageRasterizationComplete(response) => {
                let window = self.documents.borrow().find_window(response.pipeline_id);
                if let Some(ref window) = window {
                    window.handle_image_rasterization_complete_notification(cx.no_gc(), response);
                }
            },
        };
    }

    fn handle_webdriver_msg(
        &self,
        cx: &mut JSContext,
        pipeline_id: PipelineId,
        msg: WebDriverScriptCommand,
    ) {
        let documents = self.documents.borrow();
        match msg {
            WebDriverScriptCommand::AddCookie(params, reply) => {
                webdriver_handlers::handle_add_cookie(&documents, pipeline_id, params, reply)
            },
            WebDriverScriptCommand::DeleteCookies(reply) => {
                webdriver_handlers::handle_delete_cookies(&documents, pipeline_id, reply)
            },
            WebDriverScriptCommand::DeleteCookie(name, reply) => {
                webdriver_handlers::handle_delete_cookie(&documents, pipeline_id, name, reply)
            },
            WebDriverScriptCommand::ElementClear(element_id, reply) => {
                webdriver_handlers::handle_element_clear(
                    cx,
                    &documents,
                    pipeline_id,
                    element_id,
                    reply,
                )
            },
            WebDriverScriptCommand::FindElementsCSSSelector(selector, reply) => {
                webdriver_handlers::handle_find_elements_css_selector(
                    cx,
                    &documents,
                    pipeline_id,
                    selector,
                    reply,
                )
            },
            WebDriverScriptCommand::FindElementsLinkText(selector, partial, reply) => {
                webdriver_handlers::handle_find_elements_link_text(
                    cx,
                    &documents,
                    pipeline_id,
                    selector,
                    partial,
                    reply,
                )
            },
            WebDriverScriptCommand::FindElementsTagName(selector, reply) => {
                webdriver_handlers::handle_find_elements_tag_name(
                    cx,
                    &documents,
                    pipeline_id,
                    selector,
                    reply,
                )
            },
            WebDriverScriptCommand::FindElementsXpathSelector(selector, reply) => {
                webdriver_handlers::handle_find_elements_xpath_selector(
                    cx,
                    &documents,
                    pipeline_id,
                    selector,
                    reply,
                )
            },
            WebDriverScriptCommand::FindElementElementsCSSSelector(selector, element_id, reply) => {
                webdriver_handlers::handle_find_element_elements_css_selector(
                    cx,
                    &documents,
                    pipeline_id,
                    element_id,
                    selector,
                    reply,
                )
            },
            WebDriverScriptCommand::FindElementElementsLinkText(
                selector,
                element_id,
                partial,
                reply,
            ) => webdriver_handlers::handle_find_element_elements_link_text(
                cx,
                &documents,
                pipeline_id,
                element_id,
                selector,
                partial,
                reply,
            ),
            WebDriverScriptCommand::FindElementElementsTagName(selector, element_id, reply) => {
                webdriver_handlers::handle_find_element_elements_tag_name(
                    cx,
                    &documents,
                    pipeline_id,
                    element_id,
                    selector,
                    reply,
                )
            },
            WebDriverScriptCommand::FindElementElementsXPathSelector(
                selector,
                element_id,
                reply,
            ) => webdriver_handlers::handle_find_element_elements_xpath_selector(
                cx,
                &documents,
                pipeline_id,
                element_id,
                selector,
                reply,
            ),
            WebDriverScriptCommand::FindShadowElementsCSSSelector(
                selector,
                shadow_root_id,
                reply,
            ) => webdriver_handlers::handle_find_shadow_elements_css_selector(
                cx,
                &documents,
                pipeline_id,
                shadow_root_id,
                selector,
                reply,
            ),
            WebDriverScriptCommand::FindShadowElementsLinkText(
                selector,
                shadow_root_id,
                partial,
                reply,
            ) => webdriver_handlers::handle_find_shadow_elements_link_text(
                cx,
                &documents,
                pipeline_id,
                shadow_root_id,
                selector,
                partial,
                reply,
            ),
            WebDriverScriptCommand::FindShadowElementsTagName(selector, shadow_root_id, reply) => {
                webdriver_handlers::handle_find_shadow_elements_tag_name(
                    cx,
                    &documents,
                    pipeline_id,
                    shadow_root_id,
                    selector,
                    reply,
                )
            },
            WebDriverScriptCommand::FindShadowElementsXPathSelector(
                selector,
                shadow_root_id,
                reply,
            ) => webdriver_handlers::handle_find_shadow_elements_xpath_selector(
                cx,
                &documents,
                pipeline_id,
                shadow_root_id,
                selector,
                reply,
            ),
            WebDriverScriptCommand::GetElementShadowRoot(element_id, reply) => {
                webdriver_handlers::handle_get_element_shadow_root(
                    &documents,
                    pipeline_id,
                    element_id,
                    reply,
                )
            },
            WebDriverScriptCommand::ElementClick(element_id, reply) => {
                webdriver_handlers::handle_element_click(
                    cx,
                    &documents,
                    pipeline_id,
                    element_id,
                    reply,
                )
            },
            WebDriverScriptCommand::GetKnownElement(element_id, reply) => {
                webdriver_handlers::handle_get_known_element(
                    &documents,
                    pipeline_id,
                    element_id,
                    reply,
                )
            },
            WebDriverScriptCommand::GetKnownWindow(webview_id, reply) => {
                webdriver_handlers::handle_get_known_window(
                    &documents,
                    pipeline_id,
                    webview_id,
                    reply,
                )
            },
            WebDriverScriptCommand::GetKnownShadowRoot(element_id, reply) => {
                webdriver_handlers::handle_get_known_shadow_root(
                    &documents,
                    pipeline_id,
                    element_id,
                    reply,
                )
            },
            WebDriverScriptCommand::GetActiveElement(reply) => {
                webdriver_handlers::handle_get_active_element(&documents, pipeline_id, reply)
            },
            WebDriverScriptCommand::GetComputedLabel(node_id, reply) => {
                webdriver_handlers::handle_get_computed_label(
                    cx,
                    &documents,
                    pipeline_id,
                    node_id,
                    reply,
                )
            },
            WebDriverScriptCommand::GetComputedRole(node_id, reply) => {
                webdriver_handlers::handle_get_computed_role(
                    cx,
                    &documents,
                    pipeline_id,
                    node_id,
                    reply,
                )
            },
            WebDriverScriptCommand::GetPageSource(reply) => {
                webdriver_handlers::handle_get_page_source(cx, &documents, pipeline_id, reply)
            },
            WebDriverScriptCommand::GetCookies(reply) => {
                webdriver_handlers::handle_get_cookies(&documents, pipeline_id, reply)
            },
            WebDriverScriptCommand::GetCookie(name, reply) => {
                webdriver_handlers::handle_get_cookie(&documents, pipeline_id, name, reply)
            },
            WebDriverScriptCommand::GetElementTagName(node_id, reply) => {
                webdriver_handlers::handle_get_name(&documents, pipeline_id, node_id, reply)
            },
            WebDriverScriptCommand::GetElementAttribute(node_id, name, reply) => {
                webdriver_handlers::handle_get_attribute(
                    &documents,
                    pipeline_id,
                    node_id,
                    name,
                    reply,
                )
            },
            WebDriverScriptCommand::GetElementProperty(node_id, name, reply) => {
                webdriver_handlers::handle_get_property(
                    cx,
                    &documents,
                    pipeline_id,
                    node_id,
                    name,
                    reply,
                )
            },
            WebDriverScriptCommand::GetElementCSS(node_id, name, reply) => {
                webdriver_handlers::handle_get_css(
                    cx,
                    &documents,
                    pipeline_id,
                    node_id,
                    name,
                    reply,
                )
            },
            WebDriverScriptCommand::GetElementRect(node_id, reply) => {
                webdriver_handlers::handle_get_rect(cx, &documents, pipeline_id, node_id, reply)
            },
            WebDriverScriptCommand::ScrollAndGetBoundingClientRect(node_id, reply) => {
                webdriver_handlers::handle_scroll_and_get_bounding_client_rect(
                    cx,
                    &documents,
                    pipeline_id,
                    node_id,
                    reply,
                )
            },
            WebDriverScriptCommand::GetElementText(node_id, reply) => {
                webdriver_handlers::handle_get_text(cx, &documents, pipeline_id, node_id, reply)
            },
            WebDriverScriptCommand::GetElementInViewCenterPoint(node_id, reply) => {
                webdriver_handlers::handle_get_element_in_view_center_point(
                    cx,
                    &documents,
                    pipeline_id,
                    node_id,
                    reply,
                )
            },
            WebDriverScriptCommand::GetParentFrameId(reply) => {
                webdriver_handlers::handle_get_parent_frame_id(&documents, pipeline_id, reply)
            },
            WebDriverScriptCommand::GetBrowsingContextId(webdriver_frame_id, reply) => {
                webdriver_handlers::handle_get_browsing_context_id(
                    &documents,
                    pipeline_id,
                    webdriver_frame_id,
                    reply,
                )
            },
            WebDriverScriptCommand::GetUrl(reply) => {
                webdriver_handlers::handle_get_url(&documents, pipeline_id, reply)
            },
            WebDriverScriptCommand::IsEnabled(element_id, reply) => {
                webdriver_handlers::handle_is_enabled(&documents, pipeline_id, element_id, reply)
            },
            WebDriverScriptCommand::IsSelected(element_id, reply) => {
                webdriver_handlers::handle_is_selected(&documents, pipeline_id, element_id, reply)
            },
            WebDriverScriptCommand::GetTitle(reply) => {
                webdriver_handlers::handle_get_title(&documents, pipeline_id, reply)
            },
            WebDriverScriptCommand::WillSendKeys(
                element_id,
                text,
                strict_file_interactability,
                reply,
            ) => webdriver_handlers::handle_will_send_keys(
                cx,
                &documents,
                pipeline_id,
                element_id,
                text,
                strict_file_interactability,
                reply,
            ),
            // https://github.com/servo/servo/issues/23535
            // The Script messages need different treatment since the JS script might mutate
            // `self.documents`, which would conflict with the immutable borrow of it that
            // occurs for the rest of the messages.
            // We manually drop the immutable borrow first, and quickly
            // end the borrow of documents to avoid runtime error.
            WebDriverScriptCommand::ExecuteScriptWithCallback(script, reply) => {
                let window = documents.find_window(pipeline_id);
                drop(documents);
                webdriver_handlers::handle_execute_script(cx, window, script, reply);
            },
            WebDriverScriptCommand::SetProtocolHandlerAutomationMode(mode) => {
                webdriver_handlers::set_protocol_handler_automation_mode(
                    &documents,
                    pipeline_id,
                    mode,
                )
            },
            WebDriverScriptCommand::SetPermission(name, state, reply) => {
                webdriver_handlers::set_permission(&documents, pipeline_id, name, state, reply)
            },
        }
    }

    /// Batch window resize operations into a single "update the rendering" task,
    /// or, if a load is in progress, set the window size directly.
    pub(crate) fn handle_resize_message(
        &self,
        id: PipelineId,
        viewport_details: ViewportDetails,
        size_type: WindowSizeType,
    ) {
        self.profile_event(ScriptThreadEventCategory::Resize, Some(id), || {
            let window = self.documents.borrow().find_window(id);
            if let Some(ref window) = window {
                window.add_resize_event(viewport_details, size_type);
                return;
            }
            let mut loads = self.incomplete_loads.borrow_mut();
            if let Some(ref mut load) = loads.iter_mut().find(|load| load.pipeline_id == id) {
                load.viewport_details = viewport_details;
            }
        })
    }

    /// Handle changes to the theme, triggering reflow if the theme actually changed.
    fn handle_update_webview_state(&self, cx: &mut JSContext, new_state: WebViewState) {
        let Some(webview_state) = self
            .webview_states
            .borrow()
            .get(&new_state.id)
            .and_then(Weak::upgrade)
        else {
            warn!(
                "trying to update unknown webview state for {:?}",
                new_state.id
            );
            return;
        };

        let new_theme = new_state.theme.get();
        let theme_changed = webview_state.theme.replace(new_theme) != new_theme;
        let new_has_system_focus = new_state.has_system_focus.get();
        let system_focus_changed =
            webview_state.has_system_focus.replace(new_has_system_focus) != new_has_system_focus;

        if !theme_changed && !system_focus_changed {
            return;
        }

        // We need to clone the documents here, because the subsequent updates fire DOM events
        // and can then modify the document list. WebViewState updates aren't very common so
        // the overhead here isn't much of a concern.
        let documents: Vec<_> = self
            .documents
            .borrow()
            .iter()
            .map(|(_, document)| document)
            .collect();

        for document in documents {
            if document.webview_id() != new_state.id {
                continue;
            }
            if theme_changed {
                document.window().refresh_theme();
            }
            if system_focus_changed {
                document.gained_or_lost_system_focus(cx, new_has_system_focus);
            }
        }
    }

    fn handle_get_document_origin(
        &self,
        id: PipelineId,
        result_sender: GenericSender<Option<OriginSnapshot>>,
    ) {
        let _ = result_sender.send(
            self.documents
                .borrow()
                .find_document(id)
                .map(|document| document.origin().snapshot()),
        );
    }

    fn handle_get_origin_details(
        &self,
        id: PipelineId,
        result_sender: GenericSender<Option<(OriginSnapshot, Vec<ImmutableOrigin>)>>,
    ) {
        let origin_details = self.documents.borrow().find_document(id).map(|document| {
            (
                document.origin().snapshot(),
                document
                    .internal_ancestor_origin_objects_list()
                    .clone()
                    .unwrap_or_default(),
            )
        });
        let _ = result_sender.send(origin_details);
    }

    // exit_fullscreen creates a new JS promise object, so we need to have entered a realm
    fn handle_exit_fullscreen(&self, cx: &mut JSContext, id: PipelineId) {
        let document = self.documents.borrow().find_document(id);
        if let Some(document) = document {
            let mut realm = enter_auto_realm(cx, &*document);
            document.overlay_handler().exit_fullscreen(&mut realm);
        }
    }

    pub(crate) fn spawn_pipeline(&self, cx: &mut JSContext, new_pipeline_info: NewPipelineInfo) {
        self.profile_event(
            ScriptThreadEventCategory::SpawnPipeline,
            Some(new_pipeline_info.new_pipeline_id),
            || {
                // Kick off the fetch for the new resource.
                let webview_state = self.shared_webview_state(&new_pipeline_info.webview_state);
                self.pre_page_load(cx, InProgressLoad::new(new_pipeline_info, webview_state));
            },
        );
    }

    fn collect_reports(&self, cx: &mut JSContext, reports_chan: ReportsChan) {
        let documents = self.documents.borrow();
        let urls = itertools::join(documents.iter().map(|(_, d)| d.url().to_string()), ", ");

        let mut reports = vec![];
        let mut computed_objects = HashSet::new();
        perform_memory_report(|ops| {
            for (_, document) in documents.iter() {
                document
                    .window()
                    .layout()
                    .collect_reports(&mut reports, ops);

                computed_objects.extend(document.collect_reports(&mut reports, ops));
            }

            let prefix = format!("url({urls})");
            reports.extend(get_reports(cx, prefix, ops, computed_objects));
        });

        reports_chan.send(ProcessReports::new(reports));
    }

    fn handle_set_throttled_msg(&self, pipeline_id: PipelineId, throttled: bool) {
        let window = self.documents.borrow().find_window(pipeline_id);
        match window {
            Some(window) => {
                window.set_throttled(throttled);
                return;
            },
            None => {
                let mut loads = self.incomplete_loads.borrow_mut();
                if let Some(ref mut load) = loads
                    .iter_mut()
                    .find(|load| load.pipeline_id == pipeline_id)
                {
                    load.throttled = throttled;
                    return;
                }
            },
        }

        warn!("SetThrottled sent to nonexistent pipeline");
    }

    /// Handles activity change message
    fn handle_set_document_activity_msg(
        &self,
        cx: &mut JSContext,
        id: PipelineId,
        activity: DocumentActivity,
    ) {
        debug!(
            "Setting activity of {} to be {:?} in {:?}.",
            id,
            activity,
            thread::current().name()
        );

        // If a pipeline transitions to fully active, the next turn of the event
        // loop will release any pending tasks targeting that pipeline. To ensure
        // we always run those as soon as possible, not just whenever we happen to
        // receive another event, we make sure the event loop has an event waiting.
        let _ = self.senders.self_sender.send(MainThreadScriptMsg::Inactive);

        let document = self.documents.borrow().find_document(id);
        if let Some(document) = document {
            document.set_activity(cx, activity);
            return;
        }
        let mut loads = self.incomplete_loads.borrow_mut();
        if let Some(ref mut load) = loads.iter_mut().find(|load| load.pipeline_id == id) {
            load.activity = activity;
            return;
        }
        warn!("change of activity sent to nonexistent pipeline");
    }

    fn handle_focus_document_as_part_of_focusing_steps(
        &self,
        cx: &mut JSContext,
        pipeline_id: PipelineId,
        sequence: FocusSequenceNumber,
        browsing_context_id: Option<BrowsingContextId>,
    ) {
        let Some(document) = self.documents.borrow().find_document(pipeline_id) else {
            warn!("Unknown {pipeline_id:?} for FocusDocumentAsPartOfFocusingSteps message.");
            return;
        };

        let focus_handler = document.focus_handler();
        if focus_handler.focus_sequence() > sequence {
            debug!(
                "Disregarding the FocusDocumentAsPartOfFocusingSteps message because \
                the contained sequence number is too old ({sequence:?} < {:?})",
                focus_handler.focus_sequence()
            );
            return;
        }

        // This is separate from the next few lines in order to drop the borrow
        // on `document.iframes()`.
        let iframe_element = browsing_context_id
            .and_then(|browsing_context_id| document.iframes().element(browsing_context_id));

        rooted!(&in(cx) let focusable_area = iframe_element
            .map(|iframe_element| FocusableArea::IFrameViewport {
                iframe_element: iframe_element.as_traced(),
                kind: iframe_element
                    .upcast::<Element>()
                    .focusable_area_kind(cx),
            })
            .unwrap_or(FocusableArea::Viewport)
        );

        rooted!(&in(cx) let new_focus_chain = focusable_area.focus_chain());
        rooted!(&in(cx) let old_focus_chain = focus_handler.current_focus_chain());

        focus_handler.focus_update_steps(
            cx,
            new_focus_chain,
            old_focus_chain,
            &focusable_area,
            false, /* for_system_focus_change */
            FocusTrigger::Script,
        );

        document.refresh_focus_rendering();
    }

    fn handle_focus_document(
        &self,
        cx: &mut JSContext,
        pipeline_id: PipelineId,
        remote_focus_operation: RemoteFocusOperation,
    ) {
        let Some(document) = self.documents.borrow().find_document(pipeline_id) else {
            warn!("Unknown {pipeline_id:?} for FocusDocument message.");
            return;
        };
        match remote_focus_operation {
            RemoteFocusOperation::Viewport => document.window().Focus(cx),
            RemoteFocusOperation::Sequential(direction, iframe_browsing_context_id) => document
                .focus_handler()
                .sequential_focus_from_another_document(cx, iframe_browsing_context_id, direction),
        }
    }

    fn handle_unfocus_document_as_part_of_focusing_steps(
        &self,
        cx: &mut JSContext,
        pipeline_id: PipelineId,
        sequence: FocusSequenceNumber,
    ) {
        let Some(document) = self.documents.borrow().find_document(pipeline_id) else {
            warn!("Unknown {pipeline_id:?} for UnfocusDocumentAsPartOfFocusingSteps");
            return;
        };

        // We ignore unfocus requests for top-level `Document`s as they *always* have focus.
        // Note that this does not take into account system focus.
        let window = document.window();
        if window.is_top_level() {
            return;
        }

        let focus_handler = document.focus_handler();
        if focus_handler.focus_sequence() > sequence {
            debug!(
                "Disregarding the Unfocus message because the contained sequence number is \
                too old ({:?} < {:?})",
                sequence,
                focus_handler.focus_sequence()
            );
            return;
        }

        rooted!(&in(cx) let new_focus_chain = vec![]);
        rooted!(&in(cx) let old_focus_chain = focus_handler.current_focus_chain());

        focus_handler.focus_update_steps(
            cx,
            new_focus_chain,
            old_focus_chain,
            &FocusableArea::Viewport,
            false, /* for_system_focus_change */
            FocusTrigger::Script,
        );

        document.refresh_focus_rendering();
    }

    #[expect(clippy::too_many_arguments)]
    /// <https://html.spec.whatwg.org/multipage/#window-post-message-steps>
    fn handle_post_message_msg(
        &self,
        cx: &mut JSContext,
        pipeline_id: PipelineId,
        source_webview: WebViewId,
        source_with_ancestry: Vec<BrowsingContextId>,
        origin: Option<ImmutableOrigin>,
        source_origin: ImmutableOrigin,
        data: StructuredSerializedData,
    ) {
        let window = self.documents.borrow().find_window(pipeline_id);
        match window {
            None => warn!("postMessage after target pipeline {} closed.", pipeline_id),
            Some(window) => {
                let mut last = None;
                for browsing_context_id in source_with_ancestry.into_iter().rev() {
                    if let Some(window_proxy) =
                        self.window_proxies.find_window_proxy(browsing_context_id)
                    {
                        last = Some(window_proxy);
                        continue;
                    }
                    let window_proxy = WindowProxy::new_dissimilar_origin(
                        cx,
                        window.upcast::<GlobalScope>(),
                        browsing_context_id,
                        source_webview,
                        last.as_deref(),
                        None,
                        CreatorBrowsingContextInfo::from(last.as_deref(), None),
                    );
                    self.window_proxies
                        .insert(cx, browsing_context_id, &window_proxy);
                    last = Some(window_proxy);
                }

                // Step 8.3: Let source be the WindowProxy object corresponding to
                // incumbentSettings's global object (a Window object).
                let source = last.expect("Source with ancestry should contain at least one bc.");

                // FIXME(#22512): enqueues a task; unnecessary delay.
                window.post_message(origin, source_origin, &source, data)
            },
        }
    }

    fn handle_stop_delaying_load_events_mode(&self, pipeline_id: PipelineId) {
        let window = self.documents.borrow().find_window(pipeline_id);
        if let Some(window) = window {
            match window.undiscarded_window_proxy() {
                Some(window_proxy) => window_proxy.stop_delaying_load_events_mode(),
                None => warn!(
                    "Attempted to take {} of 'delaying-load-events-mode' after having been discarded.",
                    pipeline_id
                ),
            };
        }
    }

    fn handle_unload_document(&self, cx: &mut JSContext, pipeline_id: PipelineId) {
        let document = self.documents.borrow().find_document(pipeline_id);
        if let Some(document) = document {
            document.unload(cx, false);
        }
    }

    fn handle_update_pipeline_id(
        &self,
        cx: &mut JSContext,
        parent_pipeline_id: PipelineId,
        browsing_context_id: BrowsingContextId,
        webview_id: WebViewId,
        new_pipeline_id: PipelineId,
        reason: UpdatePipelineIdReason,
    ) {
        let frame_element = self
            .documents
            .borrow()
            .find_iframe(parent_pipeline_id, browsing_context_id);
        let Some(frame_element) = frame_element else {
            return;
        };
        if !frame_element.update_pipeline_id(cx, new_pipeline_id, reason) {
            return;
        };

        let Some(window) = self.documents.borrow().find_window(new_pipeline_id) else {
            return;
        };
        // Ensure that the state of any local window proxies accurately reflects
        // the new pipeline.
        let _ = self.window_proxies.local_window_proxy(
            cx,
            &self.senders,
            &window,
            browsing_context_id,
            webview_id,
            Some(parent_pipeline_id),
            Some(&frame_element),
            // Any local window proxy has already been created, so there
            // is no need to pass along existing opener information that
            // will be discarded.
            None,
            new_pipeline_id,
        );
    }

    fn handle_update_history_state_msg(
        &self,
        cx: &mut JSContext,
        pipeline_id: PipelineId,
        history_state_id: Option<HistoryStateId>,
        url: ServoUrl,
    ) {
        let Some(window) = self.documents.borrow().find_window(pipeline_id) else {
            return warn!("update history state after pipeline {pipeline_id} closed.",);
        };
        window.History(cx).activate_state(cx, history_state_id, url);
    }

    fn handle_remove_history_states(
        &self,
        cx: &mut JSContext,
        pipeline_id: PipelineId,
        history_states: Vec<HistoryStateId>,
    ) {
        let Some(window) = self.documents.borrow().find_window(pipeline_id) else {
            return warn!("update history state after pipeline {pipeline_id} closed.",);
        };
        window.History(cx).remove_states(history_states);
    }

    /// Window was resized, but this script was not active, so don't reflow yet
    fn handle_resize_inactive_msg(&self, id: PipelineId, new_viewport_details: ViewportDetails) {
        let Some(window) = self.documents.borrow().find_window(id) else {
            // This can happen when a navigation away from about:blank begins
            // and the iframe is resized.
            warn!("ScriptThread: received a resize msg for a pipeline not in this script thread.");
            return;
        };
        window.set_viewport_details(new_viewport_details);
    }

    /// We have received notification that the response associated with a load has completed.
    /// Kick off the document and frame tree creation process using the result.
    pub(crate) fn handle_page_headers_available(
        &self,
        cx: &mut JSContext,
        webview_id: WebViewId,
        pipeline_id: PipelineId,
        metadata: Option<&Metadata>,
        origin: MutableOrigin,
        inherited_cookie_url: Option<ServoUrl>,
    ) -> Option<DomRoot<Document>> {
        if self.task_queue.is_pipeline_closed(&pipeline_id) {
            // If the pipeline closed, do not process the headers.
            return None;
        }

        let Some(idx) = self
            .incomplete_loads
            .borrow()
            .iter()
            .position(|load| load.pipeline_id == pipeline_id)
        else {
            unreachable!("Pipeline shouldn't have finished loading.");
        };

        // https://html.spec.whatwg.org/multipage/#process-a-navigate-response
        // 2. If response's status is 204 or 205, then abort these steps.
        //
        // TODO: The specification has been updated and we no longer should abort.
        let is_204_205 = match metadata {
            Some(metadata) => metadata.status.in_range(204..=205),
            _ => false,
        };

        if is_204_205 {
            // If we have an existing window that is being navigated:
            if let Some(window) = self.documents.borrow().find_window(pipeline_id) {
                let window_proxy = window.window_proxy();
                // https://html.spec.whatwg.org/multipage/
                // #navigating-across-documents:delaying-load-events-mode-2
                if window_proxy.parent().is_some() {
                    // The user agent must take this nested browsing context
                    // out of the delaying load events mode
                    // when this navigation algorithm later matures,
                    // or when it terminates (whether due to having run all the steps,
                    // or being canceled, or being aborted), whichever happens first.
                    window_proxy.stop_delaying_load_events_mode();
                }
            }
            self.senders
                .pipeline_to_constellation_sender
                .send((
                    webview_id,
                    pipeline_id,
                    ScriptToConstellationMessage::AbortLoadUrl,
                ))
                .unwrap();
            return None;
        };

        let load = self.incomplete_loads.borrow_mut().remove(idx);
        metadata.map(|meta| self.load(cx, meta, load, origin, inherited_cookie_url))
    }

    /// Handles a request for the window title.
    fn handle_get_title_msg(&self, pipeline_id: PipelineId) {
        let Some(document) = self.documents.borrow().find_document(pipeline_id) else {
            return warn!("Message sent to closed pipeline {pipeline_id}.");
        };
        document.send_title_to_embedder();
    }

    /// Handles a request to exit a pipeline and shut down layout.
    fn handle_exit_pipeline_msg(
        &self,
        cx: &mut JSContext,
        webview_id: WebViewId,
        pipeline_id: PipelineId,
        discard_browsing_context: DiscardBrowsingContext,
    ) {
        debug!("{pipeline_id}: Starting pipeline exit.");

        // Abort the parser, if any,
        // to prevent any further incoming networking messages from being handled.
        let document = self.documents.borrow_mut().remove(pipeline_id);
        if let Some(document) = document {
            // We should never have a pipeline that's still an incomplete load, but also has a Document.
            debug_assert!(
                !self
                    .incomplete_loads
                    .borrow()
                    .iter()
                    .any(|load| load.pipeline_id == pipeline_id)
            );

            if let Some(parser) = document.get_current_parser() {
                parser.abort(cx, AbortReason::PipelineExited);
            }

            document.event_handler().clear_custom_cursors();
            let window = document.window();

            if !document.window_detached() {
                // https://html.spec.whatwg.org/multipage/#nav-traversal-ui:close-a-top-level-traversable
                // > Browser user agents should offer users the ability to arbitrarily close
                // > any top-level traversable in their top-level traversable set.
                //
                // Make sure to do this before shutting down layout, as unloading can access
                // layout information as well such as `getBoundingClientRect`
                if discard_browsing_context == DiscardBrowsingContext::Yes && window.is_top_level()
                {
                    window.close(cx);
                }

                debug!("{pipeline_id}: Shutting down layout");
                document.window().layout_mut().exit_now();
            }

            // Clear any active animations and unroot all of the associated DOM objects.
            debug!("{pipeline_id}: Clearing animations");
            document.animation_manager().clear();

            if !document.window_detached() {
                // We discard the browsing context after requesting layout shut down,
                // to avoid running layout on detached iframes.
                if discard_browsing_context == DiscardBrowsingContext::Yes {
                    let browsing_context_id = window.window_proxy().browsing_context_id();
                    window.discard_browsing_context();
                    self.window_proxies.remove(cx, browsing_context_id);
                }

                // Clear the image cache now, instead of waiting for the Window to be
                // garbage collected. See servo/servo#45239.
                window.image_cache().clear();

                // Tear down the GlobalScope to ensure that garbage collection happens
                // immediately.
                window.as_global_scope().tear_down();

                debug!("{pipeline_id}: Clearing JavaScript runtime");
                window.clear_js_runtime();
            }
        }

        // Prevent any further work for this Pipeline.
        self.task_queue
            .remove_tasks_for_exiting_pipeline(&pipeline_id);

        debug!("{pipeline_id}: Sending PipelineExited message to constellation");
        self.senders
            .pipeline_to_constellation_sender
            .send((
                webview_id,
                pipeline_id,
                ScriptToConstellationMessage::PipelineExited,
            ))
            .ok();

        self.paint_api
            .pipeline_exited(webview_id, pipeline_id, PipelineExitSource::Script);

        #[cfg(feature = "devtools")]
        self.devtools_state.notify_pipeline_exited(pipeline_id);
        self.pipeline_to_node_ids.borrow_mut().remove(&pipeline_id);

        // This prunes any promises that are now no longer active due to this pipeline going away
        // or that have been dropped on other threads.
        LivePromiseReferences::expensive_prune_dropped_promises();

        debug!("{pipeline_id}: Finished pipeline exit");
    }

    /// Handles a request to exit the script thread and shut down layout.
    fn handle_exit_script_thread_msg(&self, cx: &mut JSContext) {
        debug!("Exiting script thread.");

        let mut webview_and_pipeline_ids = Vec::new();
        webview_and_pipeline_ids.extend(
            self.incomplete_loads
                .borrow()
                .iter()
                .next()
                .map(|load| (load.webview_id(), load.pipeline_id)),
        );
        webview_and_pipeline_ids.extend(
            self.documents
                .borrow()
                .iter()
                .next()
                .map(|(pipeline_id, document)| (document.webview_id(), pipeline_id)),
        );

        for (webview_id, pipeline_id) in webview_and_pipeline_ids {
            self.handle_exit_pipeline_msg(cx, webview_id, pipeline_id, DiscardBrowsingContext::Yes);
        }

        self.background_hang_monitor.unregister();

        // If we're in multiprocess mode, shut-down the IPC router for this process.
        // If we are in single process but IPC mode there is only one ROUTER, so we should not shut it down.
        if opts::get().multiprocess {
            debug!("Exiting IPC router thread in script thread.");
            ipc_channel::router::ROUTER.shutdown();
        }

        debug!("Exited script thread.");
    }

    /// Handles animation tick requested during testing.
    pub(crate) fn handle_tick_all_animations_for_testing(no_gc: &NoGC, id: PipelineId) {
        with_script_thread(|script_thread| {
            let Some(document) = script_thread.documents.borrow().find_document(id) else {
                warn!("Animation tick for tests for closed pipeline {id}.");
                return;
            };
            document.maybe_mark_animating_nodes_as_dirty(no_gc);
        });
    }

    /// Updates the `FontFace`s of `@font-face` rules whose fonts finished loading, so that their
    /// status and `loaded` promise reflect the result of the load.
    fn handle_finished_web_font_loads(&self, cx: &mut JSContext, pipeline_id: PipelineId) {
        let Some(document) = self.documents.borrow().find_document(pipeline_id) else {
            return;
        };

        let finished_loads = document
            .window()
            .font_context()
            .take_finished_web_font_loads();
        if finished_loads.is_empty() {
            return;
        }

        document
            .Fonts(cx)
            .handle_finished_web_font_loads(cx, finished_loads);
    }

    /// Handles a Web font being loaded. Does nothing if the page no longer exists.
    fn handle_web_font_loaded(&self, no_gc: &NoGC, pipeline_id: PipelineId) {
        let Some(document) = self.documents.borrow().find_document(pipeline_id) else {
            warn!("Web font loaded in closed pipeline {}.", pipeline_id);
            return;
        };

        // TODO: This should only dirty nodes that are waiting for a web font to finish loading!
        document.dirty_all_nodes(no_gc);

        document
            .window()
            .font_context()
            .decrement_count_of_loading_fonts_by_one();
    }

    /// Handles a worklet being loaded by triggering a relayout of the page. Does nothing if the
    /// page no longer exists.
    fn handle_worklet_loaded(&self, pipeline_id: PipelineId) {
        if let Some(document) = self.documents.borrow().find_document(pipeline_id) {
            document.add_restyle_reason(RestyleReason::PaintWorkletLoaded);
        }
    }

    /// Notify a window of a storage event
    #[allow(clippy::too_many_arguments)]
    fn handle_storage_event(
        &self,
        cx: &mut JSContext,
        pipeline_id: PipelineId,
        storage_type: WebStorageType,
        url: ServoUrl,
        key: Option<String>,
        old_value: Option<String>,
        new_value: Option<String>,
    ) {
        let Some(window) = self.documents.borrow().find_window(pipeline_id) else {
            return warn!("Storage event sent to closed pipeline {pipeline_id}.");
        };

        let storage = match storage_type {
            WebStorageType::Local => window.GetLocalStorage(cx),
            WebStorageType::Session => window.GetSessionStorage(cx),
        };
        let Ok(storage) = storage else {
            return;
        };

        storage.queue_storage_event(url, key, old_value, new_value);
    }

    /// Notify the containing document of a child iframe that has completed loading.
    fn handle_iframe_finished_loading(
        &self,
        cx: &mut JSContext,
        parent_id: PipelineId,
        browsing_context_id: BrowsingContextId,
        child_id: PipelineId,
        aborted: bool,
        initial_about_blank: bool,
    ) {
        let iframe = self
            .documents
            .borrow()
            .find_iframe(parent_id, browsing_context_id);
        match iframe {
            Some(iframe) => iframe.load_finished(cx, child_id, aborted, initial_about_blank),
            None => warn!("Message sent to closed pipeline {}.", parent_id),
        }
    }

    fn ask_constellation_for_top_level_info(
        &self,
        sender_webview_id: WebViewId,
        sender_pipeline_id: PipelineId,
        browsing_context_id: BrowsingContextId,
    ) -> Option<WebViewId> {
        let (result_sender, result_receiver) = generic_channel::channel().unwrap();
        let msg = ScriptToConstellationMessage::GetTopForBrowsingContext(
            browsing_context_id,
            result_sender,
        );
        self.senders
            .pipeline_to_constellation_sender
            .send((sender_webview_id, sender_pipeline_id, msg))
            .expect("Failed to send to constellation.");
        result_receiver
            .recv()
            .expect("Failed to get top-level id from constellation.")
    }

    /// The entry point to document loading. Defines bindings, sets up the window and document
    /// objects, parses HTML and CSS, and kicks off initial layout.
    fn load(
        &self,
        cx: &mut JSContext,
        metadata: &Metadata,
        incomplete: InProgressLoad,
        origin: MutableOrigin,
        inherited_cookie_url: Option<ServoUrl>,
    ) -> DomRoot<Document> {
        let webview_id = incomplete.webview_id();
        let script_to_constellation_chan = ScriptToConstellationChan {
            sender: self.senders.pipeline_to_constellation_sender.clone(),
            webview_id,
            pipeline_id: incomplete.pipeline_id,
        };

        let final_url = metadata.final_url.clone();
        let _ = script_to_constellation_chan
            .send(ScriptToConstellationMessage::SetFinalUrl(final_url.clone()));

        debug!(
            "ScriptThread: loading {} on pipeline {:?}",
            incomplete.load_data.url, incomplete.pipeline_id
        );

        let realm_prerequisites = self.realm_prerequisites(
            &incomplete.webview_state,
            incomplete.pipeline_id,
            final_url.clone(),
            incomplete.parent_info.is_some(),
            incomplete.viewport_details,
            incomplete.user_content_manager_id,
        );
        let image_cache = realm_prerequisites.image_cache;
        let webview_state = incomplete.webview_state.clone();

        let iframe = incomplete.parent_info.and_then(|parent_id| {
            self.documents
                .borrow()
                .find_iframe(parent_id, incomplete.browsing_context_id)
        });
        // Make sure to filter parent_info again, in the event that an iframe
        // was removed from a document prior to the load finishing. This can
        // happen when an iframe is appended to a document, which triggers a
        // load, and then immediately afterwards would get removed.
        //
        // This means that the parent_info should be set either if the iframe
        // could be found in the current script_thread (same-origin) or if the
        // document is not in current script_thread (cross-origin).
        //
        // In the event that the iframe could no longer be found for the `parent_id`
        // in the current script_thread, but the parent_info would have been set,
        // then the parent-child relation was removed prior to load finishing and
        // hence we filter it out here.
        let iframe_in_this_script_thread = iframe.is_some();
        let parent_info = incomplete.parent_info.filter(|parent_id| {
            iframe_in_this_script_thread ||
                self.documents.borrow().find_document(*parent_id).is_none()
        });

        // Create the window and document objects.
        // <https://html.spec.whatwg.org/multipage/#set-up-a-window-environment-settings-object>
        // <https://html.spec.whatwg.org/multipage/#initialise-the-document-object>
        // Step 3. Let creationURL be navigationParams's response's URL.
        let creation_url = final_url.clone();
        let window = match window_for_replacement(
            &self.window_proxies,
            incomplete.browsing_context_id,
            &origin,
        ) {
            Some(window) => {
                window.set_up_a_window_environment_settings_object(
                    self.layout_factory
                        .create(realm_prerequisites.layout_config),
                    creation_url,
                    // TODO(37417): Set correct top-level URL here.
                    final_url.clone(),
                    incomplete.navigation_start,
                    incomplete.viewport_details,
                );
                window
            },
            None => {
                self.create_window_and_browsing_context(
                    cx,
                    &webview_state,
                    incomplete.pipeline_id,
                    incomplete.parent_info,
                    parent_info,
                    incomplete.viewport_details,
                    origin.clone(),
                    creation_url,
                    // TODO(37417): Set correct top-level URL here. Currently, we only specify the
                    // url of the current window. However, in case this is an iframe, we should
                    // pass in the URL from the frame that includes the iframe (which potentially
                    // is another nested iframe in a frame).
                    final_url.clone(),
                    incomplete.load_data.inherited_secure_context,
                    incomplete
                        .load_data
                        .inherited_upgrade_insecure_navigations_set,
                    incomplete.navigation_start,
                    realm_prerequisites.user_scripts,
                    realm_prerequisites.layout_config,
                    incomplete.browsing_context_id,
                    incomplete.opener,
                    incomplete.frame_name.map(DOMString::from),
                    iframe.as_deref(),
                )
            },
        };

        self.post_create_realm(cx, incomplete.pipeline_id, &window);

        let mut realm = enter_auto_realm(cx, &*window);
        let cx = &mut realm;

        // https://html.spec.whatwg.org/multipage/#resource-metadata-management
        // > The Document's source file's last modification date and time must be derived from
        // > relevant features of the networking protocols used, e.g.
        // > from the value of the HTTP `Last-Modified` header of the document,
        // > or from metadata in the file system for local files.
        // > If the last modification date and time are not known,
        // > the attribute must return the current date and time in the above format.
        let last_modified = metadata.headers.as_ref().and_then(|headers| {
            headers
                .typed_get::<LastModified>()
                .and_then(|last_modified| {
                    ZonedDateTime::try_from(SystemTime::from(last_modified)).ok()
                })
                .map(|date_time| date_time.strftime("%m/%d/%Y %H:%M:%S").to_string())
        });

        let loader = DocumentLoader::new_with_threads(
            self.resource_threads.clone(),
            Some(final_url.clone()),
        );

        let content_type: Option<Mime> = metadata
            .content_type
            .clone()
            .map(Serde::into_inner)
            .map(Mime::from_ct);
        let encoding_hint_from_content_type = content_type
            .as_ref()
            .and_then(|mime| mime.get_parameter(CHARSET))
            .and_then(|charset| Encoding::for_label(charset.as_bytes()));

        let is_html_document = match content_type {
            Some(ref mime) if mime.type_ == APPLICATION && mime.has_suffix("xml") => {
                IsHTMLDocument::NonHTMLDocument
            },

            Some(ref mime) if mime.matches(TEXT, XML) || mime.matches(APPLICATION, XML) => {
                IsHTMLDocument::NonHTMLDocument
            },
            _ => IsHTMLDocument::HTMLDocument,
        };

        // Step 14. If navigationParams's request is non-null:
        // Step 14.1. Set document's referrer to the empty string.
        // Step 14.2. Let referrer be navigationParams's request's referrer.
        // Step 14.3. If referrer is a URL record, then set document's referrer
        //   to the serialization of referrer.
        // TODO: verify that this actually matches the specification.
        let referrer = metadata
            .referrer
            .as_ref()
            .map(|referrer| referrer.clone().into_string());

        // Step 9. Let document be a new Document, with
        // - content type: contentType
        // - origin: navigationParams's origin
        // - active sandboxing set: navigationParams's final sandboxing flag set
        // - load timing info: loadTimingInfo
        // - URL: creationURL
        // - current document readiness: "loading"
        // - about base URL: navigationParams's about base URL
        let document = Document::new(
            cx,
            &window,
            HasBrowsingContext::Yes,
            Some(final_url.clone()),
            incomplete.load_data.about_base_url,
            origin,
            inherited_cookie_url,
            is_html_document,
            content_type,
            last_modified,
            incomplete.activity,
            loader,
            referrer,
            Some(metadata.status.raw_code()),
            incomplete.load_data.is_initial_about_blank,
            true,
            incomplete.load_data.inherited_insecure_requests_policy,
            incomplete.load_data.has_trustworthy_ancestor_origin,
            self.custom_element_reaction_stack.clone(),
            incomplete.load_data.creation_sandboxing_flag_set,
            incomplete.pipeline_id,
            image_cache,
        );

        // Step 8. Let loadTimingInfo be a new document load timing info with its
        //   navigation start time set to navigationParams's response's timing
        //   info's start time.
        document.set_navigation_start(incomplete.navigation_start);

        let referrer_policy = metadata
            .headers
            .as_deref()
            .and_then(|h| h.typed_get::<ReferrerPolicyHeader>())
            .into();
        document.set_referrer_policy(referrer_policy);

        self.documents
            .borrow_mut()
            .insert(incomplete.pipeline_id, &document);

        // Step 10. Set window's associated Document to document.
        window.init_document(&document);

        let window_proxy = window.window_proxy();
        if window_proxy.parent().is_some() {
            // https://html.spec.whatwg.org/multipage/#navigating-across-documents:delaying-load-events-mode-2
            // The user agent must take this nested browsing context
            // out of the delaying load events mode
            // when this navigation algorithm later matures.
            window_proxy.stop_delaying_load_events_mode();
        }

        if let Some(parent_pipeline) = parent_info {
            if iframe_in_this_script_thread {
                // For any similar-origin iframe, ensure that the contentWindow/contentDocument
                // APIs resolve to the new window/document as soon as parsing starts.
                self.handle_update_pipeline_id(
                    cx,
                    parent_pipeline,
                    window_proxy.browsing_context_id(),
                    webview_id,
                    incomplete.pipeline_id,
                    UpdatePipelineIdReason::Navigation,
                );
            } else {
                // For any cross-origin iframe, we need to ask the constellation whether the
                // pipeline is fully active or not. This is required so that during initial
                // document creation, the parent proxy can be queried for information such
                // as document origin and document ancestor origin location.
                let (result_sender, result_receiver) = generic_channel::channel().unwrap();
                let msg = ScriptToConstellationMessage::IsCurrentlyFullyActive(
                    parent_pipeline,
                    result_sender,
                );
                self.senders
                    .pipeline_to_constellation_sender
                    .send((webview_id, incomplete.pipeline_id, msg))
                    .expect("Failed to send to constellation.");
                let is_parent_fully_active = result_receiver
                    .recv()
                    .expect("Failed to get top-level id from constellation.");
                if is_parent_fully_active {
                    window_proxy
                        .parent()
                        .expect("Must either have a frame element or remote proxy")
                        .set_pipeline_id(parent_pipeline);
                }
            }
        }

        let refresh_header = metadata.headers.as_deref().and_then(|h| h.get(REFRESH));
        // Step 17. If navigationParams's response has a `Refresh` header:
        if let Some(refresh_val) = refresh_header {
            // Step 17.1. Let value be the isomorphic decoding of the value of the header.
            // Step 17.2. Run the shared declarative refresh steps with document and value.

            // There are tests that this header handles Unicode code points
            document.shared_declarative_refresh_steps(
                refresh_val.as_bytes(),
                /* from_meta_element */ false,
            );
        }

        self.senders
            .pipeline_to_constellation_sender
            .send((
                webview_id,
                incomplete.pipeline_id,
                ScriptToConstellationMessage::ActivateDocument,
            ))
            .unwrap();

        // Notify devtools that a new script global exists.
        #[cfg(feature = "devtools")]
        {
            let incomplete_browsing_context_id: BrowsingContextId = webview_id.into();
            let is_top_level_global =
                incomplete_browsing_context_id == incomplete.browsing_context_id;
            self.notify_devtools(
                document.Title(),
                final_url.clone(),
                is_top_level_global,
                (
                    incomplete.browsing_context_id,
                    incomplete.pipeline_id,
                    None,
                    webview_id,
                ),
            );
        }

        if !incomplete.load_data.is_initial_about_blank {
            if is_html_document == IsHTMLDocument::NonHTMLDocument {
                ServoParser::parse_xml_document(
                    cx,
                    &document,
                    None,
                    final_url,
                    encoding_hint_from_content_type,
                );
            } else {
                ServoParser::parse_html_document(
                    cx,
                    &document,
                    None,
                    final_url,
                    encoding_hint_from_content_type,
                    incomplete.load_data.container_document_encoding,
                );
            }
        }

        if incomplete.activity == DocumentActivity::FullyActive {
            window.resume(cx);
        } else {
            window.suspend(cx);
        }

        if incomplete.throttled {
            window.set_throttled(true);
        }

        document
    }

    #[cfg(feature = "devtools")]
    fn notify_devtools(
        &self,
        title: DOMString,
        url: ServoUrl,
        is_top_level_global: bool,
        (browsing_context_id, pipeline_id, worker_id, webview_id): (
            BrowsingContextId,
            PipelineId,
            Option<WorkerId>,
            WebViewId,
        ),
    ) {
        if let Some(ref chan) = self.senders.devtools_server_sender {
            let page_info = DevtoolsPageInfo {
                title: String::from(title),
                url,
                is_top_level_global,
                is_service_worker: false,
            };
            chan.send(ScriptToDevtoolsControlMsg::NewGlobal(
                (browsing_context_id, pipeline_id, worker_id, webview_id),
                self.senders.devtools_client_to_script_thread_sender.clone(),
                page_info.clone(),
            ))
            .unwrap();

            let state = NavigationState::Stop(pipeline_id, page_info);
            let _ = chan.send(ScriptToDevtoolsControlMsg::Navigate(
                browsing_context_id,
                state,
            ));
        }
    }

    /// Queue input events for later dispatching as part of a `update_the_rendering` task.
    fn handle_input_event(
        &self,
        webview_id: WebViewId,
        pipeline_id: PipelineId,
        event: ConstellationInputEvent,
    ) {
        let Some(document) = self.documents.borrow().find_document(pipeline_id) else {
            warn!("Input event sent to closed pipeline {pipeline_id}.");
            let _ = self
                .senders
                .pipeline_to_embedder_sender
                .send(EmbedderMsg::InputEventsHandled(
                    webview_id,
                    vec![InputEventOutcome {
                        id: event.event.id,
                        result: Default::default(),
                    }],
                ));
            return;
        };
        document.event_handler().note_pending_input_event(event);
    }

    /// See the docs for [`ScriptThreadMessage::SetAccessibilityActive`].
    fn set_accessibility_active(
        &self,
        pipeline_id: PipelineId,
        active: bool,
        embedder_epoch: Epoch,
    ) {
        if !(pref!(accessibility_enabled)) {
            return;
        }

        let Some(document) = self.documents.borrow().find_document(pipeline_id) else {
            if active {
                error!("Trying to set accessibility active on stale document: {pipeline_id}");
            }
            return;
        };

        document
            .window()
            .layout()
            .set_accessibility_active(active, Some(embedder_epoch));
    }

    /// See the docs for [`ScriptThreadMessage::ForwardAccessibilityAction`].
    fn forward_accessibility_action(
        &self,
        pipeline_id: PipelineId,
        action_request: accesskit::ActionRequest,
    ) {
        if !(pref!(accessibility_enabled)) {
            return;
        }

        let Some(document) = self.documents.borrow().find_document(pipeline_id) else {
            error!("Trying to forward accessibility action to stale document: {pipeline_id}");
            return;
        };

        document
            .window()
            .layout()
            .handle_accessibility_action(action_request);
    }

    /// Handle a "navigate an iframe" message from the constellation.
    fn handle_navigate_iframe(
        &self,
        cx: &mut JSContext,
        parent_pipeline_id: PipelineId,
        browsing_context_id: BrowsingContextId,
        load_data: LoadData,
        history_handling: NavigationHistoryBehavior,
        target_snapshot_params: TargetSnapshotParams,
    ) {
        let iframe = self
            .documents
            .borrow()
            .find_iframe(parent_pipeline_id, browsing_context_id);
        if let Some(iframe) = iframe {
            iframe.navigate_or_reload_child_browsing_context(
                cx,
                load_data,
                history_handling,
                ProcessingMode::NotFirstTime,
                target_snapshot_params,
            );
        }
    }

    /// <https://html.spec.whatwg.org/multipage/#evaluate-a-javascript:-url>
    ///
    /// This fills the provided [`LoadData`] with the result of evaluating the given
    /// JavaScript URL. Returns `true` if a result is produced and `false` otherwise.
    fn evaluate_a_javascript_url(
        cx: &mut JSContext,
        global_scope: &GlobalScope,
        load_data: &mut LoadData,
    ) -> bool {
        // Step 1. Let urlString be the result of running the URL serializer on url.
        // Step 2. Let encodedScriptSource be the result of removing the leading "javascript:"
        // from urlString.
        let encoded = &load_data.url[Position::AfterScheme..][1..];

        // Step 3. Let scriptSource be the UTF-8 decoding of the percent-decoding of
        // encodedScriptSource.
        let script_source = percent_decode(encoded.as_bytes()).decode_utf8_lossy();

        // Step 4. Let settings be targetNavigable's active document's relevant settings
        // object.
        // Step 5. Let baseURL be settings's API base URL.
        let base_url = global_scope.api_base_url();

        // Step 6. Let script be the result of creating a classic script given scriptSource,
        // settings, baseURL, and the default script fetch options.
        let mut realm = enter_auto_realm(cx, global_scope);
        let cx = &mut realm.current_realm();
        let classic_script = global_scope.create_a_classic_script(
            cx,
            script_source,
            base_url,
            ScriptOptions::ReturnsAValue,
            ScriptFetchOptions::default(),
            Some(IntroductionType::JAVASCRIPT_URL),
            1, // line_number
        );

        // Step 7. Let evaluationStatus be the result of running the classic script script.
        rooted!(&in(cx) let mut return_value = UndefinedValue());
        let evaluation_status = global_scope.run_a_classic_script(
            cx,
            classic_script,
            RethrowErrors::No,
            Some(return_value.handle_mut()),
        );

        // Step 8. Let result be null.
        // Step 9. If evaluationStatus is a normal completion, and evaluationStatus.
        // is a String, then set result to evaluationStatus.
        // Step 10. Otherwise, return null.
        if evaluation_status.is_err() || !return_value.get().is_string() {
            return false;
        }
        let Ok(ConversionResult::Success(body)) =
            DOMString::from_jsval(cx, return_value.handle(), StringificationBehavior::Empty)
        else {
            return false;
        };

        // Step 11. Let response be a new response with
        // - URL: targetNavigable's active document's URL
        // - header list: (`Content-Type`, `text/html;charset=utf-8`)
        // - body the UTF-8 encoding of result, as a body
        load_data.url = global_scope.get_url();
        load_data
            .headers
            .typed_insert(headers::ContentType::from(mime::TEXT_HTML_UTF_8));
        load_data.js_eval_result = Some(body.into());

        // Step 12. Let policyContainer be targetNavigable's active document's policy
        // container.
        let policy_container = global_scope.policy_container();
        load_data.policy_container = Some(policy_container);

        // Step 13. Let finalSandboxFlags be policyContainer's CSP list's CSP-derived
        // sandboxing flags.
        // TODO: Implement this.

        // Step 14. Let coop be targetNavigable's active document's opener policy.
        // TODO: Implement this.

        // Step 15. Let coopEnforcementResult be a new opener policy enforcement result with
        // - url: url
        // - origin: newDocumentOrigin
        // - opener policy: coop
        // TODO Implement this.

        // Step 16. Let navigationParams be a new navigation params, with
        // - id: navigationId
        // - navigable: targetNavigable
        // - request: null
        // - response: response
        // - fetch: controller null
        // - commit early hints: null
        // - COOP enforcement result: coopEnforcementResult
        // - reserved environment: null
        // - origin: newDocumentOrigin
        // - policy container: policyContainer
        // - final sandboxing flag set: finalSandboxFlags
        // - iframe element referrer policy: targetSnapshotParams's iframe element referrer policy
        // - opener policy: coop
        // - navigation timing type: "navigate"
        // - about base URL: targetNavigable's active document's about base URL
        // - user involvement: userInvolvement
        //
        // TODO: Implement the rest of these once Servo supports navigation params.
        load_data.about_base_url = global_scope.as_window().Document().about_base_url();
        true
    }

    /// Instructs the constellation to fetch the document that will be loaded. Stores the InProgressLoad
    /// argument until a notification is received that the fetch is complete.
    #[servo_tracing::instrument(skip_all)]
    fn pre_page_load(&self, cx: &mut JSContext, mut incomplete: InProgressLoad) {
        let origin_from_snapshot = || -> Option<MutableOrigin> {
            match incomplete.load_data.load_origin {
                LoadOrigin::Script(ref snapshot) => {
                    Some(MutableOrigin::from_snapshot(snapshot.clone()))
                },
                // Step 3 of <https://html.spec.whatwg.org/multipage/#navigate>.
                // Step 6.3 doesn't apply, as no document started this load.
                _ => Some(MutableOrigin::new(ImmutableOrigin::new_opaque())),
            }
        };

        let preserved_origin_and_cookie_url = || -> Option<(MutableOrigin, ServoUrl)> {
            // When loading `about:blank`, `about:srcdoc` and `javascript:`
            // URLs, the specification says that the origin should be aliased
            // from the creator origin. This means that changes to the creator
            // origin via things like `document.domain` are reflected in the
            // child Document. This code attempts to look up the creator
            // Document and alias the origin for these type of pages.
            //
            // TODO: This should be eliminated by not having these types of pages
            // use the parser at at all.
            // In line with other browsers, we inherit the URL for cookies aswell.
            let creator_pipeline_id = incomplete.load_data.creator_pipeline_id?;
            let creator = ScriptThread::find_document(creator_pipeline_id)?;
            Some((creator.origin().clone(), creator.cookie_url()))
        };
        let url = &incomplete.load_data.url;
        if url.matches_about_blank() || incomplete.load_data.js_eval_result.is_some() {
            let (source_origin, cookie_url) = preserved_origin_and_cookie_url().unzip();
            let source_origin = source_origin.or_else(origin_from_snapshot);
            self.start_synchronous_page_load(cx, incomplete, source_origin, cookie_url);
            return;
        }
        if url.is_about_srcdoc() {
            let (source_origin, cookie_url) = preserved_origin_and_cookie_url().unzip();
            let source_origin = source_origin.or_else(origin_from_snapshot);
            self.page_load_about_srcdoc(cx, incomplete, source_origin, cookie_url);
            return;
        }

        let source_origin = origin_from_snapshot();
        let context = ParserContext::new(
            incomplete.webview_id(),
            incomplete.pipeline_id,
            incomplete.load_data.url.clone(),
            incomplete.load_data.creation_sandboxing_flag_set,
            incomplete.parent_info,
            incomplete.target_snapshot_params,
            source_origin,
        );
        self.incomplete_parser_contexts
            .0
            .borrow_mut()
            .push((incomplete.pipeline_id, context));

        let request_builder = incomplete.request_builder();
        incomplete.controller = FetchController::new(
            request_builder.id,
            false,
            self.resource_threads.core_thread.clone(),
        );
        NavigationListener::new(request_builder, self.senders.self_sender.clone())
            .initiate_fetch(&self.resource_threads.core_thread, None);
        self.incomplete_loads.borrow_mut().push(incomplete);
    }

    fn handle_navigation_response(
        &self,
        cx: &mut JSContext,
        pipeline_id: PipelineId,
        message: FetchResponseMsg,
    ) {
        if let Some(metadata) = NavigationListener::http_redirect_metadata(&message) {
            self.handle_navigation_redirect(pipeline_id, metadata);
            return;
        };

        match message {
            FetchResponseMsg::ProcessResponse(_request_id, metadata) => {
                self.handle_fetch_metadata(cx, pipeline_id, metadata)
            },
            FetchResponseMsg::ProcessResponseChunk(_request_id, chunk) => {
                self.handle_fetch_chunk(cx, pipeline_id, chunk)
            },
            FetchResponseMsg::ProcessResponseEOF(_request_id, eof, timing) => {
                self.handle_fetch_eof(cx, pipeline_id, eof, timing)
            },
            FetchResponseMsg::ProcessCspViolations(request_id, violations) => {
                self.handle_csp_violations(cx, pipeline_id, request_id, violations)
            },
            FetchResponseMsg::ProcessRequestBody(..) => {},
            FetchResponseMsg::ProcessContentLength(_request_id, _size) => {},
        }
    }

    fn handle_fetch_metadata(
        &self,
        cx: &mut JSContext,
        id: PipelineId,
        fetch_metadata: Result<FetchMetadata, NetworkError>,
    ) {
        match fetch_metadata {
            Ok(_) => (),
            Err(NetworkError::Crash(..)) => (),
            Err(ref e) => {
                warn!("Network error: {:?}", e);
            },
        };

        let mut incomplete_parser_contexts = self.incomplete_parser_contexts.0.borrow_mut();
        let parser = incomplete_parser_contexts
            .iter_mut()
            .find(|&&mut (pipeline_id, _)| pipeline_id == id);
        if let Some(&mut (_, ref mut ctxt)) = parser {
            ctxt.process_response(self, cx, fetch_metadata);
        }
    }

    fn handle_fetch_chunk(&self, cx: &mut JSContext, pipeline_id: PipelineId, chunk: Bytes) {
        let mut incomplete_parser_contexts = self.incomplete_parser_contexts.0.borrow_mut();
        let parser = incomplete_parser_contexts
            .iter_mut()
            .find(|&&mut (parser_pipeline_id, _)| parser_pipeline_id == pipeline_id);
        if let Some(&mut (_, ref mut ctxt)) = parser {
            ctxt.process_response_chunk(cx, chunk);
        }
    }

    #[expect(clippy::redundant_clone, reason = "False positive")]
    fn handle_fetch_eof(
        &self,
        cx: &mut JSContext,
        id: PipelineId,
        eof: Result<(), NetworkError>,
        timing: ResourceFetchTiming,
    ) {
        let idx = self
            .incomplete_parser_contexts
            .0
            .borrow()
            .iter()
            .position(|&(pipeline_id, _)| pipeline_id == id);

        if let Some(idx) = idx {
            let (_, context) = self.incomplete_parser_contexts.0.borrow_mut().remove(idx);

            // we need to register an iframe entry to the performance timeline if present
            if let Some(window_proxy) = context
                .get_document()
                .and_then(|document| document.browsing_context()) &&
                let Some(frame_element) = window_proxy.frame_element()
            {
                let iframe_ctx = IframeContext::new(
                    frame_element
                        .downcast::<HTMLIFrameElement>()
                        .expect("WindowProxy::frame_element should be an HTMLIFrameElement"),
                );

                // submit_timing will only accept timing that is of type ResourceTimingType::Resource
                let mut resource_timing = timing.clone();
                resource_timing.timing_type = ResourceTimingType::Resource;
                submit_timing(
                    cx,
                    &frame_element.owner_global(),
                    &iframe_ctx,
                    &eof,
                    &resource_timing,
                );
            }

            context.process_response_eof(cx, eof, timing);
        }
    }

    fn handle_csp_violations(
        &self,
        cx: &mut JSContext,
        pipeline_id: PipelineId,
        _request_id: RequestId,
        violations: Vec<Violation>,
    ) {
        let mut incomplete_parser_contexts = self.incomplete_parser_contexts.0.borrow_mut();
        let parser = incomplete_parser_contexts
            .iter_mut()
            .find(|&&mut (parser_pipeline_id, _)| parser_pipeline_id == pipeline_id);
        let Some(&mut (_, ref mut ctxt)) = parser else {
            return;
        };
        // We need to report violations for navigations in iframes in the parent page
        let pipeline_id = ctxt.parent_info().unwrap_or(pipeline_id);
        if let Some(global) = self.documents.borrow().find_global(pipeline_id) {
            global.report_csp_violations(cx, violations, None, None);
        }
    }

    fn handle_navigation_redirect(&self, id: PipelineId, metadata: &Metadata) {
        // TODO(mrobinson): This tries to accomplish some steps from
        // <https://html.spec.whatwg.org/multipage/#process-a-navigate-fetch>, but it's
        // very out of sync with the specification.
        assert!(metadata.location_url.is_some());

        let mut incomplete_loads = self.incomplete_loads.borrow_mut();
        let Some(incomplete_load) = incomplete_loads
            .iter_mut()
            .find(|incomplete_load| incomplete_load.pipeline_id == id)
        else {
            return;
        };

        // Update the `url_list` of the incomplete load to track all redirects. This will be reflected
        // in the new `RequestBuilder` as well.
        incomplete_load
            .url_list
            .push(UrlWithBlobClaim::from_url_without_having_claimed_blob(
                metadata.final_url.clone(),
            ));

        let mut request_builder = incomplete_load.request_builder();
        request_builder.referrer = metadata
            .referrer
            .clone()
            .map(Referrer::ReferrerUrl)
            .unwrap_or(Referrer::NoReferrer);
        request_builder.referrer_policy = metadata.referrer_policy;
        request_builder.origin = request_builder
            .client
            .as_ref()
            .expect("Must have a client during redirect")
            .origin
            .clone();

        let headers = metadata
            .headers
            .as_ref()
            .map(|headers| headers.clone().into_inner())
            .unwrap_or_default();

        let response_init = Some(ResponseInit {
            url: metadata.final_url.clone(),
            location_url: metadata.location_url.clone(),
            headers,
            referrer: metadata.referrer.clone(),
            status_code: metadata
                .status
                .try_code()
                .map(|code| code.as_u16())
                .unwrap_or(200),
        });

        incomplete_load.controller = FetchController::new(
            request_builder.id,
            false,
            self.resource_threads.core_thread.clone(),
        );
        NavigationListener::new(request_builder, self.senders.self_sender.clone())
            .initiate_fetch(&self.resource_threads.core_thread, response_init);
    }

    /// Synchronously fetch a page with fixed content. Stores the `InProgressLoad`
    /// argument until a notification is received that the fetch is complete.
    fn start_synchronous_page_load(
        &self,
        cx: &mut JSContext,
        mut incomplete: InProgressLoad,
        source_origin: Option<MutableOrigin>,
        inherited_cookie_url: Option<ServoUrl>,
    ) {
        let mut context = ParserContext::new(
            incomplete.webview_id(),
            incomplete.pipeline_id,
            incomplete.load_data.url.clone(),
            incomplete.load_data.creation_sandboxing_flag_set,
            incomplete.parent_info,
            incomplete.target_snapshot_params,
            source_origin,
        );

        let mut meta = Metadata::default(incomplete.load_data.url.clone());
        meta.set_content_type(Some(&mime::TEXT_HTML));
        meta.set_referrer_policy(incomplete.load_data.referrer_policy);

        // If this page load is the result of a javascript scheme url, map
        // the evaluation result into a response.
        let chunk = match incomplete.load_data.js_eval_result {
            Some(ref mut content) => std::mem::take(content),
            None => String::new(),
        };

        let policy_container = incomplete.load_data.policy_container.clone();
        let about_base_url = incomplete.load_data.about_base_url.clone();
        self.incomplete_loads.borrow_mut().push(incomplete);

        context.set_inherited_cookie_url(inherited_cookie_url);
        context.process_response(self, cx, Ok(FetchMetadata::Unfiltered(meta)));
        context.set_policy_container(policy_container);
        context.set_about_base_url(about_base_url);
        context.process_response_chunk(cx, chunk.into());
        context.process_response_eof(
            cx,
            Ok(()),
            ResourceFetchTiming::new(ResourceTimingType::None),
        );
    }

    /// Synchronously parse a srcdoc document from a giving HTML string.
    fn page_load_about_srcdoc(
        &self,
        cx: &mut JSContext,
        mut incomplete: InProgressLoad,
        source_origin: Option<MutableOrigin>,
        inherited_cookie_url: Option<ServoUrl>,
    ) {
        let url = ServoUrl::parse("about:srcdoc").unwrap();
        let mut meta = Metadata::default(url.clone());
        meta.set_content_type(Some(&mime::TEXT_HTML));
        meta.set_referrer_policy(incomplete.load_data.referrer_policy);

        let srcdoc = std::mem::take(&mut incomplete.load_data.srcdoc);
        let chunk = srcdoc.into_bytes();

        let policy_container = incomplete.load_data.policy_container.clone();
        let creation_sandboxing_flag_set = incomplete.load_data.creation_sandboxing_flag_set;

        let webview_id = incomplete.webview_id();
        let pipeline_id = incomplete.pipeline_id;
        let parent_info = incomplete.parent_info;
        let about_base_url = incomplete.load_data.about_base_url.clone();
        let target_snapshot_params = incomplete.target_snapshot_params;
        self.incomplete_loads.borrow_mut().push(incomplete);

        let mut context = ParserContext::new(
            webview_id,
            pipeline_id,
            url,
            creation_sandboxing_flag_set,
            parent_info,
            target_snapshot_params,
            source_origin,
        );
        context.set_inherited_cookie_url(inherited_cookie_url);
        context.process_response(self, cx, Ok(FetchMetadata::Unfiltered(meta)));
        context.set_policy_container(policy_container);
        context.set_about_base_url(about_base_url);
        context.process_response_chunk(cx, Bytes::copy_from_slice(&chunk));
        context.process_response_eof(
            cx,
            Ok(()),
            ResourceFetchTiming::new(ResourceTimingType::None),
        );
    }

    #[cfg(feature = "devtools")]
    fn handle_css_error_reporting(
        &self,
        pipeline_id: PipelineId,
        filename: String,
        line: u32,
        column: u32,
        msg: String,
    ) {
        let Some(ref sender) = self.senders.devtools_server_sender else {
            return;
        };

        if let Some(window) = self.documents.borrow().find_window(pipeline_id) &&
            window.live_devtools_updates()
        {
            let css_error = CSSError {
                filename,
                line,
                column,
                msg,
            };
            let message = ScriptToDevtoolsControlMsg::ReportCSSError(pipeline_id, css_error);
            sender.send(message).unwrap();
        }
    }

    #[cfg(feature = "devtools")]
    fn handle_navigate_to(&self, pipeline_id: PipelineId, url: ServoUrl) {
        // The constellation only needs to know the WebView ID for navigation,
        // but actors don't keep track of it. Infer WebView ID from pipeline ID instead.
        if let Some(document) = self.documents.borrow().find_document(pipeline_id) {
            self.senders
                .pipeline_to_constellation_sender
                .send((
                    document.webview_id(),
                    pipeline_id,
                    ScriptToConstellationMessage::LoadUrl(
                        LoadData::new_for_new_unrelated_webview(url),
                        NavigationHistoryBehavior::Push,
                        TargetSnapshotParams::default(),
                    ),
                ))
                .unwrap();
        }
    }

    #[cfg(feature = "devtools")]
    fn handle_traverse_history(&self, pipeline_id: PipelineId, direction: TraversalDirection) {
        // The constellation only needs to know the WebView ID for navigation,
        // but actors don't keep track of it. Infer WebView ID from pipeline ID instead.
        if let Some(document) = self.documents.borrow().find_document(pipeline_id) {
            let webview_id = document.webview_id();
            self.senders
                .pipeline_to_constellation_sender
                .send((
                    webview_id,
                    pipeline_id,
                    ScriptToConstellationMessage::TraverseHistory(
                        SessionHistoryTraversalRequest::new(
                            webview_id,
                            direction,
                            HistoryTraversalSource::Script,
                        ),
                    ),
                ))
                .unwrap();
        }
    }

    fn handle_reload(&self, cx: &mut JSContext, pipeline_id: PipelineId) {
        if let Some(window) = self.documents.borrow().find_window(pipeline_id) {
            window.Location(cx).reload_without_origin_check(cx, &window);
        }
    }

    fn handle_stop(&self, cx: &mut JSContext, pipeline_id: PipelineId) {
        if let Some(window) = self.documents.borrow().find_window(pipeline_id) {
            window.stop_loading(cx);
        }
    }

    fn handle_paint_metric(
        &self,
        cx: &mut JSContext,
        pipeline_id: PipelineId,
        event: PaintMetricEvent,
    ) {
        match self.documents.borrow().find_document(pipeline_id) {
            Some(document) => document.handle_paint_metric(cx, event),
            None => {
                warn!("Received paint metric ({event:?}) for unknown document: {pipeline_id:?}")
            },
        }
    }

    fn handle_media_session_action(
        &self,
        cx: &mut JSContext,
        pipeline_id: PipelineId,
        action: MediaSessionActionType,
    ) {
        if let Some(window) = self.documents.borrow().find_window(pipeline_id) {
            let media_session = window.Navigator(cx).MediaSession(cx);
            media_session.handle_action(cx, action);
        } else {
            warn!("No MediaSession for this pipeline ID");
        };
    }

    fn handle_set_network_online_state(&self, online: bool) {
        let previous = self.online.replace(online);
        if previous == online {
            return;
        }

        for (_, document) in self.documents.borrow().iter() {
            document.queue_online_offline_events(online);
        }
    }

    pub(crate) fn enqueue_microtask(cx: &js::context::JSContext, job: Box<dyn MicrotaskRunnable>) {
        crate::runtime::job_queue::enqueue(cx, job);
    }

    pub(crate) fn perform_a_microtask_checkpoint(&self, cx: &mut JSContext) {
        // Only perform the checkpoint if we're not shutting down.
        if self.can_continue_running_inner() {
            let globals = self
                .documents
                .borrow()
                .iter()
                .map(|(_id, document)| DomRoot::from_ref(document.window().upcast()))
                .collect();

            job_queue_microtask_checkpoint(cx, globals)
        }
    }

    fn handle_evaluate_javascript(
        &self,
        cx: &mut JSContext,
        webview_id: WebViewId,
        pipeline_id: PipelineId,
        evaluation_id: JavaScriptEvaluationId,
        script: String,
    ) {
        let Some(window) = self.documents.borrow().find_window(pipeline_id) else {
            let _ = self.senders.pipeline_to_constellation_sender.send((
                webview_id,
                pipeline_id,
                ScriptToConstellationMessage::FinishJavaScriptEvaluation(
                    evaluation_id,
                    Err(JavaScriptEvaluationError::WebViewNotReady),
                ),
            ));
            return;
        };

        let global_scope = window.as_global_scope();
        let mut realm = enter_auto_realm(cx, global_scope);
        let cx = &mut realm.current_realm();

        rooted!(&in(cx) let mut return_value = UndefinedValue());
        if let Err(err) = global_scope.evaluate_js_on_global(
            cx,
            script.into(),
            "",
            None, // No known `introductionType` for JS code from embedder
            Some(return_value.handle_mut()),
        ) {
            _ = self.senders.pipeline_to_constellation_sender.send((
                webview_id,
                pipeline_id,
                ScriptToConstellationMessage::FinishJavaScriptEvaluation(evaluation_id, Err(err)),
            ));
            return;
        };

        let result = jsval_to_webdriver(cx, global_scope, return_value.handle());
        let _ = self.senders.pipeline_to_constellation_sender.send((
            webview_id,
            pipeline_id,
            ScriptToConstellationMessage::FinishJavaScriptEvaluation(evaluation_id, result),
        ));
    }

    fn handle_refresh_cursor(&self, cx: &mut JSContext, pipeline_id: PipelineId) {
        let Some(document) = self.documents.borrow().find_document(pipeline_id) else {
            return;
        };
        document.event_handler().handle_refresh_cursor(cx);
    }

    pub(crate) fn is_servo_privileged(url: ServoUrl) -> bool {
        with_script_thread(|script_thread| script_thread.privileged_urls.contains(&url))
    }

    fn handle_request_screenshot_readiness(
        &self,
        cx: &mut JSContext,
        webview_id: WebViewId,
        pipeline_id: PipelineId,
    ) {
        let Some(window) = self.documents.borrow().find_window(pipeline_id) else {
            let _ = self.senders.pipeline_to_constellation_sender.send((
                webview_id,
                pipeline_id,
                ScriptToConstellationMessage::RespondToScreenshotReadinessRequest(
                    ScreenshotReadinessResponse::NoLongerActive,
                ),
            ));
            return;
        };
        window.request_screenshot_readiness(cx);
    }

    fn handle_embedder_control_response(
        &self,
        cx: &mut JSContext,
        id: EmbedderControlId,
        response: EmbedderControlResponse,
    ) {
        let Some(document) = self.documents.borrow().find_document(id.pipeline_id) else {
            return;
        };
        document
            .embedder_controls()
            .handle_embedder_control_response(cx, id, response);
    }

    pub(crate) fn handle_update_pinch_zoom_infos(
        &self,
        cx: &mut JSContext,
        pipeline_id: PipelineId,
        pinch_zoom_infos: PinchZoomInfos,
    ) {
        let Some(window) = self.documents.borrow().find_window(pipeline_id) else {
            warn!("Visual viewport update for closed pipeline {pipeline_id}.");
            return;
        };

        window.maybe_update_visual_viewport(cx, pinch_zoom_infos);
    }

    #[cfg(feature = "devtools")]
    pub(crate) fn devtools_want_updates_for_node(pipeline: PipelineId, node: &Node) -> bool {
        with_script_thread(|script_thread| {
            script_thread
                .devtools_state
                .wants_updates_for_node(pipeline, node)
        })
    }

    pub(crate) fn online() -> bool {
        with_script_thread(|script_thread| script_thread.online.get())
    }

    pub(crate) fn track_document(document: &Document) {
        with_script_thread(|script_thread| {
            script_thread
                .documents
                .borrow_mut()
                .insert(document.pipeline_id(), document)
        });
    }

    pub(crate) fn realm_prerequisites(
        &self,
        webview_state: &WebViewState,
        new_pipeline_id: PipelineId,
        creation_url: ServoUrl,
        is_nested_browsing_context: bool,
        viewport_details: ViewportDetails,
        user_content_manager_id: Option<UserContentManagerId>,
    ) -> RealmPrerequisites {
        let (user_scripts, user_stylesheets) = user_content_manager_id
            .and_then(|user_content_manager_id| {
                self.user_contents_for_manager_id
                    .borrow()
                    .get(&user_content_manager_id)
                    .map(|script_thread_user_contents| {
                        (
                            script_thread_user_contents.user_scripts.clone(),
                            script_thread_user_contents.user_stylesheets.clone(),
                        )
                    })
            })
            .unwrap_or_default();

        let font_context = Arc::new(FontContext::new(
            self.system_font_service.clone(),
            self.paint_api.clone(),
            self.resource_threads.clone(),
        ));

        let font_resolver = Arc::new(SvgFontResolver::new(font_context.clone()));

        let image_cache = self.image_cache_factory.create(
            webview_state.id,
            new_pipeline_id,
            &self.paint_api,
            font_resolver,
        );

        let mut random_bytes = [0u8; 16];
        SysRng
            .try_fill_bytes(&mut random_bytes)
            .expect("Failed to generate random hasher key");
        let document_random_hasher_key = (
            u64::from_ne_bytes(random_bytes[..8].try_into().unwrap()),
            u64::from_ne_bytes(random_bytes[8..].try_into().unwrap()),
        );

        let layout_config = LayoutConfig {
            id: new_pipeline_id,
            webview_id: webview_state.id,
            url: creation_url,
            is_iframe: is_nested_browsing_context,
            script_chan: self.senders.constellation_sender.clone(),
            image_cache: image_cache.clone(),
            font_context,
            time_profiler_chan: self.senders.time_profiler_sender.clone(),
            paint_api: self.paint_api.clone(),
            viewport_details,
            user_stylesheets,
            theme: webview_state.theme.get(),
            embedder_chan: self.senders.pipeline_to_embedder_sender.clone(),
            document_random_hasher_key,
        };

        RealmPrerequisites {
            user_scripts,
            layout_config,
            image_cache,
        }
    }

    #[expect(clippy::too_many_arguments)]
    /// <https://html.spec.whatwg.org/multipage/#creating-browsing-contexts:creating-a-new-javascript-realm>
    /// Step 10. Let realm execution context be the result of
    /// creating a new realm given agent and the following customizations:
    /// > For the global object, create a new Window object.
    /// > For the global this binding, use browsingContext's WindowProxy object.
    pub(crate) fn create_window_and_browsing_context(
        &self,
        cx: &mut JSContext,
        webview_state: &WebViewState,
        new_pipeline_id: PipelineId,
        parent_info_at_creation: Option<PipelineId>,
        parent_info: Option<PipelineId>,
        viewport_details: ViewportDetails,
        origin: MutableOrigin,
        creation_url: ServoUrl,
        top_level_creation_url: ServoUrl,
        inherited_secure_context: Option<bool>,
        inherited_upgrade_insecure_navigations_set: HashSet<UpgradeInsecureNavigations>,
        navigation_start: CrossProcessInstant,
        user_scripts: Rc<Vec<UserScript>>,
        layout_config: LayoutConfig,
        browsing_context_id: BrowsingContextId,
        opener: Option<BrowsingContextId>,
        frame_name: Option<DOMString>,
        frame_element: Option<&HTMLIFrameElement>,
    ) -> DomRoot<Window> {
        let webview_state = self.shared_webview_state(webview_state);
        let webview_id = webview_state.id;
        let window = Window::new(
            cx,
            webview_state,
            self.js_runtime.clone(),
            self.senders.self_sender.clone(),
            self.layout_factory.create(layout_config),
            self.senders.image_cache_sender.clone(),
            self.resource_threads.clone(),
            self.storage_threads.clone(),
            #[cfg(feature = "bluetooth")]
            self.senders.bluetooth_sender.clone(),
            self.senders.memory_profiler_sender.clone(),
            self.senders.time_profiler_sender.clone(),
            #[cfg(feature = "devtools")]
            self.senders.devtools_server_sender.clone(),
            self.senders.pipeline_to_constellation_sender.clone(),
            self.senders.pipeline_to_embedder_sender.clone(),
            self.senders.constellation_sender.clone(),
            new_pipeline_id,
            parent_info_at_creation,
            viewport_details,
            origin,
            creation_url,
            top_level_creation_url,
            navigation_start,
            #[cfg(feature = "webgl")]
            self.webgl_chan.as_ref().map(|chan| chan.channel()),
            #[cfg(feature = "webxr")]
            self.webxr_registry.clone(),
            self.paint_api.clone(),
            self.unminify_js,
            self.unminify_css,
            self.local_script_source_override.clone(),
            user_scripts,
            self.player_context.clone(),
            #[cfg(feature = "webgpu")]
            self.gpu_id_hub.clone(),
            inherited_secure_context,
            inherited_upgrade_insecure_navigations_set,
            self.this.clone(),
        );

        // Initialize the browsing context for the window.
        let window_proxy = self.window_proxies.local_window_proxy(
            cx,
            &self.senders,
            &window,
            browsing_context_id,
            webview_id,
            parent_info,
            frame_element,
            opener,
            new_pipeline_id,
        );
        window.init_window_proxy(&window_proxy);

        if let Some(name) = frame_name {
            window_proxy.set_name(&name);
        }

        window
    }

    pub(crate) fn post_create_realm(
        &self,
        cx: &mut JSContext,
        pipeline_id: PipelineId,
        window: &Window,
    ) {
        #[cfg(feature = "devtools")]
        {
            if self.senders.devtools_server_sender.is_some() &&
                let Some(debugger_global) = &self.debugger_global
            {
                debugger_global.fire_add_debuggee(cx, window.upcast(), pipeline_id, None);
            }

            self.devtools_state.notify_pipeline_created(pipeline_id);
        }
    }

    pub(crate) fn get_pointer_lock_element(&self, id: WebViewId) -> Option<DomRoot<Element>> {
        self.pointer_lock_states
            .borrow()
            .get(&id)
            .and_then(|state| state.target.get())
    }

    pub(crate) fn queue_pointer_lock_request(&self, request: PointerLockRequest, id: WebViewId) {
        // We are in steps 6.1-6.3 of requestPointerLock
        let request_element = request.element.root();
        let global = request_element.global();
        let mut states = self.pointer_lock_states.borrow_mut();
        let state = states.entry(id).or_default();
        let request_root = request_element
            .upcast::<Node>()
            .GetRootNode(&GetRootNodeOptions { composed: true });
        let target_in_same_root = state.target.get().map(|target| {
            *target
                .upcast::<Node>()
                .GetRootNode(&GetRootNodeOptions { composed: true }) ==
                *request_root
        });
        let options_equal = state.options.borrow().as_ref().is_some_and(|options| {
            options.unadjustedMovement == request.options.unadjustedMovement
        });
        match target_in_same_root {
            // > 6.1 If the user agent's pointer-lock target is an element whose shadow-including root is not equal to this's shadow-including root, then:
            Some(false) => {
                // > 6.1.1 Queue an element task on the user interaction task source, given this, to perform the following steps:
                let trusted_document = Trusted::new(&*request_element.owner_document());
                let trusted_promise = request.promise;
                global
                    .task_manager()
                    .user_interaction_task_source()
                    .queue(task!(pointer_lock_error: move |cx| {
                        // > 6.1.1.1 Fire an event named pointerlockerror at this's node document.
                        trusted_document.root().upcast::<EventTarget>().fire_event(cx, Atom::from("pointerlockerror"));
                        // > 6.1.1.2 Reject promise with a "InvalidStateError" DOMException.
                        trusted_promise.root(cx).reject_error(cx, Error::InvalidState(Some("Current lock target and requested target have different documents.".to_string())));
                    }));
            },
            // > 6.2 If the user agent's pointer-lock target's shadow-including root is equal to this's shadow-including root
            //       and options are equivalent to the current pointer-lock options, then:
            Some(true) if options_equal => {
                // > 6.2.1 Set pointer-lock target to this.
                state.target.set(Some(&*request.element.root()));
                // > 6.2.2 Queue an element task on the user interaction task source, given this, to perform the following steps:
                let trusted_document = Trusted::new(&*request_element.owner_document());
                let trusted_promise = request.promise;
                global
                    .task_manager()
                    .user_interaction_task_source()
                    .queue(task!(pointer_lock_change: move |cx| {
                        // > 6.2.2.1 Fire an event named pointerlockchange at this's node document.
                        trusted_document.root().upcast::<EventTarget>().fire_event(cx, Atom::from("pointerlockchange"));
                        // > 6.2.2.2 Resolve the promise.
                        trusted_promise.root(cx).resolve_native(cx, &());
                    }));
            },
            // > 6.3 If pointer-lock target is null, or options is not equivalent to the current pointer-lock options,
            //       process the lock request and handle response upon fulfillment:
            _ => {
                let use_unadjusted = request.options.unadjustedMovement;
                state.requests.push_back(request);
                global
                    .as_window()
                    .send_to_embedder(EmbedderMsg::LockPointer(
                        global.as_window().webview_id(),
                        use_unadjusted,
                    ));
            },
        }
    }

    fn handle_request_pointer_lock_response(&self, id: WebViewId, succeeded: bool) {
        // We are in the substeps of step 6.3 of requestPointerLock
        let mut states = self.pointer_lock_states.borrow_mut();
        let Some(state) = states.get_mut(&id) else {
            return;
        };
        let Some(current_request) = state.requests.pop_front() else {
            return;
        };

        let global = current_request.element.root().global();
        let trusted_document = Trusted::new(&*global.as_window().Document());
        let trusted_promise = current_request.promise;

        // > 6.3.1 If the lock request failed:
        if !succeeded {
            // > 6.3.1.1 Queue an element task on the user interaction task source, given this, to perform the following steps:
            global
                .task_manager()
                .user_interaction_task_source()
                .queue(task!(pointer_lock_error: move |cx| {
                    // > 6.3.1.1.1 Fire an event named pointerlockerror at this's node document.
                    trusted_document.root().upcast::<EventTarget>().fire_event(cx, Atom::from("pointerlockerror"));
                    // > 6.3.1.1.2 Reject promise with a "NotSupportedError" DOMException.
                    trusted_promise.root(cx).reject_error(cx, Error::NotSupported(Some("Failed to acquire pointer lock from embedder".to_string())));
                }));
        // > 6.3.2 If the lock request succeed:
        // > 6.3.2.1 Enter pointer lock state by performing the following:
        } else {
            // > 6.3.2.1.1 Set the user agent's pointer-lock target to this.
            state.target.set(Some(&*current_request.element.root()));
            // > 6.3.2.1.2 Set the user agent's cursor position to the current system mouse location.
            // Cursor position is currently owned by the embedder and should be frozen when pointer lock is active.

            // > 6.3.2.1.3 Set the pointer-lock options to options.
            *state.options.borrow_mut() = Some(PointerLockOptions {
                unadjustedMovement: current_request.options.unadjustedMovement,
            });
            // > 6.3.2.2 Queue an element task on the user interaction task source, given this, to perform the following steps:
            global
                .task_manager()
                .user_interaction_task_source()
                .queue(task!(pointer_lock_change: move |cx| {
                    // > 6.3.2.2.1 Fire an event named pointerlockchange at this's node document.
                    trusted_document.root().upcast::<EventTarget>().fire_event(cx, Atom::from("pointerlockchange"));
                    // > 6.3.2.2.2 Resolve the promise.
                    trusted_promise.root(cx).resolve_native(cx, &());
                }));
        }
    }

    fn handle_exit_pointer_lock_response(&self, id: WebViewId, succeeded: bool) {
        if succeeded {
            let mut states = self.pointer_lock_states.borrow_mut();
            let Some(state) = states.get_mut(&id) else {
                return;
            };
            let Some(element) = state.target.get() else {
                return;
            };
            let global = element.global();
            let trusted_document = Trusted::new(&*global.as_window().Document());
            global.task_manager().user_interaction_task_source().queue(
                task!(pointer_lock_change: move |cx| {
                    let doc = trusted_document.root();
                    doc.upcast::<EventTarget>().fire_event(cx, Atom::from("pointerlockchange"));
                    doc.set_has_exited_pointer_lock_once(true);
                }),
            );
            state.target.clear();
            state.options.borrow_mut().take();
        } else {
            warn!("Failed to exit pointer lock from embedder");
        }
    }
}

impl Drop for ScriptThread {
    fn drop(&mut self) {
        SCRIPT_THREAD_ROOT.with(|root| {
            root.set(None);
        });
    }
}

/// Steps 1, 5, and 6 of <https://html.spec.whatwg.org/multipage/#initialise-the-document-object>
fn window_for_replacement(
    script_window_proxies: &ScriptWindowProxies,
    id: BrowsingContextId,
    origin: &MutableOrigin,
) -> Option<DomRoot<Window>> {
    // Step 1. Let browsingContext be the result of obtaining a browsing context
    //   to use for a navigation response given navigationParams.
    let browsing_context = obtain_a_browsing_context(script_window_proxies, id, origin);

    // Step 5. Let window be null.
    // Step 6. If browsingContext's active document's is initial about:blank is true,
    //   and browsingContext's active document's origin is same origin-domain with
    //   navigationParams's origin, then set window to browsingContext's active window.
    browsing_context
        .and_then(|window_proxy| window_proxy.document())
        .filter(|document| {
            document.is_initial_about_blank() && document.origin().same_origin_domain(origin)
        })
        .map(|document| DomRoot::from_ref(document.window()))
}

/// <https://html.spec.whatwg.org/multipage/#obtain-browsing-context-navigation>
fn obtain_a_browsing_context(
    script_window_proxies: &ScriptWindowProxies,
    id: BrowsingContextId,
    destination_origin: &MutableOrigin,
) -> Option<DomRoot<WindowProxy>> {
    // Step 1. Let browsingContext be navigationParams's navigable's active browsing context.
    let browsing_context = script_window_proxies.find_window_proxy(id)?;
    // Step 2. If browsingContext is not a top-level browsing context, then return browsingContext.
    if browsing_context.parent().is_none() {
        return Some(browsing_context);
    }
    // Step 3. Let coopEnforcementResult be navigationParams's COOP enforcement result.
    // TODO
    // Step 4. Let swapGroup be coopEnforcementResult's needs a browsing context group switch.
    // TODO
    let swap_group = false;
    // Step 5. Let sourceOrigin be browsingContext's active document's origin.
    let document = browsing_context.document()?;
    let source_origin = document.origin();
    // Step 6. Let destinationOrigin be navigationParams's origin.
    // Passed as `destination_origin`.
    // Step 7. If sourceOrigin is not same site with destinationOrigin:
    if !is_same_site(source_origin.immutable(), destination_origin.immutable()) {
        // Step 7.1. If either of sourceOrigin or destinationOrigin have a scheme that is not an
        //   HTTP(S) scheme and the user agent considers it necessary for sourceOrigin and
        //   destinationOrigin to be isolated from each other (for implementation-defined reasons),
        //   optionally set swapGroup to true.
        // TODO
        // Step 7.2. If navigationParams's user involvement is "browser UI", optionally set
        //   swapGroup to true.
        // TODO
    }
    // Step 8. If browsingContext's group's browsing context set's size is 1, optionally set
    //   swapGroup to true.
    // TODO
    // Step 9. If swapGroup is false:
    if !swap_group {
        // Step 9.1. If coopEnforcementResult's would need a browsing context group switch due to
        //   report-only is true, set browsingContext's virtual browsing context group ID to a new
        //   unique identifier.
        // TODO
        // Step 9.2. Return browsingContext.
        return Some(browsing_context);
    }
    // Step 10. Let newBrowsingContext be the first return value of creating a new top-level browsing context and document.
    // Step 11. Let navigationCOOP be navigationParams's cross-origin opener policy.
    // Step 12. If navigationCOOP's value is "same-origin-plus-COEP", then set newBrowsingContext's
    //   group's cross-origin isolation mode to either "logical" or "concrete". The choice of which
    //   is implementation-defined.
    // Step 13. Let sandboxFlags be a clone of navigationParams's final sandboxing flag set.
    // Step 14. If sandboxFlags is not empty:
    // Step 14.1. Assert: navigationCOOP's value is "unsafe-none".
    // Step 14.2. Assert: newBrowsingContext's popup sandboxing flag set is empty.
    // Step 14.3. Set newBrowsingContext's popup sandboxing flag set to sandboxFlags.
    // Step 15. Return newBrowsingContext.
    // TODO
    Some(browsing_context)
}
