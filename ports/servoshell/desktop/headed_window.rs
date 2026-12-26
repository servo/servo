/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! A winit window implementation.

#![deny(clippy::panic)]
#![deny(clippy::unwrap_used)]

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crossbeam_channel::{RecvTimeoutError, Sender};
use euclid::{
    Angle, Length, Point2D, Rect, Rotation3D, Scale, Size2D, UnknownUnit, Vector2D, Vector3D,
};
use keyboard_types::ShortcutMatcher;
use log::{debug, error, info, warn};
use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawWindowHandle};
use servo::webxr::Quitter;
use servo::{
    AuthenticationRequest, BluetoothDeviceSelectionRequest, Cursor, CursorId,
    DeviceIndependentIntRect, DeviceIndependentPixel, DeviceIntPoint, DeviceIntRect, DeviceIntSize,
    DevicePixel, DevicePoint, EmbedderControl, EmbedderControlId, ImeEvent, InputEvent,
    InputEventId, InputEventResult, InputMethodControl, Key, KeyState, KeyboardEvent, Modifiers,
    MouseButton as ServoMouseButton, MouseButtonAction, MouseButtonEvent, MouseLeftViewportEvent,
    MouseMoveEvent, MouseMovementSource, NamedCursor, NamedKey, OffscreenRenderingContext,
    PermissionRequest, RenderingContext, ScreenGeometry, Theme, TouchEvent, TouchEventType,
    TouchId, TouchPointerType, WebRenderDebugOption, WebView, WebViewId, WheelDelta, WheelEvent,
    WheelMode, WindowRenderingContext, convert_rect_to_css_pixel,
};
use url::Url;
use winit::dpi::{LogicalSize, PhysicalPosition, PhysicalSize};
use winit::event::{
    DeviceEvent, ElementState, Ime, KeyEvent, MouseButton, MouseScrollDelta, TouchPhase,
    WindowEvent,
};
use winit::event_loop::{ActiveEventLoop, EventLoopProxy};
use winit::keyboard::{Key as LogicalKey, ModifiersState, NamedKey as WinitNamedKey};
#[cfg(target_os = "linux")]
use winit::platform::wayland::WindowAttributesExtWayland;
#[cfg(any(target_os = "linux", target_os = "windows"))]
use winit::window::Icon;
use winit::window::{Cursor as WinitCursor, CursorGrabMode, CursorIcon, CustomCursor};
#[cfg(target_os = "macos")]
use {
    objc2_app_kit::{NSColorSpace, NSView},
    objc2_foundation::MainThreadMarker,
};

use super::geometry::{winit_position_to_euclid_point, winit_size_to_euclid_size};
use super::keyutils::{CMD_OR_ALT, keyboard_event_from_winit};
use crate::desktop::accelerated_gl_media::setup_gl_accelerated_media;
use crate::desktop::dialog::Dialog;
use crate::desktop::event_loop::{AppEvent, RepaintEventLoopWaker};
use crate::desktop::gui::Gui;
use crate::desktop::keyutils::{CMD_OR_CONTROL, keyboard_modifiers_from_winit_modifiers};
use crate::prefs::ServoShellPreferences;
use crate::running_app_state::{RunningAppState, UserInterfaceCommand};
use crate::window::{
    LINE_HEIGHT, LINE_WIDTH, MIN_WINDOW_INNER_SIZE, PlatformWindow, ServoShellWindow,
    ServoShellWindowId, TopLevelWebViewCreationRequest,
};

pub(crate) const INITIAL_WINDOW_TITLE: &str = "Servo";

pub(crate) const TOOLTIP_DELAY: Duration = Duration::from_millis(500);

pub(crate) struct TooltipTimer {
    sender: Option<Sender<Option<Instant>>>,
    join_handle: Option<JoinHandle<()>>,
}

impl TooltipTimer {
    fn new(proxy: EventLoopProxy<AppEvent>, window_id: ServoShellWindowId) -> Self {
        let (sender, receiver) = crossbeam_channel::unbounded::<Option<Instant>>();
        let join_handle = thread::Builder::new()
            .name(String::from("TooltipTimerThread"))
            .spawn(move || {
                let mut deadline: Option<Instant> = None;
                loop {
                    let msg = match deadline {
                        Some(at) => receiver.recv_deadline(at),
                        None => receiver.recv().map_err(|_| RecvTimeoutError::Disconnected),
                    };

                    match msg {
                        Ok(new_deadline) => deadline = new_deadline,
                        Err(RecvTimeoutError::Timeout) => {
                            deadline = None;
                            let _ = proxy.send_event(AppEvent::RequestRepaint(window_id));
                        },
                        Err(RecvTimeoutError::Disconnected) => return,
                    }
                }
            })
            .expect("Could not create tooltip timer");

        Self {
            sender: Some(sender),
            join_handle: Some(join_handle),
        }
    }

    fn schedule(&self, delay: Duration) {
        let Some(ref sender) = self.sender else {
            return;
        };
        let _ = sender.send(Some(Instant::now() + delay));
    }

    fn cancel(&self) {
        let Some(ref sender) = self.sender else {
            return;
        };
        let _ = sender.send(None);
    }
}

impl Drop for TooltipTimer {
    fn drop(&mut self) {
        let _ = self.sender.take();
        if let Some(join_handle) = self.join_handle.take() {
            let _ = join_handle.join();
        }
    }
}

struct CachedCustomCursor {
    id: CursorId,

    cursor: CustomCursor,
}

pub struct HeadedWindow {
    /// The [`EventLoopProxy`] for this [`HeadedWindow`].
    event_loop_proxy: EventLoopProxy<AppEvent>,
    /// The egui interface that is responsible for showing the user interface elements of
    /// this headed `Window`.
    gui: RefCell<Gui>,
    screen_size: Size2D<u32, DeviceIndependentPixel>,
    webview_relative_mouse_point: Cell<Point2D<f32, DevicePixel>>,
    /// The inner size of the window in physical pixels which excludes OS decorations.
    /// It equals viewport size + (0, toolbar height).
    inner_size: Cell<PhysicalSize<u32>>,
    fullscreen: Cell<bool>,
    fullscreen_from_document: Cell<bool>,
    device_pixel_ratio_override: Option<f32>,
    xr_window: RefCell<Option<Rc<XRWindow>>>,
    xr_window_poses: RefCell<Vec<Rc<XRWindowPose>>>,
    modifiers_state: Cell<ModifiersState>,
    /// The `RenderingContext` of Servo itself. This is used to render Servo results
    /// temporarily until they can be blitted into the egui scene.
    rendering_context: Rc<OffscreenRenderingContext>,
    /// The RenderingContext that renders directly onto the Window. This is used as
    /// the target of egui rendering and also where Servo rendering results are finally
    /// blitted.
    window_rendering_context: Rc<WindowRenderingContext>,
    /// A helper that simulates touch events when the `--simulate-touch-events` flag
    /// is enabled.
    touch_event_simulator: Option<TouchEventSimulator>,
    /// Keyboard events that have been sent to Servo that have still not been handled yet.
    /// When these are handled, they will optionally be used to trigger keybindings that
    /// are overridable by web content.
    pending_keyboard_events: RefCell<HashMap<InputEventId, KeyboardEvent>>,
    // Keep this as the last field of the struct to ensure that the rendering context is
    // dropped first.
    // (https://github.com/servo/servo/issues/36711)
    winit_window: winit::window::Window,
    /// The last title set on this window. We need to store this value here, as `winit::Window::title`
    /// is not supported very many platforms.
    last_title: RefCell<String>,
    /// The current set of open dialogs.
    dialogs: RefCell<HashMap<WebViewId, Vec<Dialog>>>,
    /// The [`EmbedderControlId`] of the currently showing [`InputMethod`] interfaces,
    /// if one is showing.
    visible_input_method: Cell<Option<EmbedderControlId>>,
    /// The position of the mouse cursor after the most recent `MouseMove` event.
    last_mouse_position: Cell<Option<Point2D<f32, DeviceIndependentPixel>>>,
    tooltip_timer: TooltipTimer,
    /// The current cursor used for this window.
    current_cursor: RefCell<Cursor>,
    /// Whether or not the cursor should be updated during the next repaint.
    cursor_updated: Cell<bool>,
    /// A cached custom cursor, to prevent having to send custom cursors to winit constantly.
    current_custom_cursor: RefCell<Option<CachedCustomCursor>>,
    /// Whether pointer lock is currently active
    pointer_lock_active: Cell<bool>,
    /// Whether to use DeviceMotion or CursorMove as the mouse movement source
    /// while under pointer lock.
    mouse_movement_source: Cell<MouseMovementSource>,
}

