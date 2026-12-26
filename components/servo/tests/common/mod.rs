/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use dpi::PhysicalSize;
use embedder_traits::EventLoopWaker;
use euclid::Vector2D;
use paint_api::rendering_context::{RenderingContext, SoftwareRenderingContext};
use servo::{
    ClipboardDelegate, ConsoleLogLevel, DeviceIntRect, EmbedderControl, InputEvent, InputEventId,
    InputEventResult, JSValue, JavaScriptEvaluationError, LoadStatus, MouseButton,
    MouseButtonAction, MouseButtonEvent, MouseMoveEvent, Preferences, Servo, ServoBuilder,
    SimpleDialog, StringRequest, WebView, WebViewDelegate,
};
use webrender_api::units::DevicePoint;

pub struct ServoTest {
    pub servo: Servo,
    pub rendering_context: Rc<dyn RenderingContext>,
}

impl ServoTest {
    #[allow(dead_code)] // Used by some tests and not others
    pub(crate) fn new() -> Self {
        Self::new_with_builder(|builder| builder)
    }

    pub(crate) fn new_with_builder<F>(customize: F) -> Self
    where
        F: FnOnce(ServoBuilder) -> ServoBuilder,
    {
        let rendering_context = Rc::new(
            SoftwareRenderingContext::new(PhysicalSize {
                width: 500,
                height: 500,
            })
            .expect("Could not create SoftwareRenderingContext"),
        );
        assert!(rendering_context.make_current().is_ok());

        #[derive(Clone)]
        struct EventLoopWakerImpl(Arc<AtomicBool>);
        impl EventLoopWaker for EventLoopWakerImpl {
            fn clone_box(&self) -> Box<dyn EventLoopWaker> {
                Box::new(self.clone())
            }

            fn wake(&self) {
                self.0.store(true, Ordering::Relaxed);
            }
        }

        let user_event_triggered = Arc::new(AtomicBool::new(false));
        // Set the proxy to null as the tests will all be on localhost, hence, proxy might interfere.
        let mut preferences = Preferences::default();
        preferences.network_http_proxy_uri = String::new();
        preferences.network_https_proxy_uri = String::new();

        let builder = ServoBuilder::default()
            .preferences(preferences)
            .event_loop_waker(Box::new(EventLoopWakerImpl(user_event_triggered)));
        let builder = customize(builder);
        Self {
            servo: builder.build(),
            rendering_context,
        }
    }

    pub fn servo(&self) -> &Servo {
        &self.servo
    }

