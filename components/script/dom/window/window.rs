/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

#![cfg_attr(crown, allow(crown::jscontext_first_arg))]

use std::borrow::ToOwned;
use std::cell::{Cell, RefCell, RefMut};
use std::collections::HashSet;
use std::collections::hash_map::Entry;
use std::default::Default;
use std::ffi::c_void;
use std::io::{Write, stderr, stdout};
use std::ptr::NonNull;
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::time::{Duration, Instant};

use accesskit::Action;
use app_units::Au;
use base64::Engine;
use content_security_policy::Violation;
use content_security_policy::sandboxing_directive::SandboxingFlagSet;
use crossbeam_channel::{Sender, unbounded};
use cssparser::SourceLocation;
use dom_struct::dom_struct;
use embedder_traits::user_contents::UserScript;
use embedder_traits::{
    AlertResponse, ConfirmResponse, EmbedderMsg, PromptResponse, ScriptToEmbedderChan,
    SimpleDialogRequest, Theme, UntrustedNodeAddress, ViewportDetails,
};
use euclid::{Point2D, Rect, Scale, Size2D, Vector2D};
use fonts::{CspViolationHandler, FontContext, NetworkTimingHandler, WebFontSetDifference};
use html5ever::LocalName;
use js::context::{JSContext, NoGC};
use js::conversions::ToJSValConvertible;
use js::glue::DumpJSStack;
use js::jsapi::{
    GCReason, GetObjectRealmOrNull, JSContext as RawJSContext, JSObject, SetRealmPrincipals,
};
use js::jsval::{NullValue, UndefinedValue};
use js::realm::{AutoRealm, CurrentRealm};
use js::rust::wrappers2::{JS_GC, JS_MaybeGC};
use js::rust::{
    CustomAutoRooterGuard, HandleObject, HandleValue, MutableHandleObject, MutableHandleValue,
};
use layout_api::{
    AccessibilityActionRequest, AccessibilityDamage, AxesOverflow, BoxAreaType, CSSPixelRectVec,
    ContainerTimingRecord, FragmentType, HitTestFlags, LCPCandidate, Layout,
    LayoutImageDestination, PendingImage, PendingImageState, PendingRasterizationImage,
    PhysicalSides, QueryMsg, ReflowGoal, ReflowPhasesRun, ReflowRequest,
    ReflowRequestAccessibility, ReflowRequestRestyle, ReflowStatistics, RestyleReason,
    ScrollContainerQueryFlags, ScrollContainerResponse, SegmentGranularity, TrustedNodeAddress,
    combine_id_with_fragment_type,
};
use malloc_size_of::MallocSizeOf;
use media::WindowGLContext;
use net_traits::image_cache::{
    ImageCache, ImageCacheResponseCallback, ImageCacheResponseMessage, ImageLoadListener,
    ImageResponse, PendingImageId, PendingImageResponse, RasterizationCompleteResponse,
};
use net_traits::request::{Origin, Referrer, RequestClient, UpgradeInsecureNavigations};
use net_traits::{ResourceFetchTiming, ResourceThreads};
use num_traits::ToPrimitive;
use paint_api::display_list::scroll_range_for_scrolling_area_and_scrollport;
use paint_api::{CrossProcessPaintApi, PinchZoomInfos};
use profile_traits::generic_channel as ProfiledGenericChannel;
use profile_traits::mem::ProfilerChan as MemProfilerChan;
use profile_traits::time::ProfilerChan as TimeProfilerChan;
use rustc_hash::{FxBuildHasher, FxHashMap, FxHashSet};
use script_bindings::cell::{DomRefCell, Ref};
use script_bindings::codegen::GenericBindings::ElementBinding::ScrollLogicalPosition;
use script_bindings::dom::UnrootedDom;
use script_bindings::domstring::TracedDOMString;
use script_bindings::interfaces::{HasOrigin, WindowHelpers};
use script_bindings::js::{JS_DefineProperty, PropertyFlags};
use script_bindings::principals::ServoJSPrincipals;
use script_bindings::reflector::DomObject;
use script_bindings::root::Root;
use script_traits::{ConstellationInputEvent, ScriptThreadMessage, WebViewState};
use selectors::Parser;
use selectors::attr::CaseSensitivity;
use selectors::parser::is_css2_pseudo_element;
use servo_arc::Arc as ServoArc;
use servo_base::cross_process_instant::CrossProcessInstant;
use servo_base::generic_channel::{self, GenericCallback, GenericSender};
use servo_base::id::{BrowsingContextId, PipelineId, WebViewId};
use servo_base::text::{Utf32CodeUnits, Utf32CodeUnitsOrNodeOffset};
#[cfg(feature = "bluetooth")]
use servo_bluetooth_traits::BluetoothRequest;
#[cfg(feature = "webgl")]
use servo_canvas_traits::webgl::WebGLChan;
use servo_config::pref;
use servo_constellation_traits::{
    LoadData, LoadOrigin, ScreenshotReadinessResponse, ScriptToConstellationMessage,
    ScriptToConstellationSender, StructuredSerializedData, WindowSizeType,
};
use servo_geometry::DeviceIndependentIntRect;
use servo_url::{ImmutableOrigin, MutableOrigin, ServoUrl};
use storage_traits::StorageThreads;
use storage_traits::webstorage_thread::WebStorageType;
use style::dom::OpaqueNode;
use style::error_reporting::{ContextualParseError, ParseErrorReporter};
use style::properties::PropertyId;
use style::properties::style_structs::Font;
use style::selector_parser::{PseudoElement, SelectorParser};
use style::str::HTML_SPACE_CHARACTERS;
use style::stylesheets::{Origin as StyleOrigin, UrlExtraData};
use style_traits::CSSPixel;
use stylo_atoms::Atom;
use time::Duration as TimeDuration;
use webrender_api::ExternalScrollId;
use webrender_api::units::{
    DeviceIntSize, DevicePixel, LayoutPixel, LayoutPoint, LayoutRect, LayoutSize,
};

use crate::dom::StatelessWorkletThreadPool;
use crate::dom::bindings::callback::RootedCallback;
use crate::dom::bindings::codegen::Bindings::AnimationFrameProviderBinding::FrameRequestCallback;
use crate::dom::bindings::codegen::Bindings::DocumentBinding::{
    DocumentMethods, DocumentReadyState, NamedPropertyValue,
};
use crate::dom::bindings::codegen::Bindings::HTMLIFrameElementBinding::HTMLIFrameElementMethods;
use crate::dom::bindings::codegen::Bindings::HistoryBinding::History_Binding::HistoryMethods;
use crate::dom::bindings::codegen::Bindings::ImageBitmapBinding::{
    ImageBitmapOptions, ImageBitmapSource,
};
use crate::dom::bindings::codegen::Bindings::MediaQueryListBinding::MediaQueryList_Binding::MediaQueryListMethods;
use crate::dom::bindings::codegen::Bindings::MessagePortBinding::StructuredSerializeOptions;
use crate::dom::bindings::codegen::Bindings::ReportingObserverBinding::Report;
use crate::dom::bindings::codegen::Bindings::RequestBinding::{RequestInfo, RequestInit};
use crate::dom::bindings::codegen::Bindings::VoidFunctionBinding::VoidFunction;
use crate::dom::bindings::codegen::Bindings::WindowBinding::{
    self, DeferredRequestInit, ScrollBehavior, ScrollToOptions, WindowMethods,
    WindowPostMessageOptions,
};
use crate::dom::bindings::codegen::UnionTypes::{
    RequestOrUSVString, TrustedScriptOrString, TrustedScriptOrStringOrFunction,
};
use crate::dom::bindings::error::{Error, ErrorResult, Fallible};
use crate::dom::bindings::inheritance::{Castable, ElementTypeId, HTMLElementTypeId, NodeTypeId};
use crate::dom::bindings::num::Finite;
use crate::dom::bindings::refcounted::Trusted;
use crate::dom::bindings::reflector::DomGlobal;
use crate::dom::bindings::root::{Dom, DomRoot, MutNullableDom};
use crate::dom::bindings::str::{DOMString, USVString};
use crate::dom::bindings::structuredclone;
use crate::dom::bindings::trace::{CustomTraceable, HashMapTracedValues, JSTraceable};
use crate::dom::bindings::utils::GlobalStaticData;
use crate::dom::bindings::weakref::DOMTracker;
#[cfg(feature = "bluetooth")]
use crate::dom::bluetooth::BluetoothExtraPermissionData;
use crate::dom::closewatchermanager::CloseWatcherManager;
use crate::dom::cookiestore::cookiestore::CookieStore;
use crate::dom::csp::GlobalCspReporting;
use crate::dom::css::cssstyledeclaration::{CSSModificationAccess, CSSStyleOwner};
use crate::dom::css::cssstyleproperties::CSSStyleProperties;
use crate::dom::customelementregistry::CustomElementRegistry;
use crate::dom::document::focus::{FocusableArea, FocusableAreaKind};
use crate::dom::document::{
    AbortReason, AnimationFrameCallback, Document, LocalDescendantNavigablesIterator,
};
use crate::dom::element::Element;
use crate::dom::event::{Event, EventBubbles, EventCancelable};
use crate::dom::eventtarget::EventTarget;
use crate::dom::fetchlaterresult::FetchLaterResult;
use crate::dom::geolocation::Geolocation;
use crate::dom::globalscope::GlobalScope;
use crate::dom::history::History;
use crate::dom::html::htmlcollection::{CollectionFilter, HTMLCollection};
use crate::dom::html::htmliframeelement::HTMLIFrameElement;
use crate::dom::idbfactory::IDBFactory;
use crate::dom::inputevent::HitTestResult;
use crate::dom::location::Location;
use crate::dom::medialist::MediaList;
use crate::dom::mediaquerylist::{MediaQueryList, MediaQueryListMatchState};
use crate::dom::mediaquerylistevent::MediaQueryListEvent;
use crate::dom::messageevent::MessageEvent;
use crate::dom::navigator::Navigator;
use crate::dom::node::focus::FocusTrigger;
use crate::dom::node::{Node, NodeDamage, NodeTraits, from_untrusted_node_address};
use crate::dom::performance::performance::Performance;
use crate::dom::performanceresourcetiming::InitiatorType;
use crate::dom::promise::RootedPromise;
use crate::dom::reporting::reportingendpoint::{ReportingEndpoint, SendReportsToEndpoints};
use crate::dom::reporting::reportingobserver::ReportingObserver;
use crate::dom::scrolling_box::ScrollAxisState;
use crate::dom::selection::Selection;
use crate::dom::selection_range::RootedSelectionBoundary;
use crate::dom::serviceworker::cachestorage::CacheStorage;
use crate::dom::shadowroot::shadowroot::ShadowRoot;
use crate::dom::speech::speechsynthesis::SpeechSynthesis;
use crate::dom::storage::Storage;
#[cfg(feature = "bluetooth")]
use crate::dom::testrunner::TestRunner;
use crate::dom::trustedtypes::trustedtypepolicyfactory::TrustedTypePolicyFactory;
use crate::dom::types::{FontFace, ImageBitmap, SVGSVGElement, UIEvent};
use crate::dom::visualviewport::{VisualViewport, VisualViewportChanges};
#[cfg(feature = "webgpu")]
use crate::dom::webgpu::identityhub::IdentityHub;
use crate::dom::window::barprop::BarProp;
use crate::dom::window::layout_image::fetch_image_for_layout;
use crate::dom::window::screen::Screen;
use crate::dom::window::scrolling_box::{ScrollingBox, ScrollingBoxSource};
use crate::dom::window::useractivation::UserActivationTimestamp;
use crate::dom::windowproxy::{WindowProxy, WindowProxyHandler};
use crate::dom::worklet::Worklet;
use crate::dom::workletglobalscope::WorkletGlobalScopeType;
use crate::event_loop::script_thread::ScriptThread;
use crate::event_loop::script_window_proxies::ScriptWindowProxies;
use crate::event_loop::timers::{IsInterval, OneshotTimers, TimerCallback};
use crate::event_loop::webdriver_handlers::find_node_by_unique_id_in_document;
use crate::fetch::fetch;
use crate::fetch::network_listener::{ResourceTimingListener, submit_timing};
use crate::messaging::{MainThreadScriptMsg, ScriptEventLoopReceiver, ScriptEventLoopSender};
use crate::realms::enter_auto_realm;
use crate::runtime::job_queue::UserMicrotask;
use crate::runtime::script_runtime::Runtime;
use crate::tasks::task_manager::TaskManager;
use crate::tasks::task_source::SendableTaskSource;
use crate::window_named_properties;

#[derive(PartialEq)]
pub(crate) enum PerformReflow {
    No,
    Yes,
}

/// A callback to call when a response comes back from the `ImageCache`.
///
/// This is wrapped in a struct so that we can implement `MallocSizeOf`
/// for this type.
#[derive(MallocSizeOf)]
pub struct PendingImageCallback(
    #[ignore_malloc_size_of = "dyn Fn is currently impossible to measure"]
    #[expect(clippy::type_complexity)]
    Box<dyn Fn(PendingImageResponse, &mut JSContext) + 'static>,
);

/// Current state of the window object
#[derive(Clone, Copy, Debug, JSTraceable, MallocSizeOf, PartialEq)]
enum WindowState {
    Alive,
    Zombie, // Pipeline is closed, but the window hasn't been GCed yet.
}

/// How long we should wait before performing the initial reflow after `<body>` is parsed,
/// assuming that `<body>` take this long to parse.
const INITIAL_REFLOW_DELAY: Duration = Duration::from_millis(200);

/// During loading and parsing, layouts are suppressed to avoid flashing incomplete page
/// contents.
///
/// Exceptions:
///  - Parsing the body takes so long, that layouts are no longer suppressed in order
///    to show the user that the page is loading.
///  - Script triggers a layout query or scroll event in which case, we want to layout
///    but not display the contents.
///  - The embedder or script aborted the document load.
///
/// For more information see: <https://github.com/servo/servo/pull/6028>.
#[derive(Clone, Copy, MallocSizeOf)]
enum LayoutBlocker {
    /// The first load event hasn't been fired and we have not started to parse the `<body>` yet.
    WaitingForParse,
    /// The body is being parsed the `<body>` starting at the `Instant` specified.
    Parsing(Instant),
    /// The blocker is no longer blocked because one or more of the following things
    /// are true:
    ///
    /// - The body finished parsing and the `load` event has been fired.
    /// - Parsing took so long, that we are going to do layout anyway.
    /// - The load was aborted.
    ///
    /// Note that subsequent changes to the body can trigger parsing again, but the `Window`
    /// stays in this state.
    NotBlocked,
}

impl LayoutBlocker {
    fn layout_blocked(&self) -> bool {
        !matches!(self, Self::NotBlocked)
    }
}

/// An id used to cancel navigations; for now only used for planned form navigations.
/// Loosely based on <https://html.spec.whatwg.org/multipage/#ongoing-navigation>.
#[derive(Clone, Copy, Debug, Default, JSTraceable, MallocSizeOf, PartialEq)]
pub(crate) struct OngoingNavigation(u32);

type PendingImageRasterizationKey = (PendingImageId, DeviceIntSize);

/// Ancillary data of pending image request that was initiated by layout during a reflow.
/// This data is used to faciliate invalidating layout when the image data becomes available
/// at some point in the future.
#[cfg_attr(crown, crown::unrooted_must_root_lint::must_root)]
#[derive(JSTraceable, MallocSizeOf)]
struct PendingLayoutImageAncillaryData {
    node: Dom<Node>,
    #[no_trace]
    destination: LayoutImageDestination,
}

#[dom_struct]
pub(crate) struct Window {
    globalscope: GlobalScope,
    /// A `Weak` reference to this [`ScriptThread`] used to give to child [`Window`]s so
    /// they can more easily call methods on the [`ScriptThread`] without constantly having
    /// to pass it everywhere.
    #[ignore_malloc_size_of = "Weak does not need to be accounted"]
    #[no_trace]
    weak_script_thread: Weak<ScriptThread>,
    /// The [`WebViewState`] for this [`Window`], shared with all other
    /// [`Window`]s in the same `EventLoop`.
    #[no_trace]
    #[conditional_malloc_size_of]
    webview_state: Rc<WebViewState>,
    script_chan: Sender<MainThreadScriptMsg>,
    #[no_trace]
    #[ignore_malloc_size_of = "TODO: Add MallocSizeOf support to layout"]
    layout: RefCell<Box<dyn Layout>>,
    navigator: MutNullableDom<Navigator>,
    crypto: MutNullableDom<crate::dom::crypto::Crypto>,
    #[no_trace]
    image_cache_sender: Sender<ImageCacheResponseMessage>,
    window_proxy: MutNullableDom<WindowProxy>,
    document: MutNullableDom<Document>,
    location: MutNullableDom<Location>,
    performance: MutNullableDom<Performance>,
    #[no_trace]
    navigation_start: Cell<CrossProcessInstant>,
    /// The time of the embedder's clock that the embedder first drove this [`Window`]'s clock to,
    /// and the instant that time stands for, or `None` while the clock follows the wall clock.
    #[no_trace]
    driven_clock_origin: Cell<Option<(Duration, CrossProcessInstant)>>,
    /// The instant the embedder most recently drove this [`Window`]'s clock to.
    #[no_trace]
    driven_now: Cell<Option<CrossProcessInstant>>,
    screen: MutNullableDom<Screen>,
    session_storage: MutNullableDom<Storage>,
    local_storage: MutNullableDom<Storage>,
    /// <https://cookiestore.spec.whatwg.org/#globals>
    cookie_store: MutNullableDom<CookieStore>,
    speech_synthesis: MutNullableDom<SpeechSynthesis>,
    status: DomRefCell<TracedDOMString>,
    trusted_types: MutNullableDom<TrustedTypePolicyFactory>,

    /// The start of something resembling
    /// <https://html.spec.whatwg.org/multipage/#ongoing-navigation>
    ongoing_navigation: Cell<OngoingNavigation>,

    /// <https://w3c.github.io/ServiceWorker/#global-caches-attribute>
    caches: MutNullableDom<CacheStorage>,

    /// For sending timeline markers. Will be ignored if
    /// no devtools server
    #[no_trace]
    #[cfg(feature = "devtools")]
    devtools_markers: DomRefCell<FxHashSet<devtools_traits::TimelineMarkerType>>,
    #[no_trace]
    #[cfg(feature = "devtools")]
    devtools_marker_sender:
        DomRefCell<Option<GenericSender<Option<devtools_traits::TimelineMarker>>>>,

    /// Most recent unhandled resize event, if any.
    #[no_trace]
    unhandled_resize_event: DomRefCell<Option<(ViewportDetails, WindowSizeType)>>,

    /// The viewport at the time of the last "run the resize steps".
    ///
    /// This allows us to detect ABA changes, and suppress firing the event in that case.
    #[no_trace]
    viewport_details_at_last_resize_steps: Cell<ViewportDetails>,

    /// Parent id associated with this page, if any.
    #[no_trace]
    parent_info: Option<PipelineId>,

    /// Global static data related to the DOM.
    dom_static: GlobalStaticData,

    /// The JavaScript runtime.
    #[conditional_malloc_size_of]
    js_runtime: DomRefCell<Option<Rc<Runtime>>>,

    /// The [`ViewportDetails`] of this [`Window`]'s frame.
    #[no_trace]
    viewport_details: Cell<ViewportDetails>,

    /// A handle for communicating messages to the bluetooth thread.
    #[no_trace]
    #[cfg(feature = "bluetooth")]
    bluetooth_thread: GenericSender<BluetoothRequest>,

    #[cfg(feature = "bluetooth")]
    bluetooth_extra_permission_data: BluetoothExtraPermissionData,

    /// See the documentation for [`LayoutBlocker`]. Essentially, this flag prevents
    /// layouts from happening before the first load event, apart from a few exceptional
    /// cases.
    #[no_trace]
    layout_blocker: Cell<LayoutBlocker>,

    /// The current state of the window object
    current_state: Cell<WindowState>,

    error_reporter: CSSErrorReporter,

    /// All the MediaQueryLists we need to update
    media_query_lists: DOMTracker<MediaQueryList>,

    #[cfg(feature = "bluetooth")]
    test_runner: MutNullableDom<TestRunner>,

    /// A handle for communicating messages to the WebGL thread, if available.
    #[no_trace]
    #[cfg(feature = "webgl")]
    webgl_chan: Option<WebGLChan>,

    #[no_trace]
    #[cfg(feature = "webxr")]
    webxr_registry: Option<webxr_api::Registry>,

    /// When an element triggers an image load or starts watching an image load from the
    /// `ImageCache` it adds an entry to this list. When those loads are triggered from
    /// layout, they also add an etry to [`Self::pending_layout_images`].
    #[no_trace]
    pending_image_callbacks: DomRefCell<FxHashMap<PendingImageId, Vec<PendingImageCallback>>>,

    /// All of the elements that have an outstanding image request that was
    /// initiated by layout during a reflow. They are stored in the [`ScriptThread`]
    /// to ensure that the element can be marked dirty when the image data becomes
    /// available at some point in the future.
    pending_layout_images: DomRefCell<
        HashMapTracedValues<PendingImageId, Vec<PendingLayoutImageAncillaryData>, FxBuildHasher>,
    >,

    /// Vector images for which layout has intiated rasterization at a specific size
    /// and whose results are not yet available. They are stored in the [`ScriptThread`]
    /// so that the element can be marked dirty once the rasterization is completed.
    pending_images_for_rasterization: DomRefCell<
        HashMapTracedValues<PendingImageRasterizationKey, Vec<Dom<Node>>, FxBuildHasher>,
    >,