impl HeadedWindow {
    #[servo::servo_tracing::instrument(level = "debug", name = "HeadedWindow::new", skip_all)]
    pub(crate) fn new(
        servoshell_preferences: &ServoShellPreferences,
        event_loop: &ActiveEventLoop,
        event_loop_proxy: EventLoopProxy<AppEvent>,
        initial_url: Url,
    ) -> Rc<Self> {
        let no_native_titlebar = servoshell_preferences.no_native_titlebar;
        let inner_size = servoshell_preferences.initial_window_size;
        let window_attr = winit::window::Window::default_attributes()
            .with_title(INITIAL_WINDOW_TITLE.to_string())
            .with_decorations(!no_native_titlebar)
            .with_transparent(no_native_titlebar)
            .with_inner_size(LogicalSize::new(inner_size.width, inner_size.height))
            .with_min_inner_size(LogicalSize::new(
                MIN_WINDOW_INNER_SIZE.width,
                MIN_WINDOW_INNER_SIZE.height,
            ))
            // Must be invisible at startup; accesskit_winit setup needs to
            // happen before the window is shown for the first time.
            .with_visible(false);

        // Set a name so it can be pinned to taskbars in Linux.
        #[cfg(target_os = "linux")]
        let window_attr = window_attr.with_name("org.servo.Servo", "Servo");

        #[allow(deprecated)]
        let winit_window = event_loop
            .create_window(window_attr)
            .expect("Failed to create window.");

        #[cfg(any(target_os = "linux", target_os = "windows"))]
        {
            let icon_bytes = include_bytes!("../../../resources/servo_64.png");
            winit_window.set_window_icon(Some(load_icon(icon_bytes)));
        }

        let window_handle = winit_window
            .window_handle()
            .expect("winit window did not have a window handle");
        HeadedWindow::force_srgb_color_space(window_handle.as_raw());

        let monitor = winit_window
            .current_monitor()
            .or_else(|| winit_window.available_monitors().nth(0))
            .expect("No monitor detected");

        let (screen_size, screen_scale) = servoshell_preferences.screen_size_override.map_or_else(
            || (monitor.size(), winit_window.scale_factor()),
            |size| (PhysicalSize::new(size.width, size.height), 1.0),
        );
        let screen_scale: Scale<f64, DeviceIndependentPixel, DevicePixel> =
            Scale::new(screen_scale);
        let screen_size = (winit_size_to_euclid_size(screen_size).to_f64() / screen_scale).to_u32();
        let inner_size = winit_window.inner_size();

        let display_handle = event_loop
            .display_handle()
            .expect("could not get display handle from window");
        let window_handle = winit_window
            .window_handle()
            .expect("could not get window handle from window");
        let window_rendering_context = Rc::new(
            WindowRenderingContext::new(display_handle, window_handle, inner_size)
                .expect("Could not create RenderingContext for Window"),
        );

        // Setup for GL accelerated media handling. This is only active on certain Linux platforms
        // and Windows.
        {
            let details = window_rendering_context.surfman_details();
            setup_gl_accelerated_media(details.0, details.1);
        }

        // Make sure the gl context is made current.
        window_rendering_context
            .make_current()
            .expect("Could not make window RenderingContext current");

        let rendering_context = Rc::new(window_rendering_context.offscreen_context(inner_size));
        let gui = RefCell::new(Gui::new(
            &winit_window,
            event_loop,
            event_loop_proxy.clone(),
            rendering_context.clone(),
            initial_url,
            servoshell_preferences.device_pixel_ratio_override,
        ));

        let tooltip_timer = TooltipTimer::new(
            event_loop_proxy.clone(),
            ServoShellWindowId::from(u64::from(winit_window.id())),
        );

        debug!("Created window {:?}", winit_window.id());
        Rc::new(HeadedWindow {
            event_loop_proxy,
            gui,
            winit_window,
            webview_relative_mouse_point: Cell::new(Point2D::zero()),
            fullscreen: Cell::new(false),
            fullscreen_from_document: Cell::new(false),
            inner_size: Cell::new(inner_size),
            screen_size,
            device_pixel_ratio_override: servoshell_preferences.device_pixel_ratio_override,
            xr_window: RefCell::new(None),
            xr_window_poses: RefCell::new(vec![]),
            modifiers_state: Cell::new(ModifiersState::empty()),
            window_rendering_context,
            touch_event_simulator: servoshell_preferences
                .simulate_touch_events
                .then(Default::default),
            pending_keyboard_events: Default::default(),
            rendering_context,
            last_title: RefCell::new(String::from(INITIAL_WINDOW_TITLE)),
            dialogs: Default::default(),
            visible_input_method: Default::default(),
            last_mouse_position: Default::default(),
            tooltip_timer,
            current_cursor: Default::default(),
            cursor_updated: Default::default(),
            current_custom_cursor: Default::default(),
            pointer_lock_active: Cell::new(false),
            mouse_movement_source: Cell::new(MouseMovementSource::WindowEvent),
        })
    }

    pub(crate) fn winit_window(&self) -> &winit::window::Window {
        &self.winit_window
    }

    fn set_winit_window_cursor(&self, cursor: impl Into<WinitCursor>) {
        self.winit_window.set_cursor(cursor);
        if !self.pointer_lock_active() {
            self.winit_window.set_cursor_visible(true);
        }
    }

    fn reset_cursor(&self) {
        let cursor = CursorIcon::Default;
        *self.current_cursor.borrow_mut() = Cursor::default();
        *self.current_custom_cursor.borrow_mut() = None;
        self.cursor_updated.set(false);
        self.winit_window.set_cursor(cursor);
        self.winit_window.set_cursor_visible(true);
    }