    /// Spin the Servo event loop until the provided callback returns `false`.
    pub fn spin(&self, callback: impl Fn() -> bool) {
        while callback() {
            self.servo.spin_event_loop();
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

#[derive(Default)]
pub(crate) struct WebViewDelegateImpl {
    pub(crate) url_changed: Cell<bool>,
    pub(crate) cursor_changed: Cell<bool>,
    pub(crate) new_frame_ready: Cell<bool>,
    pub(crate) load_status_changed: Cell<bool>,
    pub(crate) controls_shown: RefCell<Vec<EmbedderControl>>,
    pub(crate) active_dialog: RefCell<Option<SimpleDialog>>,
    pub(crate) number_of_controls_shown: Cell<usize>,
    pub(crate) number_of_controls_hidden: Cell<usize>,
    pub(crate) last_accesskit_tree_updates: RefCell<Vec<accesskit::TreeUpdate>>,
    pub(crate) console_messages: RefCell<Vec<(ConsoleLogLevel, String)>>,
    pub(crate) fullscreen: Cell<bool>,
    pub(crate) crashes: Cell<usize>,
    pub(crate) input_event_result: RefCell<Option<InputEventResult>>,
    pub(crate) input_events_handled: Cell<usize>,
}

#[allow(dead_code)] // Used by some tests and not others
impl WebViewDelegateImpl {
    pub(crate) fn reset(&self) {
        self.url_changed.set(false);
        self.cursor_changed.set(false);
        self.new_frame_ready.set(false);
        self.load_status_changed.set(false);
        self.controls_shown.borrow_mut().clear();
        *self.active_dialog.borrow_mut() = None;
        self.number_of_controls_shown.set(0);
        self.number_of_controls_hidden.set(0);
        self.last_accesskit_tree_updates.borrow_mut().clear();
        self.console_messages.borrow_mut().clear();
        self.fullscreen.set(false);
        self.crashes.set(0);
        *self.input_event_result.borrow_mut() = None;
        self.input_events_handled.set(0);
    }

    pub fn last_embedder_control_rect(&self) -> DeviceIntRect {
        self.controls_shown
            .borrow()
            .last()
            .map(|control| match control {
                EmbedderControl::SelectElement(select_element) => select_element.position(),
                EmbedderControl::ColorPicker(color_picker) => color_picker.position(),
                EmbedderControl::FilePicker(..) => Default::default(),
                EmbedderControl::InputMethod(input_method_control) => {
                    input_method_control.position()
                },
                EmbedderControl::SimpleDialog(..) => Default::default(),
                EmbedderControl::ContextMenu(context_menu) => context_menu.position(),
                EmbedderControl::Tooltip(..) => Default::default(),
            })
            .unwrap_or_default()
    }
}

impl WebViewDelegate for WebViewDelegateImpl {
    fn notify_url_changed(&self, _webview: servo::WebView, _url: url::Url) {
        self.url_changed.set(true);
    }

    fn notify_cursor_changed(&self, _webview: WebView, _: servo::Cursor) {
        self.cursor_changed.set(true);
    }

    fn notify_new_frame_ready(&self, webview: WebView) {
        self.new_frame_ready.set(true);
        webview.paint();
    }

    fn notify_load_status_changed(&self, _webview: WebView, status: LoadStatus) {
        if matches!(status, LoadStatus::Complete | LoadStatus::Stopped) {
            self.load_status_changed.set(true);
        }
    }

    fn show_embedder_control(&self, _: WebView, embedder_control: EmbedderControl) {
        if let EmbedderControl::SimpleDialog(simple_dialog) = embedder_control {
            let previous_dialog = self.active_dialog.borrow_mut().replace(simple_dialog);
            assert!(previous_dialog.is_none());
            return;
        }
        // Even if not used, controls must be stored so that they do not automatically reply
        // when dropped.
        self.controls_shown.borrow_mut().push(embedder_control);

        self.number_of_controls_shown
            .set(self.number_of_controls_shown.get() + 1);
    }

    fn hide_embedder_control(&self, _webview: WebView, _control_id: servo::EmbedderControlId) {
        self.number_of_controls_hidden
            .set(self.number_of_controls_hidden.get() + 1);
    }

    fn notify_accessibility_tree_update(
        &self,
        _webview: WebView,
        tree_update: accesskit::TreeUpdate,
    ) {
        self.last_accesskit_tree_updates
            .borrow_mut()
            .push(tree_update);
    }

    fn show_console_message(&self, _webview: WebView, level: ConsoleLogLevel, message: String) {
        self.console_messages.borrow_mut().push((level, message));
    }

    fn notify_fullscreen_state_changed(&self, _webview: WebView, fullscreen: bool) {
        self.fullscreen.set(fullscreen);
    }

    fn notify_crashed(&self, _webview: WebView, _reason: String, _backtrace: Option<String>) {
        self.crashes.set(self.crashes.get() + 1);
    }

    fn notify_input_event_handled(
        &self,
        _webview: WebView,
        _event_id: InputEventId,
        result: InputEventResult,
    ) {
        *self.input_event_result.borrow_mut() = Some(result);
        self.input_events_handled
            .set(self.input_events_handled.get() + 1);
    }
}

// Used by some unit tests only. Since they compile into different binaries,
// it will be flagged as unused for certain unit tests.
#[allow(dead_code)]
pub(crate) fn click_at_point(webview: &WebView, point: DevicePoint, button: MouseButton) {
    let point = point.into();
    let movement = Vector2D::zero();
    webview.notify_input_event(InputEvent::MouseMove(MouseMoveEvent::new(point, movement)));
    webview.notify_input_event(InputEvent::MouseButton(MouseButtonEvent::new(
        MouseButtonAction::Down,
        button,
        point,
    )));
    webview.notify_input_event(InputEvent::MouseButton(MouseButtonEvent::new(
        MouseButtonAction::Up,
        button,
        point,
    )));
}

// Used by some unit tests only. Since they compile into different binaries,
// it will be flagged as unused for certain unit tests.
#[allow(dead_code)]
pub(crate) fn evaluate_javascript(
    servo_test: &ServoTest,
    webview: WebView,
    script: impl ToString,
) -> Result<JSValue, JavaScriptEvaluationError> {
    let _ = servo_test.spin(|| {
        !matches!(
            webview.load_status(),
            LoadStatus::Complete | LoadStatus::Stopped,
        )
    });

    let saved_result = Rc::new(RefCell::new(None));
    let callback_result = saved_result.clone();
    webview.evaluate_javascript(script, move |result| {
        *callback_result.borrow_mut() = Some(result)
    });

    let _ = servo_test.spin(|| saved_result.borrow().is_none());

    (*saved_result.borrow())
        .clone()
        .expect("Should have waited until value available")
}

// Used by some unit tests only. Since they compile into different binaries,
// it will be flagged as unused for certain unit tests.
#[allow(dead_code)]
pub(crate) fn show_webview_and_wait_for_rendering_to_be_ready(
    servo_test: &ServoTest,
    webview: &WebView,
    delegate: &Rc<WebViewDelegateImpl>,
) {
    servo_test.spin(|| {
        !matches!(
            webview.load_status(),
            LoadStatus::Complete | LoadStatus::Stopped,
        )
    });

    delegate.reset();

    // Trigger a change to the display of the document, so that we get at least one
    // new frame after load is complete.
    let _ = evaluate_javascript(
        &servo_test,
        webview.clone(),
        "requestAnimationFrame(() => { \
           document.body.style.background = 'red'; \
           document.body.style.background = 'green'; \
        });",
    );

    // Wait for at least one frame after the load completes.
    servo_test.spin(|| !delegate.new_frame_ready.get());
}

/// Wait for the WebRender scene to reflect the current state of the WebView
/// by triggering a screenshot, waiting for it to be ready, and then throwing
/// away the results.
// Used by some unit tests only. Since they compile into different binaries,
// it will be flagged as unused for certain unit tests.
#[allow(dead_code)]
pub fn wait_for_webview_scene_to_be_up_to_date(servo_test: &ServoTest, webview: &WebView) {
    let waiting = Rc::new(Cell::new(true));
    let callback_waiting = waiting.clone();
    webview.take_screenshot(None, move |result| {
        assert!(result.is_ok());
        callback_waiting.set(false);
    });
    servo_test.spin(move || waiting.get());
}

#[allow(dead_code)] // Used by some tests and not others
#[derive(Default)]
pub(crate) struct SimpleClipboardDelegate {
    data: RefCell<String>,
}

impl SimpleClipboardDelegate {
    #[allow(dead_code)] // Used by some tests and not others
    pub(crate) fn data(&self) -> String {
        self.data.borrow().clone()
    }
}

impl ClipboardDelegate for SimpleClipboardDelegate {
    fn clear(&self, _webview: WebView) {
        *self.data.borrow_mut() = String::new();
    }

    fn get_text(&self, _webview: WebView, request: StringRequest) {
        request.success(self.data.borrow_mut().clone());
    }

    fn set_text(&self, _webview: WebView, new_contents: String) {
        *self.data.borrow_mut() = new_contents;
    }
}