    /// Whether or not to write unminified CSS to disk.
    unminify_css: bool,

    /// A directory with local script source overrides. This allows the embedder to override the
    /// contents of scripts with one from the local disk.
    local_script_source_override: Option<String>,

    /// Worklets
    test_worklet: MutNullableDom<Worklet>,
    /// <https://drafts.css-houdini.org/css-paint-api-1/#paint-worklet>
    paint_worklet: MutNullableDom<Worklet>,

    /// Flag to identify whether mutation observers are present(true)/absent(false)
    exists_mut_observer: Cell<bool>,

    /// Cross-process access to `Paint`.
    #[no_trace]
    paint_api: CrossProcessPaintApi,

    /// The [`UserScript`]s added via `UserContentManager`. These are potentially shared with other
    /// `WebView`s in this `ScriptThread`.
    #[no_trace]
    #[conditional_malloc_size_of]
    user_scripts: Rc<Vec<UserScript>>,

    /// Window's GL context from application
    #[no_trace]
    player_context: WindowGLContext,

    /// Whether or not this [`Window`] is "throttled". When this is true animations will not run
    /// and timers will be slowed down. [`Window`]s become throttled when their [`Document`] is
    /// no longer active or when the `WebView` that contains them is hidden.
    throttled: Cell<bool>,

    /// A shared marker for the validity of any cached layout values. A value of true
    /// indicates that any such values remain valid; any new layout that invalidates
    /// those values will cause the marker to be set to false.
    #[conditional_malloc_size_of]
    layout_marker: DomRefCell<Rc<Cell<bool>>>,

    /// <https://dom.spec.whatwg.org/#window-current-event>
    current_event: MutNullableDom<Event>,

    /// <https://w3c.github.io/reporting/#windoworworkerglobalscope-registered-reporting-observer-list>
    reporting_observer_list: DomRefCell<Vec<Dom<ReportingObserver>>>,

    /// <https://w3c.github.io/reporting/#windoworworkerglobalscope-reports>
    report_list: DomRefCell<Vec<Report>>,

    /// <https://w3c.github.io/reporting/#windoworworkerglobalscope-endpoints>
    #[no_trace]
    endpoints_list: DomRefCell<Vec<ReportingEndpoint>>,

    /// The window proxies the script thread knows.
    #[conditional_malloc_size_of]
    script_window_proxies: Rc<ScriptWindowProxies>,

    /// Whether or not this [`Window`] has a pending screenshot readiness request.
    has_pending_screenshot_readiness_request: Cell<bool>,

    /// Visual viewport interface that is associated to this [`Window`].
    /// <https://drafts.csswg.org/cssom-view/#dom-window-visualviewport>
    visual_viewport: MutNullableDom<VisualViewport>,

    /// [`VisualViewport`] dimension changed and we need to process it on the next tick.
    has_changed_visual_viewport_dimension: Cell<bool>,

    /// Whether something has changed since the last "update the rendering" turn
    /// that may affect media query results, like a theme change. Consumed
    /// together with the `resized` signal to decide whether to re-evaluate
    /// `MediaQueryList`s and dispatch `change` events.
    pending_media_query_evaluation: Cell<bool>,

    /// <https://html.spec.whatwg.org/multipage/#last-activation-timestamp>
    #[no_trace]
    last_activation_timestamp: Cell<UserActivationTimestamp>,

    /// A flag to indicate whether the developer tools has requested
    /// live updates from the window.
    devtools_wants_updates: Cell<bool>,

    /// <https://www.w3.org/TR/largest-contentful-paint/#has-dispatched-scroll-event>
    has_dispatched_scroll_event: Cell<bool>,

    /// <https://wicg.github.io/event-timing/#has-dispatched-input-event>
    has_dispatched_input_event: Cell<bool>,

    /// <https://html.spec.whatwg.org/multipage/#last-history-action-activation-timestamp>
    #[no_trace]
    last_history_action_activation_timestamp: Cell<UserActivationTimestamp>,

    /// <https://html.spec.whatwg.org/multipage/#close-watcher-manager>
    close_watcher_manager: CloseWatcherManager,

    /// <https://html.spec.whatwg.org/multipage/#dom-window-locationbar>
    location_bar: MutNullableDom<BarProp>,
    /// <https://html.spec.whatwg.org/multipage/#dom-window-menubar>
    menu_bar: MutNullableDom<BarProp>,
    /// <https://html.spec.whatwg.org/multipage/#dom-window-personalbar>
    personal_bar: MutNullableDom<BarProp>,
    /// <https://html.spec.whatwg.org/multipage/#dom-window-scrollbars>
    scrollbars: MutNullableDom<BarProp>,
    /// <https://html.spec.whatwg.org/multipage/#dom-window-statusbar>
    status_bar: MutNullableDom<BarProp>,
    /// <https://html.spec.whatwg.org/multipage/#dom-window-toolbar>
    toolbar: MutNullableDom<BarProp>,
}

impl Window {
    pub(crate) fn script_thread(&self) -> Rc<ScriptThread> {
        Weak::upgrade(&self.weak_script_thread)
            .expect("Weak reference should always be upgradable when a ScriptThread is running")
    }

    pub(crate) fn webview_id(&self) -> WebViewId {
        self.webview_state.id
    }

    pub(crate) fn webview_state(&self) -> Rc<WebViewState> {
        self.webview_state.clone()
    }

    pub(crate) fn as_global_scope(&self) -> &GlobalScope {
        self.upcast::<GlobalScope>()
    }

    pub(crate) fn cookie_store(&self) -> Option<DomRoot<CookieStore>> {
        self.cookie_store.get()
    }

    /// <https://www.w3.org/TR/largest-contentful-paint/#has-dispatched-scroll-event>
    pub(crate) fn mark_has_dispatched_scroll_event(&self) {
        self.has_dispatched_scroll_event.set(true);
    }

    /// <https://wicg.github.io/event-timing/#has-dispatched-input-event>
    pub(crate) fn mark_has_dispatched_input_event(&self) {
        self.has_dispatched_input_event.set(true);
    }

    pub(crate) fn layout(&self) -> Ref<'_, Box<dyn Layout>> {
        self.layout.borrow()
    }

    pub(crate) fn layout_mut(&self) -> RefMut<'_, Box<dyn Layout>> {
        self.layout.borrow_mut()
    }

    pub(crate) fn get_exists_mut_observer(&self) -> bool {
        self.exists_mut_observer.get()
    }

    pub(crate) fn set_exists_mut_observer(&self) {
        self.exists_mut_observer.set(true);
    }

    fn clear_js_runtime_common(&self) {
        self.stop_geolocation_watches();
        self.as_global_scope()
            .remove_web_messaging_and_dedicated_workers_infra();
        self.current_state.set(WindowState::Zombie);
        self.as_global_scope()
            .task_manager()
            .cancel_all_tasks_and_ignore_future_tasks();
    }

    #[expect(unsafe_code)]
    pub(crate) fn clear_js_runtime_for_script_deallocation(&self) {
        self.clear_js_runtime_common();
        unsafe {
            *self.js_runtime.borrow_for_script_deallocation() = None;
        }
        self.window_proxy.set(None);
    }

    /// Tell the embedder to stop producing position updates for this `Window`, so that a
    /// location subscription does not outlive the pipeline that asked for it.
    fn stop_geolocation_watches(&self) {
        if let Some(geolocation) = self.maybe_geolocation() {
            geolocation.stop_all_watches();
        }
    }

    /// The `Geolocation` object of this `Window`'s `Navigator`.
    pub(crate) fn maybe_geolocation(&self) -> Option<DomRoot<Geolocation>> {
        self.navigator.get()?.maybe_geolocation()
    }

    /// A convenience method for
    /// <https://html.spec.whatwg.org/multipage/#a-browsing-context-is-discarded>
    pub(crate) fn discard_browsing_context(&self) {
        let proxy = self
            .window_proxy
            .get()
            .expect("Discarding a BC from a window that has none");
        proxy.discard_browsing_context();

        // Step 4 of https://html.spec.whatwg.org/multipage/#discard-a-document
        // Other steps performed when the `PipelineExit` message
        // is handled by the ScriptThread.
        self.as_global_scope()
            .task_manager()
            .cancel_all_tasks_and_ignore_future_tasks();

        // Remove any devicechange callbacks from the WebXR registry
        // so we don't hold any references to XRSystem
        #[cfg(feature = "webxr")]
        if let Some(mut registry) = self.webxr_registry() {
            registry.remove_device_change_callbacks(self.pipeline_id());
        }
    }

    /// Get a sender to the time profiler thread.
    pub(crate) fn time_profiler_chan(&self) -> &TimeProfilerChan {
        self.globalscope.time_profiler_chan()
    }

    /// <https://html.spec.whatwg.org/multipage/#script-settings-for-window-objects:concept-settings-object-origin>
    pub(crate) fn origin(&self) -> MutableOrigin {
        // > Return the origin of window's associated Document.
        self.Document().origin().clone()
    }

    pub(crate) fn main_thread_script_chan(&self) -> &Sender<MainThreadScriptMsg> {
        &self.script_chan
    }

    pub(crate) fn parent_info(&self) -> Option<PipelineId> {
        self.parent_info
    }

    pub(crate) fn new_script_pair(&self) -> (ScriptEventLoopSender, ScriptEventLoopReceiver) {
        let (sender, receiver) = unbounded();
        (
            ScriptEventLoopSender::MainThread(sender),
            ScriptEventLoopReceiver::MainThread(receiver),
        )
    }

    pub(crate) fn event_loop_sender(&self) -> ScriptEventLoopSender {
        ScriptEventLoopSender::MainThread(self.script_chan.clone())
    }

    pub(crate) fn image_cache(&self) -> Arc<dyn ImageCache> {
        self.Document().image_cache()
    }

    /// This can panic if it is called after the browsing context has been discarded
    pub(crate) fn window_proxy(&self) -> DomRoot<WindowProxy> {
        self.window_proxy.get().unwrap()
    }

    pub(crate) fn append_reporting_observer(&self, reporting_observer: &ReportingObserver) {
        self.reporting_observer_list
            .borrow_mut()
            .push(Dom::from_ref(reporting_observer));
    }

    pub(crate) fn remove_reporting_observer(&self, reporting_observer: &ReportingObserver) {
        let index = {
            let list = self.reporting_observer_list.borrow();
            list.iter()
                .position(|observer| &**observer == reporting_observer)
        };

        if let Some(index) = index {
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
        let trusted_window = Trusted::new(self);
        self.upcast::<GlobalScope>()
            .task_manager()
            .dom_manipulation_task_source()
            .queue(task!(send_to_reporting_endpoints: move || {
                let window = trusted_window.root();
                let reports = std::mem::take(&mut *window.report_list.borrow_mut());
                window.upcast::<GlobalScope>().send_reports_to_endpoints(
                    reports,
                    window.endpoints_list.borrow().clone(),
                );
            }));
    }

    pub(crate) fn buffered_reports(&self) -> Vec<Report> {
        self.report_list.borrow().clone()
    }

    pub(crate) fn set_endpoints_list(&self, endpoints: Vec<ReportingEndpoint>) {
        *self.endpoints_list.borrow_mut() = endpoints;
    }

    /// Returns the window proxy if it has not been discarded.
    /// <https://html.spec.whatwg.org/multipage/#a-browsing-context-is-discarded>
    pub(crate) fn undiscarded_window_proxy(&self) -> Option<DomRoot<WindowProxy>> {
        self.window_proxy
            .get()
            .filter(|window_proxy| !window_proxy.is_browsing_context_discarded())
    }

    /// Get the active [`Document`] of top-level browsing context, or return [`Window`]'s [`Document`]
    /// if it's browing context is the top-level browsing context. Returning none if the [`WindowProxy`]
    /// is discarded or the [`Document`] is in another `ScriptThread`.
    /// <https://html.spec.whatwg.org/multipage/#top-level-browsing-context>
    pub(crate) fn top_level_document_if_local(&self) -> Option<DomRoot<Document>> {
        if self.is_top_level() {
            return Some(self.Document());
        }

        let window_proxy = self.undiscarded_window_proxy()?;
        self.script_window_proxies
            .find_window_proxy(window_proxy.webview_id().into())?
            .document()
    }

    #[cfg(feature = "bluetooth")]
    pub(crate) fn bluetooth_thread(&self) -> GenericSender<BluetoothRequest> {
        self.bluetooth_thread.clone()
    }

    #[cfg(feature = "bluetooth")]
    pub(crate) fn bluetooth_extra_permission_data(&self) -> &BluetoothExtraPermissionData {
        &self.bluetooth_extra_permission_data
    }

    pub(crate) fn css_error_reporter(&self) -> &CSSErrorReporter {
        &self.error_reporter
    }

    #[cfg(feature = "webgl")]
    pub(crate) fn webgl_chan(&self) -> Option<WebGLChan> {
        self.webgl_chan.clone()
    }

    #[cfg(feature = "webxr")]
    pub(crate) fn webxr_registry(&self) -> Option<webxr_api::Registry> {
        self.webxr_registry.clone()
    }

    fn new_paint_worklet(&self, cx: &mut JSContext) -> DomRoot<Worklet> {
        debug!("Creating new paint worklet.");

        let worklet_global_scope_init = self.into();
        Worklet::new(
            cx,
            self,
            WorkletGlobalScopeType::Paint,
            Box::new(|| Rc::new(StatelessWorkletThreadPool::spawn(worklet_global_scope_init))),
        )
    }

    pub(crate) fn image_cache_response_callback(&self) -> ImageCacheResponseCallback {
        let image_cache_sender = self.image_cache_sender.clone();
        Box::new(move |message| {
            let _ = image_cache_sender.send(message);
        })
    }

    pub(crate) fn register_image_cache_listener(
        &self,
        id: PendingImageId,
        callback: impl Fn(PendingImageResponse, &mut JSContext) + 'static,
    ) {
        let is_new_listener = {
            let mut pending_image_callbacks = self.pending_image_callbacks.borrow_mut();
            let entry = pending_image_callbacks.entry(id);
            let is_new = matches!(entry, Entry::Vacant(_));
            entry
                .or_default()
                .push(PendingImageCallback(Box::new(callback)));
            is_new
        };

        if is_new_listener {
            self.image_cache().add_listener(ImageLoadListener::new(
                self.image_cache_response_callback(),
                self.pipeline_id(),
                id,
            ));
        }
    }

    fn pending_layout_image_notification(&self, no_gc: &NoGC, response: PendingImageResponse) {
        let mut images = self.pending_layout_images.borrow_mut();
        let nodes = images.entry(response.id);
        let nodes = match nodes {
            Entry::Occupied(nodes) => nodes,
            Entry::Vacant(_) => return,
        };
        if matches!(
            response.response,
            ImageResponse::Loaded(_, _) | ImageResponse::FailedToLoadOrDecode
        ) {
            for ancillary_data in nodes.get() {
                match ancillary_data.destination {
                    LayoutImageDestination::BoxTreeConstruction => {
                        ancillary_data.node.dirty(no_gc, NodeDamage::Other);
                    },
                    LayoutImageDestination::DisplayListBuilding => {
                        self.layout().set_needs_new_display_list();
                    },
                }
            }
        }

        match response.response {
            ImageResponse::MetadataLoaded(_) => {},
            ImageResponse::Loaded(_, _) | ImageResponse::FailedToLoadOrDecode => {
                nodes.remove();
            },
        }
    }

    pub(crate) fn handle_image_rasterization_complete_notification(
        &self,
        no_gc: &NoGC,
        response: RasterizationCompleteResponse,
    ) {
        let mut images = self.pending_images_for_rasterization.borrow_mut();
        let nodes = images.entry((response.image_id, response.requested_size));
        let nodes = match nodes {
            Entry::Occupied(nodes) => nodes,
            Entry::Vacant(_) => return,
        };
        for node in nodes.get() {
            node.dirty(no_gc, NodeDamage::Other);
        }
        nodes.remove();
    }

    pub(crate) fn pending_image_notification(
        &self,
        response: PendingImageResponse,
        cx: &mut JSContext,
    ) {
        // We take the images here, in order to prevent maintaining a mutable borrow when
        // image callbacks are called. These, in turn, can trigger garbage collection.
        // Normally this shouldn't trigger more pending image notifications, but just in
        // case we do not want to cause a double borrow here.
        let mut images = std::mem::take(&mut *self.pending_image_callbacks.borrow_mut());
        let Entry::Occupied(callbacks) = images.entry(response.id) else {
            let _ = std::mem::replace(&mut *self.pending_image_callbacks.borrow_mut(), images);
            return;
        };

        for callback in callbacks.get() {
            callback.0(response.clone(), cx);
        }

        match response.response {
            ImageResponse::MetadataLoaded(_) => {},
            ImageResponse::Loaded(_, _) | ImageResponse::FailedToLoadOrDecode => {
                callbacks.remove();
            },
        }

        let _ = std::mem::replace(&mut *self.pending_image_callbacks.borrow_mut(), images);
    }

    pub(crate) fn paint_api(&self) -> &CrossProcessPaintApi {
        &self.paint_api
    }

    pub(crate) fn userscripts(&self) -> &[UserScript] {
        &self.user_scripts
    }

    pub(crate) fn get_player_context(&self) -> WindowGLContext {
        self.player_context.clone()
    }

    // see note at https://dom.spec.whatwg.org/#concept-event-dispatch step 2
    pub(crate) fn dispatch_event_with_target_override(&self, cx: &mut JSContext, event: &Event) {
        event.dispatch(cx, self.upcast(), true);
    }

    pub(crate) fn font_context(&self) -> Arc<FontContext> {
        self.layout().font_context().clone()
    }

    pub(crate) fn ongoing_navigation(&self) -> OngoingNavigation {
        self.ongoing_navigation.get()
    }

    /// <https://html.spec.whatwg.org/multipage/#set-the-ongoing-navigation>
    pub(crate) fn set_ongoing_navigation(&self) -> OngoingNavigation {
        // Note: since this value, for now, is only used in a single `ScriptThread`,
        // we just increment it (it is not a uuid), which implies not
        // using a `newValue` variable.
        let new_value = self.ongoing_navigation.get().0.wrapping_add(1);

        // 1. If navigable's ongoing navigation is equal to newValue, then return.
        // Note: cannot happen in the way it is currently used.

        // TODO: 2. Inform the navigation API about aborting navigation given navigable.

        // 3. Set navigable's ongoing navigation to newValue.
        self.ongoing_navigation.set(OngoingNavigation(new_value));

        // Note: Return the ongoing navigation for the caller to use.
        OngoingNavigation(new_value)
    }

    /// <https://html.spec.whatwg.org/multipage/#nav-stop>
    pub(crate) fn stop_loading(&self, cx: &mut JSContext) {
        // 1. Let document be navigable's active document.
        let document = self.Document();

        // 2. If document's unload counter is 0, and navigable's ongoing navigation is a navigation
        // ID, then set the ongoing navigation for navigable to null.
        //
        // Note: since the concept of `navigable` is nascent in Servo, for now we only increment the
        // `ongoing_navigation`(preventing planned form navigations).
        //
        // TODO: This should also send a `AbortLoadUrl` message (in case the navigation already
        // started at the constellation).
        self.set_ongoing_navigation();

        // 3. Abort a document and its descendants given document.
        document.abort_a_document_and_its_descendants(cx, AbortReason::StopLoading);

        // This is not in the specification, but when a load is aborted in a frame, parent
        // frames need to be notified that this frame is no longer blocking the load.
        // See <https://github.com/whatwg/html/issues/10252>.
        document.notify_constellation_that_load_finished(true /* aborted */);
    }

    /// <https://html.spec.whatwg.org/multipage/#destroy-a-top-level-traversable>
    fn destroy_top_level_traversable(&self, cx: &mut JSContext) {
        // Step 1. Let browsingContext be traversable's active browsing context.
        // TODO
        // Step 2. For each historyEntry in traversable's session history entries:
        // TODO
        // Step 2.1. Let document be historyEntry's document.
        let document = self.Document();
        // Step 2.2. If document is not null, then destroy a document and its descendants given document.
        document.destroy_document_and_its_descendants(cx);
        // Step 3-6.
        self.send_to_constellation(ScriptToConstellationMessage::DiscardTopLevelBrowsingContext);
    }

    /// <https://html.spec.whatwg.org/multipage/#close-a-top-level-traversable>
    pub(crate) fn close(&self, cx: &mut JSContext) {
        // Step 1. If traversable's is closing is true, then return.
        if self
            .window_proxy
            .get()
            .is_none_or(|window_proxy| window_proxy.is_closing())
        {
            return;
        }

        // Step 2. Definitely close traversable.
        self.definitely_close(cx);
    }

    /// <https://html.spec.whatwg.org/multipage/#definitely-close-a-top-level-traversable>
    fn definitely_close(&self, cx: &mut JSContext) {
        let document = self.Document();
        // Step 1. Let toUnload be traversable's active document's inclusive descendant navigables.
        //
        // Implemented by passing `false` into the method below
        // Step 2. If the result of checking if unloading is canceled for toUnload is not "continue", then return.
        if !document.check_if_unloading_is_cancelled(cx, false) {
            return;
        }
        // Step 3. Append the following session history traversal steps to traversable:
        // TODO
        // Step 3.2. Unload a document and its descendants given traversable's active document, null, and afterAllUnloads.
        document.unload(cx, false);
        // Step 3.1. Let afterAllUnloads be an algorithm step which destroys traversable.
        self.destroy_top_level_traversable(cx);
    }

    /// <https://html.spec.whatwg.org/multipage/#cannot-show-simple-dialogs>
    fn cannot_show_simple_dialogs(&self) -> bool {
        // Step 1: If the active sandboxing flag set of window's associated Document has
        // the sandboxed modals flag set, then return true.
        if self
            .Document()
            .has_active_sandboxing_flag(SandboxingFlagSet::SANDBOXED_MODALS_FLAG)
        {
            return true;
        }

        // Step 2: If window's relevant settings object's origin and window's relevant settings
        // object's top-level origin are not same origin-domain, then return true.
        //
        // TODO: This check doesn't work currently because it seems that comparing two
        // opaque domains doesn't work between GlobalScope::top_level_creation_url and
        // Document::origin().

        // Step 3: If window's relevant agent's event loop's termination nesting level is nonzero,
        // then optionally return true.
        // TODO: This is unsupported currently.

        // Step 4: Optionally, return true. (For example, the user agent might give the
        // user the option to ignore all modal dialogs, and would thus abort at this step
        // whenever the method was invoked.)
        // TODO: The embedder currently cannot block an alert before it is sent to the embedder. This
        // requires changes to the API.

        // Step 5: Return false.
        false
    }

    /// <https://html.spec.whatwg.org/multipage/#notify-the-close-watcher-manager-about-user-activation>
    pub(crate) fn notify_the_close_watcher_manager_about_user_activation(&self) {
        // Step 1. Let manager be window's close watcher manager.
        let manager = self.close_watcher_manager();

        // Step 2. If manager's next user interaction allows a new group is true, then increment
        // manager's allowed number of groups.
        if manager.next_user_interaction_allows_a_new_group() {
            manager.increment_allowed_number_of_groups();
        }

        // Step 3. Set manager's next user interaction allows a new group to false.
        manager.set_next_user_interaction_allows_a_new_group(false);
    }

    pub(crate) fn close_watcher_manager(&self) -> &CloseWatcherManager {
        &self.close_watcher_manager
    }

    pub(crate) fn perform_a_microtask_checkpoint(&self, cx: &mut JSContext) {
        self.script_thread().perform_a_microtask_checkpoint(cx);
    }

    /// Part of <https://fetch.spec.whatwg.org/#populate-request-from-client>
    pub(crate) fn request_client(&self, no_gc: Option<&NoGC>) -> RequestClient {
        // Step 1.2.2. If global is a Window object and global’s navigable is not null,
        // then set request’s traversable for user prompts to global’s navigable’s traversable navigable.
        let (
            preloaded_resources,
            insecure_requests_policy,
            has_trustworthy_ancestor_origin,
            policy_container,
            origin,
            network_partition_key,
        ) = if let Some(no_gc) = no_gc {
            let document = self.document_unrooted(no_gc);
            (
                document.preloaded_resources().clone(),
                document.insecure_requests_policy(),
                document.has_trustworthy_ancestor_or_current_origin(),
                document.policy_container().clone(),
                document.origin().clone(),
                document.determine_the_network_partition_key(),
            )
        } else {
            let document = self.Document();
            (
                document.preloaded_resources().clone(),
                document.insecure_requests_policy(),
                document.has_trustworthy_ancestor_or_current_origin(),
                document.policy_container().clone(),
                document.origin().clone(),
                document.determine_the_network_partition_key(),
            )
        };
        RequestClient {
            preloaded_resources,
            policy_container,
            origin: Origin::Origin(origin.immutable().clone()),
            is_nested_browsing_context: !self.is_top_level(),
            insecure_requests_policy,
            upgrade_insecure_navigations_set: self
                .as_global_scope()
                .upgrade_insecure_navigations_set()
                .clone(),
            has_trustworthy_ancestor_origin,
            network_partition_key,
        }
    }

    #[expect(unsafe_code)]
    pub(crate) fn gc(&self, cx: &mut JSContext) {
        unsafe { JS_GC(cx, GCReason::API) };
    }

    #[expect(unsafe_code)]
    pub(crate) fn maybe_gc(&self, cx: &mut JSContext) {
        unsafe { JS_MaybeGC(cx) };
    }

    pub(crate) fn with_timers<T>(&self, f: impl FnOnce(&OneshotTimers) -> T) -> T {
        let document = self.Document();
        f(document.timers())
    }

    /// <https://html.spec.whatwg.org/multipage/#process-close-watchers>
    pub(crate) fn process_close_watchers(&self, cx: &mut JSContext) -> bool {
        // Step 1. Let processedACloseWatcher be false.
        let mut processed_a_close_watcher = false;

        // Step 2. If window's close watcher manager's groups is not empty:
        // Step 2.1. Let group be the last item in window's close watcher manager's groups.
        //
        // We need to clone the group as request_to_close can modify the groups.
        let close_watcher_manager = self.close_watcher_manager();
        let group = close_watcher_manager.groups().last().cloned();
        if let Some(group) = group {
            // Step 2.2. For each closeWatcher of group, in reverse order:
            for close_watcher in group.iter().rev() {
                // Step 2.2.1. If the result of running closeWatcher's get enabled state is true, set processedACloseWatcher to true.
                if close_watcher.get_enabled_state() {
                    processed_a_close_watcher = true;
                }

                // Step 2.2.2. Let shouldProceed be the result of requesting to close closeWatcher with true.
                let should_proceed = close_watcher.request_to_close(cx, true);

                // Step 2.2.3. If shouldProceed is false, then break.
                if !should_proceed {
                    break;
                }
            }
        }

        // Step 3. If window's close watcher manager's allowed number of groups is greater than 1, decrement it by 1.
        if close_watcher_manager.allowed_number_of_groups() > 1 {
            close_watcher_manager.decrement_allowed_number_of_groups();
        }

        // Step 4. Return processedACloseWatcher.
        processed_a_close_watcher
    }
}