    fn apply_cursor(&self, event_loop: &ActiveEventLoop) {
        let mut failed_to_apply = false;
        match &*self.current_cursor.borrow() {
            Cursor::Named(named_cursor) => match named_cursor {
                NamedCursor::Default => self.set_winit_window_cursor(CursorIcon::Default),
                NamedCursor::Pointer => self.set_winit_window_cursor(CursorIcon::Pointer),
                NamedCursor::ContextMenu => self.set_winit_window_cursor(CursorIcon::ContextMenu),
                NamedCursor::Help => self.set_winit_window_cursor(CursorIcon::Help),
                NamedCursor::Progress => self.set_winit_window_cursor(CursorIcon::Progress),
                NamedCursor::Wait => self.set_winit_window_cursor(CursorIcon::Wait),
                NamedCursor::Cell => self.set_winit_window_cursor(CursorIcon::Cell),
                NamedCursor::Crosshair => self.set_winit_window_cursor(CursorIcon::Crosshair),
                NamedCursor::Text => self.set_winit_window_cursor(CursorIcon::Text),
                NamedCursor::VerticalText => self.set_winit_window_cursor(CursorIcon::VerticalText),
                NamedCursor::Alias => self.set_winit_window_cursor(CursorIcon::Alias),
                NamedCursor::Copy => self.set_winit_window_cursor(CursorIcon::Copy),
                NamedCursor::Move => self.set_winit_window_cursor(CursorIcon::Move),
                NamedCursor::NoDrop => self.set_winit_window_cursor(CursorIcon::NoDrop),
                NamedCursor::NotAllowed => self.set_winit_window_cursor(CursorIcon::NotAllowed),
                NamedCursor::Grab => self.set_winit_window_cursor(CursorIcon::Grab),
                NamedCursor::Grabbing => self.set_winit_window_cursor(CursorIcon::Grabbing),
                NamedCursor::EResize => self.set_winit_window_cursor(CursorIcon::EResize),
                NamedCursor::NResize => self.set_winit_window_cursor(CursorIcon::NResize),
                NamedCursor::NeResize => self.set_winit_window_cursor(CursorIcon::NeResize),
                NamedCursor::NwResize => self.set_winit_window_cursor(CursorIcon::NwResize),
                NamedCursor::SResize => self.set_winit_window_cursor(CursorIcon::SResize),
                NamedCursor::SeResize => self.set_winit_window_cursor(CursorIcon::SeResize),
                NamedCursor::SwResize => self.set_winit_window_cursor(CursorIcon::SwResize),
                NamedCursor::WResize => self.set_winit_window_cursor(CursorIcon::WResize),
                NamedCursor::EwResize => self.set_winit_window_cursor(CursorIcon::EwResize),
                NamedCursor::NsResize => self.set_winit_window_cursor(CursorIcon::NsResize),
                NamedCursor::NeswResize => self.set_winit_window_cursor(CursorIcon::NeswResize),
                NamedCursor::NwseResize => self.set_winit_window_cursor(CursorIcon::NwseResize),
                NamedCursor::ColResize => self.set_winit_window_cursor(CursorIcon::ColResize),
                NamedCursor::RowResize => self.set_winit_window_cursor(CursorIcon::RowResize),
                NamedCursor::AllScroll => self.set_winit_window_cursor(CursorIcon::AllScroll),
                NamedCursor::ZoomIn => self.set_winit_window_cursor(CursorIcon::ZoomIn),
                NamedCursor::ZoomOut => self.set_winit_window_cursor(CursorIcon::ZoomOut),
                NamedCursor::None => self.winit_window.set_cursor_visible(false),
            },
            // For the url case, we can only set the winit cursor with the event loop.
            Cursor::Image(custom_cursor) => {
                // If the cursor matches the current cached custom cursor, use that.
                if let Some(cached_custom_cursor) = &*self.current_custom_cursor.borrow() &&
                    cached_custom_cursor.id == custom_cursor.id()
                {
                    return self.set_winit_window_cursor(cached_custom_cursor.cursor.clone());
                }

                let hotspot = custom_cursor.metadata().hotspot;
                let hotspot = (
                    hotspot.0.min(u16::MAX as u32) as u16,
                    hotspot.1.min(u16::MAX as u32) as u16,
                );

                let cursor_image = custom_cursor.image();
                match CustomCursor::from_rgba(
                    cursor_image.unmultiply_data(),
                    cursor_image.width as u16,
                    cursor_image.height as u16,
                    hotspot.0,
                    hotspot.1,
                ) {
                    Ok(source) => {
                        let cursor = event_loop.create_custom_cursor(source);
                        let cached_custom_cursor = CachedCustomCursor {
                            id: custom_cursor.id(),
                            cursor: cursor.clone(),
                        };
                        *self.current_custom_cursor.borrow_mut() = Some(cached_custom_cursor);
                        self.set_winit_window_cursor(cursor);
                    },
                    Err(error) => {
                        error!("Error reading image data for custom cursor image: {error}");
                        failed_to_apply = true;
                    },
                }
            },
        };
        if failed_to_apply {
            self.reset_cursor();
        }
    }

    fn handle_keyboard_input(
        &self,
        state: Rc<RunningAppState>,
        window: &Rc<ServoShellWindow>,
        winit_event: KeyEvent,
    ) {
        // First, handle servoshell key bindings that are not overridable by, or visible to, the page.
        let keyboard_event = keyboard_event_from_winit(&winit_event, self.modifiers_state.get());
        if self.handle_intercepted_key_bindings(state, window, &keyboard_event) {
            return;
        }

        // Then we deliver character and keyboard events to the page in the active webview.
        let Some(webview) = window.active_webview() else {
            return;
        };

        for xr_window_pose in self.xr_window_poses.borrow().iter() {
            xr_window_pose.handle_xr_rotation(&winit_event, self.modifiers_state.get());
            xr_window_pose.handle_xr_translation(&keyboard_event);
        }

        let id = webview.notify_input_event(InputEvent::Keyboard(keyboard_event.clone()));
        self.pending_keyboard_events
            .borrow_mut()
            .insert(id, keyboard_event);
    }

    /// Helper function to handle a click
    fn handle_mouse_button_event(
        &self,
        webview: &WebView,
        button: MouseButton,
        action: ElementState,
    ) {
        // `point` can be outside viewport, such as at toolbar with negative y-coordinate.
        let point = self.webview_relative_mouse_point.get();
        let webview_rect: Rect<_, _> = webview.size().into();
        if !webview_rect.contains(point) {
            return;
        }

        // A primary or secondary mouse button event moves keyboard focus to the webview.
        if button == MouseButton::Left || button == MouseButton::Right {
            self.gui.borrow_mut().set_webview_widget_focused(true);
        }

        if self
            .touch_event_simulator
            .as_ref()
            .is_some_and(|touch_event_simulator| {
                touch_event_simulator
                    .maybe_consume_move_button_event(webview, button, action, point)
            })
        {
            return;
        }

        let mouse_button = match &button {
            MouseButton::Left => ServoMouseButton::Primary,
            MouseButton::Right => ServoMouseButton::Secondary,
            MouseButton::Middle => ServoMouseButton::Auxiliary,
            MouseButton::Back => ServoMouseButton::Back,
            MouseButton::Forward => ServoMouseButton::Forward,
            MouseButton::Other(value) => ServoMouseButton::Other(*value),
        };

        let action = match action {
            ElementState::Pressed => MouseButtonAction::Down,
            ElementState::Released => MouseButtonAction::Up,
        };

        webview.notify_input_event(InputEvent::MouseButton(MouseButtonEvent::new(
            action,
            mouse_button,
            point.into(),
        )));
    }

    /// Helper function to handle mouse move events.
    fn handle_mouse_move_event(&self, webview: &WebView, position: PhysicalPosition<f64>) {
        let mut point = winit_position_to_euclid_point(position).to_f32();
        point.y -= (self.toolbar_height() * self.hidpi_scale_factor()).0;

        let previous_point = self.webview_relative_mouse_point.get();
        self.webview_relative_mouse_point.set(point);

        let webview_rect: Rect<_, _> = webview.size().into();
        if !webview_rect.contains(point) {
            if webview_rect.contains(previous_point) {
                webview.notify_input_event(InputEvent::MouseLeftViewport(
                    MouseLeftViewportEvent::default(),
                ));
            }
            return;
        }

        if self
            .touch_event_simulator
            .as_ref()
            .is_some_and(|touch_event_simulator| {
                touch_event_simulator.maybe_consume_mouse_move_event(webview, point)
            })
        {
            return;
        }

        let movement = Vector2D::new(point.x - previous_point.x, point.y - previous_point.y);
        webview.notify_input_event(InputEvent::MouseMove(MouseMoveEvent::new(
            point.into(),
            movement,
        )));
    }

