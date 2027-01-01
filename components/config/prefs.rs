/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! Preferences are the global configuration options that can be changed at runtime.

use std::env::consts::ARCH;
use std::sync::{RwLock, RwLockReadGuard};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use servo_config_macro::ServoPreferences;

pub use crate::pref_util::PrefValue;

static PREFERENCES: RwLock<Preferences> = RwLock::new(Preferences::const_default());

/// A trait to be implemented by components that wish to be notified about runtime changes to the
/// global preferences for the current process.
pub trait PreferencesObserver: Send + Sync {
    /// This method is called when the global preferences have been updated. The argument to the
    /// method is an array of tuples where the first component is the name of the preference and
    /// the second component is the new value of the preference.
    fn prefs_changed(&self, _changes: &[(&'static str, PrefValue)]) {}
}

static OBSERVERS: RwLock<Vec<Box<dyn PreferencesObserver>>> = RwLock::new(Vec::new());

#[inline]
/// Get the current set of global preferences for Servo.
pub fn get() -> RwLockReadGuard<'static, Preferences> {
    PREFERENCES.read().unwrap()
}

/// Subscribe to notifications about changes to the global preferences for the current process.
pub fn add_observer(observer: Box<dyn PreferencesObserver>) {
    OBSERVERS.write().unwrap().push(observer);
}

/// Update the values of the global preferences for the current process. This also notifies the
/// observers previously added using [`add_observer`].
pub fn set(preferences: Preferences) {
    // Get list of changes, returning early if the preferences haven't changed.
    let changed = preferences.diff(&PREFERENCES.read().unwrap());
    if changed.is_empty() {
        return;
    }

    // Map between Stylo preference names and Servo preference names.
    stylo_static_prefs::set_pref!("layout.threads", preferences.layout_threads as i32);
    stylo_static_prefs::set_pref!(
        "layout.css.anchor-positioning.enabled",
        preferences.layout_css_anchor_positioning_enabled
    );
    stylo_static_prefs::set_pref!(
        "layout.css.backdrop-filter.enabled",
        preferences.layout_css_backdrop_filter_enabled
    );
    stylo_static_prefs::set_pref!(
        "layout.css.columns.enabled",
        preferences.layout_css_columns_enabled
    );
    stylo_static_prefs::set_pref!(
        "layout.css.container-queries.enabled",
        preferences.layout_css_container_queries_enabled
    );
    stylo_static_prefs::set_pref!(
        "layout.css.ellipse-corners.enabled",
        preferences.layout_css_ellipse_corners_enabled
    );
    stylo_static_prefs::set_pref!(
        "layout.css.font-variations.enabled",
        preferences.layout_css_font_variations_enabled
    );
    // The `display: math` CSS value is part of the same experimental MathML feature
    // as the `MathMLElement` interface, so a single pref enables both.
    stylo_static_prefs::set_pref!(
        "layout.css.display-math.enabled",
        preferences.mathml_core_enabled
    );
    stylo_static_prefs::set_pref!(
        "layout.css.math-properties.enabled",
        preferences.mathml_core_enabled
    );
    stylo_static_prefs::set_pref!(
        "layout.css.webkit-text-fill-color.enabled",
        preferences.layout_css_webkit_text_fill_color_enabled
    );
    stylo_static_prefs::set_pref!(
        "layout.css.text-combine-upright.enabled",
        preferences.layout_css_writing_mode_enabled
    );
    stylo_static_prefs::set_pref!(
        "layout.css.writing-mode.enabled",
        preferences.layout_css_writing_mode_enabled
    );
    stylo_static_prefs::set_pref!(
        "layout.css.writing-mode.sideways.enabled",
        preferences.layout_css_writing_mode_enabled
    );
    stylo_static_prefs::set_pref!(
        "layout.css.writing-mode.text-orientation.enabled",
        preferences.layout_css_writing_mode_enabled
    );
    stylo_static_prefs::set_pref!("layout.css.baseline-metric.modern.enabled", true);
    stylo_static_prefs::set_pref!("layout.css.display-grid-lanes.enabled", true);

    *PREFERENCES.write().unwrap() = preferences;

    for observer in &*OBSERVERS.read().unwrap() {
        observer.prefs_changed(&changed);
    }
}

/// A convenience macro for accessing a preference value using its static path.
/// Passing an invalid path is a compile-time error.
#[macro_export]
macro_rules! pref {
    ($name: ident) => {
        $crate::prefs::get().$name.clone()
    };
}

/// The set of global preferences supported by Servo.
///
/// Each preference has a default value that determines its initial state. These defaults
/// fall into roughly three categories:
/// - **Stable**: enabled by default.
/// - **Experimental**: disabled by default, but intended to be enabled for experimental use.
/// - **Unstable**: disabled by default.
///
/// For a full overview of which preferences are experimental, see the
/// [experimental features documentation](https://book.servo.org/design-documentation/experimental-features.html).
#[derive(Clone, Deserialize, Serialize, ServoPreferences)]
pub struct Preferences {
    pub fonts_default: String,
    pub fonts_serif: String,
    pub fonts_sans_serif: String,
    pub fonts_monospace: String,
    pub fonts_default_size: u64,
    pub fonts_default_monospace_size: u64,
    /// The amount of time that a half cycle of a text caret blink takes in milliseconds.
    /// If this value is less than or equal to zero, then caret blink is disabled.
    pub editing_caret_blink_time: u64,
    pub css_animations_testing_enabled: bool,
    /// Start the devtools server at startup
    pub devtools_server_enabled: bool,
    /// The address:port the devtools server listens to, default to 127.0.0.1:7000.
    pub devtools_server_listen_address: String,
    /// Maximum number of bytes of each network response body that is sent to devtools.
    pub devtools_network_response_body_limit: i64,
    // feature: WebGPU | #24706 | Web/API/WebGPU_API
    pub dom_webgpu_enabled: bool,
    /// List of comma-separated backends to be used by wgpu.
    pub dom_webgpu_wgpu_backend: String,
    // feature: Adopted Stylesheet | #38132 | Web/API/Document/adoptedStyleSheets
    pub dom_adoptedstylesheet_enabled: bool,
    pub dom_allow_preloading_module_descendants: bool,
    // feature: Clipboard API | #36084 | Web/API/Clipboard_API
    pub dom_async_clipboard_enabled: bool,
    pub dom_bluetooth_enabled: bool,
    pub dom_bluetooth_testing_enabled: bool,
    pub dom_allow_scripts_to_close_windows: bool,
    // feature: Media Capture and Streams API | #26861 | Web/API/Media_Capture_and_Streams_API
    pub dom_canvas_capture_enabled: bool,
    pub dom_canvas_text_enabled: bool,
    /// Selects the canvas backend.
    ///
    /// The only implemented backend is `vello_cpu`; empty and unknown values
    /// also select it, to make it easier to add backends in future.
    pub dom_canvas_backend: String,
    /// Maximum number of buffered canvas commands before an automatic flush is triggered.
    ///
    /// A lower value keeps the paint thread fed with work (better parallelism),
    /// while a higher value improves batching efficiency (fewer channel operations, lower power).
    ///
    /// See <https://github.com/servo/servo/pull/45301> for measurements.
    pub dom_canvas_msg_buffer_size: u64,
    pub dom_composition_event_enabled: bool,
    // feature: Credential Management API | #38788 | Web/API/Credential_Management_API
    pub dom_credential_management_enabled: bool,
    // feature: WebCrypto API | #40687 | Web/API/Web_Crypto_API
    pub dom_crypto_subtle_enabled: bool,
    pub dom_document_dblclick_timeout: u64,
    pub dom_document_dblclick_dist: u64,
    // feature: File and Directory Entries API | #45653 | Web/API/File_and_Directory_Entries_API
    pub dom_entries_api_enabled: bool,
    // feature: Document.execCommand | #25005 | Web/API/Document/execCommand
    pub dom_exec_command_enabled: bool,
    // feature: CSS Font Loading API | #29376 | Web/API/CSS_Font_Loading_API
    pub dom_fontface_enabled: bool,
    pub dom_fullscreen_test: bool,
    // feature: Gamepad API | #10977 | Web/API/Gamepad_API
    pub dom_gamepad_enabled: bool,
    // feature: Geolocation API | #38903 | Web/API/Geolocation_API
    pub dom_geolocation_enabled: bool,
    /// Make the built-in geolocation backend report a fixed position instead of reporting that
    /// no position is available for testing purposes.
    pub dom_geolocation_test_position_enabled: bool,
    /// The accuracy, in meters, reported when `dom_geolocation_test_position_enabled` is set.
    pub dom_geolocation_test_accuracy: f64,
    /// The heading, in degrees, reported when `dom_geolocation_test_position_enabled` is set.
    pub dom_geolocation_test_heading: f64,
    /// The latitude, in degrees, reported when `dom_geolocation_test_position_enabled` is set.
    pub dom_geolocation_test_latitude: f64,
    /// The longitude, in degrees, reported when `dom_geolocation_test_position_enabled` is set.
    pub dom_geolocation_test_longitude: f64,
    /// The speed, in meters per second, reported when `dom_geolocation_test_position_enabled`
    /// is set.
    pub dom_geolocation_test_speed: f64,
    // feature: Screen Wake Lock API | #43615 | Web/API/Screen_Wake_Lock_API
    pub dom_wakelock_enabled: bool,
    // feature: IndexedDB | #6963 | Web/API/IndexedDB_API
    pub dom_indexeddb_enabled: bool,
    // feature: IntersectionObserver | #35767 | Web/API/Intersection_Observer_API
    pub dom_intersection_observer_enabled: bool,
    pub dom_microdata_testing_enabled: bool,
    // feature: Navigator.registerProtocolHandler() | #40615 | Web/API/Navigator/registerProtocolHandler
    pub dom_navigator_protocol_handlers_enabled: bool,
    // feature: Notification API | #34841 | Web/API/Notifications_API
    pub dom_notification_enabled: bool,
    // feature: OffscreenCanvas | #34111 | Web/API/OffscreenCanvas
    pub dom_offscreen_canvas_enabled: bool,
    pub dom_parallel_css_parsing_enabled: bool,
    // feature: Permissions API | #31235 | Web/API/Permissions_API
    pub dom_permissions_enabled: bool,
    pub dom_permissions_testing_allowed_in_nonsecure_contexts: bool,
    // feature: Sanitizer API | #43948 | Web/API/HTML_Sanitizer_API
    pub dom_sanitizer_enabled: bool,
    pub dom_script_asynch: bool,
    // feature: Storage API | #43976 | Web/API/Storage_API
    pub dom_storage_manager_api_enabled: bool,
    // feature: ServiceWorker | #36538 | Web/API/Service_Worker_API
    pub dom_serviceworker_enabled: bool,
    pub dom_serviceworker_timeout_seconds: u64,
    // feature: SharedWorker | #7458 | Web/API/SharedWorker
    pub dom_sharedworker_enabled: bool,
    pub dom_servo_helpers_enabled: bool,
    pub dom_servoparser_async_html_tokenizer_enabled: bool,
    // feature: Web Speech API | #38270 | Web/API/Web_Speech_API
    pub dom_speech_synthesis_enabled: bool,
    pub dom_testbinding_enabled: bool,
    pub dom_testbinding_prefcontrolled_enabled: bool,
    pub dom_testbinding_prefcontrolled2_enabled: bool,
    pub dom_testbinding_preference_value_falsy: bool,
    pub dom_testbinding_preference_value_quote_string_test: String,
    pub dom_testbinding_preference_value_space_string_test: String,
    pub dom_testbinding_preference_value_string_empty: String,
    pub dom_testbinding_preference_value_string_test: String,
    pub dom_testbinding_preference_value_truthy: bool,
    pub dom_testing_element_activation_enabled: bool,
    pub dom_testing_html_input_element_select_files_enabled: bool,
    pub dom_testperf_enabled: bool,
    // https://testutils.spec.whatwg.org#availability
    pub dom_testutils_enabled: bool,
    /// <https://w3c.github.io/touch-events/#conditionally-exposing-legacy-touch-event-apis>
    pub dom_touch_events_legacy_apis_enabled: bool,
    /// <https://html.spec.whatwg.org/multipage/#transient-activation-duration>
    pub dom_transient_activation_duration_ms: i64,
    // feature: Web Animations | #36950 | Web/API/Web_Animations_API
    pub dom_web_animations_enabled: bool,
    /// Enable WebGL2 APIs.
    // feature: WebGL2 | #41394 | Web/API/WebGL2RenderingContext
    pub dom_webgl2_enabled: bool,
    // feature: WebRTC | #41396 | Web/API/WebRTC_API
    pub dom_webrtc_enabled: bool,
    // feature: WebRTC Transceiver | #41396 | Web/API/RTCRtpTransceiver
    pub dom_webrtc_transceiver_enabled: bool,
    pub dom_webxr_enabled: bool,
    pub dom_webxr_test: bool,
    pub dom_webxr_first_person_observer_view: bool,
    pub dom_webxr_glwindow_enabled: bool,
    pub dom_webxr_glwindow_left_right: bool,
    pub dom_webxr_glwindow_red_cyan: bool,
    pub dom_webxr_glwindow_spherical: bool,
    pub dom_webxr_glwindow_cubemap: bool,
    pub dom_webxr_hands_enabled: bool,
    // feature: WebXR Layers | #27468 | Web/API/XRCompositionLayer
    pub dom_webxr_layers_enabled: bool,
    pub dom_webxr_openxr_enabled: bool,
    pub dom_webxr_sessionavailable: bool,
    pub dom_webxr_unsafe_assume_user_intent: bool,
    pub dom_worklet_enabled: bool,
    pub dom_worklet_blockingsleep_enabled: bool,
    pub dom_worklet_testing_enabled: bool,
    pub dom_worklet_timeout_ms: u64,
    /// <https://drafts.csswg.org/cssom-view/#the-visualviewport-interface>
    // feature: VisualViewport | #41341 | Web/API/VisualViewport
    pub dom_visual_viewport_enabled: bool,
    /// The name of the embedder product.
    pub embedder_name: String,
    /// True to compile all WebRender shaders when Servo initializes. This is mostly
    /// useful when modifying the shaders, to ensure they all compile after each change is
    /// made.
    pub gfx_precache_shaders: bool,
    /// Whether or not antialiasing is enabled for text rendering.
    pub gfx_text_antialiasing_enabled: bool,
    /// Whether or not subpixel antialiasing is enabled for text rendering.
    pub gfx_subpixel_text_antialiasing_enabled: bool,
    pub gfx_texture_swizzling_enabled: bool,
    /// The amount of image keys we request per batch for the image cache.
    pub image_key_batch_size: u64,
    /// We will delete svgs that are rasterized with an area close to already existing svgs, if it is less than this number apart.
    pub image_svg_rasterized_size_differences_allowed: u64,
    /// Whether or not the DOM inspector should show shadow roots of user-agent shadow trees
    pub inspector_show_servo_internal_shadow_roots: bool,
    /// A locale tag (eg. es-ES) to use for language negotiation instead of the system locale.
    /// An empty string represents no override.
    /// TODO: Option<> support in PrefValue
    pub intl_locale_override: String,
    pub js_asmjs_enabled: bool,
    pub js_baseline_interpreter_enabled: bool,
    /// Whether to disable the jit within SpiderMonkey
    pub js_disable_jit: bool,
    pub js_baseline_jit_enabled: bool,
    pub js_baseline_jit_unsafe_eager_compilation_enabled: bool,
    pub js_ion_enabled: bool,
    pub js_ion_unsafe_eager_compilation_enabled: bool,
    pub js_mem_gc_compacting_enabled: bool,
    pub js_mem_gc_empty_chunk_count_min: u64,
    pub js_mem_gc_high_frequency_heap_growth_max: u64,
    pub js_mem_gc_high_frequency_heap_growth_min: u64,
    pub js_mem_gc_high_frequency_high_limit_mb: u64,
    pub js_mem_gc_high_frequency_low_limit_mb: u64,
    pub js_mem_gc_high_frequency_time_limit_ms: u64,
    /// Whether or not incremental garbage collection is turned on. This is currently
    /// turned off by default as pre-barriers are not implemented yet. If turned on, it
    /// will likely lead to memory corruption.
    ///
    /// See <https://github.com/servo/servo/issues/7621>.
    pub js_mem_gc_incremental_enabled: bool,
    pub js_mem_gc_incremental_slice_ms: u64,
    pub js_mem_gc_low_frequency_heap_growth: u64,
    pub js_mem_gc_malloc_threshold_base_mb: u64,
    pub js_mem_gc_per_zone_enabled: bool,
    pub js_mem_gc_urgent_threshold_mb: u64,
    pub js_mem_gc_zeal_frequency: u64,
    pub js_mem_gc_zeal_level: u64,
    pub js_mem_max: i64,
    pub js_native_regex_enabled: bool,
    pub js_offthread_compilation_enabled: bool,
    pub js_timers_minimum_duration: u64,
    pub js_wasm_baseline_enabled: bool,
    pub js_wasm_enabled: bool,
    pub js_wasm_ion_enabled: bool,
    // feature: Container Timing| #48490 | Web/API/ContainerTiming
    pub container_timing_enabled: bool,
    // feature: Largest Contentful Paint | #42000 | Web/API/LargestContentfulPaint
    pub largest_contentful_paint_enabled: bool,
    pub layout_animations_test_enabled: bool,
    // feature: CSS Anchor Positioning | #50272 | Web/CSS/Guides/Anchor_positioning
    pub layout_css_anchor_positioning_enabled: bool,
    /// Enable support for `aspect-ratio` on non-replaced boxes.
    pub layout_css_aspect_ratio_enabled: bool,
    pub layout_css_backdrop_filter_enabled: bool,
    // feature: CSS Multicol | #22397 | Web/CSS/Guides/Multicol_layout
    pub layout_css_columns_enabled: bool,
    pub layout_css_container_queries_enabled: bool,
    pub layout_css_ellipse_corners_enabled: bool,
    // feature: Variable fonts | #38800 | Web/CSS/Guides/Fonts/Variable_fonts
    pub layout_css_font_variations_enabled: bool,
    pub layout_css_webkit_text_fill_color_enabled: bool,
    // feature: CSS writing modes | #2560 | Web/CSS/Guides/Writing_modes
    pub layout_css_writing_mode_enabled: bool,
    pub layout_style_sharing_cache_enabled: bool,
    pub layout_threads: u64,
    /// The minimum number of parallelizable jobs required before turning on parallelism
    /// for a set of jobs.
    ///
    /// When deciding whether or not to parallelize layout, this is the minimum number of
    /// jobs that must be larger than [`Self::layout_parallelism_job_size_minimum`] to
    /// turn on parallelism. An exception is when doing box tree layout, where Servo does
    /// not know the depth of the tree. In that case any task that has more jobs than this
    /// value will be parallelized.
    ///
    /// The goal of these two values is to allow tuning Servo's parallelism for both wide
    /// and deep trees.
    pub layout_parallelism_job_count_minimum: u64,
    /// The minimum size of a layout job to be considered for parallelization.
    ///
    /// When deciding whether or not to parallelize layout, jobs greater than this size
    /// are counted when considering the [`Self::layout_parallelism_job_count_minimum`]
    /// threshold for turning on parallelism. Generally the size of the job is based on
    /// the number of tasks to process in the subtree. For instance, this might be the
    /// number of boxes to process in a box tree subtree.
    ///
    /// The goal of these two values is to allow tuning Servo's parallelism for both wide
    /// and deep trees.
    pub layout_parallelism_job_size_minimum: u64,
    /// feature: MathML | #49078 | Web/MathML
    pub mathml_core_enabled: bool,
    /// Enable hardware acceleration for video playback.
    pub media_glvideo_enabled: bool,
    /// Enable a non-standard event handler for verifying behavior of media elements during tests.
    pub media_testing_enabled: bool,
    /// The default timeout set for establishing a network connection in seconds. This amount
    /// if for the entire process of connecting to an address. For instance, if a particular host is
    /// associated with multiple IP addresses, this timeout will be divided equally among
    /// each IP address.
    pub network_connection_timeout: u64,
    pub network_enforce_tls_enabled: bool,
    pub network_enforce_tls_localhost: bool,
    pub network_enforce_tls_onion: bool,
    /// Whether or not the HTTP cache is enabled.
    pub network_http_cache_enabled: bool,
    /// Whether or not the HTTP disk cache is enabled.
    pub network_http_disk_cache_enabled: bool,
    /// Maximum size of the disk cache file in bytes.
    pub network_http_disk_cache_size: u64,
    /// A url for a http proxy. We treat an empty string as no proxy.
    pub network_http_proxy_uri: String,
    /// A url for a https proxy. We treat an empty string as no proxy.
    pub network_https_proxy_uri: String,
    /// The domains for which we will not have a proxy. No effect if `network_http_proxy_uri` is not set.
    /// The exact behavior is given by
    /// <https://docs.rs/hyper-util/latest/hyper_util/client/proxy/matcher/struct.Builder.html#method.no>
    pub network_http_no_proxy: String,
    /// The weight of the http memory cache
    /// Notice that this is not equal to the number of different urls in the cache.
    pub network_http_cache_size: u64,
    pub network_local_directory_listing_enabled: bool,
    /// Force the use of `rust-webpki` verification for CA roots. If this is false (the
    /// default), then `rustls-platform-verifier` will be used, except on Android where
    /// `rust-webpki` is always used.
    pub network_use_webpki_roots: bool,
    /// The maximum content size we will forward for preallocation, defaults to 5MB
    pub network_max_content_length: u64,
    /// Experimental option. If enabled servo will attempt to optimize thread placement
    /// and/or priority of critical servo threads to optimize performance.
    #[doc(hidden)]
    pub perf_thread_boost_enabled: bool,
    /// The length of the session history, in navigations, for each `WebView. Back-forward
    /// cache entries that are more than `session_history_max_length` steps in the future or
    /// `session_history_max_length` steps in the past will be discarded. Navigating forward
    /// or backward to that entry will cause the entire page to be reloaded.
    pub session_history_max_length: i64,
    /// The background color of shell's viewport. This will be used by OpenGL's `glClearColor`.
    pub shell_background_color_rgba: [f64; 4],
    /// <https://storage.spec.whatwg.org/#obtain-a-storage-key>
    pub storage_enabled: bool,
    pub webgl_testing_context_creation_error: bool,
    /// Maximum number of workers for the main thread pool
    pub thread_pool_workers_max: u64,
    /// Number of workers per thread pool, if we fail to detect how much
    /// parallelism is available at runtime.
    pub thread_pool_fallback_workers: u64,
    /// Maximum number of workers for the asynchronous networking runtime thread pool
    pub thread_pool_async_runtime_workers_max: u64,
    /// Number of worker threads used to rasterize a canvas.
    /// This preference currently only affects the vello_cpu backend.
    /// Setting this pref to `0` uses the single-threaded backend and
    /// avoids creating a threadpool.
    /// For small canvas sizes this pref is ignored and no threadpool is created.
    pub thread_pool_canvas_workers: u64,
    /// Maximum number of workers for WebRender
    pub thread_pool_webrender_workers_max: u64,
    /// The user-agent to use for Servo. This can also be set via [`UserAgentPlatform`] in
    /// order to set the value to the default value for the given platform.
    pub user_agent: String,
    /// Whether or not the viewport meta tag is enabled.
    pub viewport_meta_enabled: bool,
    pub log_filter: String,
    /// Whether the accessibility code is enabled.
    pub accessibility_enabled: bool,
    /// Whether to run accessibility tree integrity checks, and any other expensive checks.
    /// This should only be true in tests.
    pub expensive_accessibility_test_assertions_enabled: bool,
    /// Exposes internal JS API functions that are usually restricted to `about:...` pages
    /// Useful if you want to get memory report or force GC in a test page
    pub expose_servointernals_globally: bool,
}

impl Preferences {
    const fn const_default() -> Self {
        Self {
            css_animations_testing_enabled: false,
            editing_caret_blink_time: 600,
            devtools_server_enabled: false,
            devtools_server_listen_address: String::new(),
            devtools_network_response_body_limit: 1024 * 1024, // 1 MB
            dom_adoptedstylesheet_enabled: false,
            dom_allow_preloading_module_descendants: false,
            dom_allow_scripts_to_close_windows: false,
            dom_async_clipboard_enabled: false,
            dom_bluetooth_enabled: false,
            dom_bluetooth_testing_enabled: false,
            dom_canvas_capture_enabled: false,
            dom_canvas_text_enabled: true,
            dom_canvas_backend: String::new(),
            dom_canvas_msg_buffer_size: 16,
            dom_composition_event_enabled: false,
            dom_credential_management_enabled: false,
            dom_crypto_subtle_enabled: true,
            dom_document_dblclick_dist: 1,
            dom_document_dblclick_timeout: 300,
            dom_entries_api_enabled: false,
            dom_exec_command_enabled: false,
            dom_fontface_enabled: false,
            dom_fullscreen_test: false,
            dom_gamepad_enabled: true,
            dom_geolocation_enabled: false,
            dom_geolocation_test_position_enabled: false,
            dom_geolocation_test_accuracy: 0.0,
            dom_geolocation_test_heading: 0.0,
            dom_geolocation_test_latitude: -37.0675,
            dom_geolocation_test_longitude: -12.3111,
            dom_geolocation_test_speed: 0.0,
            dom_wakelock_enabled: false,
            dom_indexeddb_enabled: false,
            dom_intersection_observer_enabled: false,
            dom_microdata_testing_enabled: false,
            dom_navigator_protocol_handlers_enabled: false,
            dom_notification_enabled: false,
            dom_parallel_css_parsing_enabled: true,
            dom_offscreen_canvas_enabled: false,
            dom_permissions_enabled: false,
            dom_permissions_testing_allowed_in_nonsecure_contexts: false,
            dom_sanitizer_enabled: false,
            dom_script_asynch: false,
            dom_storage_manager_api_enabled: false,
            dom_serviceworker_enabled: false,
            dom_serviceworker_timeout_seconds: 60,
            dom_sharedworker_enabled: true,
            dom_servo_helpers_enabled: false,
            dom_servoparser_async_html_tokenizer_enabled: false,
            dom_speech_synthesis_enabled: false,
            dom_testbinding_enabled: false,
            dom_testbinding_prefcontrolled2_enabled: false,
            dom_testbinding_prefcontrolled_enabled: false,
            dom_testbinding_preference_value_falsy: false,
            dom_testbinding_preference_value_quote_string_test: String::new(),
            dom_testbinding_preference_value_space_string_test: String::new(),
            dom_testbinding_preference_value_string_empty: String::new(),
            dom_testbinding_preference_value_string_test: String::new(),
            dom_testbinding_preference_value_truthy: false,
            dom_testing_element_activation_enabled: false,
            dom_testing_html_input_element_select_files_enabled: false,
            dom_testperf_enabled: false,
            dom_testutils_enabled: false,
            // Following Firefox and Chrome, we are enabling the touch events legacy APIs for android.
            // Additionally, enabling it in ohos for compatibility as well.
            dom_touch_events_legacy_apis_enabled: cfg!(target_os = "android") |
                cfg!(target_env = "ohos"),
            dom_transient_activation_duration_ms: 5000,
            dom_web_animations_enabled: false,
            dom_webgl2_enabled: false,
            dom_webgpu_enabled: false,
            dom_webgpu_wgpu_backend: String::new(),
            dom_webrtc_enabled: false,
            dom_webrtc_transceiver_enabled: false,
            dom_webxr_enabled: true,
            dom_webxr_first_person_observer_view: false,
            dom_webxr_glwindow_cubemap: false,
            dom_webxr_glwindow_enabled: true,
            dom_webxr_glwindow_left_right: false,
            dom_webxr_glwindow_red_cyan: false,
            dom_webxr_glwindow_spherical: false,
            dom_webxr_hands_enabled: true,
            dom_webxr_layers_enabled: false,
            dom_webxr_openxr_enabled: true,
            dom_webxr_sessionavailable: false,
            dom_webxr_test: false,
            dom_webxr_unsafe_assume_user_intent: false,
            dom_worklet_blockingsleep_enabled: false,
            dom_worklet_enabled: false,
            dom_worklet_testing_enabled: false,
            dom_worklet_timeout_ms: 10,
            dom_visual_viewport_enabled: false,
            accessibility_enabled: false,
            expensive_accessibility_test_assertions_enabled: false,
            fonts_default: String::new(),
            fonts_default_monospace_size: 13,
            fonts_default_size: 16,
            fonts_monospace: String::new(),
            fonts_sans_serif: String::new(),
            fonts_serif: String::new(),
            gfx_precache_shaders: false,
            gfx_text_antialiasing_enabled: true,
            gfx_subpixel_text_antialiasing_enabled: true,
            gfx_texture_swizzling_enabled: true,
            image_key_batch_size: 10,
            image_svg_rasterized_size_differences_allowed: 50,
            inspector_show_servo_internal_shadow_roots: false,
            intl_locale_override: String::new(),
            js_asmjs_enabled: true,
            js_baseline_interpreter_enabled: true,
            js_baseline_jit_enabled: true,
            js_baseline_jit_unsafe_eager_compilation_enabled: false,
            js_disable_jit: false,
            js_ion_enabled: true,
            js_ion_unsafe_eager_compilation_enabled: false,
            // The layout system currently does not work with compacting GC, so it is disabled by default.
            // See https://github.com/servo/servo/issues/47577
            js_mem_gc_compacting_enabled: false,
            js_mem_gc_empty_chunk_count_min: 1,
            js_mem_gc_high_frequency_heap_growth_max: 300,
            js_mem_gc_high_frequency_heap_growth_min: 150,
            js_mem_gc_high_frequency_high_limit_mb: 500,
            js_mem_gc_high_frequency_low_limit_mb: 100,
            js_mem_gc_high_frequency_time_limit_ms: 1000,
            js_mem_gc_incremental_enabled: false,
            js_mem_gc_incremental_slice_ms: 10,
            js_mem_gc_low_frequency_heap_growth: 150,
            js_mem_gc_malloc_threshold_base_mb: 38,
            js_mem_gc_per_zone_enabled: false,
            js_mem_gc_urgent_threshold_mb: 16,
            js_mem_gc_zeal_frequency: 100,
            js_mem_gc_zeal_level: 0,
            js_mem_max: -1,
            js_native_regex_enabled: true,
            js_offthread_compilation_enabled: true,
            js_timers_minimum_duration: 1000,
            js_wasm_baseline_enabled: true,
            js_wasm_enabled: true,
            js_wasm_ion_enabled: true,
            container_timing_enabled: false,
            largest_contentful_paint_enabled: false,
            layout_animations_test_enabled: false,
            layout_css_anchor_positioning_enabled: false,
            layout_css_aspect_ratio_enabled: false,
            layout_css_backdrop_filter_enabled: false,
            layout_css_columns_enabled: false,
            layout_css_container_queries_enabled: false,
            layout_css_ellipse_corners_enabled: false,
            layout_css_font_variations_enabled: false,
            layout_css_webkit_text_fill_color_enabled: false,
            layout_css_writing_mode_enabled: false,
            layout_style_sharing_cache_enabled: true,
            // TODO(mrobinson): This should likely be based on the number of processors.
            layout_threads: 3,
            layout_parallelism_job_count_minimum: 4,
            layout_parallelism_job_size_minimum: 16,
            mathml_core_enabled: false,
            media_glvideo_enabled: false,
            media_testing_enabled: false,
            network_connection_timeout: 15,
            network_enforce_tls_enabled: false,
            network_enforce_tls_localhost: false,
            network_enforce_tls_onion: false,
            network_http_cache_enabled: true,
            network_http_disk_cache_enabled: false,
            network_http_disk_cache_size: 1024 * 1024 * 100, // Roughly 100MB
            network_http_proxy_uri: String::new(),
            network_https_proxy_uri: String::new(),
            network_http_no_proxy: String::new(),
            network_http_cache_size: 5000,
            network_local_directory_listing_enabled: true,
            network_use_webpki_roots: false,
            network_max_content_length: 5 * 1024 * 1024,
            perf_thread_boost_enabled: true,
            session_history_max_length: 20,
            shell_background_color_rgba: [1.0, 1.0, 1.0, 1.0],
            storage_enabled: true,
            log_filter: String::new(),
            thread_pool_workers_max: 4,
            thread_pool_async_runtime_workers_max: 6,
            thread_pool_fallback_workers: 3,
            // <https://github.com/linebender/vello/blob/c95b228e1cf73bf96338e8c8ae0d145553f8f99c/sparse_strips/vello_cpu/examples/basic.rs#L51>
            // According to this example 2-4 give the best results.
            thread_pool_canvas_workers: 3,
            thread_pool_webrender_workers_max: 4,
            webgl_testing_context_creation_error: false,
            user_agent: String::new(),
            viewport_meta_enabled: false,
            expose_servointernals_globally: false,
            embedder_name: String::new(),
        }
    }

    /// The amount of time that a half cycle of a text caret blink takes. If blinking is disabled
    /// this returns `None`.
    pub fn editing_caret_blink_time(&self) -> Option<Duration> {
        if self.editing_caret_blink_time > 0 {
            Some(Duration::from_millis(self.editing_caret_blink_time))
        } else {
            None
        }
    }
}

impl Default for Preferences {
    fn default() -> Self {
        let mut preferences = Self::const_default();
        preferences.user_agent = UserAgentPlatform::default().to_user_agent_string();
        if let Ok(proxy_uri) = std::env::var("http_proxy").or_else(|_| std::env::var("HTTP_PROXY"))
        {
            preferences.network_http_proxy_uri = proxy_uri;
        }
        if let Ok(proxy_uri) =
            std::env::var("https_proxy").or_else(|_| std::env::var("HTTPS_PROXY"))
        {
            preferences.network_https_proxy_uri = proxy_uri;
        }
        if let Ok(no_proxy) = std::env::var("no_proxy").or_else(|_| std::env::var("NO_PROXY")) {
            preferences.network_http_no_proxy = no_proxy
        }

        preferences.embedder_name = "unknown-servo-embedder".into();

        preferences
    }
}

pub enum UserAgentPlatform {
    Desktop,
    Android,
    OpenHarmony,
    Ios,
}

impl UserAgentPlatform {
    /// Return the default `UserAgentPlatform` for this platform. This is
    /// not an implementation of `Default` so that it can be `const`.
    pub const fn default() -> Self {
        if cfg!(target_os = "android") {
            Self::Android
        } else if cfg!(target_env = "ohos") {
            Self::OpenHarmony
        } else if cfg!(target_os = "ios") {
            Self::Ios
        } else {
            Self::Desktop
        }
    }
}

impl UserAgentPlatform {
    /// Convert this [`UserAgentPlatform`] into its corresponding `String` value, ie the
    /// default user-agent to use for this platform.
    pub fn to_user_agent_string(&self) -> String {
        const SERVO_VERSION: &str = env!("CARGO_PKG_VERSION");
        match self {
            UserAgentPlatform::Desktop
                if cfg!(all(target_os = "windows", target_arch = "x86_64")) =>
            {
                format!(
                    "Mozilla/5.0 (Windows NT 10.0; Win64; {ARCH}; rv:153.0) Servo/{SERVO_VERSION} Firefox/153.0"
                )
            },
            UserAgentPlatform::Desktop if cfg!(target_os = "macos") => {
                format!(
                    "Mozilla/5.0 (Macintosh; Intel Mac OS X 10.15; rv:153.0) Servo/{SERVO_VERSION} Firefox/153.0"
                )
            },
            UserAgentPlatform::Desktop => {
                format!(
                    "Mozilla/5.0 (X11; Linux {ARCH}; rv:153.0) Servo/{SERVO_VERSION} Firefox/153.0"
                )
            },
            UserAgentPlatform::Android => {
                format!(
                    "Mozilla/5.0 (Android 10; Mobile; rv:153.0) Servo/{SERVO_VERSION} Firefox/153.0"
                )
            },
            UserAgentPlatform::OpenHarmony => format!(
                "Mozilla/5.0 (OpenHarmony; Mobile; rv:153.0) Servo/{SERVO_VERSION} Firefox/153.0"
            ),
            UserAgentPlatform::Ios => format!(
                "Mozilla/5.0 (iPhone; CPU iPhone OS 18_6 like Mac OS X; rv:153.0) Servo/{SERVO_VERSION} Firefox/153.0"
            ),
        }
    }
}