#[derive(Debug, MallocSizeOf)]
pub(crate) struct FontCspHandler {
    pub(crate) task_source: SendableTaskSource,
}

impl CspViolationHandler for FontCspHandler {
    fn process_violations(&self, violations: Vec<Violation>) {
        self.task_source.queue(task!(csp_violation: move |cx| {
            if let Some(global) = GlobalScope::current() {
                global.report_csp_violations(cx, violations, None, None);
            }
        }));
    }

    fn clone(&self) -> Box<dyn CspViolationHandler> {
        Box::new(Self {
            task_source: self.task_source.clone(),
        })
    }
}

#[derive(Debug, MallocSizeOf)]
pub(crate) struct FontNetworkTimingHandler {
    pub(crate) task_source: SendableTaskSource,
}

impl NetworkTimingHandler for FontNetworkTimingHandler {
    fn submit_timing(&self, url: ServoUrl, response: ResourceFetchTiming) {
        self.task_source.queue(task!(network_timing: move |cx| {
            let Some(global) = GlobalScope::current() else {
                return
            };

            submit_timing(
                cx,
                &global,
                &FontFetchListener {
                    url,
                },
                &Ok(()),
                &response,
            );
        }));
    }

    fn clone(&self) -> Box<dyn NetworkTimingHandler> {
        Box::new(Self {
            task_source: self.task_source.clone(),
        })
    }
}

#[derive(Debug)]
struct FontFetchListener {
    url: ServoUrl,
}

impl ResourceTimingListener for FontFetchListener {
    fn resource_timing_information(&self) -> (InitiatorType, ServoUrl) {
        (InitiatorType::Css, self.url.clone())
    }
}

/// <https://html.spec.whatwg.org/multipage/#atob>
pub(crate) fn base64_btoa(input: DOMString) -> Fallible<DOMString> {
    // "The btoa() method must throw an InvalidCharacterError exception if
    //  the method's first argument contains any character whose code point
    //  is greater than U+00FF."
    if input.str().chars().any(|c: char| c > '\u{FF}') {
        Err(Error::InvalidCharacter(None))
    } else {
        // "Otherwise, the user agent must convert that argument to a
        //  sequence of octets whose nth octet is the eight-bit
        //  representation of the code point of the nth character of
        //  the argument,"
        let octets = input
            .str()
            .chars()
            .map(|c: char| c as u8)
            .collect::<Vec<u8>>();

        // "and then must apply the base64 algorithm to that sequence of
        //  octets, and return the result. [RFC4648]"
        let config =
            base64::engine::general_purpose::GeneralPurposeConfig::new().with_encode_padding(true);
        let engine = base64::engine::GeneralPurpose::new(&base64::alphabet::STANDARD, config);
        Ok(DOMString::from(engine.encode(octets)))
    }
}

/// <https://html.spec.whatwg.org/multipage/#atob>
pub(crate) fn base64_atob(input: DOMString) -> Fallible<DOMString> {
    // "Remove all space characters from input."
    fn is_html_space(c: char) -> bool {
        HTML_SPACE_CHARACTERS.contains(&c)
    }
    let without_spaces = input
        .str()
        .chars()
        .filter(|&c| !is_html_space(c))
        .collect::<String>();
    let mut input = &*without_spaces;

    // "If the length of input divides by 4 leaving no remainder, then:
    //  if input ends with one or two U+003D EQUALS SIGN (=) characters,
    //  remove them from input."
    if input.len() % 4 == 0 {
        if input.ends_with("==") {
            input = &input[..input.len() - 2]
        } else if input.ends_with('=') {
            input = &input[..input.len() - 1]
        }
    }

    // "If the length of input divides by 4 leaving a remainder of 1,
    //  throw an InvalidCharacterError exception and abort these steps."
    if input.len() % 4 == 1 {
        return Err(Error::InvalidCharacter(None));
    }

    // "If input contains a character that is not in the following list of
    //  characters and character ranges, throw an InvalidCharacterError
    //  exception and abort these steps:
    //
    //  U+002B PLUS SIGN (+)
    //  U+002F SOLIDUS (/)
    //  Alphanumeric ASCII characters"
    if input
        .chars()
        .any(|c| c != '+' && c != '/' && !c.is_alphanumeric())
    {
        return Err(Error::InvalidCharacter(None));
    }

    let config = base64::engine::general_purpose::GeneralPurposeConfig::new()
        .with_decode_padding_mode(base64::engine::DecodePaddingMode::RequireNone)
        .with_decode_allow_trailing_bits(true);
    let engine = base64::engine::GeneralPurpose::new(&base64::alphabet::STANDARD, config);

    let data = engine
        .decode(input)
        .map_err(|_| Error::InvalidCharacter(None))?;
    Ok(data.iter().map(|&b| b as char).collect::<String>().into())
}