    /// Handle key events before sending them to Servo.
    fn handle_intercepted_key_bindings(
        &self,
        state: Rc<RunningAppState>,
        window: &Rc<ServoShellWindow>,
        key_event: &KeyboardEvent,
    ) -> bool {
        let Some(active_webview) = window.active_webview() else {
            return false;
        };

        let mut handled = true;
        ShortcutMatcher::from_event(key_event.event.clone())
            .shortcut(CMD_OR_CONTROL, 'W', || {
                window.close_webview(active_webview.id());
            })
            .shortcut(Modifiers::CONTROL, Key::Named(NamedKey::F9), || {
                active_webview.capture_webrender();
            })
            .shortcut(Modifiers::CONTROL, Key::Named(NamedKey::F10), || {
                active_webview.toggle_webrender_debugging(WebRenderDebugOption::RenderTargetDebug);
            })
            .shortcut(Modifiers::CONTROL, Key::Named(NamedKey::F11), || {
                active_webview.toggle_webrender_debugging(WebRenderDebugOption::TextureCacheDebug);
            })
            .shortcut(Modifiers::CONTROL, Key::Named(NamedKey::F12), || {
                active_webview.toggle_webrender_debugging(WebRenderDebugOption::Profiler);
            })
            .shortcut(CMD_OR_ALT, Key::Named(NamedKey::ArrowRight), || {
                active_webview.go_forward(1);
            })
            .optional_shortcut(
                cfg!(not(target_os = "windows")),
                CMD_OR_CONTROL,
                ']',
                || {
                    active_webview.go_forward(1);
                },
            )
            .shortcut(CMD_OR_ALT, Key::Named(NamedKey::ArrowLeft), || {
                active_webview.go_back(1);
            })
            .optional_shortcut(
                cfg!(not(target_os = "windows")),
                CMD_OR_CONTROL,
                '[',
                || {
                    active_webview.go_back(1);
                },
            )
            .optional_shortcut(
                self.get_fullscreen(),
                Modifiers::empty(),
                Key::Named(NamedKey::Escape),
                || active_webview.exit_fullscreen(),
            )
            .optional_shortcut(
                self.pointer_lock_active(),
                Modifiers::empty(),
                Key::Named(NamedKey::Escape),
                || active_webview.request_pointer_unlock(),
            )
            // Select the first 8 tabs via shortcuts
            .shortcut(CMD_OR_CONTROL, '1', || window.activate_webview_by_index(0))
            .shortcut(CMD_OR_CONTROL, '2', || window.activate_webview_by_index(1))
            .shortcut(CMD_OR_CONTROL, '3', || window.activate_webview_by_index(2))
            .shortcut(CMD_OR_CONTROL, '4', || window.activate_webview_by_index(3))
            .shortcut(CMD_OR_CONTROL, '5', || window.activate_webview_by_index(4))
            .shortcut(CMD_OR_CONTROL, '6', || window.activate_webview_by_index(5))
            .shortcut(CMD_OR_CONTROL, '7', || window.activate_webview_by_index(6))
            .shortcut(CMD_OR_CONTROL, '8', || window.activate_webview_by_index(7))
            // Cmd/Ctrl 9 is a bit different in that it focuses the last tab instead of the 9th
            .shortcut(CMD_OR_CONTROL, '9', || {
                let len = window.webviews().len();
                if len > 0 {
                    window.activate_webview_by_index(len - 1)
                }
            })
            .shortcut(Modifiers::CONTROL, Key::Named(NamedKey::PageDown), || {
                if let Some(index) = window.get_active_webview_index() {
                    window.activate_webview_by_index((index + 1) % window.webviews().len())
                }
            })
            .shortcut(Modifiers::CONTROL, Key::Named(NamedKey::PageUp), || {
                if let Some(index) = window.get_active_webview_index() {
                    let len = window.webviews().len();
                    window.activate_webview_by_index((index + len - 1) % len);
                }
            })
            .shortcut(CMD_OR_CONTROL, 'T', || {
                let url = Url::parse("servo:newtab")
                    .expect("Should be able to unconditionally parse 'servo:newtab' as URL");
                window.create_and_activate_toplevel_webview(
                    state.clone(),
                    TopLevelWebViewCreationRequest::WithUrl(url),
                );
            })
            .shortcut(CMD_OR_CONTROL, 'Q', || state.schedule_exit())
            .otherwise(|| handled = false);
        handled
    }

    #[cfg_attr(not(target_os = "macos"), expect(unused_variables))]
    fn force_srgb_color_space(window_handle: RawWindowHandle) {
        #[cfg(target_os = "macos")]
        {
            if let RawWindowHandle::AppKit(handle) = window_handle {
                assert!(MainThreadMarker::new().is_some());
                unsafe {
                    let view = handle.ns_view.cast::<NSView>().as_ref();
                    view.window()
                        .expect("Should have a window")
                        .setColorSpace(Some(&NSColorSpace::sRGBColorSpace()));
                }
            }
        }
    }

    fn show_ime(&self, control_id: EmbedderControlId, input_method: InputMethodControl) {
        self.visible_input_method.set(Some(control_id));

        let position = input_method.position().to_f32();
        let toolbar_height = (self.toolbar_height() * self.hidpi_scale_factor()).0;
        self.winit_window.set_ime_allowed(true);
        self.winit_window.set_ime_cursor_area(
            PhysicalPosition::new(position.min.x, position.min.y + toolbar_height),
            PhysicalSize::new(position.width(), position.height()),
        );
    }

    pub(crate) fn for_each_active_dialog(
        &self,
        window: &ServoShellWindow,
        callback: impl Fn(&mut Dialog) -> bool,
    ) {
        let Some(active_webview) = window.active_webview() else {
            return;
        };
        let mut dialogs = self.dialogs.borrow_mut();
        let Some(dialogs) = dialogs.get_mut(&active_webview.id()) else {
            return;
        };
        if dialogs.is_empty() {
            return;
        }

        // If a dialog is open, clear any Servo cursor. TODO: This should restore the
        // cursor too, when all dialogs close. In general, we need a better cursor
        // management strategy.
        self.set_cursor(Cursor::default());
        dialogs.retain_mut(callback);
    }

    fn add_dialog(&self, webview_id: WebViewId, dialog: Dialog) {
        self.dialogs
            .borrow_mut()
            .entry(webview_id)
            .or_default()
            .push(dialog)
    }

    fn remove_dialog(&self, webview_id: WebViewId, embedder_control_id: EmbedderControlId) {
        let mut dialogs = self.dialogs.borrow_mut();
        if let Some(dialogs) = dialogs.get_mut(&webview_id) {
            dialogs.retain(|dialog| dialog.embedder_control_id() != Some(embedder_control_id));
        }
        dialogs.retain(|_, dialogs| !dialogs.is_empty());
    }

    fn has_active_dialog_for_webview(&self, webview_id: WebViewId) -> bool {
        // First lazily clean up any empty dialog vectors.
        let mut dialogs = self.dialogs.borrow_mut();
        dialogs.retain(|_, dialogs| !dialogs.is_empty());
        dialogs.contains_key(&webview_id)
    }

    fn toolbar_height(&self) -> Length<f32, DeviceIndependentPixel> {
        self.gui.borrow().toolbar_height()
    }

    pub(crate) fn handle_winit_window_event(
        &self,
        state: Rc<RunningAppState>,
        event_loop: &ActiveEventLoop,
        window: Rc<ServoShellWindow>,
        event: WindowEvent,
    ) {
        // Handle resize events first, so that any subsequent redrawing draws onto a buffer of the
        // correct size.
        let mut resized = false;
        if let WindowEvent::Resized(new_inner_size) = event &&
            self.inner_size.get() != new_inner_size
        {
            self.inner_size.set(new_inner_size);
            self.window_rendering_context.resize(new_inner_size);
            resized = true;
        }

        // If requested to redraw or resized, repaint as soon as possible, so that new buffer
        // contents are available to the window manager.
        if event == WindowEvent::RedrawRequested || resized {
            let mut gui = self.gui.borrow_mut();
            if self.cursor_updated.get() {
                self.apply_cursor(event_loop);
                self.cursor_updated.set(false);
            }
            gui.update(&state, &window, self);
            gui.paint(&self.winit_window);
        }

        if let WindowEvent::CursorMoved { position, .. } = event {
            self.last_mouse_position.set(Some(
                winit_position_to_euclid_point(position).to_f32() / self.hidpi_scale_factor(),
            ));
        }
        let should_forward_mouse_event_to_egui = || {
            // If a dialog is showing, it always captures all mouse events.
            if window
                .active_webview()
                .is_some_and(|webview| self.has_active_dialog_for_webview(webview.id()))
            {
                return true;
            }
            // Otherwise, if the cursor is over the egui interface, forward the event.
            self.last_mouse_position
                .get()
                .is_none_or(|point| self.gui.borrow().is_in_egui_toolbar_rect(point))
        };

        // Handle the event
        let mut consumed = false;
        match event {
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                // Intercept any ScaleFactorChanged events away from EguiGlow::on_window_event, so
                // we can use our own logic for calculating the scale factor and set egui’s
                // scale factor to that value manually.
                let desired_scale_factor = self.hidpi_scale_factor().get();
                let effective_egui_zoom_factor = desired_scale_factor / scale_factor as f32;

                info!(
                    "window scale factor changed to {}, setting egui zoom factor to {}",
                    scale_factor, effective_egui_zoom_factor
                );

                self.gui
                    .borrow()
                    .set_zoom_factor(effective_egui_zoom_factor);

                window.hidpi_scale_factor_changed();

                // Request a winit redraw event, so we can recomposite, update and paint
                // the GUI, and present the new frame.
                self.winit_window.request_redraw();
            },
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Forward,
                ..
            } => {
                window.queue_user_interface_command(UserInterfaceCommand::Forward);
                consumed = true;
            },
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Back,
                ..
            } => {
                window.queue_user_interface_command(UserInterfaceCommand::Back);
                consumed = true;
            },
            WindowEvent::KeyboardInput { .. } | WindowEvent::Ime(_)
                if self.gui.borrow().webview_widget_focused() =>
            {
                // Keyboard events should go to the WebView unless some other GUI
                // component has keyboard focus.
                //
                // TODO: Release focus from the webview if keyboard focus moves past the beginning
                // or end of the web contents.
            },
            ref event => {
                if let WindowEvent::Focused(focused) = event {
                    state.set_window_has_focus(window.clone(), *focused);

                    if !focused {
                        // If the window lost focus, update the gui so that if focus is in web
                        // contents the webview widget can surrender focus to avoid a crash in
                        // accesskit when on_window_event() is called below.
                        //
                        // If the window gained focus, we still need to wait a tick before
                        // requesting focus on the webview widget, so skip it here.
                        self.gui.borrow_mut().update(&state, &window, self);
                    }
                }

                let response = self
                    .gui
                    .borrow_mut()
                    .on_window_event(&self.winit_window, event);

                if response.repaint && *event != WindowEvent::RedrawRequested {
                    self.winit_window.request_redraw();
                }

                // All CursorMoved events, even when forwarded to the WebView, are also
                // forwarded to Gui (above). This is because egui needs to know when
                // the mouse is moving in other parts of the view in order to properly
                // hide tooltips.
                if let WindowEvent::CursorMoved { .. } = event &&
                    !should_forward_mouse_event_to_egui()
                {
                    consumed = false;
                } else {
                    consumed = response.consumed;
                }
            },
        }

        if !consumed && let Some(webview) = window.active_webview() {
            match event {
                WindowEvent::KeyboardInput { event, .. } => {
                    self.handle_keyboard_input(state, &window, event)
                },
                WindowEvent::ModifiersChanged(modifiers) => {
                    self.modifiers_state.set(modifiers.state())
                },
                WindowEvent::MouseInput { state, button, .. } => {
                    self.handle_mouse_button_event(&webview, button, state);
                },
                WindowEvent::CursorMoved { position, .. } => {
                    if self.gui.borrow_mut().restart_pending_tooltip_delay() {
                        self.tooltip_timer.schedule(TOOLTIP_DELAY);
                    }
                    if self.mouse_movement_source() == MouseMovementSource::WindowEvent {
                        self.handle_mouse_move_event(&webview, position);
                    }
                },
                WindowEvent::CursorLeft { .. } => {
                    let webview_rect: Rect<_, _> = webview.size().into();
                    if webview_rect.contains(self.webview_relative_mouse_point.get()) {
                        webview.notify_input_event(InputEvent::MouseLeftViewport(
                            MouseLeftViewportEvent::default(),
                        ));
                    }
                },
                WindowEvent::MouseWheel { delta, .. } => {
                    let (delta_x, delta_y, mode) = match delta {
                        MouseScrollDelta::LineDelta(delta_x, delta_y) => (
                            (delta_x * LINE_WIDTH) as f64,
                            (delta_y * LINE_HEIGHT) as f64,
                            WheelMode::DeltaPixel,
                        ),
                        MouseScrollDelta::PixelDelta(delta) => {
                            (delta.x, delta.y, WheelMode::DeltaPixel)
                        },
                    };

                    // Create wheel event before snapping to the major axis of movement
                    let delta = WheelDelta {
                        x: delta_x,
                        y: delta_y,
                        z: 0.0,
                        mode,
                    };
                    let point = self.webview_relative_mouse_point.get();
                    webview.notify_input_event(InputEvent::Wheel(WheelEvent::new(
                        delta,
                        point.into(),
                        keyboard_modifiers_from_winit_modifiers(self.modifiers_state.get()),
                    )));
                },
                WindowEvent::Touch(touch) => {
                    webview.notify_input_event(InputEvent::Touch(TouchEvent::new(
                        winit_phase_to_touch_event_type(touch.phase),
                        TouchId(touch.id as i32),
                        DevicePoint::new(touch.location.x as f32, touch.location.y as f32).into(),
                        TouchPointerType::Touch,
                    )));
                },
                WindowEvent::PinchGesture { delta, .. } => {
                    webview.adjust_pinch_zoom(
                        delta as f32 + 1.0,
                        self.webview_relative_mouse_point.get(),
                    );
                },
                WindowEvent::CloseRequested => {
                    window.schedule_close();
                },
                WindowEvent::ThemeChanged(theme) => {
                    webview.notify_theme_change(match theme {
                        winit::window::Theme::Light => Theme::Light,
                        winit::window::Theme::Dark => Theme::Dark,
                    });
                },
                WindowEvent::Ime(ime) => match ime {
                    Ime::Enabled => {},
                    Ime::Preedit(text, range) => {
                        // TODO: this naively filters out empty preedits. We have to do this because
                        // winit sends an empty preedit before a commit, which we don't want to send
                        // to the webview. However, empty preedits are also used for cancelations,
                        // which we do want to send to Servo. Right now, winit provides no means to
                        // distinguish synthetic, pre-commit preedits and actual cancelations. This
                        // should be resolved in winit 0.31.0
                        // See: https://github.com/rust-windowing/winit/pull/4768
                        if !text.is_empty() {
                            webview
                                .notify_input_event(InputEvent::Ime(ImeEvent::Update(text, range)));
                        }
                    },
                    Ime::Commit(text) => {
                        webview.notify_input_event(InputEvent::Ime(ImeEvent::Commit(text)));
                    },
                    Ime::Disabled => {
                        // There are two reasons we receive this message from winit:
                        //
                        // 1. The user dismissed the IME. In that case we want to inform Servo
                        //    so it can unfocus the current editable element.
                        // 2. Servo changed focus and requested that we dismiss the IME, which
                        //    in turn triggers this message. We know this is the case when we don't
                        //    expect any IME to be open and shouldn't send any more messages to
                        //    Servo as it might cause unexpected blurring of the newly focused
                        //    element.
                        if self.visible_input_method.take().is_some() {
                            webview.notify_input_event(InputEvent::Ime(ImeEvent::Dismissed));
                        }
                    },
                },
                WindowEvent::DroppedFile(dropped_file) => {
                    if let Ok(url) = Url::from_file_path(&dropped_file) {
                        webview.load(url);
                    } else {
                        log::error!(
                            "Failed to create URL for dropped file ({})",
                            dropped_file.display()
                        );
                    }
                },
                _ => {},
            }
        }
    }

    pub(crate) fn handle_winit_app_event(&self, state: Rc<RunningAppState>, app_event: AppEvent) {
        if let AppEvent::Accessibility(ref event) = app_event {
            match &event.window_event {
                egui_winit::accesskit_winit::WindowEvent::InitialTreeRequested => {
                    state.set_accessibility_active(true);
                },
                egui_winit::accesskit_winit::WindowEvent::ActionRequested(req) => {
                    if req.target_tree != accesskit::TreeId::ROOT {
                        state.servo.forward_accessibility_action(req.clone());
                    }
                },
                egui_winit::accesskit_winit::WindowEvent::AccessibilityDeactivated => {
                    state.set_accessibility_active(false);
                },
            }

            if self
                .gui
                .borrow_mut()
                .handle_accesskit_event(&event.window_event)
            {
                self.winit_window.request_redraw();
            }
        }
    }

    pub(crate) fn handle_winit_device_event(
        &self,
        state: Rc<RunningAppState>,
        device_event: DeviceEvent,
    ) {
        let Some(window) = state.focused_window() else {
            return;
        };
        if let DeviceEvent::MouseMotion { delta } = device_event &&
            let Some(webview) = window.active_webview() &&
            self.pointer_lock_active() &&
            self.mouse_movement_source() == MouseMovementSource::DeviceMotion
        {
            webview.notify_input_event(InputEvent::MouseMove(MouseMoveEvent {
                point: self.webview_relative_mouse_point.get().into(),
                movement: Vector2D::new(delta.0 as f32, delta.1 as f32),
                is_compatibility_event_for_touch: false,
            }));
        }
    }

    pub(crate) fn is_fullscreen_from_document(&self) -> bool {
        self.fullscreen_from_document.get()
    }

    pub(crate) fn handle_xr_window_event(
        &self,
        window_id: winit::window::WindowId,
        event: &WindowEvent,
    ) -> bool {
        let Some(xr_window) = &*self.xr_window.borrow() else {
            return false;
        };
        if xr_window.winit_window.id() != window_id {
            return false;
        }
        match event {
            WindowEvent::CloseRequested | WindowEvent::Destroyed => {
                xr_window.close();
                true
            },
            // This could be extended to support basic input while in a GlWindow WebXR session,
            // see <https://github.com/servo/servo/issues/24774>
            _ => false,
        }
    }
}