impl WindowMethods<crate::DomTypeHolder> for Window {
    /// <https://html.spec.whatwg.org/multipage/#dom-alert>
    fn Alert_(&self) {
        // Step 2: If the method was invoked with no arguments, then let message be the
        // empty string; otherwise, let message be the method's first argument.
        self.Alert(DOMString::new());
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-alert>
    fn Alert(&self, mut message: DOMString) {
        // Step 1: If we cannot show simple dialogs for this, then return.
        if self.cannot_show_simple_dialogs() {
            return;
        }

        // Step 2 is handled in the other variant of this method.
        //
        // Step 3: Set message to the result of normalizing newlines given message.
        message.normalize_newlines();

        // Step 4. Set message to the result of optionally truncating message.
        // This is up to the embedder.

        // Step 5: Let userPromptHandler be WebDriver BiDi user prompt opened with this,
        // "alert", and message.
        // TODO: Add support for WebDriver BiDi.

        // Step 6: If userPromptHandler is "none", then:
        //  1. Show message to the user, treating U+000A LF as a line break.
        //  2. Optionally, pause while waiting for the user to acknowledge the message.
        {
            // Print to the console.
            // Ensure that stderr doesn't trample through the alert() we use to
            // communicate test results (see executorservo.py in wptrunner).
            let stderr = stderr();
            let mut stderr = stderr.lock();
            let stdout = stdout();
            let mut stdout = stdout.lock();
            writeln!(&mut stdout, "\nALERT: {message}").unwrap();
            stdout.flush().unwrap();
            stderr.flush().unwrap();
        }

        let (sender, receiver) =
            ProfiledGenericChannel::channel(self.global().time_profiler_chan().clone()).unwrap();
        let dialog = SimpleDialogRequest::Alert {
            id: self.Document().embedder_controls().next_control_id(),
            message: String::from(message),
            response_sender: sender,
        };
        self.send_to_embedder(EmbedderMsg::ShowSimpleDialog(self.webview_id(), dialog));
        receiver.recv().unwrap_or_else(|_| {
            // If the receiver is closed, we assume the dialog was cancelled.
            debug!("Alert dialog was cancelled or failed to show.");
            AlertResponse::Ok
        });

        // Step 7: Invoke WebDriver BiDi user prompt closed with this, "alert", and true.
        // TODO: Implement support for WebDriver BiDi.
    }

    /// <https://w3c.github.io/ServiceWorker/#global-caches-attribute>
    fn Caches(&self, cx: &mut JSContext) -> DomRoot<CacheStorage> {
        self.caches
            .or_init(|| CacheStorage::new(cx, self.as_global_scope()))
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-confirm>
    fn Confirm(&self, mut message: DOMString) -> bool {
        // Step 1: If we cannot show simple dialogs for this, then return false.
        if self.cannot_show_simple_dialogs() {
            return false;
        }

        // Step 2: Set message to the result of normalizing newlines given message.
        message.normalize_newlines();

        // Step 3: Set message to the result of optionally truncating message.
        // We let the embedder handle this.

        // Step 4: Show message to the user, treating U+000A LF as a line break, and ask
        // the user to respond with a positive or negative response.
        let (sender, receiver) =
            ProfiledGenericChannel::channel(self.global().time_profiler_chan().clone()).unwrap();
        let dialog = SimpleDialogRequest::Confirm {
            id: self.Document().embedder_controls().next_control_id(),
            message: String::from(message),
            response_sender: sender,
        };
        self.send_to_embedder(EmbedderMsg::ShowSimpleDialog(self.webview_id(), dialog));

        // Step 5: Let userPromptHandler be WebDriver BiDi user prompt opened with this,
        // "confirm", and message.
        //
        // Step 6: Let accepted be false.
        //
        // Step 7: If userPromptHandler is "none", then:
        //  1. Pause until the user responds either positively or negatively.
        //  2. If the user responded positively, then set accepted to true.
        //
        // Step 8: If userPromptHandler is "accept", then set accepted to true.
        //
        // Step 9: Invoke WebDriver BiDi user prompt closed with this, "confirm", and accepted.
        // TODO: Implement WebDriver BiDi and handle these steps.
        //
        // Step 10: Return accepted.
        match receiver.recv() {
            Ok(ConfirmResponse::Ok) => true,
            Ok(ConfirmResponse::Cancel) => false,
            Err(_) => {
                warn!("Confirm dialog was cancelled or failed to show.");
                false
            },
        }
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-prompt>
    fn Prompt(&self, mut message: DOMString, default: DOMString) -> Option<DOMString> {
        // Step 1: If we cannot show simple dialogs for this, then return null.
        if self.cannot_show_simple_dialogs() {
            return None;
        }

        // Step 2: Set message to the result of normalizing newlines given message.
        message.normalize_newlines();

        // Step 3. Set message to the result of optionally truncating message.
        // Step 4: Set default to the result of optionally truncating default.
        // We let the embedder handle these steps.

        // Step 5: Show message to the user, treating U+000A LF as a line break, and ask
        // the user to either respond with a string value or abort. The response must be
        // defaulted to the value given by default.
        let (sender, receiver) =
            ProfiledGenericChannel::channel(self.global().time_profiler_chan().clone()).unwrap();
        let dialog = SimpleDialogRequest::Prompt {
            id: self.Document().embedder_controls().next_control_id(),
            message: String::from(message),
            default: String::from(default),
            response_sender: sender,
        };
        self.send_to_embedder(EmbedderMsg::ShowSimpleDialog(self.webview_id(), dialog));

        // Step 6: Let userPromptHandler be WebDriver BiDi user prompt opened with this,
        // "prompt", and message.
        // TODO: Add support for WebDriver BiDi.
        //
        // Step 7: Let result be null.
        //
        // Step 8: If userPromptHandler is "none", then:
        //  1. Pause while waiting for the user's response.
        //  2. If the user did not abort, then set result to the string that the user responded with.
        //
        // Step 9: Otherwise, if userPromptHandler is "accept", then set result to the empty string.
        // TODO: Implement this.
        //
        // Step 10: Invoke WebDriver BiDi user prompt closed with this, "prompt", false if
        // result is null or true otherwise, and result.
        // TODO: Add support for WebDriver BiDi.
        //
        // Step 11: Return result.
        match receiver.recv() {
            Ok(PromptResponse::Ok(input)) => Some(input.into()),
            Ok(PromptResponse::Cancel) => None,
            Err(_) => {
                warn!("Prompt dialog was cancelled or failed to show.");
                None
            },
        }
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-window-stop>
    fn Stop(&self, cx: &mut JSContext) {
        // 1. If this's navigable is null, then return.
        // Note: Servo doesn't have a concept of navigable yet.

        // 2. Stop loading this's navigable.
        self.stop_loading(cx);
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-window-focus>
    fn Focus(&self, cx: &mut JSContext) {
        // Step 1. Let current be this's navigable.
        // Note: We don't necessarily have access to the navigable, because it might
        // be in another process.

        // Step 2. If current is null, then return.
        //
        // Note: This is equivalent to there being an active `Document`.
        let document = self.Document();
        if !document.is_active() {
            return;
        }

        // Step 3. If the allow focus steps given current's active document return false, then return.
        // TODO: Implement this.

        // Step 4. Run the focusing steps with current.
        document
            .focus_handler()
            .focus(cx, &FocusableArea::Viewport, FocusTrigger::Script);

        // Step 5. If current is a top-level traversable, user agents are encouraged to trigger some
        // sort of notification to indicate to the user that the page is attempting to gain focus.
        //
        // Note: We currently don't do this. Most browsers don't.
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-window-blur>
    fn Blur(&self) {
        // > User agents are encouraged to ignore calls to this `blur()` method
        // > entirely.
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-open>
    fn Open(
        &self,
        cx: &mut JSContext,
        url: USVString,
        target: DOMString,
        features: DOMString,
    ) -> Fallible<Option<DomRoot<WindowProxy>>> {
        self.window_proxy().open(cx, url, target, features)
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-opener>
    fn GetOpener(&self, cx: &mut CurrentRealm, mut retval: MutableHandleValue) -> Fallible<()> {
        // Step 1, Let current be this Window object's browsing context.
        let current = match self.window_proxy.get() {
            Some(proxy) => proxy,
            // Step 2, If current is null, then return null.
            None => {
                retval.set(NullValue());
                return Ok(());
            },
        };
        // Still step 2, since the window's BC is the associated doc's BC,
        // see https://html.spec.whatwg.org/multipage/#window-bc
        // and a doc's BC is null if it has been discarded.
        // see https://html.spec.whatwg.org/multipage/#concept-document-bc
        if current.is_browsing_context_discarded() {
            retval.set(NullValue());
            return Ok(());
        }
        // Step 3 to 5.
        current.opener(cx, retval);
        Ok(())
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-opener>
    fn SetOpener(&self, cx: &mut JSContext, value: HandleValue) -> ErrorResult {
        // Step 1.
        if value.is_null() {
            if let Some(proxy) = self.window_proxy.get() {
                proxy.disown();
            }
            return Ok(());
        }

        // Step 2.
        let obj = self.reflector().get_jsobject();
        let result = JS_DefineProperty(
            cx,
            obj,
            c"opener",
            value,
            PropertyFlags::ENUMERABLE | PropertyFlags::WRITABLE | PropertyFlags::CONFIGURABLE,
        );

        if result { Ok(()) } else { Err(Error::JSFailed) }
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-window-closed>
    fn Closed(&self) -> bool {
        self.window_proxy
            .get()
            .map(|ref proxy| proxy.is_browsing_context_discarded() || proxy.is_closing())
            .unwrap_or(true)
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-window-close>
    fn Close(&self, cx: &mut JSContext) {
        // Step 1. Let thisTraversable be this's navigable.
        let window_proxy = match self.window_proxy.get() {
            Some(proxy) => proxy,
            // Step 2. If thisTraversable is not a top-level traversable, then return.
            None => return,
        };
        // Step 3. If thisTraversable's is closing is true, then return.
        if window_proxy.is_closing() {
            return;
        }
        // Note: check the length of the "session history", as opposed to the joint session history?
        // see https://github.com/whatwg/html/issues/3734
        if let Ok(history_length) = self.History(cx).GetLength() {
            // Keep this check for windows moved across ScriptThreads after a cross-site
            // navigation. Their new WindowProxy doesn't carry is_created_by_web_content
            // yet, but they always have an opener.
            let is_auxiliary = window_proxy.is_auxiliary();
            let is_created_by_web_content = window_proxy.is_created_by_web_content();

            // https://html.spec.whatwg.org/multipage/#script-closable
            let is_script_closable = (self.is_top_level() && history_length == 1) ||
                is_auxiliary ||
                is_created_by_web_content ||
                pref!(dom_allow_scripts_to_close_windows);

            // TODO: rest of Step 3:
            // Is the incumbent settings object's responsible browsing context familiar with current?
            // Is the incumbent settings object's responsible browsing context allowed to navigate current?
            if is_script_closable {
                // Step 6.1. Set thisTraversable's is closing to true.
                window_proxy.close();

                // Step 6.2. Queue a task on the DOM manipulation task source to definitely close thisTraversable.
                let this = Trusted::new(self);
                let task = task!(window_close_browsing_context: move |cx| {
                    let window = this.root();
                    window.definitely_close(cx);
                });
                self.as_global_scope()
                    .task_manager()
                    .dom_manipulation_task_source()
                    .queue(task);
            }
        }
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-document-2>
    fn Document(&self) -> DomRoot<Document> {
        self.document
            .get()
            .expect("Document accessed before initialization.")
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-history>
    fn History(&self, cx: &mut JSContext) -> DomRoot<History> {
        self.Document().history(cx)
    }

    /// <https://w3c.github.io/IndexedDB/#factory-interface>
    fn IndexedDB(&self, cx: &mut JSContext) -> DomRoot<IDBFactory> {
        self.upcast::<GlobalScope>().ensure_indexeddb_factory(cx)
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-window-customelements>
    fn CustomElements(&self, cx: &mut JSContext) -> DomRoot<CustomElementRegistry> {
        // Step 1: Assert: this's associated Document's custom element registry is
        // a CustomElementRegistry object.
        let document = self.Document();
        if let Some(registry) = document.custom_element_registry() {
            return registry;
        }
        // A Window's associated Document is always created with
        // a new CustomElementRegistry object.
        let registry = CustomElementRegistry::new(cx, self);
        document.set_custom_element_registry(&registry);
        // Step 2: Return this's associated Document's custom element registry.
        registry
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-location>
    fn Location(&self, cx: &mut JSContext) -> DomRoot<Location> {
        self.location.or_init(|| Location::new(cx, self))
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-sessionstorage>
    fn GetSessionStorage(&self, cx: &mut JSContext) -> Fallible<DomRoot<Storage>> {
        // Step 1. If this's associated Document's session storage holder is non-null,
        // then return this's associated Document's session storage holder.
        if let Some(storage) = self.session_storage.get() {
            return Ok(storage);
        }

        // Step 2. Let map be the result of running obtain a session storage bottle map
        // with this's relevant settings object and "sessionStorage".
        // Step 3. If map is failure, then throw a "SecurityError" DOMException.
        if self.as_global_scope().obtain_storage_key().is_none() {
            return Err(Error::Security(Some(
                "Cannot obtain a storage key for sessionStorage.".to_owned(),
            )));
        }

        // Step 4. Let storage be a new Storage object whose map is map.
        let storage = Storage::new(cx, self, WebStorageType::Session);

        // Step 5. Set this's associated Document's session storage holder to storage.
        self.session_storage.set(Some(&storage));

        // Step 6. Return storage.
        Ok(storage)
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-localstorage>
    fn GetLocalStorage(&self, cx: &mut JSContext) -> Fallible<DomRoot<Storage>> {
        // Step 1. If this's associated Document's local storage holder is non-null,
        // then return this's associated Document's local storage holder.
        if let Some(storage) = self.local_storage.get() {
            return Ok(storage);
        }

        // Step 2. Let map be the result of running obtain a local storage bottle map
        // with this's relevant settings object and "localStorage".
        // Step 3. If map is failure, then throw a "SecurityError" DOMException.
        if self.as_global_scope().obtain_storage_key().is_none() {
            return Err(Error::Security(Some(
                "Cannot obtain a storage key for localStorage.".to_owned(),
            )));
        }

        // Step 4. Let storage be a new Storage object whose map is map.
        let storage = Storage::new(cx, self, WebStorageType::Local);

        // Step 5. Set this's associated Document's local storage holder to storage.
        self.local_storage.set(Some(&storage));

        // Step 6. Return storage.
        Ok(storage)
    }

    /// <https://cookiestore.spec.whatwg.org/#Window>
    fn CookieStore(&self, cx: &mut JSContext) -> DomRoot<CookieStore> {
        self.cookie_store
            .or_init(|| CookieStore::new(cx, self.upcast::<GlobalScope>()))
    }

    /// <https://webaudio.github.io/web-speech-api/#dom-window-speechsynthesis>
    fn SpeechSynthesis(&self, cx: &mut JSContext) -> DomRoot<SpeechSynthesis> {
        self.speech_synthesis
            .or_init(|| SpeechSynthesis::new(cx, self))
    }

    /// <https://dvcs.w3.org/hg/webcrypto-api/raw-file/tip/spec/Overview.html#dfn-GlobalCrypto>
    fn Crypto(&self, cx: &mut JSContext) -> DomRoot<crate::dom::crypto::Crypto> {
        self.crypto
            .or_init(|| crate::dom::crypto::Crypto::new(cx, self.as_global_scope()))
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-frameelement>
    fn GetFrameElement(&self) -> Option<DomRoot<Element>> {
        // Steps 1-3.
        let window_proxy = self.window_proxy.get()?;

        // Step 4-5.
        let container = window_proxy.frame_element()?;

        // Step 6.
        let container_doc = container.owner_document();
        let current_doc = GlobalScope::current()
            .expect("No current global object")
            .as_window()
            .Document();
        if !current_doc
            .origin()
            .same_origin_domain(&container_doc.origin())
        {
            return None;
        }
        // Step 7.
        Some(DomRoot::from_ref(container))
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-reporterror>
    fn ReportError(&self, cx: &mut JSContext, error: HandleValue) {
        self.as_global_scope().report_an_exception(cx, error);
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-navigator>
    fn Navigator(&self, cx: &mut JSContext) -> DomRoot<Navigator> {
        self.navigator.or_init(|| Navigator::new(cx, self))
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-clientinformation>
    fn ClientInformation(&self, cx: &mut JSContext) -> DomRoot<Navigator> {
        self.Navigator(cx)
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-settimeout>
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
        self.as_global_scope().set_timeout_or_interval(
            cx,
            callback,
            args,
            Duration::from_millis(timeout.max(0) as u64),
            IsInterval::NonInterval,
        )
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-windowtimers-cleartimeout>
    fn ClearTimeout(&self, handle: i32) {
        self.as_global_scope().clear_timeout_or_interval(handle);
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
        self.as_global_scope().set_timeout_or_interval(
            cx,
            callback,
            args,
            Duration::from_millis(timeout.max(0) as u64),
            IsInterval::Interval,
        )
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-windowtimers-clearinterval>
    fn ClearInterval(&self, handle: i32) {
        self.ClearTimeout(handle);
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-queuemicrotask>
    fn QueueMicrotask(&self, cx: &JSContext, callback: RootedCallback<VoidFunction>) {
        ScriptThread::enqueue_microtask(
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
            self.as_global_scope(),
            image,
            0,
            0,
            None,
            None,
            options,
            realm,
            move |buffer| self.image_cache().decode_image(buffer),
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
            self.as_global_scope(),
            image,
            sx,
            sy,
            Some(sw),
            Some(sh),
            options,
            realm,
            move |buffer| self.image_cache().decode_image(buffer),
        )
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-window>
    fn Window(&self) -> DomRoot<WindowProxy> {
        self.window_proxy()
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-self>
    fn Self_(&self) -> DomRoot<WindowProxy> {
        self.window_proxy()
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-frames>
    fn Frames(&self) -> DomRoot<WindowProxy> {
        self.window_proxy()
    }

    /// <https://html.spec.whatwg.org/multipage/#accessing-other-browsing-contexts>
    fn Length(&self) -> u32 {
        self.Document().iframes().active_iframe_count() as u32
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-parent>
    fn GetParent(&self) -> Option<DomRoot<WindowProxy>> {
        // Steps 1-3.
        let window_proxy = self.undiscarded_window_proxy()?;

        // Step 4.
        if let Some(parent) = window_proxy.parent() {
            return Some(DomRoot::from_ref(parent));
        }
        // Step 5.
        Some(window_proxy)
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-top>
    fn GetTop(&self) -> Option<DomRoot<WindowProxy>> {
        // Steps 1-3.
        let window_proxy = self.undiscarded_window_proxy()?;

        // Steps 4-5.
        Some(DomRoot::from_ref(window_proxy.top()))
    }

    // https://dvcs.w3.org/hg/webperf/raw-file/tip/specs/
    // NavigationTiming/Overview.html#sec-window.performance-attribute
    fn Performance(&self, cx: &mut JSContext) -> DomRoot<Performance> {
        self.performance
            .or_init(|| Performance::new(cx, self.as_global_scope(), self.navigation_start.get()))
    }

    // https://html.spec.whatwg.org/multipage/#globaleventhandlers
    global_event_handlers!();

    // https://html.spec.whatwg.org/multipage/#windoweventhandlers
    window_event_handlers!();

    /// <https://developer.mozilla.org/en-US/docs/Web/API/Window/screen>
    fn Screen(&self, cx: &mut JSContext) -> DomRoot<Screen> {
        self.screen.or_init(|| Screen::new(cx, self))
    }

    /// <https://drafts.csswg.org/cssom-view/#dom-window-visualviewport>
    fn GetVisualViewport(&self, cx: &mut JSContext) -> Option<DomRoot<VisualViewport>> {
        // > If the associated document is fully active, the visualViewport attribute must return the
        // > VisualViewport object associated with the Window object’s associated document. Otherwise,
        // > it must return null.
        if !self.Document().is_fully_active() {
            return None;
        }

        Some(self.get_or_init_visual_viewport(cx))
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-windowbase64-btoa>
    fn Btoa(&self, btoa: DOMString) -> Fallible<DOMString> {
        base64_btoa(btoa)
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-windowbase64-atob>
    fn Atob(&self, atob: DOMString) -> Fallible<DOMString> {
        base64_atob(atob)
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-window-requestanimationframe>
    fn RequestAnimationFrame(
        &self,
        callback: RootedCallback<FrameRequestCallback>,
    ) -> Fallible<u32> {
        Ok(self
            .Document()
            .request_animation_frame(AnimationFrameCallback::FrameRequestCallback {
                callback: callback.to_traced(),
            }))
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-window-cancelanimationframe>
    fn CancelAnimationFrame(&self, ident: u32) -> ErrorResult {
        let doc = self.Document();
        doc.cancel_animation_frame(ident);
        Ok(())
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-window-postmessage>
    fn PostMessage(
        &self,
        cx: &mut JSContext,
        message: HandleValue,
        target_origin: USVString,
        transfer: CustomAutoRooterGuard<Vec<*mut JSObject>>,
    ) -> ErrorResult {
        let incumbent = GlobalScope::incumbent().expect("no incumbent global?");
        let source = incumbent.as_window();
        let source_origin = source.Document().origin().immutable().clone();

        self.post_message_impl(&target_origin, source_origin, source, cx, message, transfer)
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-messageport-postmessage>
    fn PostMessage_(
        &self,
        cx: &mut JSContext,
        message: HandleValue,
        options: &WindowPostMessageOptions,
    ) -> ErrorResult {
        auto_root!(&in(cx) let transfer =
            options
                .parent
                .transfer
                .iter()
                .map(|js| js.get())
                .collect::<Vec<_>>());

        let incumbent = GlobalScope::incumbent().expect("no incumbent global?");
        let source = incumbent.as_window();

        let source_origin = source.Document().origin().immutable().clone();

        self.post_message_impl(
            &options.targetOrigin,
            source_origin,
            source,
            cx,
            message,
            transfer,
        )
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-window-captureevents>
    fn CaptureEvents(&self) {
        // This method intentionally does nothing
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-window-releaseevents>
    fn ReleaseEvents(&self) {
        // This method intentionally does nothing
    }

    fn WebdriverElement(&self, id: DOMString) -> Option<DomRoot<Element>> {
        find_node_by_unique_id_in_document(&self.Document(), id.into()).and_then(Root::downcast)
    }

    fn WebdriverFrame(&self, browsing_context_id: DOMString) -> Option<DomRoot<WindowProxy>> {
        self.Document()
            .iframes()
            .iter()
            .find(|iframe| {
                iframe
                    .browsing_context_id()
                    .as_ref()
                    .map(BrowsingContextId::to_string) ==
                    Some(browsing_context_id.to_string())
            })
            .and_then(|iframe| iframe.GetContentWindow())
    }

    fn WebdriverWindow(&self, webview_id: DOMString) -> DomRoot<WindowProxy> {
        let window_proxy = &self
            .window_proxy
            .get()
            .expect("Should always have a WindowProxy when calling WebdriverWindow");
        assert!(
            self.is_top_level(),
            "Window must be top level browsing context."
        );
        assert!(self.webview_id().to_string() == webview_id);
        DomRoot::from_ref(window_proxy)
    }

    fn WebdriverShadowRoot(&self, id: DOMString) -> Option<DomRoot<ShadowRoot>> {
        find_node_by_unique_id_in_document(&self.Document(), id.into()).and_then(Root::downcast)
    }

    /// <https://drafts.csswg.org/cssom/#dom-window-getcomputedstyle>
    fn GetComputedStyle(
        &self,
        cx: &mut JSContext,
        element: &Element,
        pseudo: Option<DOMString>,
    ) -> DomRoot<CSSStyleProperties> {
        // Step 2: Let obj be elt.
        // We don't store CSSStyleOwner directly because it stores a `Dom` which must be
        // rooted. This avoids the rooting the value temporarily.
        let mut is_null = false;

        // Step 3: If pseudoElt is provided, is not the empty string, and starts with a colon, then:
        let pseudo = pseudo
            .filter(|pseudo| pseudo.starts_with(':'))
            .and_then(|pseudo| {
                // Step 3.1: Parse pseudoElt as a <pseudo-element-selector>, and let type be the result.
                let pseudo = pseudo.str();
                let pseudo = pseudo
                    .strip_prefix("::")
                    .or_else(|| {
                        pseudo
                            .strip_prefix(":")
                            .filter(|pseudo_name| is_css2_pseudo_element(pseudo_name))
                    })
                    .and_then(|pseudo_name| {
                        SelectorParser {
                            stylesheet_origin: StyleOrigin::Author,
                            namespaces: &Default::default(),
                            url_data: &UrlExtraData(self.Document().url().get_arc()),
                            for_supports_rule: false,
                        }
                        .parse_pseudo_element(pseudo_name)
                        .ok()
                    });
                // Step 3.2: If type is failure, or is a ::slotted() or ::part()
                // pseudo-element, let obj be null.
                is_null = pseudo.is_none();
                pseudo
            });

        // Step 4. Let decls be an empty list of CSS declarations.
        // Step 5: If obj is not null, and elt is connected, part of the flat tree, and
        // its shadow-including root has a browsing context which either doesn’t have a
        // browsing context container, or whose browsing context container is being
        // rendered, set decls to a list of all longhand properties that are supported CSS
        // properties, in lexicographical order, with the value being the resolved value
        // computed for obj using the style rules associated with doc.  Additionally,
        // append to decls all the custom properties whose computed value for obj is not
        // the guaranteed-invalid value.
        //
        // Note: The specification says to generate the list of declarations beforehand, yet
        // also says the list should be alive. This is why we do not do step 4 and 5 here.
        // See: https://github.com/w3c/csswg-drafts/issues/6144
        //
        // Step 6:  Return a live CSSStyleProperties object with the following properties:
        CSSStyleProperties::new(
            cx,
            self,
            if is_null {
                CSSStyleOwner::Null
            } else {
                CSSStyleOwner::Element(Dom::from_ref(element))
            },
            pseudo,
            CSSModificationAccess::Readonly,
        )
    }

    // https://drafts.csswg.org/cssom-view/#dom-window-innerheight
    // TODO Include Scrollbar
    fn InnerHeight(&self) -> i32 {
        self.viewport_details
            .get()
            .size
            .height
            .to_i32()
            .unwrap_or(0)
    }

    // https://drafts.csswg.org/cssom-view/#dom-window-innerwidth
    // TODO Include Scrollbar
    fn InnerWidth(&self) -> i32 {
        self.viewport_details.get().size.width.to_i32().unwrap_or(0)
    }

    /// <https://drafts.csswg.org/cssom-view/#dom-window-scrollx>
    fn ScrollX(&self, cx: &mut JSContext) -> i32 {
        self.scroll_offset(cx).x as i32
    }

    /// <https://drafts.csswg.org/cssom-view/#dom-window-pagexoffset>
    fn PageXOffset(&self, cx: &mut JSContext) -> i32 {
        self.ScrollX(cx)
    }

    /// <https://drafts.csswg.org/cssom-view/#dom-window-scrolly>
    fn ScrollY(&self, cx: &mut JSContext) -> i32 {
        self.scroll_offset(cx).y as i32
    }

    /// <https://drafts.csswg.org/cssom-view/#dom-window-pageyoffset>
    fn PageYOffset(&self, cx: &mut JSContext) -> i32 {
        self.ScrollY(cx)
    }

    /// <https://drafts.csswg.org/cssom-view/#dom-window-scroll>
    fn Scroll(&self, cx: &mut JSContext, options: &ScrollToOptions) {
        // Step 1: If invoked with one argument, follow these substeps:
        // Step 1.1: Let options be the argument.
        // Step 1.2: Let x be the value of the left dictionary member of options, if
        // present, or the viewport’s current scroll position on the x axis otherwise.
        let x = options.left.unwrap_or(0.0) as f32;

        // Step 1.3: Let y be the value of the top dictionary member of options, if
        // present, or the viewport’s current scroll position on the y axis otherwise.
        let y = options.top.unwrap_or(0.0) as f32;

        // The rest of the specification continues from `Self::scroll`.
        self.scroll(cx, x, y, options.parent.behavior);
    }

    /// <https://drafts.csswg.org/cssom-view/#dom-window-scroll>
    fn Scroll_(&self, cx: &mut JSContext, x: f64, y: f64) {
        // Step 2: If invoked with two arguments, follow these substeps:
        // Step 2.1 Let options be null converted to a ScrollToOptions dictionary. [WEBIDL]
        // Step 2.2: Let x and y be the arguments, respectively.
        self.scroll(cx, x as f32, y as f32, ScrollBehavior::Auto);
    }

    /// <https://drafts.csswg.org/cssom-view/#dom-window-scrollto>
    ///
    /// > When the scrollTo() method is invoked, the user agent must act as if the
    /// > scroll() method was invoked with the same arguments.
    fn ScrollTo(&self, cx: &mut JSContext, options: &ScrollToOptions) {
        self.Scroll(cx, options);
    }

    /// <https://drafts.csswg.org/cssom-view/#dom-window-scrollto>:
    ///
    /// > When the scrollTo() method is invoked, the user agent must act as if the
    /// > scroll() method was invoked with the same arguments.
    fn ScrollTo_(&self, cx: &mut JSContext, x: f64, y: f64) {
        self.Scroll_(cx, x, y)
    }

    /// <https://drafts.csswg.org/cssom-view/#dom-window-scrollby>
    fn ScrollBy(&self, cx: &mut JSContext, options: &ScrollToOptions) {
        // When the scrollBy() method is invoked, the user agent must run these steps:
        // Step 1: If invoked with two arguments, follow these substeps:
        //   This doesn't apply here.

        // Step 2: Normalize non-finite values for the left and top dictionary members of options.
        let mut options = options.clone();
        let x = options.left.unwrap_or(0.0);
        let x = if x.is_finite() { x } else { 0.0 };
        let y = options.top.unwrap_or(0.0);
        let y = if y.is_finite() { y } else { 0.0 };

        // Step 3: Add the value of scrollX to the left dictionary member.
        options.left.replace(x + self.ScrollX(cx) as f64);

        // Step 4. Add the value of scrollY to the top dictionary member.
        options.top.replace(y + self.ScrollY(cx) as f64);

        // Step 5: Act as if the scroll() method was invoked with options as the only argument.
        self.Scroll(cx, &options)
    }

    /// <https://drafts.csswg.org/cssom-view/#dom-window-scrollby>
    fn ScrollBy_(&self, cx: &mut JSContext, x: f64, y: f64) {
        // When the scrollBy() method is invoked, the user agent must run these steps:
        // Step 1: If invoked with two arguments, follow these substeps:
        // Step 1.1: Let options be null converted to a ScrollToOptions dictionary.
        let mut options = ScrollToOptions::empty();

        // Step 1.2: Let x and y be the arguments, respectively.
        // Step 1.3: Let the left dictionary member of options have the value x.
        options.left.replace(x);

        // Step 1.5:  Let the top dictionary member of options have the value y.
        options.top.replace(y);

        // Now follow the specification for the one argument option.
        self.ScrollBy(cx, &options);
    }

    /// <https://drafts.csswg.org/cssom-view/#dom-window-resizeto>
    fn ResizeTo(&self, width: i32, height: i32) {
        // Step 1
        let window_proxy = match self.window_proxy.get() {
            Some(proxy) => proxy,
            None => return,
        };

        // If target is not an auxiliary browsing context that was created by a script
        // (as opposed to by an action of the user), then return.
        if !window_proxy.is_auxiliary() {
            return;
        }

        let dpr = self.device_pixel_ratio();
        let size = Size2D::new(width, height).to_f32() * dpr;
        self.send_to_embedder(EmbedderMsg::ResizeTo(self.webview_id(), size.to_i32()));
    }

    /// <https://drafts.csswg.org/cssom-view/#dom-window-resizeby>
    fn ResizeBy(&self, x: i32, y: i32) {
        let size = self.client_window().size();
        // Step 1
        self.ResizeTo(x + size.width, y + size.height)
    }

    /// <https://drafts.csswg.org/cssom-view/#dom-window-moveto>
    fn MoveTo(&self, x: i32, y: i32) {
        // Step 1
        // TODO determine if this operation is allowed
        let dpr = self.device_pixel_ratio();
        let point = Point2D::new(x, y).to_f32() * dpr;
        let msg = EmbedderMsg::MoveTo(self.webview_id(), point.to_i32());
        self.send_to_embedder(msg);
    }

    /// <https://drafts.csswg.org/cssom-view/#dom-window-moveby>
    fn MoveBy(&self, x: i32, y: i32) {
        let origin = self.client_window().min;
        // Step 1
        self.MoveTo(x + origin.x, y + origin.y)
    }

    /// <https://drafts.csswg.org/cssom-view/#dom-window-screenx>
    fn ScreenX(&self) -> i32 {
        self.client_window().min.x
    }

    /// <https://drafts.csswg.org/cssom-view/#ref-for-dom-window-screenleft>
    fn ScreenLeft(&self) -> i32 {
        self.client_window().min.x
    }

    /// <https://drafts.csswg.org/cssom-view/#dom-window-screeny>
    fn ScreenY(&self) -> i32 {
        self.client_window().min.y
    }

    /// <https://drafts.csswg.org/cssom-view/#ref-for-dom-window-screentop>
    fn ScreenTop(&self) -> i32 {
        self.client_window().min.y
    }

    /// <https://drafts.csswg.org/cssom-view/#dom-window-outerheight>
    fn OuterHeight(&self) -> i32 {
        self.client_window().height()
    }

    /// <https://drafts.csswg.org/cssom-view/#dom-window-outerwidth>
    fn OuterWidth(&self) -> i32 {
        self.client_window().width()
    }

    /// <https://drafts.csswg.org/cssom-view/#dom-window-devicepixelratio>
    fn DevicePixelRatio(&self) -> Finite<f64> {
        Finite::wrap(self.device_pixel_ratio().get() as f64)
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-window-status>
    fn Status(&self) -> DOMString {
        self.status.borrow().clone().root()
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-window-status>
    fn SetStatus(&self, status: DOMString) {
        *self.status.borrow_mut() = status.traced()
    }

    /// <https://drafts.csswg.org/cssom-view/#dom-window-matchmedia>
    fn MatchMedia(&self, cx: &mut JSContext, query: DOMString) -> DomRoot<MediaQueryList> {
        let media_query_list = MediaList::parse_media_list(&query.str(), self);
        let document = self.Document();
        let mql = MediaQueryList::new(cx, &document, media_query_list);
        self.media_query_lists.track(&*mql);
        mql
    }

    /// <https://fetch.spec.whatwg.org/#dom-global-fetch>
    fn Fetch(
        &self,
        realm: &mut CurrentRealm,
        input: RequestOrUSVString,
        init: &RequestInit,
    ) -> RootedPromise {
        fetch::Fetch(self.upcast(), input, init, realm)
    }

    /// <https://fetch.spec.whatwg.org/#dom-window-fetchlater>
    fn FetchLater(
        &self,
        cx: &mut JSContext,
        input: RequestInfo,
        init: &DeferredRequestInit,
    ) -> Fallible<DomRoot<FetchLaterResult>> {
        fetch::FetchLater(cx, self, input, init)
    }

    #[cfg(feature = "bluetooth")]
    fn TestRunner(&self, cx: &mut JSContext) -> DomRoot<TestRunner> {
        self.test_runner
            .or_init(|| TestRunner::new(cx, self.upcast()))
    }

    fn RunningAnimationCount(&self) -> u32 {
        self.document.get().map_or(0, |document| {
            document.animation_manager().running_animation_count() as u32
        })
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-name>
    fn SetName(&self, name: DOMString) {
        if let Some(proxy) = self.undiscarded_window_proxy() {
            proxy.set_name(&name);
        }
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-name>
    fn Name(&self) -> DOMString {
        match self.undiscarded_window_proxy() {
            Some(proxy) => proxy.get_name(),
            None => DOMString::new(),
        }
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-origin>
    fn Origin(&self) -> USVString {
        USVString(self.origin().immutable().ascii_serialization().into_owned())
    }

    /// <https://w3c.github.io/selection-api/#dom-window-getselection>
    fn GetSelection(&self, cx: &mut JSContext) -> Option<DomRoot<Selection>> {
        self.document.get().and_then(|d| d.GetSelection(cx))
    }

    /// <https://dom.spec.whatwg.org/#dom-window-event>
    fn Event(&self, cx: &mut JSContext, rval: MutableHandleValue) {
        if let Some(ref event) = self.current_event.get() {
            event.reflector().get_jsobject().to_jsval(cx, rval);
        }
    }

    fn IsSecureContext(&self) -> bool {
        self.as_global_scope().is_secure_context()
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-window-nameditem>
    fn NamedGetter(&self, cx: &mut JSContext, name: DOMString) -> Option<NamedPropertyValue> {
        if name.is_empty() {
            return None;
        }
        let document = self.Document();

        // https://html.spec.whatwg.org/multipage/#document-tree-child-browsing-context-name-property-set
        let iframes: Vec<_> = document
            .iframes()
            .iter()
            .filter(|iframe| {
                if let Some(window) = iframe.GetContentWindow() {
                    return window.get_name() == name;
                }
                false
            })
            .collect();

        let iframe_iter = iframes.iter().map(|iframe| iframe.upcast::<Element>());

        let name = Atom::from(name);

        // Step 1.
        let elements_with_name = document.get_elements_with_name(cx, &name);
        let name_iter = elements_with_name
            .iter()
            .map(|element| &**element)
            .filter(|elem| is_named_element_with_name_attribute(elem));

        let elements_with_id = document.get_elements_with_id(cx, &name);
        let id_iter = elements_with_id
            .iter()
            .map(|element| &**element)
            .filter(|elem| is_named_element_with_id_attribute(elem));

        // Step 2.
        for elem in iframe_iter.clone() {
            if let Some(nested_window_proxy) = elem
                .downcast::<HTMLIFrameElement>()
                .and_then(|iframe| iframe.GetContentWindow())
            {
                return Some(NamedPropertyValue::WindowProxy(nested_window_proxy));
            }
        }

        let mut elements = iframe_iter.chain(name_iter).chain(id_iter);

        let first = elements.next()?;

        if elements.next().is_none() {
            // Step 3.
            return Some(NamedPropertyValue::Element(DomRoot::from_ref(first)));
        }

        // Step 4.
        #[derive(JSTraceable, MallocSizeOf)]
        struct WindowNamedGetter {
            #[no_trace]
            name: Atom,
        }
        impl CollectionFilter for WindowNamedGetter {
            fn filter(&self, elem: &Element, _root: &Node) -> bool {
                let type_ = match elem.upcast::<Node>().type_id() {
                    NodeTypeId::Element(ElementTypeId::HTMLElement(type_)) => type_,
                    _ => return false,
                };
                if elem.get_id().as_ref() == Some(&self.name) {
                    return true;
                }
                match type_ {
                    HTMLElementTypeId::HTMLEmbedElement |
                    HTMLElementTypeId::HTMLFormElement |
                    HTMLElementTypeId::HTMLImageElement |
                    HTMLElementTypeId::HTMLObjectElement => {
                        elem.get_name().as_ref() == Some(&self.name)
                    },
                    _ => false,
                }
            }
        }
        let collection = HTMLCollection::create(
            cx,
            self,
            document.upcast(),
            Box::new(WindowNamedGetter { name }),
        );
        Some(NamedPropertyValue::HTMLCollection(collection))
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-tree-accessors:supported-property-names>
    fn SupportedPropertyNames(&self, no_gc: &NoGC) -> Vec<DOMString> {
        self.Document().SupportedPropertyNames(no_gc)
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-structuredclone>
    fn StructuredClone(
        &self,
        cx: &mut JSContext,
        value: HandleValue,
        options: &StructuredSerializeOptions,
        retval: MutableHandleValue,
    ) -> Fallible<()> {
        self.as_global_scope()
            .structured_clone(cx, value, options, retval)
    }

    fn TrustedTypes(&self, cx: &mut JSContext) -> DomRoot<TrustedTypePolicyFactory> {
        self.trusted_types
            .or_init(|| TrustedTypePolicyFactory::new(cx, self.as_global_scope()))
    }

    fn Locationbar(&self, cx: &mut JSContext) -> DomRoot<BarProp> {
        self.location_bar.or_init(|| BarProp::new(cx, self))
    }

    fn Menubar(&self, cx: &mut JSContext) -> DomRoot<BarProp> {
        self.location_bar.or_init(|| BarProp::new(cx, self))
    }

    fn Personalbar(&self, cx: &mut JSContext) -> DomRoot<BarProp> {
        self.personal_bar.or_init(|| BarProp::new(cx, self))
    }

    fn Scrollbars(&self, cx: &mut JSContext) -> DomRoot<BarProp> {
        self.scrollbars.or_init(|| BarProp::new(cx, self))
    }

    fn Statusbar(&self, cx: &mut JSContext) -> DomRoot<BarProp> {
        self.status_bar.or_init(|| BarProp::new(cx, self))
    }

    fn Toolbar(&self, cx: &mut JSContext) -> DomRoot<BarProp> {
        self.toolbar.or_init(|| BarProp::new(cx, self))
    }
}

impl Window {
    pub(crate) fn unminify_css(&self) -> bool {
        self.unminify_css
    }

    pub(crate) fn scroll_offset(&self, cx: &mut JSContext) -> Vector2D<f32, LayoutPixel> {
        self.scroll_offset_query_with_external_scroll_id(cx, self.pipeline_id().root_scroll_id())
    }

    // https://heycam.github.io/webidl/#named-properties-object
    /// <https://html.spec.whatwg.org/multipage/#named-access-on-the-window-object>
    pub(crate) fn create_named_properties_object(
        cx: &mut JSContext,
        proto: HandleObject,
        object: MutableHandleObject,
    ) {
        window_named_properties::create(cx, proto, object)
    }

    pub(crate) fn current_event(&self) -> Option<DomRoot<Event>> {
        self.current_event.get()
    }

    pub(crate) fn set_current_event(&self, event: Option<&Event>) -> Option<DomRoot<Event>> {
        let current = self.current_event();
        self.current_event.set(event);
        current
    }

    /// <https://html.spec.whatwg.org/multipage/#window-post-message-steps>
    fn post_message_impl(
        &self,
        target_origin: &USVString,
        source_origin: ImmutableOrigin,
        source: &Window,
        cx: &mut JSContext,
        message: HandleValue,
        transfer: CustomAutoRooterGuard<Vec<*mut JSObject>>,
    ) -> ErrorResult {
        // Step 1-2, 6-8.
        let data = structuredclone::write(cx, message, Some(transfer))?;

        // Step 3-5.
        let target_origin = match target_origin.0[..].as_ref() {
            "*" => None,
            "/" => Some(source_origin.clone()),
            url => match ServoUrl::parse(url) {
                Ok(url) => Some(url.origin()),
                Err(_) => return Err(Error::Syntax(None)),
            },
        };

        // Step 9.
        self.post_message(target_origin, source_origin, &source.window_proxy(), data);
        Ok(())
    }

    // https://drafts.css-houdini.org/css-paint-api-1/#paint-worklet
    pub(crate) fn paint_worklet(&self, cx: &mut JSContext) -> DomRoot<Worklet> {
        self.paint_worklet.or_init(|| self.new_paint_worklet(cx))
    }

    pub(crate) fn clear_js_runtime(&self) {
        self.clear_js_runtime_common();

        // Clean up any active promises
        // https://github.com/servo/servo/issues/15318
        self.Document().teardown_custom_element_registry();

        *self.js_runtime.borrow_mut() = None;

        if let Some(performance) = self.performance.get() {
            performance.clear_and_disable_performance_entry_buffer();
        }

        // From <https://w3c.github.io/IndexedDB/#database-connection>
        // > The connection can be closed through several means. If the execution context where
        // > the connection was created is destroyed (for example due to the user navigating away
        // > from that page), the connection is closed.
        if let Some(factory) = self.upcast::<GlobalScope>().indexeddb_factory() {
            factory.abort_pending_upgrades_and_close_databases();
        }

        // Callbacks may contain `Trusted` references, which are rooted and would
        // prevent the window from being GCed.
        self.pending_image_callbacks.borrow_mut().clear();

        // Last, so that the teardown steps above can still use the connection.
        self.upcast::<GlobalScope>()
            .close_client_storage_connection();
    }

    /// <https://drafts.csswg.org/cssom-view/#dom-window-scroll>
    pub(crate) fn scroll(&self, cx: &mut JSContext, x: f32, y: f32, behavior: ScrollBehavior) {
        // Step 3: Normalize non-finite values for x and y.
        let xfinite = if x.is_finite() { x } else { 0.0 };
        let yfinite = if y.is_finite() { y } else { 0.0 };

        // Step 4: If there is no viewport, abort these steps.
        // Currently every frame has a viewport in Servo.

        // Step 5. Let `viewport width` be the width of the viewport excluding the width
        // of the scroll bar, if any.
        // Step 6. `Let viewport height` be the height of the viewport excluding the
        // height of the scroll bar, if any.
        //
        // TODO: Servo does not yet support scrollbars.
        let viewport = self.viewport_details.get().size;

        // Step 7:
        // If the viewport has rightward overflow direction
        //    Let x be max(0, min(x, viewport scrolling area width - viewport width)).
        // If the viewport has leftward overflow direction
        //    Let x be min(0, max(x, viewport width - viewport scrolling area width)).
        // TODO: Implement this.

        // Step 8:
        // If the viewport has downward overflow direction
        //    Let y be max(0, min(y, viewport scrolling area height - viewport height)).
        // If the viewport has upward overflow direction
        //    Let y be min(0, max(y, viewport height - viewport scrolling area height)).
        // TODO: Implement this.

        // Step 9: Let position be the scroll position the viewport would have by aligning
        // the x-coordinate x of the viewport scrolling area with the left of the viewport
        // and aligning the y-coordinate y of the viewport scrolling area with the top of
        // the viewport.
        let scrolling_area = self.scrolling_area_query(cx, None).to_f32();
        let scroll_range = scroll_range_for_scrolling_area_and_scrollport(
            &scrolling_area.to_box2d().cast_unit(),
            &LayoutRect::from_size(LayoutSize::new(viewport.width, viewport.height)),
        );
        let x = xfinite.clamp(scroll_range.0.x, scroll_range.1.x);
        let y = yfinite.clamp(scroll_range.0.y, scroll_range.1.y);

        // Step 10: If position is the same as the viewport’s current scroll position, and
        // the viewport does not have an ongoing smooth scroll, abort these steps.
        let scroll_offset = self.scroll_offset(cx);
        if x == scroll_offset.x && y == scroll_offset.y {
            return;
        }

        // Step 11: Let document be the viewport’s associated Document.
        // Step 12: Perform a scroll of the viewport to position, document’s root element
        // as the associated element, if there is one, or null otherwise, and the scroll
        // behavior being the value of the behavior dictionary member of options.
        self.perform_a_scroll(
            cx,
            x,
            y,
            self.pipeline_id().root_scroll_id(),
            behavior,
            None,
        );
    }

    /// <https://drafts.csswg.org/cssom-view/#perform-a-scroll>
    pub(crate) fn perform_a_scroll(
        &self,
        cx: &mut JSContext,
        x: f32,
        y: f32,
        scroll_id: ExternalScrollId,
        _behavior: ScrollBehavior,
        element: Option<&Element>,
    ) {
        // Step 1. Abort any ongoing smooth scroll for box.
        // TODO: Implement this when we have smooth scrolling.

        // Step 2. Resolve all pending scroll Promises whose scroll container is box with
        // an interrupted scroll result.
        // TODO: Implement this when we have smooth scrolling.

        // Step 3. Let scrollPromise be a new Promise.
        // TODO: Implement this when we have smooth scrolling.

        // Step 4. Return scrollPromise, and run the remaining steps in parallel.
        // TODO: Implement this when we have smooth scrolling.

        // Step 5. If the user agent honors the scroll-behavior property and one of the
        // following is true:
        // * behavior is "auto" and element is not null and its computed value of the
        //   scroll-behavior property is smooth, or
        // * behavior is smooth
        // then perform a smooth scroll of box to position; otherwise, perform an instant
        // scroll of box to position.
        //
        // TODO(mrobinson, #18709): Add smooth scrolling support to WebRender so that we
        // can properly process ScrollBehavior here.
        let (reflow_phases_run, _) = self.reflow(
            cx,
            ReflowGoal::UpdateScrollNode(scroll_id, Vector2D::new(x, y)),
        );
        if reflow_phases_run.needs_frame() {
            self.paint_api()
                .generate_frame(vec![self.webview_id().into()]);
        }

        // Step 6. Wait until either the position has finished updating, or scrollPromise
        // has been resolved.
        // TODO: Implement this when we have smooth scrolling.

        // Step 7. If scrollPromise is still in the pending state:
        // Step 7.1. If the scroll position changed as a result of this call, emit the
        // scrollend event.
        if reflow_phases_run.contains(ReflowPhasesRun::UpdatedScrollNodeOffset) {
            match element {
                Some(element) if !scroll_id.is_root() => element.handle_scroll_event(),
                _ => self.Document().handle_viewport_scroll_event(),
            };
        }

        // Step 7.2. Resolve scrollPromise with a non-interrupted scroll result.
        // TODO: Implement this when we have smooth scrolling.
    }

    pub(crate) fn device_pixel_ratio(&self) -> Scale<f32, CSSPixel, DevicePixel> {
        self.viewport_details.get().hidpi_scale_factor
    }

    fn client_window(&self) -> DeviceIndependentIntRect {
        let (sender, receiver) = generic_channel::channel().expect("Failed to create IPC channel!");

        self.send_to_embedder(EmbedderMsg::GetWindowRect(self.webview_id(), sender));

        receiver.recv().unwrap_or_default()
    }

    /// Prepares to tick animations and then does a reflow which also advances the
    /// layout animation clock.
    pub(crate) fn advance_animation_clock(&self, no_gc: &NoGC, delta: TimeDuration) {
        self.Document()
            .advance_animation_timeline_for_testing(delta);
        ScriptThread::handle_tick_all_animations_for_testing(no_gc, self.pipeline_id());
    }

    /// The current time of this [`Window`]'s clock: the wall clock, unless the embedder drives it.
    pub(crate) fn now(&self) -> CrossProcessInstant {
        self.driven_now
            .get()
            .unwrap_or_else(CrossProcessInstant::now)
    }

    /// Drives this [`Window`]'s clock to `clock_time` of the embedder's clock. The first time picks
    /// up from the wall clock, so that time keeps moving forward for the document, and later times
    /// move the clock by however much the embedder's clock moved.
    pub(crate) fn set_driven_time(&self, clock_time: Duration) {
        let (origin_time, origin_instant) = match self.driven_clock_origin.get() {
            Some(origin) => origin,
            None => {
                let origin = (clock_time, CrossProcessInstant::now());
                self.driven_clock_origin.set(Some(origin));
                origin
            },
        };
        // The embedder's clock may also move backwards. Times too far apart for a `TimeDuration`
        // saturate rather than overflow.
        let offset = match clock_time.checked_sub(origin_time) {
            Some(forward) => TimeDuration::try_from(forward).unwrap_or(TimeDuration::MAX),
            None => TimeDuration::try_from(origin_time - clock_time)
                .map_or(TimeDuration::MIN, |backward| -backward),
        };
        self.driven_now.set(Some(origin_instant + offset));
    }

    /// Stops driving this [`Window`]'s clock, which follows the wall clock again from now on.
    pub(crate) fn reset_driven_time(&self) {
        self.driven_clock_origin.set(None);
        self.driven_now.set(None);
    }

    /// Reflows the page unconditionally if possible and not suppressed. This method will wait for
    /// the layout to complete. If there is no window size yet, the page is presumed invisible and
    /// no reflow is performed. If reflow is suppressed, no reflow will be performed for ForDisplay
    /// goals.
    ///
    /// NOTE: This method should almost never be called directly! Layout and rendering updates should
    /// happen as part of the HTML event loop via *update the rendering*.
    pub(crate) fn reflow(
        &self,
        cx: &mut JSContext,
        reflow_goal: ReflowGoal,
    ) -> (ReflowPhasesRun, ReflowStatistics) {
        let document = self.Document();

        // Never reflow inactive Documents.
        if !document.is_fully_active() {
            return Default::default();
        }

        self.document_unrooted(cx.no_gc())
            .ensure_safe_to_run_script_or_layout();

        // Explicitly match, so that a variant addition (unlikely but possible)
        // would break here, and force considering if parents are already laid out
        // or need a flush.
        match reflow_goal {
            ReflowGoal::LayoutQuery(_) | ReflowGoal::UpdateScrollNode(..) => {
                self.flush_ancestor_layouts_if_necessary(cx);
            },
            ReflowGoal::UpdateTheRendering => { /* Parents will have already been processed */ },
        }

        // If layouts are blocked, we block all layouts that are for display only. Other
        // layouts (for queries and scrolling) are not blocked, as they do not display
        // anything and script expects the layout to be up-to-date after they run.
        let pipeline_id = self.pipeline_id();
        if reflow_goal == ReflowGoal::UpdateTheRendering &&
            self.layout_blocker.get().layout_blocked()
        {
            debug!("Suppressing pre-load-event reflow pipeline {pipeline_id}");
            return Default::default();
        }

        debug!("script: performing reflow for goal {reflow_goal:?}");
        #[cfg(feature = "devtools")]
        let marker = if self.need_emit_timeline_marker(devtools_traits::TimelineMarkerType::Reflow)
        {
            Some(devtools_traits::TimelineMarker::start("Reflow".to_owned()))
        } else {
            None
        };

        if let Some(selection) = document.selection() {
            selection.update_overlaps_document_selection_flags(cx.no_gc());
        }

        let restyle_reason = document.restyle_reason(cx.no_gc());
        document.clear_restyle_reasons();
        let restyle = if restyle_reason.needs_restyle() {
            debug!("Invalidating layout cache due to reflow condition {restyle_reason:?}",);
            // Invalidate any existing cached layout values.
            self.layout_marker.borrow().set(false);
            // Create a new layout caching token.
            *self.layout_marker.borrow_mut() = Rc::new(Cell::new(true));

            // If the viewport changed and viewport units were used, all nodes need
            // to be restyled, because we currently do not track which ones rely on
            // viewport units.
            if restyle_reason.contains(RestyleReason::ViewportChanged) &&
                self.layout().device().used_viewport_size()
            {
                document.dirty_all_nodes(cx.no_gc());
            }

            let stylesheets_changed = document.flush_stylesheets_for_reflow();
            let pending_restyles = document.drain_pending_restyles(cx.no_gc());
            let dirty_root = document
                .take_dirty_root()
                .filter(|_| !stylesheets_changed)
                .or_else(|| document.GetDocumentElement())
                .map(|root| root.upcast::<Node>().to_trusted_node_address());

            Some(ReflowRequestRestyle {
                reason: restyle_reason,
                dirty_root,
                stylesheets_changed,
                pending_restyles,
            })
        } else {
            None
        };

        // If there are any duplicate ids, their targets may need to be updated in the id map before
        // layout runs, so that the map can gather their elements in DOM order.
        document.id_map().resolve_all(cx.no_gc(), document.upcast());

        let document_context = self.as_global_scope().web_font_context(cx.no_gc());
        let should_update_accessibility_tree = matches!(
            reflow_goal,
            ReflowGoal::UpdateTheRendering | ReflowGoal::LayoutQuery(QueryMsg::AccessKitNodeQuery)
        );
        let accessibility =
            if should_update_accessibility_tree && self.layout().accessibility_active() {
                let rooted_nodes_for_integrity_check =
                    document.rooted_nodes_for_accessibility_integrity_check();
                let focused_element = document
                    .focus_handler()
                    .focused_area()
                    .element()
                    .map(|element| element.upcast::<Node>().to_opaque());
                let damage = document
                    .accessibility_data_mut()
                    .drain_pending_accessibility_damage();
                Some(ReflowRequestAccessibility {
                    damage,
                    focused_element,
                    rooted_nodes_for_integrity_check,
                })
            } else {
                None
            };

        // Send new document and relevant styles to layout.
        let reflow = ReflowRequest {
            document: document.upcast::<Node>().to_trusted_node_address(),
            epoch: document.current_rendering_epoch(),
            restyle,
            viewport_details: self.viewport_details.get(),
            origin: self.origin().immutable().clone(),
            reflow_goal,
            animation_timeline_value: document.current_animation_timeline_value(),
            animations: document.animation_manager().sets(),
            animating_images: document.animation_manager().animating_images(),
            highlighted_dom_node: document.highlighted_dom_node().map(|node| node.to_opaque()),
            frame_focused: self.webview_state().has_system_focus.get() &&
                document.focus_handler().has_focus(),
            halt_lcp: self.has_dispatched_scroll_event.get() ||
                self.has_dispatched_input_event.get(),
            paint_timing_eligible: document.paint_timing_eligible(),
            paint_timing_info: document.paint_timing_info(),
            document_context,
            accessibility,
            new_top_layer: document.overlay_handler().top_layer_opaque_nodes(),
        };

        let Some(reflow_result) = self.layout.borrow_mut().reflow(reflow) else {
            return Default::default();
        };

        self.handle_accessibility_actions(reflow_result.pending_accessibility_actions, cx);

        debug!("script: layout complete");
        #[cfg(feature = "devtools")]
        if let Some(marker) = marker {
            self.emit_timeline_marker(marker.end());
        }

        self.handle_new_or_removed_web_fonts_post_reflow(cx, reflow_result.changed_web_fonts);

        self.handle_pending_images_post_reflow(
            cx,
            reflow_result.pending_images,
            reflow_result.pending_rasterization_images,
            reflow_result.pending_svg_elements_for_serialization,
        );

        if let Some(candidate) = reflow_result.lcp_candidate {
            self.process_lcp_candidate_post_reflow(candidate, &document);
        }

        if !reflow_result.container_timing_records.is_empty() {
            self.process_container_timing_records_post_reflow(
                reflow_result.container_timing_records,
                &document,
            );
        }

        if let Some(iframe_sizes) = reflow_result.iframe_sizes {
            document
                .iframes()
                .handle_new_iframe_sizes_after_layout(cx, self, iframe_sizes);
        }

        document.update_animations_post_reflow();

        (
            reflow_result.reflow_phases_run,
            reflow_result.reflow_statistics,
        )
    }

    pub(crate) fn request_screenshot_readiness(&self, cx: &mut JSContext) {
        self.has_pending_screenshot_readiness_request.set(true);
        self.maybe_resolve_pending_screenshot_readiness_requests(cx);
    }

    pub(crate) fn maybe_resolve_pending_screenshot_readiness_requests(&self, cx: &mut JSContext) {
        let pending_request = self.has_pending_screenshot_readiness_request.get();
        if !pending_request {
            return;
        }

        let document = self.Document();
        if document.ReadyState() != DocumentReadyState::Complete {
            return;
        }

        if document.render_blocking_element_count() > 0 {
            return;
        }

        // Checks if the html element has reftest-wait attribute present.
        // See http://testthewebforward.org/docs/reftests.html
        // and https://web-platform-tests.org/writing-tests/crashtest.html
        if document.GetDocumentElement().is_some_and(|elem| {
            elem.has_class(&atom!("reftest-wait"), CaseSensitivity::CaseSensitive) ||
                elem.has_class(&Atom::from("test-wait"), CaseSensitivity::CaseSensitive)
        }) {
            return;
        }

        if self.font_context().web_fonts_still_loading() != 0 {
            return;
        }

        if self.Document().Fonts(cx).waiting_to_fullfill_promise() {
            return;
        }

        if !self.pending_layout_images.borrow().is_empty() ||
            !self.pending_images_for_rasterization.borrow().is_empty()
        {
            return;
        }

        let document = self.Document();
        if document.needs_rendering_update(cx.no_gc()) {
            return;
        }

        // When all these conditions are met, notify the Constellation that we are ready to
        // have our screenshot taken, when the given layout Epoch has been rendered.
        let epoch = document.current_rendering_epoch();
        let pipeline_id = self.pipeline_id();
        debug!("Ready to take screenshot of {pipeline_id:?} at epoch={epoch:?}");

        self.send_to_constellation(
            ScriptToConstellationMessage::RespondToScreenshotReadinessRequest(
                ScreenshotReadinessResponse::Ready(epoch),
            ),
        );
        self.has_pending_screenshot_readiness_request.set(false);
    }

    /// If parsing has taken a long time and reflows are still waiting for the `load` event,
    /// start allowing them. See <https://github.com/servo/servo/pull/6028>.
    pub(crate) fn reflow_if_reflow_timer_expired(&self, cx: &mut JSContext) {
        // Only trigger a long parsing time reflow if we are in the first parse of `<body>`
        // and it started more than `INITIAL_REFLOW_DELAY` ago.
        if !matches!(
            self.layout_blocker.get(),
            LayoutBlocker::Parsing(instant) if instant + INITIAL_REFLOW_DELAY < Instant::now()
        ) {
            return;
        }
        self.allow_layout_if_necessary(cx, PerformReflow::Yes);
    }

    /// Block layout for this `Window` until parsing is done. If parsing takes a long time,
    /// we want to layout anyway, so schedule a moment in the future for when layouts are
    /// allowed even though parsing isn't finished and we havne't sent a load event.
    pub(crate) fn prevent_layout_until_load_event(&self) {
        // If we have already started parsing or have already fired a load event, then
        // don't delay the first layout any longer.
        if !matches!(self.layout_blocker.get(), LayoutBlocker::WaitingForParse) {
            return;
        }

        self.layout_blocker
            .set(LayoutBlocker::Parsing(Instant::now()));
    }

    /// Inform the [`Window`] that layout is allowed either because `load` has happened
    /// or because parsing the `<body>` took so long that we cannot wait any longer.
    pub(crate) fn allow_layout_if_necessary(
        &self,
        cx: &mut JSContext,
        force_reflow: PerformReflow,
    ) {
        if matches!(self.layout_blocker.get(), LayoutBlocker::NotBlocked) {
            return;
        }

        self.layout_blocker.set(LayoutBlocker::NotBlocked);

        // We do this immediately instead of scheduling a future task, because this can
        // happen if parsing is taking a very long time, which means that the
        // `ScriptThread` is busy doing the parsing and not doing layouts.
        //
        // TOOD(mrobinson): It's expected that this is necessary when in the process of
        // parsing, as we need to interrupt it to update contents, but why is this
        // necessary when parsing finishes? Not doing the synchronous update in that case
        // causes iframe tests to become flaky. It seems there's an issue with the timing of
        // iframe size updates.
        //
        // See <https://github.com/servo/servo/issues/14719>
        if force_reflow == PerformReflow::No {
            return;
        }
        let document = self.Document();
        if !document.is_render_blocked() && document.update_the_rendering(cx).0.needs_frame() {
            self.paint_api()
                .generate_frame(vec![self.webview_id().into()]);
        }
    }

    pub(crate) fn layout_blocked(&self) -> bool {
        self.layout_blocker.get().layout_blocked()
    }

    fn flush_ancestor_layouts_if_necessary(&self, cx: &mut JSContext) {
        let Some(parent_pipeline_id) = self.parent_info else {
            return;
        };
        let Some(parent_window) = ScriptThread::find_window(parent_pipeline_id) else {
            return;
        };
        // If we can't run layout we need to abort, otherwise we'd run into the same check but as an assert
        // later.
        if !parent_window.Document().is_safe_to_run_script_or_layout() {
            return;
        }
        // This avoids unneccessary (work and) flashes of unstyled content according to:
        // <https://github.com/mozilla-firefox/firefox/blob/446c6e609dbd7c355c2fb27209dfe4833211991f/dom/base/Document.cpp#L11827-L11851>
        if parent_window.Document().is_render_blocked() {
            return;
        }
        parent_window.flush_ancestor_layouts_if_necessary(cx);
        if parent_window
            .document_unrooted(cx.no_gc())
            .restyle_reason(cx.no_gc())
            .needs_restyle()
        {
            parent_window.reflow(
                cx,
                ReflowGoal::LayoutQuery(QueryMsg::FlushForUpdateTheRenderingQuery),
            );
        }
    }

    /// Trigger a reflow that is required by certain queries.
    pub(crate) fn layout_reflow(&self, cx: &mut JSContext, query_msg: QueryMsg) {
        self.reflow(cx, ReflowGoal::LayoutQuery(query_msg));
    }

    /// Trigger a reflow in preparation for subsequent queries that don't perform a reflow.
    pub(crate) fn reflow_for_non_flushing_update_the_rendering_queries(&self, cx: &mut JSContext) {
        self.reflow(
            cx,
            ReflowGoal::LayoutQuery(QueryMsg::FlushForUpdateTheRenderingQuery),
        );
    }

    pub(crate) fn resolved_font_style_query(
        &self,
        cx: &mut JSContext,
        node: &Node,
        value: String,
    ) -> Option<ServoArc<Font>> {
        self.layout_reflow(cx, QueryMsg::ResolvedFontStyleQuery);

        let document = self.Document();
        let animations = document.animation_manager().sets();
        self.layout.borrow().query_resolved_font_style(
            node.to_trusted_node_address(),
            &value,
            animations,
            document.current_animation_timeline_value(),
        )
    }

    /// Query the ancestor node that establishes the containing block for the given node.
    /// <https://drafts.csswg.org/css-position-3/#def-cb>
    #[expect(unsafe_code)]
    pub(crate) fn containing_block_node_query_without_reflow(
        &self,
        node: &Node,
    ) -> Option<DomRoot<Node>> {
        self.layout
            .borrow()
            .query_containing_block(node.to_trusted_node_address())
            .map(|address| unsafe { from_untrusted_node_address(address) })
    }

    /// Query whether a node is part of another node's containing block chain.
    /// <https://drafts.csswg.org/css-display/#containing-block-chain>
    pub(crate) fn is_containing_block_descendant_query_without_reflow(
        &self,
        possible_ancestor: &Node,
        possible_descendant: &Node,
    ) -> bool {
        self.layout.borrow().query_containing_block_is_descendant(
            possible_ancestor.to_trusted_node_address(),
            possible_descendant.to_trusted_node_address(),
        )
    }

    /// Query the used padding values for the given node, but do not force a reflow.
    /// This is used for things like `ResizeObserver` which should observe the value
    /// from the most recent reflow, but do not need it to reflect the current state of
    /// the DOM / style.
    pub(crate) fn padding_query_without_reflow(&self, node: &Node) -> Option<PhysicalSides<Au>> {
        let layout = self.layout.borrow();
        layout.query_padding(node.to_trusted_node_address())
    }

    /// Do the same kind of query as `Self::box_area_query`, but do not force a reflow.
    /// This is used for things like `IntersectionObserver` which should observe the value
    /// from the most recent reflow, but do not need it to reflect the current state of
    /// the DOM / style.
    pub(crate) fn box_area_query_without_reflow(
        &self,
        node: &Node,
        area: BoxAreaType,
        exclude_transform_and_inline: bool,
    ) -> Option<Rect<Au, CSSPixel>> {
        let layout = self.layout.borrow();
        layout.ensure_stacking_context_tree(self.viewport_details.get());
        layout.query_box_area(
            node.to_trusted_node_address(),
            area,
            exclude_transform_and_inline,
        )
    }

    pub(crate) fn box_area_query(
        &self,
        cx: &mut JSContext,
        node: &Node,
        area: BoxAreaType,
        exclude_transform_and_inline: bool,
    ) -> Option<Rect<Au, CSSPixel>> {
        self.layout_reflow(cx, QueryMsg::BoxArea);
        self.box_area_query_without_reflow(node, area, exclude_transform_and_inline)
    }

    pub(crate) fn box_areas_query(
        &self,
        cx: &mut JSContext,
        node: &Node,
        area: BoxAreaType,
    ) -> CSSPixelRectVec {
        self.layout_reflow(cx, QueryMsg::BoxAreas);
        self.layout
            .borrow()
            .query_box_areas(node.to_trusted_node_address(), area)
    }

    pub(crate) fn client_rect_query(&self, cx: &mut JSContext, node: &Node) -> Rect<i32, CSSPixel> {
        self.layout_reflow(cx, QueryMsg::ClientRectQuery);
        self.layout
            .borrow()
            .query_client_rect(node.to_trusted_node_address())
    }

    pub(crate) fn current_css_zoom_query(&self, cx: &mut JSContext, node: &Node) -> f32 {
        self.layout_reflow(cx, QueryMsg::CurrentCSSZoomQuery);
        self.layout
            .borrow()
            .query_current_css_zoom(node.to_trusted_node_address())
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-document-2>
    pub(crate) fn document_unrooted<'a>(&self, no_gc: &'a NoGC) -> UnrootedDom<'a, Document> {
        self.document
            .get_unrooted(no_gc)
            .expect("Document accessed before initialization.")
    }

    /// Find the scroll area of the given node, if it is not None. If the node
    /// is None, find the scroll area of the viewport.
    pub(crate) fn scrolling_area_query(
        &self,
        cx: &mut JSContext,
        node: Option<&Node>,
    ) -> Rect<i32, CSSPixel> {
        self.layout_reflow(cx, QueryMsg::ScrollingAreaOrOffsetQuery);
        self.layout
            .borrow()
            .query_scrolling_area(node.map(Node::to_trusted_node_address))
    }

    pub(crate) fn scroll_offset_query(
        &self,
        cx: &mut JSContext,
        node: &Node,
    ) -> Vector2D<f32, LayoutPixel> {
        let external_scroll_id = ExternalScrollId(
            combine_id_with_fragment_type(node.to_opaque().id(), FragmentType::FragmentBody),
            self.pipeline_id().into(),
        );
        self.scroll_offset_query_with_external_scroll_id(cx, external_scroll_id)
    }

    fn scroll_offset_query_with_external_scroll_id(
        &self,
        cx: &mut JSContext,
        external_scroll_id: ExternalScrollId,
    ) -> Vector2D<f32, LayoutPixel> {
        self.layout_reflow(cx, QueryMsg::ScrollingAreaOrOffsetQuery);
        self.scroll_offset_query_with_external_scroll_id_no_reflow(external_scroll_id)
    }

    fn scroll_offset_query_with_external_scroll_id_no_reflow(
        &self,
        external_scroll_id: ExternalScrollId,
    ) -> Vector2D<f32, LayoutPixel> {
        self.layout
            .borrow()
            .scroll_offset(external_scroll_id)
            .unwrap_or_default()
    }

    /// <https://drafts.csswg.org/cssom-view/#scroll-an-element>
    // TODO(stevennovaryo): Need to update the scroll API to follow the spec since it is quite outdated.
    pub(crate) fn scroll_an_element(
        &self,
        cx: &mut JSContext,
        element: &Element,
        x: f32,
        y: f32,
        behavior: ScrollBehavior,
    ) {
        let scroll_id = ExternalScrollId(
            combine_id_with_fragment_type(
                element.upcast::<Node>().to_opaque().id(),
                FragmentType::FragmentBody,
            ),
            self.pipeline_id().into(),
        );

        // Step 6.
        // > Perform a scroll of box to position, element as the associated element and behavior as
        // > the scroll behavior.
        self.perform_a_scroll(cx, x, y, scroll_id, behavior, Some(element));
    }

    pub(crate) fn resolved_style_query(
        &self,
        cx: &mut JSContext,
        element: TrustedNodeAddress,
        pseudo: Option<PseudoElement>,
        property: PropertyId,
    ) -> DOMString {
        self.layout_reflow(cx, QueryMsg::ResolvedStyleQuery(property.clone()));

        let document = self.Document();
        let animations = document.animation_manager().sets();
        DOMString::from(self.layout.borrow().query_resolved_style(
            element,
            pseudo,
            property,
            animations,
            document.current_animation_timeline_value(),
        ))
    }

    pub(crate) fn accesskit_node_query(
        &self,
        cx: &mut JSContext,
        element: TrustedNodeAddress,
    ) -> Option<accesskit::Node> {
        debug_assert!(pref!(accessibility_enabled));
        self.layout().set_accessibility_active(true, None);
        self.layout_reflow(cx, QueryMsg::AccessKitNodeQuery);
        self.layout().query_accesskit_node(element)
    }

    /// If the given |browsing_context_id| refers to an `<iframe>` that is an element
    /// in this [`Window`] and that `<iframe>` has been laid out, return its size.
    /// Otherwise, return `None`.
    pub(crate) fn get_iframe_viewport_details_if_known(
        &self,
        cx: &mut JSContext,
        browsing_context_id: BrowsingContextId,
    ) -> Option<ViewportDetails> {
        // Reflow might fail, but do a best effort to return the right size.
        self.layout_reflow(cx, QueryMsg::InnerWindowDimensionsQuery);
        self.Document()
            .iframes()
            .viewport_details(browsing_context_id)
    }

    #[expect(unsafe_code)]
    pub(crate) fn offset_parent_query(
        &self,
        cx: &mut JSContext,
        node: &Node,
    ) -> (Option<DomRoot<Element>>, Rect<Au, CSSPixel>) {
        self.layout_reflow(cx, QueryMsg::OffsetParentQuery);
        let response = self
            .layout
            .borrow()
            .query_offset_parent(node.to_trusted_node_address());
        let element = response.node_address.and_then(|parent_node_address| {
            let node = unsafe { from_untrusted_node_address(parent_node_address) };
            DomRoot::downcast(node)
        });
        (element, response.rect)
    }

    pub(crate) fn scroll_container_query(
        &self,
        cx: &mut JSContext,
        node: Option<&Node>,
        flags: ScrollContainerQueryFlags,
    ) -> Option<ScrollContainerResponse> {
        self.layout_reflow(cx, QueryMsg::ScrollParentQuery);
        self.layout
            .borrow()
            .query_scroll_container(node.map(Node::to_trusted_node_address), flags)
    }

    #[expect(unsafe_code)]
    pub(crate) fn scrolling_box_query(
        &self,
        cx: &mut JSContext,
        node: Option<&Node>,
        flags: ScrollContainerQueryFlags,
    ) -> Option<ScrollingBox> {
        self.scroll_container_query(cx, node, flags)
            .and_then(|response| {
                Some(match response {
                    ScrollContainerResponse::Viewport(overflow, writing_mode) => (
                        ScrollingBoxSource::Viewport(self.Document()),
                        overflow,
                        writing_mode,
                    ),
                    ScrollContainerResponse::Element(
                        parent_node_address,
                        overflow,
                        writing_mode,
                    ) => {
                        let node = unsafe { from_untrusted_node_address(parent_node_address) };
                        (
                            ScrollingBoxSource::Element(DomRoot::downcast(node)?),
                            overflow,
                            writing_mode,
                        )
                    },
                })
            })
            .map(|(source, overflow, writing_mode)| {
                ScrollingBox::new(source, overflow, writing_mode)
            })
    }

    #[expect(unsafe_code)]
    pub(crate) fn text_index_query_on_node_for_event(
        &self,
        cx: &mut JSContext,
        node: &Node,
        point_in_viewport: Point2D<Au, CSSPixel>,
    ) -> Option<(DomRoot<Node>, Utf32CodeUnits)> {
        self.layout_reflow(cx, QueryMsg::TextIndexOrSegmentQuery);
        let result = self
            .layout
            .borrow()
            .query_text_index(node.to_trusted_node_address(), point_in_viewport)?;
        let node = unsafe { from_untrusted_node_address(result.0.into()) };
        Some((node, result.1))
    }

    /// For the given `CharacterData` node and UTF-32 text offset in that node, find
    /// the text segment with the given granularity within its containing inline
    /// formatting context. This returns `None` when the node isn't a `CharacterData`
    /// or the segment otherwise cannot be found.
    #[expect(unsafe_code)]
    pub(crate) fn query_text_segment(
        &self,
        cx: &mut JSContext,
        node: &Node,
        offset: Utf32CodeUnitsOrNodeOffset,
        granularity: SegmentGranularity,
    ) -> Option<(RootedSelectionBoundary, RootedSelectionBoundary)> {
        self.layout_reflow(cx, QueryMsg::TextIndexOrSegmentQuery);
        let ((start_node, start_offset), (end_node, end_offset)) = self
            .layout()
            .query_text_segment(node.to_trusted_node_address(), offset, granularity)?;
        let start = RootedSelectionBoundary::new_with_utf32_offset(
            unsafe { from_untrusted_node_address(start_node.into()) },
            start_offset,
        );
        let end = RootedSelectionBoundary::new_with_utf32_offset(
            unsafe { from_untrusted_node_address(end_node.into()) },
            end_offset,
        );
        Some((start, end))
    }

    pub(crate) fn elements_from_point_query(
        &self,
        cx: &mut JSContext,
        flags: HitTestFlags,
        point: LayoutPoint,
    ) -> layout_api::HitTestResult {
        self.layout_reflow(cx, QueryMsg::ElementsFromPoint);
        self.layout().hit_test(flags, point)
    }

    pub(crate) fn query_effective_overflow(
        &self,
        cx: &mut JSContext,
        node: &Node,
    ) -> Option<AxesOverflow> {
        self.layout_reflow(cx, QueryMsg::EffectiveOverflow);
        self.query_effective_overflow_without_reflow(node)
    }

    pub(crate) fn query_effective_overflow_without_reflow(
        &self,
        node: &Node,
    ) -> Option<AxesOverflow> {
        self.layout
            .borrow()
            .query_effective_overflow(node.to_trusted_node_address())
    }

    pub(crate) fn hit_test_from_input_event(
        &self,
        cx: &mut JSContext,
        flags: HitTestFlags,
        input_event: &ConstellationInputEvent,
    ) -> Option<HitTestResult> {
        self.hit_test_from_point_in_viewport(
            cx,
            flags,
            input_event.hit_test_result.as_ref()?.point_in_viewport,
        )
    }

    #[expect(unsafe_code)]
    pub(crate) fn hit_test_from_point_in_viewport(
        &self,
        cx: &mut JSContext,
        flags: HitTestFlags,
        point_in_frame: Point2D<f32, CSSPixel>,
    ) -> Option<HitTestResult> {
        let result = self.elements_from_point_query(cx, flags, point_in_frame.cast_unit());
        let item = result.items.into_iter().next()?;

        let point_relative_to_initial_containing_block =
            point_in_frame + self.scroll_offset(cx).cast_unit();

        // SAFETY: This is safe because `Window::query_elements_from_point` has ensured that
        // layout has run and any OpaqueNodes that no longer refer to real nodes are gone.
        let from_opaque_node = |node: OpaqueNode| {
            let address = UntrustedNodeAddress(node.0 as *const c_void);
            unsafe { from_untrusted_node_address(address) }
        };
        let node = from_opaque_node(item.node);
        Some(HitTestResult {
            node,
            dom_position_for_selection: result.dom_position_for_selection.map(|(node, offset)| {
                RootedSelectionBoundary::new_with_utf32_offset(from_opaque_node(node), offset)
            }),
            named_cursor: item.named_cursor,
            custom_cursors: item.custom_cursors,
            point_in_node: item.point_in_target,
            point_in_frame,
            point_relative_to_initial_containing_block,
        })
    }

    pub(crate) fn init_window_proxy(&self, window_proxy: &WindowProxy) {
        assert!(
            self.window_proxy
                .get()
                .is_none_or(|current_proxy| &*current_proxy as *const WindowProxy == window_proxy)
        );
        self.window_proxy.set(Some(window_proxy));
    }

    pub(crate) fn init_document(&self, document: &Document) {
        assert!(
            self.document
                .get()
                .is_none_or(|document| document.is_initial_about_blank())
        );
        assert!(document.window() == self);
        self.document.set(Some(document));
        self.update_jsprincipals_from_document(document);
        self.layout_mut().set_quirks_mode(document.quirks_mode());
    }

    /// The `JSPrincipals` object inside a [`Window`] stores a mutable origin used for
    /// same-origin checks within SpiderMonkey. When the entire origin of a [`Window`]'s
    /// [`Document`] object is replaced or the [`Document`] object itself is replaced with a
    /// [`Document`] with a different origin, the `JSPrincipals` stored inside the [`Window`]
    /// also needs to change. This ensures that same origin checks are done against the correct
    /// origin.
    #[expect(unsafe_code)]
    pub(crate) fn update_jsprincipals_from_document(&self, document: &Document) {
        let realm = unsafe { GetObjectRealmOrNull(self.reflector().get_jsobject().get()) };
        let new_principals = ServoJSPrincipals::new::<crate::DomTypeHolder>(&document.origin());
        unsafe { SetRealmPrincipals(realm, new_principals.as_raw()) };
    }

    pub(crate) fn load_data_for_document(
        &self,
        url: ServoUrl,
        pipeline_id: PipelineId,
    ) -> LoadData {
        let source_document = self.Document();
        let secure_context = if self.is_top_level() {
            None
        } else {
            Some(self.IsSecureContext())
        };

        let upgrade_insecure_navigations_set = self
            .as_global_scope()
            .upgrade_insecure_navigations_set()
            .clone();

        LoadData::new(
            LoadOrigin::Script(self.origin().snapshot()),
            url,
            source_document.about_base_url(),
            Some(pipeline_id),
            Referrer::ReferrerUrl(source_document.url()),
            source_document.get_referrer_policy(),
            secure_context,
            Some(source_document.insecure_requests_policy()),
            upgrade_insecure_navigations_set,
            source_document.has_trustworthy_ancestor_origin(),
            source_document.creation_sandboxing_flag_set_considering_parent_iframe(),
        )
    }

    /// Handle a potential change to the [`ViewportDetails`] of this [`Window`],
    /// triggering a reflow if any change occurred.
    pub(crate) fn set_viewport_details(&self, viewport_details: ViewportDetails) {
        let viewport_size_changed = self.viewport_details.get().size != viewport_details.size;
        self.viewport_details.set(viewport_details);
        if !self.layout_mut().set_viewport_details(viewport_details) {
            return;
        }
        let document = self.Document();
        document.add_restyle_reason(RestyleReason::ViewportChanged);
        if viewport_size_changed && document.accessibility_active() {
            document
                .accessibility_data_mut()
                .add_pending_accessibility_damage_for_node(
                    document.upcast(),
                    AccessibilityDamage::Layout,
                );
        }
    }

    pub(crate) fn viewport_details(&self) -> ViewportDetails {
        self.viewport_details.get()
    }

    pub(crate) fn get_or_init_visual_viewport(
        &self,
        cx: &mut JSContext,
    ) -> DomRoot<VisualViewport> {
        self.visual_viewport.or_init(|| {
            VisualViewport::new_from_layout_viewport(cx, self, self.viewport_details().size)
        })
    }

    /// Update the [`VisualViewport`] of this [`Window`] if necessary and note the changes to be processed in the event loop.
    pub(crate) fn maybe_update_visual_viewport(
        &self,
        cx: &mut JSContext,
        pinch_zoom_infos: PinchZoomInfos,
    ) {
        // We doesn't need to do anything if the following condition is fulfilled. Since there are no JS listener
        // to fire and we could reconstruct visual viewport from layout viewport in case JS access it.
        if pinch_zoom_infos.rect == Rect::from_size(self.viewport_details().size) &&
            self.visual_viewport.get().is_none()
        {
            return;
        }

        let visual_viewport = self.get_or_init_visual_viewport(cx);
        let changes = visual_viewport.update_from_pinch_zoom_infos(pinch_zoom_infos);

        if changes.intersects(VisualViewportChanges::DimensionChanged) {
            self.has_changed_visual_viewport_dimension.set(true);
        }
        if changes.intersects(VisualViewportChanges::OffsetChanged) {
            visual_viewport.handle_scroll_event();
        }
    }

    pub(crate) fn webview_theme(&self) -> Theme {
        self.webview_state.theme.get()
    }

    pub(crate) fn refresh_theme(&self) {
        // The theme is chosen in this order of precedence:
        //  1. The devtools theme override
        //  2. The Document theme
        //  3. The theme set on the WebView
        let document = self.Document();
        let new_theme = document
            .theme_override()
            .or(document.theme())
            .unwrap_or(self.webview_theme());
        if !self.layout_mut().set_theme(new_theme) {
            return;
        }
        document.add_restyle_reason(RestyleReason::ThemeChanged);
        // The change in `prefers-color-scheme` may flip `MediaQueryList`
        // results so we flag the next "update the rendering" turn to re-evaluate them.
        self.pending_media_query_evaluation.set(true);
    }

    /// Returns true and clears the flag if a media-feature change has
    /// occurred since the last call.
    pub(crate) fn take_pending_media_query_evaluation(&self) -> bool {
        self.pending_media_query_evaluation.replace(false)
    }

    pub(crate) fn has_pending_media_query_evaluation(&self) -> bool {
        self.pending_media_query_evaluation.get()
    }

    pub(crate) fn get_url(&self) -> ServoUrl {
        self.Document().url()
    }

    pub(crate) fn windowproxy_handler(&self) -> &'static WindowProxyHandler {
        self.dom_static.windowproxy_handler
    }

    pub(crate) fn add_resize_event(&self, event: ViewportDetails, event_type: WindowSizeType) {
        if self.viewport_details() == event {
            return;
        }

        // Apply the new viewport, since the new size needs to be observable immediately.
        self.set_viewport_details(event);

        // Whenever we receive a new resize event we forget about all the ones that came before
        // it, to avoid unnecessary relayouts
        *self.unhandled_resize_event.borrow_mut() = Some((event, event_type))
    }

    pub(crate) fn take_unhandled_resize_event(&self) -> Option<(ViewportDetails, WindowSizeType)> {
        self.unhandled_resize_event.borrow_mut().take()
    }

    /// Whether or not this [`Window`] has any resize events that have not been processed.
    pub(crate) fn has_unhandled_resize_event(&self) -> bool {
        self.unhandled_resize_event.borrow().is_some()
    }

    pub(crate) fn suspend(&self, cx: &mut JSContext) {
        // Suspend timer events.
        self.as_global_scope().suspend();

        // Set the window proxy to be a cross-origin window.
        if self.window_proxy().currently_active() == Some(self.global().pipeline_id()) {
            self.window_proxy().unset_currently_active(cx);
        }

        // A hint to the JS runtime that now would be a good time to
        // GC any unreachable objects generated by user script,
        // or unattached DOM nodes. Attached DOM nodes can't be GCd yet,
        // as the document might be reactivated later.
        self.maybe_gc(cx);
    }

    pub(crate) fn resume(&self, cx: &mut JSContext) {
        // Resume timer events.
        self.as_global_scope().resume();

        // Set the window proxy to be this object.
        self.window_proxy().set_currently_active(cx, self);

        // Push the document title to `Paint` since we are
        // activating this document due to a navigation.
        self.Document().title_changed();
    }

    pub(crate) fn is_alive(&self) -> bool {
        self.current_state.get() == WindowState::Alive
    }

    /// <https://html.spec.whatwg.org/multipage/#top-level-browsing-context>
    pub(crate) fn is_top_level(&self) -> bool {
        self.parent_info.is_none()
    }

    /// Layout viewport part of:
    /// <https://drafts.csswg.org/cssom-view/#document-run-the-resize-steps>
    ///
    /// Handle the pending viewport resize.
    fn run_resize_steps_for_layout_viewport(&self, cx: &mut JSContext) -> bool {
        let Some((new_size, size_type)) = self.take_unhandled_resize_event() else {
            return false;
        };

        // The viewport was already updated in `add_resize_event`, so these steps
        // only fire the event, and only if the viewport differs from the last one.
        let current_viewport = self.viewport_details();
        if current_viewport == self.viewport_details_at_last_resize_steps.get() {
            return false;
        }
        self.viewport_details_at_last_resize_steps
            .set(current_viewport);

        debug!(
            "Running resize steps for pipeline {:?} with viewport {new_size:?}",
            self.pipeline_id(),
        );

        // http://dev.w3.org/csswg/cssom-view/#resizing-viewports
        if size_type == WindowSizeType::Resize {
            let mut realm = enter_auto_realm(cx, self);
            let cx = &mut realm.current_realm();
            let uievent = UIEvent::new(
                cx,
                self,
                atom!("resize"),
                EventBubbles::DoesNotBubble,
                EventCancelable::NotCancelable,
                Some(self),
                0i32,
                0u32,
            );
            uievent.upcast::<Event>().fire(cx, self.upcast());
        }

        true
    }

    /// An implementation of:
    /// <https://drafts.csswg.org/cssom-view/#document-run-the-resize-steps>
    ///
    /// Returns true if there were any pending viewport resize events.
    pub(crate) fn run_the_resize_steps(&self, cx: &mut JSContext) -> bool {
        let layout_viewport_resized = self.run_resize_steps_for_layout_viewport(cx);

        if self.has_changed_visual_viewport_dimension.get() {
            let visual_viewport = self.get_or_init_visual_viewport(cx);

            let uievent = UIEvent::new(
                cx,
                self,
                atom!("resize"),
                EventBubbles::DoesNotBubble,
                EventCancelable::NotCancelable,
                Some(self),
                0i32,
                0u32,
            );
            uievent.upcast::<Event>().fire(cx, visual_viewport.upcast());

            self.has_changed_visual_viewport_dimension.set(false);
        }

        layout_viewport_resized
    }

    /// Evaluate media query lists and report changes
    /// <https://drafts.csswg.org/cssom-view/#evaluate-media-queries-and-report-changes>
    pub(crate) fn evaluate_media_queries_and_report_changes(&self, cx: &mut JSContext) {
        let mut realm = enter_auto_realm(cx, self);
        let cx = &mut realm.current_realm();
        rooted_vec!(let mut mql_list);

        self.media_query_lists.for_each(|mql| {
            if let MediaQueryListMatchState::Changed = mql.evaluate_changes() {
                // Recording list of changed Media Queries
                mql_list.push(Dom::from_ref(&*mql));
            }
        });
        // Sending change events for all changed Media Queries
        for mql in mql_list.iter() {
            let event = MediaQueryListEvent::new(
                cx,
                &mql.global(),
                atom!("change"),
                false,
                false,
                mql.Media(),
                mql.Matches(),
            );
            event
                .upcast::<Event>()
                .fire(cx, mql.upcast::<EventTarget>());
        }
    }

    /// Set whether to use less resources by running timers at a heavily limited rate.
    pub(crate) fn set_throttled(&self, throttled: bool) {
        self.throttled.set(throttled);
        if throttled {
            self.as_global_scope().slow_down_timers();
        } else {
            self.as_global_scope().speed_up_timers();
        }
    }

    pub(crate) fn throttled(&self) -> bool {
        self.throttled.get()
    }

    pub(crate) fn local_script_source(&self) -> &Option<String> {
        &self.local_script_source_override
    }

    pub(crate) fn set_navigation_start(&self) {
        self.navigation_start.set(CrossProcessInstant::now());
    }

    pub(crate) fn navigation_start(&self) -> CrossProcessInstant {
        self.navigation_start.get()
    }

    pub(crate) fn set_last_activation_timestamp(&self, time: UserActivationTimestamp) {
        self.last_activation_timestamp.set(time);
    }

    pub(crate) fn set_last_history_action_activation_timestamp(
        &self,
        time: UserActivationTimestamp,
    ) {
        self.last_history_action_activation_timestamp.set(time);
    }

    pub(crate) fn send_to_embedder(&self, msg: EmbedderMsg) {
        self.as_global_scope()
            .script_to_embedder_chan()
            .send(msg)
            .unwrap();
    }

    pub(crate) fn send_to_constellation(&self, msg: ScriptToConstellationMessage) {
        self.as_global_scope()
            .script_to_constellation_chan()
            .send(msg)
            .unwrap();
    }

    #[cfg(feature = "webxr")]
    pub(crate) fn in_immersive_xr_session(&self) -> bool {
        self.navigator
            .get()
            .as_ref()
            .and_then(|nav| nav.xr())
            .is_some_and(|xr| xr.pending_or_active_session())
    }

    #[cfg(all(feature = "webgl", not(feature = "webxr")))]
    pub(crate) fn in_immersive_xr_session(&self) -> bool {
        false
    }

    /// Adds and removes entries from `document.fonts` as needed after a reflow.
    fn handle_new_or_removed_web_fonts_post_reflow(
        &self,
        cx: &mut JSContext,
        changed_web_fonts: WebFontSetDifference,
    ) {
        if changed_web_fonts.is_empty() {
            return;
        }

        let document = self.Document();
        let fonts = document.Fonts(cx);
        if !changed_web_fonts.removed_font_faces.is_empty() {
            fonts.notify_font_face_rules_removed(cx, &changed_web_fonts.removed_font_faces);
        }

        if !changed_web_fonts.removed_font_faces.is_empty() ||
            changed_web_fonts.cascade_index_of_any_rule_changed
        {
            // TODO: This should only dirty nodes that are rendered using any of the removed
            // web fonts!
            document.dirty_all_nodes(cx.no_gc());
        }

        // Adding each `FontFace` switches the set to loading if needed.
        for new_web_font in changed_web_fonts.added_font_faces {
            if let Some(font_face) = FontFace::new_for_web_font(cx, self.upcast(), new_web_font) {
                fonts.add_css_connected_font_face(cx, &font_face);
            }
        }
    }

    /// Resolve the LCP candidate OpaqueNode to a DOM Element and store it on the document.
    #[expect(unsafe_code)]
    fn process_lcp_candidate_post_reflow(&self, candidate: LCPCandidate, document: &Document) {
        let element = candidate.node.and_then(|node| {
            let node_address = UntrustedNodeAddress(node.id() as *const c_void);
            let node = unsafe { from_untrusted_node_address(node_address) };
            DomRoot::downcast::<Element>(node)
        });
        document.store_lcp_candidate(candidate, element.as_deref());
    }

    /// Resolve each Container Timing record's [`OpaqueNode`]s to DOM elements and park
    /// the record on the document, keyed by its ID, until paint reports the time the
    /// frame carrying it was composited.
    ///
    /// <https://wicg.github.io/container-timing/>
    #[expect(unsafe_code)]
    fn process_container_timing_records_post_reflow(
        &self,
        records: Vec<ContainerTimingRecord>,
        document: &Document,
    ) {
        // Safety: these are nodes layout saw during the display list build for this same
        // reflow, so they are still live. Same reasoning as
        // `process_lcp_candidate_post_reflow` above.
        let resolve = |node: OpaqueNode| unsafe {
            let node_address = UntrustedNodeAddress(node.id() as *const c_void);
            DomRoot::downcast::<Element>(from_untrusted_node_address(node_address))
        };

        for record in records {
            let Some(root_element) = resolve(record.root_element) else {
                continue;
            };
            // Layout only knows that this element was a container root when its boxes were
            // built. Read the identifier now, and skip the record if the attribute has
            // since been removed.
            let Some(identifier) =
                root_element.get_attribute_string_value(&LocalName::from("containertiming"))
            else {
                continue;
            };
            let last_painted_element = record.last_painted_element.and_then(resolve);
            document.store_container_timing_record(
                record,
                identifier,
                &root_element,
                last_painted_element.as_deref(),
            );
        }
    }

    #[expect(unsafe_code)]
    fn handle_pending_images_post_reflow(
        &self,
        cx: &mut JSContext,
        pending_images: Vec<PendingImage>,
        pending_rasterization_images: Vec<PendingRasterizationImage>,
        pending_svg_element_for_serialization: Vec<UntrustedNodeAddress>,
    ) {
        let pipeline_id = self.pipeline_id();
        let image_cache = self.image_cache();
        for image in pending_images {
            let id = image.id;
            let node = unsafe { from_untrusted_node_address(image.node) };

            if let PendingImageState::Unrequested(ref url) = image.state {
                fetch_image_for_layout(
                    url.clone(),
                    &node,
                    id,
                    image.is_internal_request,
                    image_cache.clone(),
                );
            }

            let mut images = self.pending_layout_images.borrow_mut();
            if !images.contains_key(&id) {
                let trusted_node = Trusted::new(&*node);
                self.register_image_cache_listener(id, move |response, cx| {
                    trusted_node
                        .root()
                        .owner_window()
                        .pending_layout_image_notification(cx.no_gc(), response);
                });
            }

            let nodes = images.entry(id).or_default();
            if !nodes.iter().any(|n| *n.node == *node) {
                nodes.push(PendingLayoutImageAncillaryData {
                    node: Dom::from_ref(&*node),
                    destination: image.destination,
                });
            }
        }

        for image in pending_rasterization_images {
            let node = unsafe { from_untrusted_node_address(image.node) };

            let mut images = self.pending_images_for_rasterization.borrow_mut();
            if !images.contains_key(&(image.id, image.size)) {
                let image_cache_sender = self.image_cache_sender.clone();
                image_cache.add_rasterization_complete_listener(
                    pipeline_id,
                    image.id,
                    image.size,
                    Box::new(move |response| {
                        let _ = image_cache_sender.send(response);
                    }),
                );
            }

            let nodes = images.entry((image.id, image.size)).or_default();
            if !nodes.iter().any(|n| **n == *node) {
                nodes.push(Dom::from_ref(&*node));
            }
        }

        for node in pending_svg_element_for_serialization.into_iter() {
            let node = unsafe { from_untrusted_node_address(node) };
            let svg = node.downcast::<SVGSVGElement>().unwrap();
            svg.serialize_and_cache_subtree(cx);
            node.dirty(cx.no_gc(), NodeDamage::Other);
        }
    }

    #[expect(unsafe_code)]
    fn handle_accessibility_actions(
        &self,
        actions: Vec<AccessibilityActionRequest>,
        cx: &mut JSContext,
    ) {
        for action_request in actions {
            let target_opaque = action_request.target;
            let target = unsafe { from_untrusted_node_address(target_opaque.into()) };
            match action_request.action {
                Action::Click => {
                    target.fire_synthetic_pointer_event_not_trusted(cx, atom!("click"));
                },
                Action::Focus => {
                    let Some(document) = self.document.get() else {
                        continue;
                    };
                    let kind = target
                        .downcast::<Element>()
                        .map(|element| Element::focusable_area_kind(element, cx))
                        .unwrap_or_default();
                    if kind == FocusableAreaKind::empty() {
                        // Don't attempt to focus an unfocusable node.
                        continue;
                    }
                    rooted!(&in(cx) let focusable_area = FocusableArea::Node {
                        node: target.as_traced(),
                        kind,
                    });
                    document
                        .focus_handler()
                        .focus(cx, &focusable_area, FocusTrigger::Click)
                },
                Action::ScrollIntoView => {
                    let Some(element) = target.downcast::<Element>() else {
                        continue;
                    };
                    element.scroll_into_view_with_options(
                        cx,
                        ScrollBehavior::Auto,
                        ScrollAxisState::new_always_scroll_position(ScrollLogicalPosition::Start),
                        ScrollAxisState::new_always_scroll_position(ScrollLogicalPosition::Nearest),
                        None,
                        None,
                    );
                },
                _ => {},
            }
        }
    }

    /// <https://html.spec.whatwg.org/multipage/#sticky-activation>
    pub(crate) fn has_sticky_activation(&self) -> bool {
        // > When the current high resolution time given W is greater than or equal to the last activation timestamp in W, W is said to have sticky activation.
        UserActivationTimestamp::TimeStamp(CrossProcessInstant::now()) >=
            self.last_activation_timestamp.get()
    }

    /// <https://html.spec.whatwg.org/multipage/#history-action-activation>
    pub(crate) fn has_history_action_activation(&self) -> bool {
        // > When the last history-action activation timestamp of W
        // > is not equal to the last activation timestamp of W,
        // > then W is said to have history-action activation.
        self.last_history_action_activation_timestamp.get() != self.last_activation_timestamp.get()
    }

    /// <https://html.spec.whatwg.org/multipage/#transient-activation>
    pub(crate) fn has_transient_activation(&self) -> bool {
        // > When the current high resolution time given W is greater than or equal to the last activation timestamp in W, and less than the last activation
        // > timestamp in W plus the transient activation duration, then W is said to have transient activation.
        let current_time = CrossProcessInstant::now();
        UserActivationTimestamp::TimeStamp(current_time) >= self.last_activation_timestamp.get() &&
            UserActivationTimestamp::TimeStamp(current_time) <
                self.last_activation_timestamp.get() +
                    pref!(dom_transient_activation_duration_ms)
    }

    pub(crate) fn consume_last_activation_timestamp(&self) {
        if self.last_activation_timestamp.get() != UserActivationTimestamp::PositiveInfinity {
            self.set_last_activation_timestamp(UserActivationTimestamp::NegativeInfinity);
        }
    }

    /// <https://html.spec.whatwg.org/multipage/#consume-user-activation>
    pub(crate) fn consume_user_activation(&self) {
        // Step 1.
        // > If W's navigable is null, then return.
        if self.undiscarded_window_proxy().is_none() {
            return;
        }

        // Step 2.
        // > Let top be W's navigable's top-level traversable.
        // TODO: This wouldn't work if top level document is in another ScriptThread.
        let Some(top_level_document) = self.top_level_document_if_local() else {
            return;
        };

        // Step 3.
        // > Let navigables be the inclusive descendant navigables of top's active document.
        // Step 4.
        // > Let windows be the list of Window objects constructed by taking the active window of each item in navigables.
        // Step 5.
        // > For each window in windows, if window's last activation timestamp is not positive infinity, then set window's last activation timestamp to negative infinity.
        // TODO: this would not work for disimilar origin descendant, since we doesn't store the document in this script thread.
        top_level_document
            .window()
            .consume_last_activation_timestamp();
        for document in LocalDescendantNavigablesIterator::new(&top_level_document) {
            document.window().consume_last_activation_timestamp();
        }
    }

    /// <https://html.spec.whatwg.org/multipage/#consume-history-action-user-activation>
    pub(crate) fn consume_history_action_user_activation(&self) {
        // Step 1. If W's navigable is null, then return.
        if self.undiscarded_window_proxy().is_none() {
            return;
        }

        // Step 2. Let top be W's navigable's top-level traversable.
        // TODO: This wouldn't work if top level document is in another ScriptThread.
        let Some(top_level_document) = self.top_level_document_if_local() else {
            return;
        };

        // Step 3. Let navigables be the inclusive descendant navigables of top's active document.
        // Step 4. Let windows be the list of Window objects constructed by taking the active window
        // of each item in navigables.
        // Step 5. For each window in windows, set window's last history-action activation timestamp
        // to window's last activation timestamp.
        // TODO: this would not work for disimilar origin descendant, since we doesn't store the document in this script thread.
        top_level_document
            .window()
            .set_last_history_action_activation_timestamp(
                top_level_document.window().last_activation_timestamp.get(),
            );
        for document in LocalDescendantNavigablesIterator::new(&top_level_document) {
            document
                .window()
                .set_last_history_action_activation_timestamp(
                    document.window().last_activation_timestamp.get(),
                );
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        cx: &mut JSContext,
        webview_state: Rc<WebViewState>,
        runtime: Rc<Runtime>,
        script_chan: Sender<MainThreadScriptMsg>,
        layout: Box<dyn Layout>,
        image_cache_sender: Sender<ImageCacheResponseMessage>,
        resource_threads: ResourceThreads,
        storage_threads: StorageThreads,
        #[cfg(feature = "bluetooth")] bluetooth_thread: GenericSender<BluetoothRequest>,
        mem_profiler_chan: MemProfilerChan,
        time_profiler_chan: TimeProfilerChan,
        #[cfg(feature = "devtools")] devtools_chan: Option<
            GenericCallback<devtools_traits::ScriptToDevtoolsControlMsg>,
        >,
        script_to_constellation_sender: ScriptToConstellationSender,
        embedder_chan: ScriptToEmbedderChan,
        control_chan: GenericSender<ScriptThreadMessage>,
        pipeline_id: PipelineId,
        parent_info: Option<PipelineId>,
        viewport_details: ViewportDetails,
        origin: MutableOrigin,
        creation_url: ServoUrl,
        top_level_creation_url: ServoUrl,
        navigation_start: CrossProcessInstant,
        #[cfg(feature = "webgl")] webgl_chan: Option<WebGLChan>,
        #[cfg(feature = "webxr")] webxr_registry: Option<webxr_api::Registry>,
        paint_api: CrossProcessPaintApi,
        unminify_js: bool,
        unminify_css: bool,
        local_script_source: Option<String>,
        user_scripts: Rc<Vec<UserScript>>,
        player_context: WindowGLContext,
        #[cfg(feature = "webgpu")] gpu_id_hub: Arc<IdentityHub>,
        inherited_secure_context: Option<bool>,
        inherited_upgrade_insecure_navigations_set: HashSet<UpgradeInsecureNavigations>,
        weak_script_thread: Weak<ScriptThread>,
    ) -> DomRoot<Self> {
        let error_reporter = CSSErrorReporter {
            pipelineid: pipeline_id,
            script_chan: control_chan,
        };

        let win = Box::new(Self {
            webview_state,
            globalscope: GlobalScope::new_inherited(
                #[cfg(feature = "devtools")]
                devtools_chan,
                mem_profiler_chan,
                time_profiler_chan,
                script_to_constellation_sender,
                embedder_chan,
                resource_threads,
                storage_threads,
                creation_url,
                Some(top_level_creation_url),
                #[cfg(feature = "webgpu")]
                gpu_id_hub,
                inherited_secure_context,
                inherited_upgrade_insecure_navigations_set,
                unminify_js,
            ),
            caches: Default::default(),
            ongoing_navigation: Default::default(),
            script_chan,
            layout: RefCell::new(layout),
            image_cache_sender,
            navigator: Default::default(),
            crypto: Default::default(),
            location: Default::default(),
            window_proxy: Default::default(),
            document: Default::default(),
            performance: Default::default(),
            navigation_start: Cell::new(navigation_start),
            driven_clock_origin: Default::default(),
            driven_now: Default::default(),
            screen: Default::default(),
            session_storage: Default::default(),
            local_storage: Default::default(),
            cookie_store: Default::default(),
            speech_synthesis: Default::default(),
            status: DomRefCell::new(DOMString::new().traced()),
            parent_info,
            dom_static: GlobalStaticData::new(),
            js_runtime: DomRefCell::new(Some(runtime)),
            #[cfg(feature = "bluetooth")]
            bluetooth_thread,
            #[cfg(feature = "bluetooth")]
            bluetooth_extra_permission_data: BluetoothExtraPermissionData::new(),
            unhandled_resize_event: Default::default(),
            viewport_details_at_last_resize_steps: Cell::new(viewport_details),
            viewport_details: Cell::new(viewport_details),
            layout_blocker: Cell::new(LayoutBlocker::WaitingForParse),
            current_state: Cell::new(WindowState::Alive),
            #[cfg(feature = "devtools")]
            devtools_marker_sender: Default::default(),
            #[cfg(feature = "devtools")]
            devtools_markers: Default::default(),
            error_reporter,
            media_query_lists: DOMTracker::new(),
            #[cfg(feature = "bluetooth")]
            test_runner: Default::default(),
            #[cfg(feature = "webgl")]
            webgl_chan,
            #[cfg(feature = "webxr")]
            webxr_registry,
            pending_image_callbacks: Default::default(),
            pending_layout_images: Default::default(),
            pending_images_for_rasterization: Default::default(),
            unminify_css,
            local_script_source_override: local_script_source,
            test_worklet: Default::default(),
            paint_worklet: Default::default(),
            exists_mut_observer: Cell::new(false),
            paint_api,
            user_scripts,
            player_context,
            throttled: Cell::new(false),
            layout_marker: DomRefCell::new(Rc::new(Cell::new(true))),
            current_event: MutNullableDom::new(None),
            trusted_types: Default::default(),
            reporting_observer_list: Default::default(),
            report_list: Default::default(),
            endpoints_list: Default::default(),
            script_window_proxies: ScriptThread::window_proxies(),
            has_pending_screenshot_readiness_request: Default::default(),
            visual_viewport: Default::default(),
            weak_script_thread,
            has_changed_visual_viewport_dimension: Default::default(),
            pending_media_query_evaluation: Default::default(),
            last_activation_timestamp: Cell::new(UserActivationTimestamp::PositiveInfinity),
            devtools_wants_updates: Default::default(),
            has_dispatched_scroll_event: Cell::new(false),
            has_dispatched_input_event: Cell::new(false),
            // https://html.spec.whatwg.org/multipage/#last-history-action-activation-timestamp
            // > A last history-action activation timestamp, which is either a DOMHighResTimeStamp
            // > or positive infinity, initially positive infinity.
            last_history_action_activation_timestamp: Cell::new(
                UserActivationTimestamp::PositiveInfinity,
            ),
            close_watcher_manager: CloseWatcherManager::new(),
            location_bar: MutNullableDom::new(None),
            menu_bar: MutNullableDom::new(None),
            personal_bar: MutNullableDom::new(None),
            scrollbars: MutNullableDom::new(None),
            status_bar: MutNullableDom::new(None),
            toolbar: MutNullableDom::new(None),
        });

        WindowBinding::Wrap::<crate::DomTypeHolder>(cx, &origin, win)
    }

    pub(crate) fn task_manager(&self) -> Rc<TaskManager> {
        self.Document().task_manager()
    }

    pub(crate) fn pipeline_id(&self) -> PipelineId {
        self.Document().pipeline_id()
    }

    #[cfg(feature = "devtools")]
    pub(crate) fn live_devtools_updates(&self) -> bool {
        self.devtools_wants_updates.get()
    }

    #[cfg(feature = "devtools")]
    pub(crate) fn set_devtools_wants_updates(&self, value: bool) {
        self.devtools_wants_updates.set(value);
    }

    /// Create a new cached instance of the given value.
    pub(crate) fn cache_layout_value<T>(&self, value: T) -> LayoutValue<T>
    where
        T: Copy + MallocSizeOf,
    {
        LayoutValue::new(self.layout_marker.borrow().clone(), value)
    }

    /// This method is an approximation of the specification [algorithm].
    /// It exists in this form because we still store some fields in Window/GlobalScope
    /// that realistically are specific to the active document. Where possible they
    /// should be migrated to Document and WorkerGlobalScope, but currently doing so would result
    /// in much more complicated code. This method is the compromise, where we mutate the values
    /// in place to match the values that the specification expects.
    ///
    /// [algorithm] <https://html.spec.whatwg.org/multipage/#set-up-a-window-environment-settings-object>
    pub(crate) fn set_up_a_window_environment_settings_object(
        &self,
        layout: Box<dyn Layout>,
        creation_url: ServoUrl,
        top_level_creation_url: ServoUrl,
        navigation_start: CrossProcessInstant,
        viewport_details: ViewportDetails,
    ) {
        *self.layout.borrow_mut() = layout;
        self.set_viewport_details(viewport_details);
        self.navigation_start.set(navigation_start);

        // A driven clock starts over with the new environment, so that its time does not
        // precede the new navigation start.
        self.reset_driven_time();

        // Step 6. Set settings object's creation URL to creationURL, settings object's top-level
        // creation URL to topLevelCreationURL, and settings object's top-level origin to topLevelOrigin.
        let global = self.upcast::<GlobalScope>();
        global.set_creation_url(creation_url);
        global.set_top_level_creation_url(top_level_creation_url);

        self.Document().detach_window();
    }
}

#[cfg(feature = "devtools")]
impl Window {
    pub(crate) fn need_emit_timeline_marker(
        &self,
        timeline_type: devtools_traits::TimelineMarkerType,
    ) -> bool {
        let markers = self.devtools_markers.borrow();
        markers.contains(&timeline_type)
    }

    pub(crate) fn emit_timeline_marker(&self, marker: devtools_traits::TimelineMarker) {
        let sender = self.devtools_marker_sender.borrow();
        let sender = sender.as_ref().expect("There is no marker sender");
        sender.send(Some(marker)).unwrap();
    }

    pub(crate) fn set_devtools_timeline_markers(
        &self,
        markers: Vec<devtools_traits::TimelineMarkerType>,
        reply: GenericSender<Option<devtools_traits::TimelineMarker>>,
    ) {
        *self.devtools_marker_sender.borrow_mut() = Some(reply);
        self.devtools_markers.borrow_mut().extend(markers);
    }

    pub(crate) fn drop_devtools_timeline_markers(
        &self,
        markers: Vec<devtools_traits::TimelineMarkerType>,
    ) {
        let mut devtools_markers = self.devtools_markers.borrow_mut();
        for marker in markers {
            devtools_markers.remove(&marker);
        }
        if devtools_markers.is_empty() {
            *self.devtools_marker_sender.borrow_mut() = None;
        }
    }
}
/// An instance of a value associated with a particular snapshot of layout. This stored
/// value can only be read as long as the associated layout marker that is considered
/// valid. It will automatically become unavailable when the next layout operation is
/// performed.
#[derive(MallocSizeOf)]
pub(crate) struct LayoutValue<T: MallocSizeOf> {
    #[conditional_malloc_size_of]
    is_valid: Rc<Cell<bool>>,
    value: T,
}

#[expect(unsafe_code)]
unsafe impl<T: JSTraceable + MallocSizeOf> JSTraceable for LayoutValue<T> {
    unsafe fn trace(&self, trc: *mut js::jsapi::JSTracer) {
        unsafe { self.value.trace(trc) };
    }
}

impl<T: Copy + MallocSizeOf> LayoutValue<T> {
    fn new(marker: Rc<Cell<bool>>, value: T) -> Self {
        LayoutValue {
            is_valid: marker,
            value,
        }
    }

    /// Retrieve the stored value if it is still valid.
    pub(crate) fn get(&self) -> Result<T, ()> {
        if self.is_valid.get() {
            return Ok(self.value);
        }
        Err(())
    }
}

impl Window {
    // https://html.spec.whatwg.org/multipage/#dom-window-postmessage step 7.
    pub(crate) fn post_message(
        &self,
        target_origin: Option<ImmutableOrigin>,
        source_origin: ImmutableOrigin,
        source: &WindowProxy,
        data: StructuredSerializedData,
    ) {
        let this = Trusted::new(self);
        let source = Trusted::new(source);
        let task = task!(post_serialised_message: move |cx| {
            let this = this.root();
            let source = source.root();
            let document = this.Document();

            // Step 7.1.
            if let Some(ref target_origin) = target_origin
                && !target_origin.same_origin(&*document.origin()) {
                    return;
                }

            // Steps 7.2.-7.5.
            let obj = this.reflector().get_jsobject();
            let mut realm = AutoRealm::new(cx, NonNull::new(obj.get()).unwrap());
            let cx = &mut *realm;
            rooted!(&in(cx) let mut message_clone = UndefinedValue());
            if let Ok(ports) = structuredclone::read(cx, this.upcast(), data, message_clone.handle_mut()) {
                // Step 7.6, 7.7
                MessageEvent::dispatch_jsval(
                    cx,
                    this.upcast(),
                    this.upcast(),
                    message_clone.handle(),
                    Some(source_origin.ascii_serialization()),
                    Some(&*source),
                    ports,
                );
            } else {
                // Step 4, fire messageerror.
                MessageEvent::dispatch_error(
                    cx,
                    this.upcast(),
                    this.upcast(),
                );
            }
        });
        // TODO(#12718): Use the "posted message task source".
        self.as_global_scope()
            .task_manager()
            .dom_manipulation_task_source()
            .queue(task);
    }
}

#[derive(Clone, MallocSizeOf)]
pub(crate) struct CSSErrorReporter {
    pub(crate) pipelineid: PipelineId,
    pub(crate) script_chan: GenericSender<ScriptThreadMessage>,
}
unsafe_no_jsmanaged_fields!(CSSErrorReporter);

impl ParseErrorReporter for CSSErrorReporter {
    fn report_error(
        &self,
        url: &UrlExtraData,
        location: SourceLocation,
        error: ContextualParseError,
    ) {
        if log_enabled!(log::Level::Info) {
            info!(
                "Url:\t{}\n{}:{} {}",
                url.0.as_str(),
                location.line,
                location.column,
                error
            )
        }

        // TODO: report a real filename
        #[cfg(feature = "devtools")]
        let _ = self.script_chan.send(ScriptThreadMessage::ReportCSSError(
            self.pipelineid,
            url.0.to_string(),
            location.line,
            location.column,
            error.to_string(),
        ));
    }
}

fn is_named_element_with_name_attribute(elem: &Element) -> bool {
    let type_ = match elem.upcast::<Node>().type_id() {
        NodeTypeId::Element(ElementTypeId::HTMLElement(type_)) => type_,
        _ => return false,
    };
    matches!(
        type_,
        HTMLElementTypeId::HTMLEmbedElement |
            HTMLElementTypeId::HTMLFormElement |
            HTMLElementTypeId::HTMLImageElement |
            HTMLElementTypeId::HTMLObjectElement
    )
}

fn is_named_element_with_id_attribute(elem: &Element) -> bool {
    elem.is_html_element() || elem.is_svg_element()
}

#[expect(unsafe_code)]
#[unsafe(no_mangle)]
/// Helper for interactive debugging sessions in lldb/gdb.
unsafe extern "C" fn dump_js_stack(cx: *mut RawJSContext) {
    unsafe {
        DumpJSStack(cx, true, false, false);
    }
}

impl WindowHelpers for Window {
    fn create_named_properties_object(
        cx: &mut JSContext,
        proto: HandleObject,
        object: MutableHandleObject,
    ) {
        Self::create_named_properties_object(cx, proto, object)
    }
}

impl HasOrigin for Window {
    fn origin(&self) -> MutableOrigin {
        Window::origin(self)
    }
}