impl PlatformWindow for HeadedWindow {
    fn platform_manages_focus(&self) -> bool {
        true
    }

    fn as_headed_window(&self) -> Option<&Self> {
        Some(self)
    }

    fn screen_geometry(&self) -> ScreenGeometry {
        let hidpi_factor = self.hidpi_scale_factor();
        let toolbar_size = Size2D::new(0.0, (self.toolbar_height() * self.hidpi_scale_factor()).0);
        let screen_size = self.screen_size.to_f32() * hidpi_factor;

        // FIXME: In reality, this should subtract screen space used by the system interface
        // elements, but it is difficult to get this value with `winit` currently. See:
        // See https://github.com/rust-windowing/winit/issues/2494
        let available_screen_size = screen_size - toolbar_size;

        let window_rect = DeviceIntRect::from_origin_and_size(
            winit_position_to_euclid_point(self.winit_window.outer_position().unwrap_or_default()),
            winit_size_to_euclid_size(self.winit_window.outer_size()).to_i32(),
        );

        ScreenGeometry {
            size: screen_size.to_i32(),
            available_size: available_screen_size.to_i32(),
            window_rect,
        }
    }

    fn device_hidpi_scale_factor(&self) -> Scale<f32, DeviceIndependentPixel, DevicePixel> {
        Scale::new(self.winit_window.scale_factor() as f32)
    }

    fn hidpi_scale_factor(&self) -> Scale<f32, DeviceIndependentPixel, DevicePixel> {
        self.device_pixel_ratio_override
            .map(Scale::new)
            .unwrap_or_else(|| self.device_hidpi_scale_factor())
    }

    fn update_user_interface_state(&self, _: &RunningAppState, window: &ServoShellWindow) -> bool {
        let title = window
            .active_webview()
            .and_then(|webview| {
                webview
                    .page_title()
                    .filter(|title| !title.is_empty())
                    .or_else(|| webview.url().map(|url| url.to_string()))
            })
            .unwrap_or_else(|| INITIAL_WINDOW_TITLE.to_string());
        if title != *self.last_title.borrow() {
            self.winit_window.set_title(&title);
            *self.last_title.borrow_mut() = title;
        }

        self.gui.borrow_mut().update_webview_data(window)
    }

    fn request_repaint(&self, _: &ServoShellWindow) {
        self.winit_window.request_redraw();
    }

    fn request_resize(&self, _: &WebView, new_outer_size: DeviceIntSize) -> Option<DeviceIntSize> {
        // Allocate space for the window deocrations, but do not let the inner size get
        // smaller than `MIN_WINDOW_INNER_SIZE` or larger than twice the screen size.
        let inner_size = self.winit_window.inner_size();
        let outer_size = self.winit_window.outer_size();
        let decoration_size: DeviceIntSize = Size2D::new(
            outer_size.width - inner_size.width,
            outer_size.height - inner_size.height,
        )
        .cast();

        let screen_size = (self.screen_size.to_f32() * self.hidpi_scale_factor()).to_i32();
        let new_outer_size =
            new_outer_size.clamp(MIN_WINDOW_INNER_SIZE + decoration_size, screen_size * 2);

        if outer_size.width == new_outer_size.width as u32 &&
            outer_size.height == new_outer_size.height as u32
        {
            return Some(new_outer_size);
        }

        let new_inner_size = new_outer_size - decoration_size;
        self.winit_window
            .request_inner_size(PhysicalSize::new(
                new_inner_size.width,
                new_inner_size.height,
            ))
            .map(|resulting_size| {
                // `Some` means that winit applied the resize synchronously, in which case it may
                // not emit a subsequent `WindowEvent::Resized`.
                if self.inner_size.get() != resulting_size {
                    self.inner_size.set(resulting_size);
                    self.window_rendering_context.resize(resulting_size);
                }

                DeviceIntSize::new(
                    resulting_size.width as i32 + decoration_size.width,
                    resulting_size.height as i32 + decoration_size.height,
                )
            })
    }

    fn window_rect(&self) -> DeviceIndependentIntRect {
        let outer_size = self.winit_window.outer_size();
        let scale = self.hidpi_scale_factor();

        let outer_size = winit_size_to_euclid_size(outer_size).to_i32();

        let origin = self
            .winit_window
            .outer_position()
            .map(winit_position_to_euclid_point)
            .unwrap_or_default();
        convert_rect_to_css_pixel(
            DeviceIntRect::from_origin_and_size(origin, outer_size),
            scale,
        )
    }

    fn set_position(&self, point: DeviceIntPoint) {
        self.winit_window
            .set_outer_position::<PhysicalPosition<i32>>(PhysicalPosition::new(point.x, point.y))
    }

    fn set_fullscreen(&self, state: bool) {
        let monitor = self
            .winit_window()
            .current_monitor()
            .or_else(|| self.winit_window.available_monitors().nth(0))
            .expect("No monitor detected");
        if self.fullscreen.get() != state {
            self.winit_window.set_fullscreen(if state {
                Some(winit::window::Fullscreen::Borderless(Some(monitor)))
            } else {
                None
            });
        }
        self.fullscreen.set(state);
        self.fullscreen_from_document.set(state);
    }

    fn get_fullscreen(&self) -> bool {
        self.fullscreen.get()
    }

    fn set_pointer_lock_active(&self, state: bool) {
        self.pointer_lock_active.set(state);
    }

    fn pointer_lock_active(&self) -> bool {
        self.pointer_lock_active.get()
    }

    fn set_mouse_movement_source(&self, value: MouseMovementSource) {
        self.mouse_movement_source.set(value);
    }

    fn mouse_movement_source(&self) -> MouseMovementSource {
        self.mouse_movement_source.get()
    }

    fn set_cursor(&self, cursor: Cursor) {
        let mut current_cursor = self.current_cursor.borrow_mut();
        if *current_cursor != cursor {
            *current_cursor = cursor;
            self.cursor_updated.set(true);
            self.winit_window.request_redraw();
        }
    }

    fn clear_custom_cursors(&self, cursors: &[CursorId]) {
        let mut current = self.current_custom_cursor.borrow_mut();
        if current
            .as_ref()
            .is_some_and(|current| cursors.contains(&current.id))
        {
            *current = None;
        }
    }

    fn id(&self) -> ServoShellWindowId {
        let id: u64 = self.winit_window.id().into();
        id.into()
    }

    #[cfg(feature = "webxr")]
    fn new_glwindow(&self, event_loop: &ActiveEventLoop) -> Rc<dyn servo::webxr::GlWindow> {
        let size = self.winit_window.outer_size();

        let window_attr = winit::window::Window::default_attributes()
            .with_title("Servo XR".to_string())
            .with_inner_size(size)
            .with_visible(false);

        let winit_window = event_loop
            .create_window(window_attr)
            .expect("Failed to create window.");

        let pose = Rc::new(XRWindowPose {
            xr_rotation: Cell::new(Rotation3D::identity()),
            xr_translation: Cell::new(Vector3D::zero()),
        });
        self.xr_window_poses.borrow_mut().push(pose.clone());

        let xr_window = Rc::new(XRWindow {
            winit_window,
            pose,
            quitter: RefCell::new(None),
        });
        *self.xr_window.borrow_mut() = Some(xr_window.clone());
        xr_window
    }

    fn rendering_context(&self) -> Rc<dyn RenderingContext> {
        self.rendering_context.clone()
    }

    fn theme(&self) -> servo::Theme {
        match self.winit_window.theme() {
            Some(winit::window::Theme::Dark) => servo::Theme::Dark,
            Some(winit::window::Theme::Light) | None => servo::Theme::Light,
        }
    }

    fn maximize(&self, _webview: &WebView) {
        self.winit_window.set_maximized(true);
    }

    /// Handle servoshell key bindings that may have been prevented by the page in the active webview.
    fn notify_input_event_handled(
        &self,
        webview: &WebView,
        id: InputEventId,
        result: InputEventResult,
    ) {
        let Some(keyboard_event) = self.pending_keyboard_events.borrow_mut().remove(&id) else {
            return;
        };
        if result.intersects(InputEventResult::DefaultPrevented | InputEventResult::Consumed) {
            return;
        }

        ShortcutMatcher::from_event(keyboard_event.event)
            .shortcut(CMD_OR_CONTROL, '=', || {
                webview.set_page_zoom(webview.page_zoom() + 0.1);
            })
            .shortcut(CMD_OR_CONTROL, '+', || {
                webview.set_page_zoom(webview.page_zoom() + 0.1);
            })
            .shortcut(CMD_OR_CONTROL, '-', || {
                webview.set_page_zoom(webview.page_zoom() - 0.1);
            })
            .shortcut(CMD_OR_CONTROL, '0', || {
                webview.set_page_zoom(1.0);
            })
            .shortcut(CMD_OR_CONTROL, 'R', || webview.reload())
            .shortcut(Modifiers::empty(), Key::Named(NamedKey::F5), || {
                webview.reload()
            });
    }

    fn has_platform_focus(&self) -> bool {
        self.winit_window.has_focus()
    }

    fn show_embedder_control(&self, webview_id: WebViewId, embedder_control: EmbedderControl) {
        let control_id = embedder_control.id();
        match embedder_control {
            EmbedderControl::SelectElement(prompt) => {
                self.add_dialog(webview_id, Dialog::new_select_element_dialog(prompt));
            },
            EmbedderControl::ColorPicker(color_picker) => {
                self.add_dialog(webview_id, Dialog::new_color_picker_dialog(color_picker));
            },
            EmbedderControl::InputMethod(input_method_control) => {
                self.show_ime(control_id, input_method_control);
            },
            EmbedderControl::FilePicker(file_picker) => {
                let waker = RepaintEventLoopWaker::new(self.event_loop_proxy.clone(), self.id());
                self.add_dialog(
                    webview_id,
                    Dialog::new_file_dialog(file_picker, &self.winit_window, waker),
                );
            },
            EmbedderControl::SimpleDialog(simple_dialog) => {
                self.add_dialog(webview_id, Dialog::new_simple_dialog(simple_dialog));
            },
            EmbedderControl::ContextMenu(prompt) => {
                self.add_dialog(webview_id, Dialog::new_context_menu(prompt));
            },
            EmbedderControl::Tooltip(tooltip_control) => {
                self.gui
                    .borrow_mut()
                    .show_tooltip(webview_id, &tooltip_control);
                self.tooltip_timer.schedule(TOOLTIP_DELAY);
            },
        }
    }

    fn hide_embedder_control(&self, webview_id: WebViewId, embedder_control_id: EmbedderControlId) {
        if self.gui.borrow_mut().hide_tooltip(embedder_control_id) {
            self.tooltip_timer.cancel();
        }
        if self.visible_input_method.get() == Some(embedder_control_id) {
            self.visible_input_method.set(None);
            self.winit_window.set_ime_allowed(false);
            return;
        }
        self.remove_dialog(webview_id, embedder_control_id);
    }

    fn show_bluetooth_device_dialog(
        &self,
        webview_id: WebViewId,
        request: BluetoothDeviceSelectionRequest,
    ) {
        self.add_dialog(webview_id, Dialog::new_device_selection_dialog(request));
    }

    fn show_permission_dialog(&self, webview_id: WebViewId, permission_request: PermissionRequest) {
        self.add_dialog(
            webview_id,
            Dialog::new_permission_request_dialog(permission_request),
        );
    }

    fn show_http_authentication_dialog(
        &self,
        webview_id: WebViewId,
        authentication_request: AuthenticationRequest,
    ) {
        self.add_dialog(
            webview_id,
            Dialog::new_authentication_dialog(authentication_request),
        );
    }

    fn dismiss_embedder_controls_for_webview(&self, webview_id: WebViewId) {
        self.dialogs.borrow_mut().remove(&webview_id);
        if self
            .gui
            .borrow_mut()
            .dismiss_tooltips_for_webview(webview_id)
        {
            self.tooltip_timer.cancel();
        }
    }

    fn show_console_message(&self, level: servo::ConsoleLogLevel, message: &str) {
        println!("{message}");
        log::log!(level.into(), "{message}");
    }

    fn notify_accessibility_tree_update(
        &self,
        _webview: WebView,
        tree_update: accesskit::TreeUpdate,
    ) {
        self.gui
            .borrow_mut()
            .notify_accessibility_tree_update(tree_update);
    }

    fn lock_pointer(&self, _use_unadjusted: bool) -> bool {
        // TODO: Properly distinguish adjusted vs unadjusted mouse movement across platforms.
        // The current setup will unconditionally grab the cursor however it can,
        // then set a flag to read mouse movement deltas from DeviceEvent::MouseMotion.
        // On macOS, that event returns OS-adjusted movement values,
        // but on all other platforms it returns unadjusted movement values.
        let locked = self
            .winit_window
            .set_cursor_grab(CursorGrabMode::Locked)
            .or_else(|_| self.winit_window.set_cursor_grab(CursorGrabMode::Confined));
        match locked {
            Ok(_) => {
                self.winit_window.set_cursor_visible(false);
                self.set_pointer_lock_active(true);
                self.set_mouse_movement_source(MouseMovementSource::DeviceMotion);

                true
            },
            Err(e) => {
                warn!("Failed to lock pointer: {:?}", e);
                false
            },
        }
    }

    fn unlock_pointer(&self) -> bool {
        if let Err(e) = self
            .winit_window
            .set_cursor_grab(winit::window::CursorGrabMode::None)
        {
            warn!("Failed to unlock pointer: {:?}", e);
            return false;
        }
        self.winit_window.set_cursor_visible(true);

        self.set_pointer_lock_active(false);
        self.set_mouse_movement_source(MouseMovementSource::WindowEvent);

        true
    }
}

fn winit_phase_to_touch_event_type(phase: TouchPhase) -> TouchEventType {
    match phase {
        TouchPhase::Started => TouchEventType::Down,
        TouchPhase::Moved => TouchEventType::Move,
        TouchPhase::Ended => TouchEventType::Up,
        TouchPhase::Cancelled => TouchEventType::Cancel,
    }
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
fn load_icon(icon_bytes: &[u8]) -> Icon {
    let (icon_rgba, icon_width, icon_height) = {
        use image::{GenericImageView, Pixel};
        let image = image::load_from_memory(icon_bytes).expect("Failed to load icon");
        let (width, height) = image.dimensions();
        let mut rgba = Vec::with_capacity((width * height) as usize * 4);
        for (_, _, pixel) in image.pixels() {
            rgba.extend_from_slice(&pixel.to_rgba().0);
        }
        (rgba, width, height)
    };
    Icon::from_rgba(icon_rgba, icon_width, icon_height).expect("Failed to load icon")
}

#[cfg(feature = "webxr")]
struct XRWindow {
    winit_window: winit::window::Window,
    pose: Rc<XRWindowPose>,
    quitter: RefCell<Option<Quitter>>,
}

impl XRWindow {
    fn close(&self) {
        if let Some(quitter) = self.quitter.borrow().as_ref() {
            quitter.quit();
        }
        self.winit_window.set_visible(false);
    }
}

struct XRWindowPose {
    xr_rotation: Cell<Rotation3D<f32, UnknownUnit, UnknownUnit>>,
    xr_translation: Cell<Vector3D<f32, UnknownUnit>>,
}

#[cfg(feature = "webxr")]
impl servo::webxr::GlWindow for XRWindow {
    fn get_render_target(
        &self,
        device: &mut surfman::Device,
        _context: &mut surfman::Context,
    ) -> servo::webxr::GlWindowRenderTarget {
        self.winit_window.set_visible(true);
        let window_handle = self
            .winit_window
            .window_handle()
            .expect("could not get window handle from window");
        let size = self.winit_window.inner_size();
        let size = Size2D::new(size.width as i32, size.height as i32);
        let native_widget = device
            .connection()
            .create_native_widget_from_window_handle(window_handle, size)
            .expect("Failed to create native widget");
        servo::webxr::GlWindowRenderTarget::NativeWidget(native_widget)
    }

    fn get_rotation(&self) -> Rotation3D<f32, UnknownUnit, UnknownUnit> {
        self.pose.xr_rotation.get()
    }

    fn get_translation(&self) -> Vector3D<f32, UnknownUnit> {
        self.pose.xr_translation.get()
    }

    fn get_mode(&self) -> servo::webxr::GlWindowMode {
        use servo::pref;
        if pref!(dom_webxr_glwindow_red_cyan) {
            servo::webxr::GlWindowMode::StereoRedCyan
        } else if pref!(dom_webxr_glwindow_left_right) {
            servo::webxr::GlWindowMode::StereoLeftRight
        } else if pref!(dom_webxr_glwindow_spherical) {
            servo::webxr::GlWindowMode::Spherical
        } else if pref!(dom_webxr_glwindow_cubemap) {
            servo::webxr::GlWindowMode::Cubemap
        } else {
            servo::webxr::GlWindowMode::Blit
        }
    }

    fn display_handle(&self) -> raw_window_handle::DisplayHandle<'_> {
        self.winit_window
            .display_handle()
            .expect("Every window should have a display handle")
    }

    fn set_quitter(&self, quitter: Quitter) {
        *self.quitter.borrow_mut() = Some(quitter);
    }
}

impl XRWindowPose {
    fn handle_xr_translation(&self, input: &KeyboardEvent) {
        if input.event.state != KeyState::Down {
            return;
        }
        const NORMAL_TRANSLATE: f32 = 0.1;
        const QUICK_TRANSLATE: f32 = 1.0;
        let mut x = 0.0;
        let mut z = 0.0;
        match input.event.key {
            Key::Character(ref k) => match &**k {
                "w" => z = -NORMAL_TRANSLATE,
                "W" => z = -QUICK_TRANSLATE,
                "s" => z = NORMAL_TRANSLATE,
                "S" => z = QUICK_TRANSLATE,
                "a" => x = -NORMAL_TRANSLATE,
                "A" => x = -QUICK_TRANSLATE,
                "d" => x = NORMAL_TRANSLATE,
                "D" => x = QUICK_TRANSLATE,
                _ => return,
            },
            _ => return,
        };
        let (old_x, old_y, old_z) = self.xr_translation.get().to_tuple();
        let vec = Vector3D::new(x + old_x, old_y, z + old_z);
        self.xr_translation.set(vec);
    }

    fn handle_xr_rotation(&self, input: &KeyEvent, modifiers: ModifiersState) {
        if input.state != ElementState::Pressed {
            return;
        }
        let mut x = 0.0;
        let mut y = 0.0;
        match input.logical_key {
            LogicalKey::Named(WinitNamedKey::ArrowUp) => x = 1.0,
            LogicalKey::Named(WinitNamedKey::ArrowDown) => x = -1.0,
            LogicalKey::Named(WinitNamedKey::ArrowLeft) => y = 1.0,
            LogicalKey::Named(WinitNamedKey::ArrowRight) => y = -1.0,
            _ => return,
        };
        if modifiers.shift_key() {
            x *= 10.0;
            y *= 10.0;
        }
        let x: Rotation3D<_, UnknownUnit, UnknownUnit> = Rotation3D::around_x(Angle::degrees(x));
        let y: Rotation3D<_, UnknownUnit, UnknownUnit> = Rotation3D::around_y(Angle::degrees(y));
        let rotation = self.xr_rotation.get().then(&x).then(&y);
        self.xr_rotation.set(rotation);
    }
}

#[derive(Default)]
pub struct TouchEventSimulator {
    pub left_mouse_button_down: Cell<bool>,
}

impl TouchEventSimulator {
    fn maybe_consume_move_button_event(
        &self,
        webview: &WebView,
        button: MouseButton,
        action: ElementState,
        point: DevicePoint,
    ) -> bool {
        if button != MouseButton::Left {
            return false;
        }

        if action == ElementState::Pressed && !self.left_mouse_button_down.get() {
            webview.notify_input_event(InputEvent::Touch(TouchEvent::new(
                TouchEventType::Down,
                TouchId(0),
                point.into(),
                TouchPointerType::Touch,
            )));
            self.left_mouse_button_down.set(true);
        } else if action == ElementState::Released {
            webview.notify_input_event(InputEvent::Touch(TouchEvent::new(
                TouchEventType::Up,
                TouchId(0),
                point.into(),
                TouchPointerType::Touch,
            )));
            self.left_mouse_button_down.set(false);
        }

        true
    }

    fn maybe_consume_mouse_move_event(
        &self,
        webview: &WebView,
        point: Point2D<f32, DevicePixel>,
    ) -> bool {
        if !self.left_mouse_button_down.get() {
            return false;
        }

        webview.notify_input_event(InputEvent::Touch(TouchEvent::new(
            TouchEventType::Move,
            TouchId(0),
            point.into(),
            TouchPointerType::Touch,
        )));
        true
    }
}
