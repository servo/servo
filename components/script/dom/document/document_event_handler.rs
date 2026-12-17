/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::array::from_ref;
use std::cell::Cell;
use std::f64::consts::PI;
use std::mem;
use std::time::{Duration, Instant};

use embedder_traits::{
    Cursor, CursorMetadata, EditingAction, EmbedderMsg, ImeEvent, InputEvent, InputEventId,
    InputEventOutcome, InputEventResult, KeyboardEvent as EmbedderKeyboardEvent, MouseButton,
    MouseButtonAction, MouseButtonEvent, MouseLeftViewportEvent, MouseMoveEvent,
    TouchEvent as EmbedderTouchEvent, TouchEventType, TouchId, TouchPointerType,
    UntrustedNodeAddress, WheelEvent as EmbedderWheelEvent,
};
#[cfg(feature = "gamepad")]
use embedder_traits::{
    GamepadEvent as EmbedderGamepadEvent, GamepadSupportedHapticEffects, GamepadUpdateType,
};
use euclid::{Point2D, Vector2D};
use html5ever::local_name;
use js::context::{JSContext, NoGC};
use keyboard_types::{
    Code, Key, KeyState, KeyboardEvent as KeyboardTypesEvent, Modifiers, NamedKey,
};
use layout_api::{HitTestFlags, ScrollContainerQueryFlags, node_id_from_scroll_id};
use log::warn;
use net_traits::image_cache::{
    Image, ImageCacheResult, ImageOrMetadataAvailable, ImageResponse, PendingImageId,
};
use net_traits::request::InternalRequest;
use pixels::PixelFormat;
use rustc_hash::FxHashMap;
use script_bindings::cell::DomRefCell;
use script_bindings::codegen::GenericBindings::DocumentBinding::DocumentMethods;
use script_bindings::codegen::GenericBindings::ElementBinding::ScrollLogicalPosition;
use script_bindings::codegen::GenericBindings::EventBinding::EventMethods;
#[cfg(feature = "gamepad")]
use script_bindings::codegen::GenericBindings::GamepadBinding::GamepadMappingType;
use script_bindings::codegen::GenericBindings::HTMLElementBinding::HTMLElementMethods;
use script_bindings::codegen::GenericBindings::HTMLLabelElementBinding::HTMLLabelElementMethods;
use script_bindings::codegen::GenericBindings::TouchBinding::TouchMethods;
use script_bindings::codegen::GenericBindings::WindowBinding::{ScrollBehavior, WindowMethods};
use script_bindings::inheritance::Castable;
use script_bindings::num::Finite;
use script_bindings::root::{Dom, DomRoot, DomSlice};
use script_bindings::str::DOMString;
use script_traits::{ConstellationInputEvent, MouseButtons};
use servo_base::generic_channel::GenericSharedMemory;
use servo_base::id::CursorId;
use servo_config::pref;
use servo_constellation_traits::{
    KeyboardScroll, LoadData, NavigationHistoryBehavior, ScriptToConstellationMessage,
};
use servo_url::ServoUrl;
use style::Atom;
use style::values::computed::Image as StyleImage;
use style_traits::CSSPixel;
use url::Url;
use webrender_api::ExternalScrollId;

#[cfg(feature = "gamepad")]
use crate::dom::bindings::codegen::Bindings::PermissionStatusBinding::PermissionName;
use crate::dom::bindings::inheritance::{ElementTypeId, HTMLElementTypeId, NodeTypeId};
use crate::dom::bindings::refcounted::Trusted;
use crate::dom::bindings::root::MutNullableDom;
use crate::dom::bindings::trace::NoTrace;
use crate::dom::document::FireMouseEventType;
use crate::dom::document::editing::editing_action_from_keyboard_event;
use crate::dom::document::focus::FocusableArea;
use crate::dom::document::interactive_element_command::InteractiveElementCommand;
use crate::dom::event::{EventBubbles, EventCancelable, EventComposed, EventFlags};
#[cfg(feature = "gamepad")]
use crate::dom::gamepad::gamepad::{Gamepad, contains_user_gesture};
#[cfg(feature = "gamepad")]
use crate::dom::gamepad::gamepadevent::GamepadEventType;
use crate::dom::html::form_controls::htmlinputelement::HTMLInputElement;
use crate::dom::html::htmldialogelement::HTMLDialogElement;
use crate::dom::html::htmlelement::HTMLElement;
use crate::dom::inputevent::HitTestResult;
use crate::dom::iterators::ShadowIncluding;
use crate::dom::keyboardevent::KeyboardEvent;
use crate::dom::layout_image::fetch_image_for_layout;
use crate::dom::links::htmlhyperlinkelementutils::HyperlinkElement;
use crate::dom::node::focus::FocusTrigger;
use crate::dom::node::{self, Node, NodeTraits};
use crate::dom::pointerevent::{PointerEvent, PointerId};
use crate::dom::types::{
    Element, Event, EventTarget, GlobalScope, HTMLAnchorElement, HTMLImageElement,
    HTMLLabelElement, MouseEvent, Touch, TouchEvent, TouchList, WheelEvent, Window,
};
use crate::dom::window::scrolling_box::{ScrollAxisState, ScrollRequirement, ScrollingBoxAxis};
use crate::dom::window::windowproxy::WindowOpenType;
use crate::drag::drag_gesture::DragGesture;
use crate::navigation::navigate;
use crate::realms::enter_auto_realm;

/// A data structure used for tracking the state of a particular mouse button's clicks.
/// This is used to determine when to fire click events and for click counting. Click
/// counts can be reset to 0 if a mouse button event happens at a sufficient distance or
/// time from the previous one.
///
/// From <https://w3c.github.io/uievents/#current-click-count>:
/// > Implementations MUST maintain the current click count when generating mouse
/// > events. This MUST be a non-negative integer indicating the number of consecutive
/// > clicks of a pointing device button within a specific time. The delay after which
/// > the count resets is specific to the environment configuration.
#[derive(Default, JSTraceable, MallocSizeOf)]
struct ButtonClickState {
    #[no_trace]
    down_point: Option<Point2D<f32, CSSPixel>>,
    last_click_time: Option<Instant>,
    #[no_trace]
    last_click_point: Option<Point2D<f32, CSSPixel>>,
    click_count: usize,
}

impl ButtonClickState {
    fn reset_click_count(&mut self) {
        self.click_count = 0;
        self.last_click_time = None;
        self.last_click_point = None;
    }

    fn increment_click_count(&mut self, point: Point2D<f32, CSSPixel>) -> usize {
        self.last_click_time = Some(Instant::now());
        self.last_click_point = Some(point);
        self.click_count += 1;
        self.click_count
    }
}

#[derive(Default, JSTraceable, MallocSizeOf)]
struct MouseClickTracker {
    state: FxHashMap<NoTrace<MouseButton>, ButtonClickState>,
}

impl MouseClickTracker {
    fn on_mouse_down(&mut self, button: MouseButton, point_in_frame: Point2D<f32, CSSPixel>) {
        for (state_button, state) in &mut self.state {
            if state_button.0 != button {
                state.reset_click_count();
            }
        }

        let state = self.state.entry(NoTrace(button)).or_default();
        state.down_point = Some(point_in_frame);

        let (Some(previous_point), Some(previous_time)) =
            (state.last_click_point, state.last_click_time)
        else {
            return;
        };

        let double_click_timeout =
            Duration::from_millis(pref!(dom_document_dblclick_timeout) as u64);
        let double_click_distance_threshold = pref!(dom_document_dblclick_dist) as u64;

        // Calculate distance between this click and the previous click.
        let line = point_in_frame - previous_point;
        let distance = (line.dot(line) as f64).sqrt();
        if Instant::now().duration_since(previous_time) > double_click_timeout ||
            distance > double_click_distance_threshold as f64
        {
            state.reset_click_count();
        }
    }

    fn on_mouse_up(
        &mut self,
        button: MouseButton,
        point_in_frame: Point2D<f32, CSSPixel>,
    ) -> usize {
        self.state
            .entry(NoTrace(button))
            .or_default()
            .increment_click_count(point_in_frame)
    }

    fn click_count_for(&self, button: MouseButton) -> usize {
        self.state
            .get(&NoTrace(button))
            .map_or(0, |state| state.click_count)
    }

    fn take_last_mouse_button_down_point(
        &mut self,
        mouse_button: MouseButton,
    ) -> Option<Point2D<f32, CSSPixel>> {
        self.state
            .get_mut(&NoTrace(mouse_button))
            .and_then(|state| state.down_point.take())
    }

    fn reset_all(&mut self) {
        for state in self.state.values_mut() {
            state.reset_click_count();
        }
    }
}

#[derive(Default, JSTraceable, MallocSizeOf)]
struct PendingInputEvents {
    /// Pending input events, to be handled at the next rendering opportunity.
    #[no_trace]
    pending_input_events: Vec<ConstellationInputEvent>,
    /// The index of the last mouse move event in the pending input events queue.
    mouse_move_event_index: Option<usize>,
    /// The [`InputEventId`]s of mousemove events that have been coalesced.
    #[no_trace]
    coalesced_mouse_move_event_ids: Vec<InputEventId>,
    /// The index of the last wheel event in the pending input events queue.
    /// This is non-standard behaviour.
    /// According to <https://www.w3.org/TR/pointerevents/#dfn-coalesced-events>,
    /// we should only coalesce `pointermove` events.
    wheel_event_index: Option<usize>,
    /// The [`InputEventId`]s of wheel events that have been coalesced.
    #[no_trace]
    coalesced_wheel_event_ids: Vec<InputEventId>,
}

#[derive(Clone, Debug, Hash, Eq, PartialEq, MallocSizeOf)]
struct CustomCursorKey {
    url: Url,
    hotspot: Option<(u32, u32)>,
}

#[derive(MallocSizeOf)]
enum CustomCursorFetchResult {
    Fail,
    Pending,
    Loaded(CursorId),
}

/// The [`DocumentEventHandler`] is a structure responsible for handling input events for
/// the [`crate::Document`] and storing data related to event handling. It exists to
/// decrease the size of the [`crate::Document`] structure.
#[derive(JSTraceable, MallocSizeOf)]
#[cfg_attr(crown, crown::unrooted_must_root_lint::must_root)]
pub(crate) struct DocumentEventHandler {
    /// The [`Window`] element for this [`DocumentEventHandler`].
    window: Dom<Window>,
    /// Input events waiting for the next "update the rendering", with the state used to
    /// coalesce them.
    pending_input_state: DomRefCell<PendingInputEvents>,
    /// State that is stored to track and count clicks per-mouse button.
    button_click_state: DomRefCell<MouseClickTracker>,
    /// The current button state of the mouse. This is used to ensure that
    /// `pointerup` and `pointerdown` events are only sent when transitioning from
    /// having no mouse buttons pressed to having any and vice-versa.
    #[no_trace]
    mouse_button_state: Cell<MouseButtons>,
    /// The element that is currently hovered by the cursor.
    current_hover_target: MutNullableDom<Element>,
    /// The element that was most recently activated during a mouse button press or touch
    /// event.
    current_active_element: MutNullableDom<Element>,
    /// The element that was most recently clicked.
    most_recently_clicked_element: MutNullableDom<Element>,
    /// The most recent mouse movement point, used for processing `mouseleave` events.
    #[no_trace]
    most_recent_mousemove_point: Cell<Option<Point2D<f32, CSSPixel>>>,
    /// The currently set [`Cursor`] or `None` if the `Document` isn't being hovered
    /// by the cursor.
    #[no_trace]
    current_cursor: Cell<Option<Cursor>>,
    /// Registry of decoded cursor images. This is populated on demand when the user hovers over an
    /// item that uses a custom cursor image. The cursor image data is sent to the embedder for
    /// storage.
    #[no_trace]
    custom_cursor_registry: DomRefCell<FxHashMap<CustomCursorKey, CustomCursorFetchResult>>,
    /// <http://w3c.github.io/touch-events/#dfn-active-touch-point>
    active_touch_points: DomRefCell<Vec<Dom<Touch>>>,
    /// Whether the current touch sequence may still generate compatibility mouse events.
    touch_sequence_click_allowed: Cell<bool>,
    /// Whether the `touchstart` of the current touch sequence was consumed by script,
    /// which disables the touch slop.
    touchstart_canceled: Cell<bool>,
    /// The active keyboard modifiers for the WebView. This is updated when receiving any input event.
    #[no_trace]
    active_keyboard_modifiers: Cell<Modifiers>,
    /// Map from touch identifier to pointer ID for active touch points
    active_pointer_ids: DomRefCell<FxHashMap<i32, i32>>,
    /// Counter for generating unique pointer IDs for touch inputs
    next_touch_pointer_id: Cell<i32>,
    /// A map holding information about currently registered access key handlers.
    access_key_handlers: DomRefCell<FxHashMap<NoTrace<Code>, Dom<HTMLElement>>>,
    /// Map from pointer ID to pending pointer capture target override element.
    /// This is set by setPointerCapture and cleared by releasePointerCapture.
    /// <https://w3c.github.io/pointerevents/#pointer-capture>
    pending_pointer_capture: DomRefCell<FxHashMap<i32, Dom<Element>>>,
    /// Map from pointer ID to the actual/current pointer capture target.
    /// Updated during process_pending_pointer_capture when events are dispatched.
    pointer_capture_target: DomRefCell<FxHashMap<i32, Dom<Element>>>,
    /// The current drag gesture, if one exists. Events that affect this drag
    /// gesture will be forwarded to it.
    drag_gesture: DomRefCell<Option<DragGesture>>,

    last_tooltip: DomRefCell<Option<String>>,
}

impl DocumentEventHandler {
    pub(crate) fn new(window: &Window) -> Self {
        Self {
            window: Dom::from_ref(window),
            pending_input_state: Default::default(),
            button_click_state: Default::default(),
            mouse_button_state: Cell::new(MouseButtons::empty()),
            current_hover_target: Default::default(),
            current_active_element: Default::default(),
            most_recently_clicked_element: Default::default(),
            most_recent_mousemove_point: Default::default(),
            current_cursor: Default::default(),
            custom_cursor_registry: Default::default(),
            active_touch_points: Default::default(),
            touch_sequence_click_allowed: Cell::new(true),
            touchstart_canceled: Cell::new(false),
            active_keyboard_modifiers: Default::default(),
            active_pointer_ids: Default::default(),
            next_touch_pointer_id: Cell::new(1),
            access_key_handlers: Default::default(),
            pending_pointer_capture: Default::default(),
            pointer_capture_target: Default::default(),
            drag_gesture: Default::default(),
            last_tooltip: Default::default(),
        }
    }

    /// Note a pending input event, to be processed at the next `update_the_rendering` task.
    pub(crate) fn note_pending_input_event(&self, event: ConstellationInputEvent) {
        let pending = &mut *self.pending_input_state.borrow_mut();
        if matches!(event.event.event, InputEvent::MouseMove(..)) {
            // First try to replace any existing mouse move event.
            if let Some(index) = pending.mouse_move_event_index &&
                let Some(mouse_move_event) = pending.pending_input_events.get_mut(index)
            {
                let old_event = mem::replace(mouse_move_event, event);
                if let (InputEvent::MouseMove(old), InputEvent::MouseMove(new)) =
                    (&old_event.event.event, &mut mouse_move_event.event.event)
                {
                    new.movement += old.movement;
                }
                pending
                    .coalesced_mouse_move_event_ids
                    .push(old_event.event.id);
                return;
            }

            pending.mouse_move_event_index = Some(pending.pending_input_events.len());
        }

        if let InputEvent::Wheel(ref new_wheel_event) = event.event.event {
            // Coalesce with any existing pending wheel event by summing deltas.
            if let Some(index) = pending.wheel_event_index &&
                let Some(existing_constellation_wheel_event) =
                    pending.pending_input_events.get_mut(index) &&
                let InputEvent::Wheel(ref mut existing_wheel_event) =
                    existing_constellation_wheel_event.event.event &&
                existing_wheel_event.delta.mode == new_wheel_event.delta.mode
            {
                pending
                    .coalesced_wheel_event_ids
                    .push(existing_constellation_wheel_event.event.id);
                existing_wheel_event.delta.x += new_wheel_event.delta.x;
                existing_wheel_event.delta.y += new_wheel_event.delta.y;
                existing_wheel_event.delta.z += new_wheel_event.delta.z;
                existing_wheel_event.point = new_wheel_event.point;
                existing_constellation_wheel_event.event.id = event.event.id;
                return;
            }

            pending.wheel_event_index = Some(pending.pending_input_events.len());
        }

        pending.pending_input_events.push(event);
    }

    /// Whether or not this [`Document`] has any pending input events to be processed during
    /// "update the rendering."
    pub(crate) fn has_pending_input_events(&self) -> bool {
        !self
            .pending_input_state
            .borrow()
            .pending_input_events
            .is_empty()
    }

    fn insert_custom_cursor(
        &self,
        key: &CustomCursorKey,
        cursor_fetch_result: CustomCursorFetchResult,
    ) -> Option<CustomCursorFetchResult> {
        self.custom_cursor_registry
            .borrow_mut()
            .insert(key.clone(), cursor_fetch_result)
    }

    pub(crate) fn alternate_action_keyboard_modifier_active(&self) -> bool {
        #[cfg(target_os = "macos")]
        {
            self.active_keyboard_modifiers
                .get()
                .contains(Modifiers::META)
        }
        #[cfg(not(target_os = "macos"))]
        {
            self.active_keyboard_modifiers
                .get()
                .contains(Modifiers::CONTROL)
        }
    }

    fn take_pending_input_events(&self, no_gc: &NoGC) -> PendingInputEvents {
        mem::take(&mut *self.pending_input_state.safe_borrow_mut(no_gc))
    }

    /// Clear pending input events that will never be dispatched and notify the embedder.
    pub(crate) fn clear_pending_events_and_notify_embedder(&self, no_gc: &NoGC) {
        let PendingInputEvents {
            pending_input_events,
            coalesced_mouse_move_event_ids,
            coalesced_wheel_event_ids,
            ..
        } = self.take_pending_input_events(no_gc);

        let outcomes: Vec<_> = pending_input_events
            .into_iter()
            .map(|event| event.event.id)
            .chain(coalesced_mouse_move_event_ids)
            .chain(coalesced_wheel_event_ids)
            .map(|id| InputEventOutcome {
                id,
                result: InputEventResult::DispatchFailed,
            })
            .collect();

        if outcomes.is_empty() {
            return;
        }
        self.window
            .send_to_embedder(EmbedderMsg::InputEventsHandled(
                self.window.webview_id(),
                outcomes,
            ));
    }

    pub(crate) fn handle_pending_input_events(&self, cx: &mut JSContext) {
        debug_assert!(
            self.has_pending_input_events(),
            "handle_pending_input_events called with no events"
        );
        let mut realm = enter_auto_realm(cx, &*self.window);
        let cx = &mut realm.current_realm();

        let PendingInputEvents {
            pending_input_events,
            mut coalesced_mouse_move_event_ids,
            mut coalesced_wheel_event_ids,
            ..
        } = self.take_pending_input_events(cx.no_gc());

        let mut input_event_outcomes = Vec::with_capacity(
            pending_input_events.len() +
                coalesced_mouse_move_event_ids.len() +
                coalesced_wheel_event_ids.len(),
        );
        // TODO: For some of these we still aren't properly calculating whether or not
        // the event was handled or if `preventDefault()` was called on it. Each of
        // these cases needs to be examined and some of them either fire more than one
        // event or fire events later. We have to make a good decision about what to
        // return to the embedder when that happens.
        for event in pending_input_events {
            self.active_keyboard_modifiers
                .set(event.active_keyboard_modifiers);
            let result = match event.event.event {
                InputEvent::MouseButton(mouse_button_event) => {
                    self.handle_native_mouse_button_event(cx, mouse_button_event, &event);
                    InputEventResult::default()
                },
                InputEvent::MouseMove(_) => {
                    self.handle_native_mouse_move_event(cx, &event);
                    input_event_outcomes.extend(
                        mem::take(&mut coalesced_mouse_move_event_ids)
                            .into_iter()
                            .map(|id| InputEventOutcome {
                                id,
                                result: InputEventResult::default(),
                            }),
                    );
                    InputEventResult::default()
                },
                InputEvent::MouseLeftViewport(mouse_leave_event) => {
                    self.handle_mouse_left_viewport_event(cx, &event, &mouse_leave_event);
                    InputEventResult::default()
                },
                InputEvent::Touch(touch_event) => self.handle_touch_event(cx, touch_event, &event),
                InputEvent::Wheel(wheel_event) => {
                    let result = self.handle_wheel_event(cx, wheel_event, &event);
                    input_event_outcomes.extend(
                        mem::take(&mut coalesced_wheel_event_ids)
                            .into_iter()
                            .map(|id| InputEventOutcome { id, result }),
                    );
                    result
                },
                InputEvent::Keyboard(keyboard_event) => {
                    self.handle_keyboard_event(cx, keyboard_event)
                },
                InputEvent::Ime(ime_event) => self.handle_ime_event(cx, ime_event),
                #[cfg(feature = "gamepad")]
                InputEvent::Gamepad(gamepad_event) => {
                    self.handle_gamepad_event(gamepad_event);
                    InputEventResult::default()
                },
                InputEvent::EditingAction(clipboard_action) => {
                    let document = self.window.Document();
                    let focused_node = document
                        .focus_handler()
                        .focused_area()
                        .dom_anchor(&document);
                    let editing_context = document.editing_context(cx.no_gc(), &focused_node);
                    document.handle_clipboard_action(cx, &editing_context, clipboard_action)
                },
            };

            input_event_outcomes.push(InputEventOutcome {
                id: event.event.id,
                result,
            });
        }

        self.notify_embedder_that_events_were_handled(input_event_outcomes);
    }

    fn notify_embedder_that_events_were_handled(
        &self,
        input_event_outcomes: Vec<InputEventOutcome>,
    ) {
        // Wait to to notify the embedder that the event was handled until all pending DOM
        // event processing is finished.
        let trusted_window = Trusted::new(&*self.window);
        self.window
            .as_global_scope()
            .task_manager()
            .dom_manipulation_task_source()
            .queue_unconditionally(task!(notify_webdriver_input_event_completed: move || {
                let window = trusted_window.root();
                window.send_to_embedder(
                    EmbedderMsg::InputEventsHandled(window.webview_id(), input_event_outcomes));
            }));
    }

    /// When an event should be fired on the element that has focus, this returns the target. If
    /// there is no associated element with the focused area (such as when the viewport is focused),
    /// then the body is returned. If no body is returned then the `Window` is returned.
    ///
    /// From <https://w3c.github.io/uievents/#events-keyboard-event-order>:
    /// > The event target of a key event is the currently focused element which is
    /// > processing the keyboard activity. This is often an HTML input element or a textual
    /// > element which is editable, but MAY be an element defined by the host language to
    /// > accept keyboard input for non-text purposes, such as the activation of an
    /// > accelerator key or trigger of some other behavior. If no suitable element is in
    /// > focus, the event target will be the HTML body element if available, otherwise the
    /// > root element.
    pub(crate) fn target_for_events_following_focus(&self) -> DomRoot<EventTarget> {
        let document = self.window.Document();
        match &*document.focus_handler().focused_area() {
            FocusableArea::Node { node, .. } => DomRoot::from_ref(node.upcast()),
            FocusableArea::IFrameViewport { iframe_element, .. } => {
                DomRoot::from_ref(iframe_element.upcast())
            },
            FocusableArea::Viewport => document
                .GetBody()
                .map(DomRoot::upcast)
                .or_else(|| document.GetDocumentElement().map(DomRoot::upcast))
                .unwrap_or_else(|| DomRoot::from_ref(self.window.upcast())),
        }
    }

    pub(crate) fn set_cursor(&self, cursor: Option<Cursor>) {
        if cursor == self.current_cursor.get() {
            return;
        }
        self.current_cursor.set(cursor);
        self.window.send_to_embedder(EmbedderMsg::SetCursor(
            self.window.webview_id(),
            cursor.unwrap_or_default(),
        ));
    }

    /// Clear any loaded cursors from the cursor registry and instructs the embedder to
    /// clear any references to those cursors.
    pub(crate) fn clear_custom_cursors(&self) {
        let cursors = self
            .custom_cursor_registry
            .borrow_mut()
            .drain()
            .filter_map(|(_, cursor_fetch_status)| {
                if let CustomCursorFetchResult::Loaded(cursor_id) = cursor_fetch_status {
                    Some(cursor_id)
                } else {
                    None
                }
            })
            .collect::<Vec<_>>();

        if cursors.is_empty() {
            return;
        }

        self.window
            .send_to_embedder(EmbedderMsg::ClearCursors(self.window.webview_id(), cursors));
    }

    fn process_hit_test_cursor(&self, hit_test_result: &HitTestResult) -> Cursor {
        // Process cursor images, looking for the first one that is in the registry, fallback to
        // querying from the image cache
        hit_test_result
            .custom_cursors
            .iter()
            .find_map(|cursor_image| {
                let StyleImage::Url(url) = &cursor_image.image else {
                    return None;
                };
                let url = url.url()?;

                let hotspot = if cursor_image.has_hotspot {
                    Some((cursor_image.hotspot_x as u32, cursor_image.hotspot_y as u32))
                } else {
                    None
                };

                let key = CustomCursorKey {
                    url: (**url).clone(),
                    hotspot,
                };

                if let Some(cursor_fetch_result) =
                    self.custom_cursor_registry.borrow_mut().get(&key)
                {
                    match cursor_fetch_result {
                        CustomCursorFetchResult::Fail | CustomCursorFetchResult::Pending => None,
                        CustomCursorFetchResult::Loaded(cursor_id) => {
                            Some(Cursor::Image(*cursor_id))
                        },
                    }
                } else {
                    self.handle_cursor_url(&hit_test_result.node, key)
                }
            })
            .unwrap_or(Cursor::Named(hit_test_result.named_cursor))
    }

    fn handle_cursor_url(&self, node: &Node, key: CustomCursorKey) -> Option<Cursor> {
        let cache_result = self.window.image_cache().get_cached_image_status(
            ServoUrl::from_url(key.url.clone()),
            self.window.origin().immutable(),
            None,
        );
        match cache_result {
            ImageCacheResult::Available(ImageOrMetadataAvailable::ImageAvailable {
                image, ..
            }) => self.process_cursor_image_response(image, key),
            ImageCacheResult::Available(ImageOrMetadataAvailable::MetadataAvailable(_, id)) |
            ImageCacheResult::Pending(id) => {
                // If there are no cursor image callbacks associated with this pending image id,
                // register a callback and add a listener for the image load response.
                self.register_cursor_image_cache_callback(id, key);
                None
            },
            ImageCacheResult::ReadyForRequest(id) => {
                // If the result is ReadyForRequest, then there are no pending loads for this image
                // id. Register a callback and add a listener, then trigger the fetch job.
                let url = key.url.clone().into();
                self.register_cursor_image_cache_callback(id, key);
                fetch_image_for_layout(
                    url,
                    node,
                    id,
                    InternalRequest::No,
                    self.window.image_cache().clone(),
                );
                None
            },
            ImageCacheResult::FailedToLoadOrDecode => {
                self.insert_custom_cursor(&key, CustomCursorFetchResult::Fail);
                None
            },
        }
    }

    fn register_cursor_image_cache_callback(&self, id: PendingImageId, key: CustomCursorKey) {
        self.insert_custom_cursor(&key, CustomCursorFetchResult::Pending);

        let document = self.window.Document();
        self.window
            .register_image_cache_listener(id, move |response, cx| {
                // If the Document is no longer tracking the load of this cursor then exit early.
                let event_handler = document.event_handler();
                if !matches!(
                    event_handler.custom_cursor_registry.borrow().get(&key),
                    Some(CustomCursorFetchResult::Pending)
                ) {
                    return;
                }

                let image = match response.response {
                    ImageResponse::Loaded(image, ..) => image,
                    ImageResponse::MetadataLoaded(..) => {
                        return;
                    },
                    ImageResponse::FailedToLoadOrDecode => {
                        event_handler.insert_custom_cursor(&key, CustomCursorFetchResult::Fail);
                        return;
                    },
                };

                event_handler.process_cursor_image_response(image, key.clone());

                // Trigger a new hit test to update the cursor, if necessary
                event_handler.handle_refresh_cursor(cx);
            })
    }

    /// Rasterizes a loaded cursor file if necessary and notifies the embedder about it.
    fn process_cursor_image_response(&self, image: Image, key: CustomCursorKey) -> Option<Cursor> {
        let send_rasterized_cursor_image_to_embedder =
            |raster_image: &pixels::RasterImage| -> Cursor {
                let frame = raster_image.first_frame();
                let format = match raster_image.format {
                    PixelFormat::K8 => embedder_traits::PixelFormat::K8,
                    PixelFormat::KA8 => embedder_traits::PixelFormat::KA8,
                    PixelFormat::RGB8 => embedder_traits::PixelFormat::RGB8,
                    PixelFormat::RGBA8 => embedder_traits::PixelFormat::RGBA8,
                    PixelFormat::BGRA8 => embedder_traits::PixelFormat::BGRA8,
                };

                let embedder_image = embedder_traits::Image::new(
                    frame.width,
                    frame.height,
                    std::sync::Arc::new(GenericSharedMemory::from_arc_vec(
                        raster_image.bytes.clone(),
                    )),
                    raster_image.frames[0].byte_range.clone(),
                    format,
                );
                let cursor_id = CursorId::new();
                let _ = self.insert_custom_cursor(&key, CustomCursorFetchResult::Loaded(cursor_id));

                // From <https://drafts.csswg.org/css-ui-3/#cursor>:
                // > If the values are omitted, then the natural hotspot defined inside the
                // > image resource itself is used. If it has no natural hotspot, the top left
                // > corner of the image is used, as if 0 0 were provided.
                //
                // > If the X or Y coordinates of the hotspot (whether specified explicitly or taken
                // > from the image) fall outside of the cursor image, they must be clamped
                // > (independently) to fit.
                let hotspot = key
                    .hotspot
                    .map(|(x, y)| {
                        (
                            x.min(embedder_image.width.saturating_sub(1)),
                            y.min(embedder_image.height.saturating_sub(1)),
                        )
                    })
                    .unwrap_or_default();

                // Register the cursor in the embedder
                self.window.send_to_embedder(EmbedderMsg::RegisterCursor(
                    self.window.webview_id(),
                    cursor_id,
                    embedder_image,
                    CursorMetadata {
                        url: key.url,
                        hotspot,
                    },
                ));
                Cursor::Image(cursor_id)
            };

        match image {
            Image::Raster(raster_image) => {
                Some(send_rasterized_cursor_image_to_embedder(&raster_image))
            },
            Image::Vector(_) => {
                // TODO: Handle vector images
                error!("Custom cursor icons currently do not support vector images!");
                None
            },
        }
    }

    fn handle_mouse_left_viewport_event(
        &self,
        cx: &mut JSContext,
        input_event: &ConstellationInputEvent,
        mouse_leave_event: &MouseLeftViewportEvent,
    ) {
        if let Some(current_hover_target) = self.current_hover_target.get() {
            current_hover_target.set_hover_state_on_inclusive_ancestors(cx.no_gc(), false);

            if let Some(hit_test_result) =
                self.most_recent_mousemove_point.get().and_then(|point| {
                    self.window
                        .hit_test_from_point_in_viewport(cx, HitTestFlags::empty(), point)
                })
            {
                let mouse_out_event = MouseEvent::new_for_platform_motion_event(
                    cx,
                    &self.window,
                    FireMouseEventType::Out,
                    &hit_test_result,
                    input_event,
                );

                // Fire pointerout before mouseout
                mouse_out_event
                    .to_pointer_hover_event(cx, "pointerout")
                    .upcast::<Event>()
                    .fire(cx, current_hover_target.upcast());

                mouse_out_event
                    .upcast::<Event>()
                    .fire(cx, current_hover_target.upcast());

                self.handle_mouse_enter_leave_event(
                    cx,
                    current_hover_target.upcast(),
                    None,
                    FireMouseEventType::Leave,
                    &hit_test_result,
                    input_event,
                );
            }
        }

        // We do not want to always inform the embedder that cursor has been set to the
        // default cursor, in order to avoid a timing issue when moving between `<iframe>`
        // elements. There is currently no way to control which `SetCursor` message will
        // reach the embedder first. This is safer when leaving the `WebView` entirely.
        if !mouse_leave_event.focus_moving_to_another_iframe {
            // If focus is moving to another frame, it will decide what the new status
            // text is, but if this mouse leave event is leaving the WebView entirely,
            // then clear it.
            self.window
                .send_to_embedder(EmbedderMsg::Status(self.window.webview_id(), None));

            self.set_cursor(None);
        } else {
            self.current_cursor.set(None);
        }

        self.hide_alt_image_tooltip();

        self.current_hover_target.set(None);
        self.most_recent_mousemove_point.set(None);
    }

    fn handle_mouse_enter_leave_event(
        &self,
        cx: &mut JSContext,
        event_target: &Node,
        related_target: Option<&Node>,
        event_type: FireMouseEventType,
        hit_test_result: &HitTestResult,
        input_event: &ConstellationInputEvent,
    ) {
        assert!(matches!(
            event_type,
            FireMouseEventType::Enter | FireMouseEventType::Leave
        ));

        let is_compatibility_event_for_touch = input_event.is_compatibility_event_for_touch();

        let common_ancestor = match related_target.as_ref() {
            Some(related_target) => event_target
                .common_ancestor_in_flat_tree(cx.no_gc(), related_target)
                .unwrap_or_else(|| DomRoot::from_ref(event_target)),
            None => DomRoot::from_ref(event_target),
        };

        // We need to create a target chain in case the event target shares
        // its boundaries with its ancestors.
        let mut targets: Vec<_> = event_target
            .inclusive_ancestors_in_flat_tree_unrooted(cx.no_gc())
            .take_while(|node| *node != *common_ancestor)
            .map(|node| node.as_rooted())
            .collect();

        // The order for dispatching mouseenter/pointerenter events starts from the topmost
        // common ancestor of the event target and the related target.
        if event_type == FireMouseEventType::Enter {
            targets.reverse();
        }

        let pointer_event_name = match event_type {
            FireMouseEventType::Enter => "pointerenter",
            FireMouseEventType::Leave => "pointerleave",
            _ => unreachable!(),
        };

        for target in targets {
            let mouse_event = MouseEvent::new_for_platform_motion_event(
                cx,
                &self.window,
                event_type,
                hit_test_result,
                input_event,
            );
            mouse_event
                .upcast::<Event>()
                .set_related_target(related_target.as_ref().map(|target| target.upcast()));

            // Fire pointer event before mouse event
            if !is_compatibility_event_for_touch {
                mouse_event
                    .to_pointer_hover_event(cx, pointer_event_name)
                    .upcast::<Event>()
                    .fire(cx, target.upcast());
            }

            // Fire mouse event
            mouse_event.upcast::<Event>().fire(cx, target.upcast());
        }
    }

    /// <https://w3c.github.io/uievents/#handle-native-mouse-move>
    fn handle_native_mouse_move_event(
        &self,
        cx: &mut JSContext,
        input_event: &ConstellationInputEvent,
    ) {
        let is_compatibility_event_for_touch = input_event.is_compatibility_event_for_touch();

        // First check if the capture target is disconnected and release it if so.
        // This must happen before any pointer event fires.
        let pointer_id = PointerId::Mouse as i32;
        let released_disconnected = !is_compatibility_event_for_touch &&
            self.release_disconnected_pointer_capture(cx, pointer_id, "mouse", true);

        let hit_test_flags = if self
            .drag_gesture
            .borrow()
            .as_ref()
            .is_some_and(DragGesture::need_dom_position_from_hit_test)
        {
            HitTestFlags::IncludeDomPosition
        } else {
            HitTestFlags::empty()
        };

        // Always do full hit test so we can keep `current_hover_target` in sync
        // with the actual element under the pointer. Boundary events for hover
        // transitions are suppressed while pointer capture is active: per spec,
        // pointer events are retargeted to the capture element.
        let Some(hit_test_result) =
            self.window
                .hit_test_from_input_event(cx, hit_test_flags, input_event)
        else {
            return;
        };

        {
            let mut maybe_drag_gesture = self.drag_gesture.borrow_mut();
            if maybe_drag_gesture.as_mut().is_some_and(|drag_gesture| {
                !drag_gesture.handle_mouse_move_event(cx, input_event, &hit_test_result)
            }) {
                *maybe_drag_gesture = None;
            }
        }

        let old_mouse_move_point = self
            .most_recent_mousemove_point
            .replace(Some(hit_test_result.point_in_frame));
        let movement = match input_event.event.event {
            InputEvent::MouseMove(ref event) => event.movement,
            _ => Vector2D::zero(),
        };
        // Always dispatch compatibility `mousemove` events, even at the same
        // point as the previous one.
        if !is_compatibility_event_for_touch &&
            old_mouse_move_point == Some(hit_test_result.point_in_frame) &&
            movement == Vector2D::zero()
        {
            return;
        }

        // Update the cursor when the mouse moves, if it has changed.
        self.set_cursor(Some(self.process_hit_test_cursor(&hit_test_result)));

        let Some(new_target) = hit_test_result
            .node
            .inclusive_ancestors(ShadowIncluding::Yes)
            .find_map(DomRoot::downcast::<Element>)
        else {
            return;
        };

        let capture_is_active = !is_compatibility_event_for_touch &&
            self.get_pointer_capture_target(pointer_id).is_some();
        let old_hover_target = self.current_hover_target.get();
        let target_has_changed = old_hover_target
            .as_ref()
            .is_none_or(|old_target| *old_target != new_target);

        let pointer_lock_target = self
            .window
            .script_thread()
            .get_pointer_lock_element(self.window.webview_id());

        // Here we know the target has changed, so we must update the state,
        // dispatch mouseout to the previous one, mouseover to the new one.
        if target_has_changed && pointer_lock_target.is_none() {
            // Dispatch pointerout/mouseout and pointerleave/mouseleave to previous target.
            if let Some(old_target) = self.current_hover_target.get() {
                let old_target_is_ancestor_of_new_target = old_target
                    .upcast::<Node>()
                    .is_ancestor_of(cx.no_gc(), new_target.upcast::<Node>());

                // If the old target is an ancestor of the new target, this can be skipped
                // completely, since the node's hover state will be reset below.
                if !old_target_is_ancestor_of_new_target {
                    old_target.set_hover_state_on_inclusive_ancestors(cx.no_gc(), false);
                }

                if !capture_is_active {
                    let mouse_out_event = MouseEvent::new_for_platform_motion_event(
                        cx,
                        &self.window,
                        FireMouseEventType::Out,
                        &hit_test_result,
                        input_event,
                    );
                    mouse_out_event
                        .upcast::<Event>()
                        .set_related_target(Some(new_target.upcast()));

                    // Fire pointerout before mouseout
                    if !is_compatibility_event_for_touch {
                        mouse_out_event
                            .to_pointer_hover_event(cx, "pointerout")
                            .upcast::<Event>()
                            .fire(cx, old_target.upcast());
                    }

                    mouse_out_event
                        .upcast::<Event>()
                        .fire(cx, old_target.upcast());

                    if !old_target_is_ancestor_of_new_target {
                        let event_target = old_target.upcast::<Node>();
                        let moving_into = Some(new_target.upcast::<Node>());
                        self.handle_mouse_enter_leave_event(
                            cx,
                            event_target,
                            moving_into,
                            FireMouseEventType::Leave,
                            &hit_test_result,
                            input_event,
                        );
                    }
                }
            }

            new_target.set_hover_state_on_inclusive_ancestors(cx.no_gc(), true);

            // Dispatch pointerover/mouseover and pointerenter/mouseenter to new target.
            if !capture_is_active {
                let mouse_over_event = MouseEvent::new_for_platform_motion_event(
                    cx,
                    &self.window,
                    FireMouseEventType::Over,
                    &hit_test_result,
                    input_event,
                );
                mouse_over_event
                    .upcast::<Event>()
                    .set_related_target(old_hover_target.as_ref().map(|target| target.upcast()));

                // Fire pointerover before mouseover
                if !is_compatibility_event_for_touch {
                    mouse_over_event
                        .to_pointer_hover_event(cx, "pointerover")
                        .upcast::<Event>()
                        .dispatch(cx, new_target.upcast(), false);
                }

                mouse_over_event
                    .upcast::<Event>()
                    .dispatch(cx, new_target.upcast(), false);

                let moving_from = old_hover_target
                    .as_ref()
                    .map(|old_target| old_target.upcast::<Node>());
                let event_target = new_target.upcast::<Node>();
                self.handle_mouse_enter_leave_event(
                    cx,
                    event_target,
                    moving_from,
                    FireMouseEventType::Enter,
                    &hit_test_result,
                    input_event,
                );
            }
        }

        // Send mousemove event to topmost target, unless it's an iframe, in which case
        // `Paint` should have also sent an event to the inner document.
        let mouse_event = MouseEvent::new_for_platform_motion_event(
            cx,
            &self.window,
            FireMouseEventType::Move,
            &hit_test_result,
            input_event,
        );

        // Send pointermove event before mousemove.
        // If pointer capture is active, retarget the pointer/mouse events to
        // the capture element. Boundary events (pointerover/out/enter/leave)
        // already fired above use the actual hit-test target. Compatibility
        // events for touch ignore any capture set by the real mouse.
        let pointer_target = if is_compatibility_event_for_touch {
            None
        } else {
            self.get_pointer_capture_target(pointer_id)
        }
        .map(DomRoot::upcast::<EventTarget>)
        .unwrap_or_else(|| DomRoot::from_ref(new_target.upcast::<EventTarget>()));

        if !is_compatibility_event_for_touch {
            let pointer_event = mouse_event.to_pointer_event(cx, Atom::from("pointermove"));
            pointer_event.upcast::<Event>().set_composed(true);
            pointer_event.upcast::<Event>().fire(cx, &pointer_target);

            // Process pending pointer capture after firing event, but skip if we just
            // released a disconnected capture to avoid immediately re-capturing.
            // https://w3c.github.io/pointerevents/#process-pending-pointer-capture
            if !released_disconnected {
                self.process_pending_pointer_capture(cx, pointer_id, "mouse", true);
            }
        }

        // Send mousemove event. Routed to the capture target when capture is active.
        mouse_event.upcast::<Event>().fire(cx, &pointer_target);

        self.update_current_hover_target_and_status(cx, Some(new_target));
    }

    fn update_current_hover_target_and_status(
        &self,
        cx: &mut JSContext,
        new_hover_target: Option<DomRoot<Element>>,
    ) {
        let current_hover_target = self.current_hover_target.get();
        if current_hover_target == new_hover_target {
            return;
        }

        let previous_hover_target = self.current_hover_target.get();
        self.current_hover_target.set(new_hover_target.as_deref());

        self.update_image_alt_text(cx, new_hover_target.as_deref());

        // If the new hover target is an anchor with a status value, inform the embedder
        // of the new value.
        if let Some(target) = self.current_hover_target.get() &&
            let Some(anchor) = target
                .upcast::<Node>()
                .inclusive_ancestors(ShadowIncluding::Yes)
                .find_map(DomRoot::downcast::<HTMLAnchorElement>)
        {
            let status = anchor
                .full_href_url_for_user_interface()
                .map(|url| url.to_string());
            self.window
                .send_to_embedder(EmbedderMsg::Status(self.window.webview_id(), status));
            return;
        }

        // No state was set above, which means that the new value of the status in the embedder
        // should be `None`. Set that now. If `previous_hover_target` is `None` that means this
        // is the first mouse move event we are seeing after getting the cursor. In that case,
        // we also clear the status.
        if previous_hover_target.is_none_or(|previous_hover_target| {
            previous_hover_target
                .upcast::<Node>()
                .inclusive_ancestors(ShadowIncluding::Yes)
                .any(|node| node.is::<HTMLAnchorElement>())
        }) {
            self.window
                .send_to_embedder(EmbedderMsg::Status(self.window.webview_id(), None));
        }
    }

    /// Notify the embedder about the current image alt text, if found.
    fn update_image_alt_text(&self, cx: &mut JSContext, current: Option<&Element>) {
        let alt_text_of = |element: Option<&Element>| {
            element
                .filter(|element| element.is::<HTMLImageElement>())
                .and_then(|image| image.get_attribute_string_ref(&local_name!("alt")))
                .filter(|alt| !alt.is_empty())
                .map(|alt| alt.value().to_string())
        };

        let new_alt_text = alt_text_of(current);
        let mut last_tooltip = self.last_tooltip.borrow_mut();
        if last_tooltip.as_deref() == new_alt_text.as_deref() {
            return;
        }

        let document = self.window.Document();
        let embedder_controls = document.embedder_controls();

        let (Some(alt_text), Some(image_element), Some(point)) = (
            new_alt_text,
            current.and_then(|element| element.downcast::<HTMLImageElement>()),
            self.most_recent_mousemove_point.get(),
        ) else {
            *last_tooltip = None;
            embedder_controls.hide_tooltip();
            return;
        };

        *last_tooltip = Some(alt_text.clone());
        embedder_controls.show_tooltip(
            cx,
            alt_text,
            image_element.upcast::<HTMLElement>(),
            point.cast_unit(),
        );
    }

    fn hide_alt_image_tooltip(&self) {
        *self.last_tooltip.borrow_mut() = None;
        self.window.Document().embedder_controls().hide_tooltip();
    }

    pub(crate) fn handle_refresh_cursor(&self, cx: &mut JSContext) {
        let Some(most_recent_mousemove_point) = self.most_recent_mousemove_point.get() else {
            return;
        };

        let Some(hit_test_result) = self.window.hit_test_from_point_in_viewport(
            cx,
            HitTestFlags::empty(),
            most_recent_mousemove_point,
        ) else {
            return;
        };

        self.set_cursor(Some(self.process_hit_test_cursor(&hit_test_result)));
    }

    fn set_active_element(&self, no_gc: &NoGC, original_target: &Element) {
        let find_element_for_activation = |element: &Element| {
            // If the element is a label, the activable element is the control element.
            let node: &Node = element.upcast();
            if node.type_id() ==
                NodeTypeId::Element(ElementTypeId::HTMLElement(
                    HTMLElementTypeId::HTMLLabelElement,
                ))
            {
                let label = element.downcast::<HTMLLabelElement>().unwrap();
                if let Some(control) = label.GetControl(no_gc) {
                    return DomRoot::from_ref(control.upcast::<Element>());
                }
            }

            DomRoot::from_ref(element)
        };
        let element_for_activation = find_element_for_activation(original_target);

        // This might happen if the user is alternating between different pointing devices
        // such as two mice or a mouse and touch events. Only keep the latest activated.
        if let Some(currently_active_element) = self.current_active_element.get() {
            if currently_active_element == element_for_activation {
                return;
            }
            self.unset_active_element(no_gc);
        }

        element_for_activation.set_active_state_on_inclusive_ancestors(no_gc, true);
        self.current_active_element
            .set(Some(&*element_for_activation));
    }

    fn unset_active_element(&self, no_gc: &NoGC) {
        if let Some(active_element) = self.current_active_element.take() {
            active_element.set_active_state_on_inclusive_ancestors(no_gc, false);
        }
    }

    /// <https://w3c.github.io/uievents/#mouseevent-algorithms>
    /// Handles native mouse down, mouse up, mouse click.
    fn handle_native_mouse_button_event(
        &self,
        cx: &mut JSContext,
        mouse_button_event: MouseButtonEvent,
        input_event: &ConstellationInputEvent,
    ) {
        let is_compatibility_event_for_touch = input_event.is_compatibility_event_for_touch();

        {
            let mut maybe_drag_gesture = self.drag_gesture.borrow_mut();
            if maybe_drag_gesture
                .as_mut()
                .is_some_and(|drag_gesture| !drag_gesture.handle_mouse_button_event(input_event))
            {
                *maybe_drag_gesture = None;
            }
        }

        let flags = if input_event.primary_button_is_pressed() ||
            input_event.auxiliary_button_is_pressed()
        {
            HitTestFlags::IncludeDomPosition
        } else {
            HitTestFlags::empty()
        };
        // Ignore all incoming events without a hit test.
        let Some(hit_test_result) = self
            .window
            .hit_test_from_input_event(cx, flags, input_event)
        else {
            return;
        };

        debug!(
            "{:?}: at {:?}",
            mouse_button_event.action, hit_test_result.point_in_frame
        );

        // Set the sequential focus navigation starting point for any mouse button down event, no
        // matter if the target is not a node.
        let document = self.window.Document();
        if mouse_button_event.action == MouseButtonAction::Down {
            document
                .focus_handler()
                .set_sequential_focus_navigation_starting_point(&hit_test_result.node);
        }

        let Some(element) = hit_test_result
            .node
            .inclusive_ancestors(ShadowIncluding::Yes)
            .find_map(DomRoot::downcast::<Element>)
        else {
            return;
        };

        let pointer_lock_element = self
            .window
            .script_thread()
            .get_pointer_lock_element(self.window.webview_id());
        // When pointer lock is active, click events should be routed
        // to the pointer lock element.
        let click_target_element = pointer_lock_element.as_deref().unwrap_or(&element);
        let node = match &pointer_lock_element {
            Some(el) => el.upcast::<Node>(),
            None => element.upcast::<Node>(),
        };
        debug!("{:?} on {:?}", mouse_button_event.action, node.debug_str());

        // <https://html.spec.whatwg.org/multipage/#selector-active>
        // > If the element is being actively pointed at the element is being activated.
        // Disabled elements can also be activated, so this must happen before the
        // early return below.
        if mouse_button_event.button == MouseButton::Primary {
            if mouse_button_event.action == MouseButtonAction::Down {
                self.set_active_element(cx.no_gc(), &element);
            }
            if mouse_button_event.action == MouseButtonAction::Up {
                self.unset_active_element(cx.no_gc());
            }
        }

        // https://w3c.github.io/uievents/#hit-test
        // <https://html.spec.whatwg.org/multipage/#enabling-and-disabling-form-controls:-the-disabled-attribute>
        // > A form control that is disabled must prevent any click events that are queued on the
        // > user interaction task source from being dispatched on the element.
        if element
            .downcast::<HTMLElement>()
            .is_some_and(|html_element| html_element.is_form_element_disabled(cx.no_gc()))
        {
            return;
        }

        let mouse_event_type = match mouse_button_event.action {
            embedder_traits::MouseButtonAction::Up => atom!("mouseup"),
            embedder_traits::MouseButtonAction::Down => atom!("mousedown"),
        };

        let mouse_button = mouse_button_event.button;
        if mouse_button_event.action == MouseButtonAction::Down {
            self.hide_alt_image_tooltip();
            self.button_click_state
                .safe_borrow_mut(cx.no_gc())
                .on_mouse_down(mouse_button, hit_test_result.point_in_frame);
        }

        // From <https://w3c.github.io/pointerevents/#dfn-mousedown>
        // and <https://w3c.github.io/pointerevents/#mouseup>:
        //
        // > UIEvent.detail: indicates the current click count incremented by one. For
        // > example, if no click happened before the mousedown, detail will contain
        // > the value 1.
        let click_count = self
            .button_click_state
            .borrow()
            .click_count_for(mouse_button) +
            1;

        let mouse_event = MouseEvent::for_platform_button_event(
            cx,
            mouse_event_type,
            mouse_button_event,
            input_event.pressed_mouse_buttons,
            &self.window,
            &hit_test_result,
            input_event.active_keyboard_modifiers,
            click_count,
        );

        match mouse_button_event.action {
            MouseButtonAction::Down => {
                // Step 6. Dispatch pointerdown event.
                let pointer_event_result = if is_compatibility_event_for_touch {
                    true
                } else {
                    let pointer_event_name = if self.mouse_button_state.get().is_empty() {
                        // From <https://w3c.github.io/pointerevents/#dfn-pointerdown>
                        // > The user agent MUST fire a pointer event named pointerdown when a pointer enters
                        // > the active buttons state. For mouse, this is when the device transitions from no
                        // > buttons depressed to at least one button depressed.
                        "pointerdown".into()
                    } else {
                        // From <https://w3c.github.io/pointerevents/#dfn-pointermove>:
                        // > The user agent MUST fire a pointer event named pointermove when a pointer
                        // > changes any properties that don't fire pointerdown or pointerup events. This
                        // > includes any changes to coordinates, pressure, tangential pressure, tilt, twist,
                        // > contact geometry (width and height) or chorded buttons.
                        "pointermove".into()
                    };
                    let pointer_event = mouse_event.to_pointer_event(cx, pointer_event_name);

                    // Check for pointer capture target for mouse events
                    let pointer_id = PointerId::Mouse as i32;

                    // Release any disconnected capture target before firing pointer events
                    let released_disconnected =
                        self.release_disconnected_pointer_capture(cx, pointer_id, "mouse", true);

                    // Get the current capture target (before processing pending changes)
                    let pointer_target = self
                        .get_pointer_capture_target(pointer_id)
                        .map(DomRoot::upcast::<EventTarget>)
                        .unwrap_or_else(|| DomRoot::from_ref(node.upcast::<EventTarget>()));

                    // Update button state before firing so setPointerCapture works in handler.
                    self.mouse_button_state
                        .set(input_event.pressed_mouse_buttons);

                    let pointer_event_result =
                        self.fire_pointer_event(cx, &pointer_event, &pointer_target);

                    // Process pending pointer capture after firing event, but skip if we just
                    // released a disconnected capture to avoid immediately re-capturing.
                    // https://w3c.github.io/pointerevents/#process-pending-pointer-capture
                    if !released_disconnected {
                        self.process_pending_pointer_capture(cx, pointer_id, "mouse", true);
                    }
                    pointer_event_result
                };

                // Step 7. Let result = dispatch event at target
                let result = mouse_event
                    .upcast::<Event>()
                    .dispatch(cx, node.upcast(), false);

                // If neither the `mousedown` nor the `pointerdown` event had `preventDefault()`
                // called on them, call the default mousdown handler on retargeted node
                // (`mouse_event.target` is mutated by `dispatch` above).
                if result &&
                    pointer_event_result &&
                    let Some(node) = mouse_event
                        .upcast::<Event>()
                        .GetTarget()
                        .and_then(DomRoot::downcast::<Node>)
                {
                    let editing_context = document.editing_context(cx, &node);
                    editing_context.handle_mousedown_event(cx, &mouse_event, &hit_test_result);
                }

                // Step 8. If result is true and target is a focusable area
                // that is click focusable, then Run the focusing steps at target.
                if result {
                    // Note that this differs from the specification, because we are going to look
                    // for the first inclusive ancestor that is click focusable and then focus it.
                    // See documentation for [`Node::find_click_focusable_area`].
                    rooted!(&in(cx) let node_click_focusable_area = node.find_click_focusable_area(cx));
                    document.focus_handler().focus(
                        cx,
                        &node_click_focusable_area,
                        FocusTrigger::Click,
                    );
                }

                // Step 9. If mbutton is the secondary mouse button, then
                // Maybe show context menu with native, target.
                if let MouseButton::Secondary = mouse_button_event.button {
                    self.maybe_show_context_menu(cx, node.upcast(), &hit_test_result, input_event);
                }
            },
            // https://w3c.github.io/pointerevents/#dfn-handle-native-mouse-up
            MouseButtonAction::Up => {
                if !is_compatibility_event_for_touch {
                    // Step 6. Dispatch pointerup event.
                    let mouse_button_state = self.mouse_button_state.get();
                    let exactly_one_button = mouse_button_state.exactly_one_button_pressed();
                    let pointer_event_name = if exactly_one_button {
                        // From <https://w3c.github.io/pointerevents/#dfn-pointerup>:
                        // > The user agent MUST fire a pointer event named pointerup when a pointer leaves
                        // > the active buttons state. For mouse, this is when the device transitions from at
                        // > least one button depressed to no buttons depressed.
                        "pointerup".into()
                    } else {
                        // From <https://w3c.github.io/pointerevents/#dfn-pointermove>:
                        // > The user agent MUST fire a pointer event named pointermove when a pointer
                        // > changes any properties that don't fire pointerdown or pointerup events. This
                        // > includes any changes to coordinates, pressure, tangential pressure, tilt, twist,
                        // > contact geometry (width and height) or chorded buttons.
                        "pointermove".into()
                    };
                    let pointer_event = mouse_event.to_pointer_event(cx, pointer_event_name);

                    // Check for pointer capture target for mouse events
                    let pointer_id = PointerId::Mouse as i32;

                    // Release any disconnected capture target before firing pointer events
                    let released_disconnected =
                        self.release_disconnected_pointer_capture(cx, pointer_id, "mouse", true);

                    // Get the current capture target (before any state changes)
                    let pointer_target = self
                        .get_pointer_capture_target(pointer_id)
                        .map(DomRoot::upcast::<EventTarget>)
                        .unwrap_or_else(|| DomRoot::from_ref(node.upcast::<EventTarget>()));

                    self.fire_pointer_event(cx, &pointer_event, &pointer_target);

                    // Update button state after firing event, so setPointerCapture/releasePointerCapture
                    // work during the pointerup handler (pointer is still "active").
                    self.mouse_button_state
                        .set(input_event.pressed_mouse_buttons);

                    // Process pending pointer capture after decrementing button count, but skip
                    // if we just released a disconnected capture to avoid immediately re-capturing.
                    // https://w3c.github.io/pointerevents/#process-pending-pointer-capture
                    if !released_disconnected {
                        self.process_pending_pointer_capture(cx, pointer_id, "mouse", true);
                    }

                    // Implicitly release pointer capture when last button was released
                    if exactly_one_button {
                        self.implicit_release_pointer_capture(cx, pointer_id, "mouse", true);
                    }
                }

                // Step 7. dispatch event at target.
                mouse_event
                    .upcast::<Event>()
                    .dispatch(cx, node.upcast(), false);

                // Click counts should still work for other buttons even though they
                // do not trigger "click" and "dblclick" events, so we increment
                // even when those events are not fired.
                self.button_click_state
                    .safe_borrow_mut(cx.no_gc())
                    .on_mouse_up(mouse_button_event.button, hit_test_result.point_in_frame);

                self.maybe_trigger_click_for_mouse_button_down_event(
                    cx,
                    mouse_button_event,
                    input_event,
                    &hit_test_result,
                    click_target_element,
                );
            },
        }
    }

    /// <https://w3c.github.io/pointerevents/#handle-native-mouse-click>
    /// <https://w3c.github.io/pointerevents/#handle-native-mouse-double-click>
    fn maybe_trigger_click_for_mouse_button_down_event(
        &self,
        cx: &mut JSContext,
        event: MouseButtonEvent,
        input_event: &ConstellationInputEvent,
        hit_test_result: &HitTestResult,
        element: &Element,
    ) {
        let Some(last_mouse_button_down_point) = self
            .button_click_state
            .safe_borrow_mut(cx.no_gc())
            .take_last_mouse_button_down_point(event.button)
        else {
            return;
        };

        let distance = last_mouse_button_down_point.distance_to(hit_test_result.point_in_frame);
        let maximum_click_distance = 10.0 * self.window.device_pixel_ratio().get();
        if distance > maximum_click_distance {
            return;
        }

        let mut dispatch_button_event = |event_name: Atom, click_count: usize| {
            let mouse_event = MouseEvent::for_platform_button_event(
                cx,
                event_name,
                event,
                input_event.pressed_mouse_buttons,
                &self.window,
                hit_test_result,
                input_event.active_keyboard_modifiers,
                click_count,
            );
            let event = mouse_event.upcast::<Event>();
            event.dispatch(cx, element.upcast(), false);
            event.flags()
        };

        let click_count = self
            .button_click_state
            .borrow()
            .click_count_for(event.button);
        match event.button {
            MouseButton::Primary => {
                // From <https://w3c.github.io/pointerevents/#click>
                // > The click event type MUST be dispatched on the topmost event target indicated by the
                // > pointer, when the user presses down and releases the primary pointer button.
                self.most_recently_clicked_element.set(Some(element));

                element.set_click_in_progress(true);
                dispatch_button_event(atom!("click"), click_count);
                element.set_click_in_progress(false);

                // The firing of "dblclick" events is dependent on the platform, so we have
                // some flexibility here. Some browsers on some platforms only fire a
                // "dblclick" when the click count is 2 and others essentially fire one for
                // every 2 clicks in a sequence. In all cases, browsers set the click count
                // `detail` property to 2.
                //
                // We follow the latter approach here, considering that every sequence of
                // even numbered clicks is a series of double clicks.
                if click_count.is_multiple_of(2) {
                    dispatch_button_event(Atom::from("dblclick"), 2);
                }
            },
            // From <https://w3c.github.io/pointerevents/#dfn-auxclick>:
            // > The auxclick event type MUST be dispatched on the topmost event target
            // > indicated by the pointer, when the user presses down and releases the
            // > non-primary pointer button, or otherwise activates the pointer in a manner
            // > that simulates such an action. The actuation method of the mouse button
            // > depends upon the pointer device and the environment configuration, e.g., it
            // > MAY depend on the screen location or the delay between the press and
            // > release of the pointing device button.
            MouseButton::Auxiliary |
            MouseButton::Back |
            MouseButton::Forward |
            MouseButton::Other(..) => {
                let event_flags = dispatch_button_event(Atom::from("auxclick"), click_count);
                if !event_flags.intersects(EventFlags::Canceled | EventFlags::Handled) &&
                    event.button == MouseButton::Auxiliary
                {
                    self.maybe_activate_link_due_to_auxiliary_click(cx, element.upcast());
                }
            },
            _ => {},
        }
    }

    /// <https://www.w3.org/TR/pointerevents4/#maybe-show-context-menu>
    fn maybe_show_context_menu(
        &self,
        cx: &mut JSContext,
        target: &EventTarget,
        hit_test_result: &HitTestResult,
        input_event: &ConstellationInputEvent,
    ) {
        // <https://w3c.github.io/pointerevents/#contextmenu>
        let menu_event = PointerEvent::new(
            cx,
            &self.window,                // window
            "contextmenu".into(),        // type
            EventBubbles::Bubbles,       // can_bubble
            EventCancelable::Cancelable, // cancelable
            Some(&self.window),          // view
            0,                           // detail
            hit_test_result.point_in_frame.to_i32(),
            hit_test_result.point_in_frame.to_i32(),
            hit_test_result
                .point_relative_to_initial_containing_block
                .to_i32(),
            input_event.active_keyboard_modifiers,
            MouseButton::Secondary,
            input_event.pressed_mouse_buttons,
            None,                            // related_target
            None,                            // point_in_target
            PointerId::Mouse as i32,         // pointer_id
            1,                               // width
            1,                               // height
            0.5,                             // pressure
            0.0,                             // tangential_pressure
            0,                               // tilt_x
            0,                               // tilt_y
            0,                               // twist
            PI / 2.0,                        // altitude_angle
            0.0,                             // azimuth_angle
            DOMString::from_static("mouse"), // pointer_type
            true,                            // is_primary
            &[],                             // coalesced_events
            &[],                             // predicted_events
            0.,
            0.,
        );
        menu_event.upcast::<Event>().set_composed(true);

        // Step 3. Let result = dispatch menuevent at target.
        let result = menu_event.upcast::<Event>().fire(cx, target);

        // Step 4. If result is true, then show the UA context menu
        if result {
            self.window
                .Document()
                .embedder_controls()
                .show_context_menu(cx, hit_test_result);
        };
    }

    fn handle_touch_event(
        &self,
        cx: &mut JSContext,
        event: EmbedderTouchEvent,
        input_event: &ConstellationInputEvent,
    ) -> InputEventResult {
        let flags = HitTestFlags::empty();
        // Ignore all incoming events without a hit test.
        let Some(hit_test_result) = self
            .window
            .hit_test_from_input_event(cx, flags, input_event)
        else {
            self.update_active_touch_points_when_early_return(event);
            return Default::default();
        };

        let TouchId(identifier) = event.touch_id;

        let Some(element) = hit_test_result
            .node
            .inclusive_ancestors(ShadowIncluding::Yes)
            .find_map(DomRoot::downcast::<Element>)
        else {
            self.update_active_touch_points_when_early_return(event);
            return Default::default();
        };

        let current_target = DomRoot::upcast::<EventTarget>(element.clone());
        let window = &*self.window;

        let client_x = Finite::wrap(hit_test_result.point_in_frame.x as f64);
        let client_y = Finite::wrap(hit_test_result.point_in_frame.y as f64);
        let page_x =
            Finite::wrap(hit_test_result.point_in_frame.x as f64 + window.PageXOffset(cx) as f64);
        let page_y =
            Finite::wrap(hit_test_result.point_in_frame.y as f64 + window.PageYOffset(cx) as f64);

        // This is used to construct pointerevent and touchdown event.
        let pointer_touch = Touch::new(
            cx,
            window,
            identifier,
            &current_target,
            client_x,
            client_y, // TODO: Get real screen coordinates?
            client_x,
            client_y,
            page_x,
            page_y,
        );

        // Dispatch pointer event before updating active touch points and before touch event.
        let pointer_event_name = match event.event_type {
            TouchEventType::Down => "pointerdown",
            TouchEventType::Move => "pointermove",
            TouchEventType::Up => "pointerup",
            TouchEventType::Cancel => "pointercancel",
        };

        // Map the embedder-side subtype to the spec `pointerType` string.
        let pointer_type = match event.pointer_type {
            TouchPointerType::Pen => "pen",
            TouchPointerType::Touch => "touch",
        };

        // Get or create pointer ID for this touch
        let pointer_id = self.get_or_create_pointer_id_for_touch(identifier);
        let is_primary = self.is_primary_pointer(pointer_id);

        // For touch devices (which don't support hover), fire pointerover/pointerenter
        // <https://w3c.github.io/pointerevents/#mapping-for-devices-that-do-not-support-hover>
        if matches!(event.event_type, TouchEventType::Down) {
            // Fire pointerover
            let pointer_over = pointer_touch.to_pointer_event(
                cx,
                window,
                "pointerover",
                pointer_id,
                is_primary,
                pointer_type,
                input_event.active_keyboard_modifiers,
                true, // cancelable
                Some(hit_test_result.point_in_node),
            );
            pointer_over.upcast::<Event>().fire(cx, &current_target);

            // Fire pointerenter hierarchically (from topmost ancestor to target)
            self.fire_pointer_event_for_touch(
                cx,
                &element,
                &pointer_touch,
                pointer_id,
                "pointerenter",
                is_primary,
                pointer_type,
                input_event,
                &hit_test_result,
            );
        }

        // Release any disconnected capture target before firing pointer events,
        // but not for pointercancel: let implicit_release handle that so
        // lostpointercapture fires after pointercancel per spec.
        let released_disconnected = if matches!(event.event_type, TouchEventType::Cancel) {
            false
        } else {
            self.release_disconnected_pointer_capture(cx, pointer_id, pointer_type, is_primary)
        };

        // Get the current capture target (before processing pending changes)
        let pointer_target = self
            .get_pointer_capture_target(pointer_id)
            .map(DomRoot::upcast::<EventTarget>)
            .unwrap_or_else(|| current_target.clone());

        let pointer_event = pointer_touch.to_pointer_event(
            cx,
            window,
            pointer_event_name,
            pointer_id,
            is_primary,
            pointer_type,
            input_event.active_keyboard_modifiers,
            event.is_cancelable(),
            Some(hit_test_result.point_in_node),
        );
        self.fire_pointer_event(cx, &pointer_event, &pointer_target);

        // Process pending pointer capture after firing event, but skip if we just
        // released a disconnected capture (to avoid immediately re-capturing).
        // Also skip for pointercancel: per spec, process pending only runs for
        // pointerdown, pointermove, and pointerup, not pointercancel.
        // https://w3c.github.io/pointerevents/#process-pending-pointer-capture
        if !released_disconnected && !matches!(event.event_type, TouchEventType::Cancel) {
            self.process_pending_pointer_capture(cx, pointer_id, pointer_type, is_primary);
        }

        // Implicitly release pointer capture on pointerup or pointercancel
        // For pointercancel, this fires lostpointercapture after the pointercancel event.
        if matches!(
            event.event_type,
            TouchEventType::Up | TouchEventType::Cancel
        ) {
            self.implicit_release_pointer_capture(cx, pointer_id, pointer_type, is_primary);
        }

        // For touch devices, fire pointerout/pointerleave after pointerup/pointercancel
        // <https://w3c.github.io/pointerevents/#mapping-for-devices-that-do-not-support-hover>
        if matches!(
            event.event_type,
            TouchEventType::Up | TouchEventType::Cancel
        ) {
            // Fire pointerout
            let pointer_out = pointer_touch.to_pointer_event(
                cx,
                window,
                "pointerout",
                pointer_id,
                is_primary,
                pointer_type,
                input_event.active_keyboard_modifiers,
                true, // cancelable
                Some(hit_test_result.point_in_node),
            );
            pointer_out.upcast::<Event>().fire(cx, &current_target);

            // Fire pointerleave hierarchically (from target to topmost ancestor)
            self.fire_pointer_event_for_touch(
                cx,
                &element,
                &pointer_touch,
                pointer_id,
                "pointerleave",
                is_primary,
                pointer_type,
                input_event,
                &hit_test_result,
            );
        }

        let (touch_dispatch_target, changed_touch) = match event.event_type {
            TouchEventType::Down => {
                self.touch_sequence_click_allowed.set(true);
                self.touchstart_canceled.set(false);
                // Add a new touch point
                self.active_touch_points
                    .safe_borrow_mut(cx.no_gc())
                    .push(Dom::from_ref(&*pointer_touch));
                self.set_active_element(cx.no_gc(), &element);
                (current_target, pointer_touch)
            },
            _ => {
                // From <https://w3c.github.io/touch-events/#dfn-touchend>:
                // > For move/up/cancel:
                // > The target of this event must be the same Element on which the touch
                // > point started when it was first placed on the surface, even if the touch point
                // > has since moved outside the interactive area of the target element.
                let active_touch_points = self.active_touch_points.borrow();
                let Some(index) = active_touch_points
                    .iter()
                    .position(|point| point.Identifier() == identifier)
                else {
                    warn!("No active touch point for {:?}", event.event_type);
                    return Default::default();
                };
                // This is the original target that was selected during `touchstart` event handling.
                let original_target = active_touch_points[index].Target();
                drop(active_touch_points);

                let touch_with_touchstart_target = Touch::new(
                    cx,
                    window,
                    identifier,
                    &original_target,
                    client_x,
                    client_y,
                    client_x,
                    client_y,
                    page_x,
                    page_y,
                );

                let mut active_touch_points = self.active_touch_points.safe_borrow_mut(cx.no_gc());
                // Update or remove the stored touch
                match event.event_type {
                    TouchEventType::Move => {
                        active_touch_points[index] = Dom::from_ref(&*touch_with_touchstart_target);
                    },
                    TouchEventType::Up | TouchEventType::Cancel => {
                        active_touch_points.swap_remove(index);
                        self.remove_pointer_id_for_touch(identifier);
                        self.unset_active_element(cx.no_gc());
                    },
                    TouchEventType::Down => unreachable!("Should have been handled above"),
                }
                (original_target, touch_with_touchstart_target)
            },
        };

        // The slop withholds only the `touchmove`; `pointermove` was already dispatched
        // above. The touch point was refreshed by the match above as well.
        // A `touchstart` consumed by script disables the slop.
        if event.suppress_touchmove && !self.touchstart_canceled.get() {
            return Default::default();
        }

        rooted_vec!(let mut target_touches);
        target_touches.extend(
            self.active_touch_points
                .borrow()
                .iter()
                .filter(|touch| touch.Target() == touch_dispatch_target)
                .cloned(),
        );

        let event_name = match event.event_type {
            TouchEventType::Down => "touchstart",
            TouchEventType::Move => "touchmove",
            TouchEventType::Up => "touchend",
            TouchEventType::Cancel => "touchcancel",
        };

        let touches = TouchList::new(cx, window, self.active_touch_points.borrow().as_ref_slice());
        let changed_touches = TouchList::new(cx, window, from_ref(&&*changed_touch));
        let target_touches = TouchList::new(cx, window, target_touches.as_ref_slice());

        let touch_event = TouchEvent::new(
            cx,
            window,
            event_name.into(),
            EventBubbles::Bubbles,
            EventCancelable::from(event.is_cancelable()),
            EventComposed::Composed,
            Some(window),
            0i32,
            &touches,
            &changed_touches,
            &target_touches,
            // FIXME: modifier keys
            false,
            false,
            false,
            false,
        );
        let dom_event = touch_event.upcast::<Event>();
        dom_event.fire(cx, &touch_dispatch_target);
        let flags = dom_event.flags();

        if flags.contains(EventFlags::Canceled) {
            // `preventDefault()` on `touchstart` or `touchend` suppresses compat mouse
            // events. On `touchstart` it also disables the touch slop.
            match event.event_type {
                TouchEventType::Down => {
                    self.touch_sequence_click_allowed.set(false);
                    self.touchstart_canceled.set(true);
                },
                TouchEventType::Up => self.touch_sequence_click_allowed.set(false),
                TouchEventType::Move | TouchEventType::Cancel => {},
            }
        }

        // Generate the compatibility mouse events synchronously as part of
        // `touchend`, before the embedder is told the touch event was handled.
        let synthesizes_mouse_events = matches!(event.event_type, TouchEventType::Up) &&
            event.can_synthesize_mouse_events &&
            self.touch_sequence_click_allowed.get() &&
            !flags.contains(EventFlags::Canceled) &&
            self.active_touch_points.borrow().is_empty();

        if synthesizes_mouse_events {
            self.synthesize_compatibility_mouse_events(cx, &event, input_event);
        } else if matches!(
            event.event_type,
            TouchEventType::Up | TouchEventType::Cancel
        ) {
            // A touchend that doesn't synthesize compatibility mouse events ends the
            // click sequence.
            // See https://github.com/servo/servo/issues/46497#issuecomment-6030515485>
            self.button_click_state
                .safe_borrow_mut(cx.no_gc())
                .reset_all();
        }

        flags.into()
    }

    /// Generate the compatibility mouse events for a tap while handling `touchend`.
    ///
    /// <http://w3c.github.io/touch-events/#mouse-events>
    fn synthesize_compatibility_mouse_events(
        &self,
        cx: &mut JSContext,
        event: &EmbedderTouchEvent,
        input_event: &ConstellationInputEvent,
    ) {
        // Reuse the touch event's hit test result and keyboard modifiers.
        let make_input_event =
            |input_event_to_send: InputEvent, pressed_mouse_buttons: MouseButtons| {
                ConstellationInputEvent {
                    hit_test_result: input_event.hit_test_result.clone(),
                    pressed_mouse_buttons,
                    active_keyboard_modifiers: input_event.active_keyboard_modifiers,
                    event: input_event_to_send.into(),
                }
            };

        let point = event.point;
        let mouse_move_input_event = make_input_event(
            InputEvent::MouseMove(MouseMoveEvent::new_compatibility_for_touch(point)),
            MouseButtons::empty(),
        );
        self.handle_native_mouse_move_event(cx, &mouse_move_input_event);

        for (action, pressed_mouse_buttons) in [
            (MouseButtonAction::Down, MouseButtons::Primary),
            (MouseButtonAction::Up, MouseButtons::empty()),
        ] {
            let button_event =
                MouseButtonEvent::new_compatibility_for_touch(action, MouseButton::Primary, point);
            self.handle_native_mouse_button_event(
                cx,
                button_event,
                &make_input_event(InputEvent::MouseButton(button_event), pressed_mouse_buttons),
            );
        }
    }

    /// Updates the active touch points when a hit test fails early.
    ///
    /// - For `Down`: No action needed; a failed down event won't create an active point.
    /// - For `Move`: No action needed; position information is unavailable, so we cannot update.
    /// - For `Up`/`Cancel`: Remove the corresponding touch point and its pointer ID mapping.
    ///
    /// When a touchup or touchcancel occurs at that touch point,
    /// a warning is triggered: Received touchup/touchcancel event for a non-active touch point.
    fn update_active_touch_points_when_early_return(&self, event: EmbedderTouchEvent) {
        match event.event_type {
            TouchEventType::Down | TouchEventType::Move => {},
            TouchEventType::Up | TouchEventType::Cancel => {
                let mut active_touch_points = self.active_touch_points.borrow_mut();
                if let Some(index) = active_touch_points
                    .iter()
                    .position(|t| t.Identifier() == event.touch_id.0)
                {
                    active_touch_points.swap_remove(index);
                    self.remove_pointer_id_for_touch(event.touch_id.0);
                } else {
                    warn!(
                        "Received {:?} for a non-active touch point {}",
                        event.event_type, event.touch_id.0
                    );
                }
            },
        }
    }

    /// The entry point for all key processing for web content
    fn handle_keyboard_event(
        &self,
        cx: &mut JSContext,
        keyboard_event: EmbedderKeyboardEvent,
    ) -> InputEventResult {
        let event_type = keyboard_event.event.state.event_type().into();
        // We should update the state of the focus handler even if the default action
        // of the keyboard event will be prevented. That could be the case where in
        // the callback of a keydown event we cancel the event, but also pass on focus
        // to another element. In that case, the newly script focused element should
        // still match `:focus-visible`.
        if event_type == atom!("keydown") {
            self.window
                .Document()
                .focus_handler()
                .set_last_user_interaction_was_keyboard(true);
        }

        let target = &self.target_for_events_following_focus();
        let keyevent = KeyboardEvent::new_with_platform_keyboard_event(
            cx,
            &self.window,
            event_type,
            &keyboard_event.event,
        );

        let event = keyevent.upcast::<Event>();
        event.set_composed(true);
        // <https://html.spec.whatwg.org/multipage/#close-requests>
        // > Some example close requests are:
        // > - The Esc key on desktop platforms.
        // > On platforms where pressing the Esc key is interpreted as a close request, the user agent
        // > must interpret the key being pressed down as the close request, instead of the key being
        // > released. Thus, in the above algorithm, the "relevant events" that are fired must be the
        // > single keydown event.
        if keyboard_event.event.state == KeyState::Down &&
            keyboard_event.event.key == Key::Named(NamedKey::Escape)
        {
            self.close_request_steps(cx, Some((event, target)));
        } else {
            event.fire(cx, target);
        }

        // From https://w3c.github.io/uievents/#keys-cancelable-keys:
        // > Canceling the default action of a keydown event MUST NOT affect its
        // > respective keyup event, but it MUST prevent the respective beforeinput and
        // > input (and keypress if supported) events from being generated.
        let mut flags = event.flags();
        if keyboard_event.event.state != KeyState::Down || flags.contains(EventFlags::Canceled) {
            return flags.into();
        }

        // From <https://w3c.github.io/uievents/#keypress-event-order>:
        // > The keypress event type MUST be dispatched after the keydown event and before
        // > the keyup event associated with the same key.
        let fires_keypress_event = keyboard_event_fires_keypress_event(&keyboard_event);
        if fires_keypress_event {
            let keypress_event = KeyboardEvent::new_with_platform_keyboard_event(
                cx,
                &self.window,
                atom!("keypress"),
                &keyboard_event.event,
            );
            keypress_event.upcast::<Event>().set_composed(true);
            let event = keypress_event.upcast::<Event>();
            event.fire(cx, target);
            flags |= event.flags();
        }

        // If the event was canceled or consumed during event propagation do not run the
        // default keydown event handler.
        if flags.intersects(EventFlags::Handled | EventFlags::Canceled) {
            return flags.into();
        }

        self.run_default_keydown_handler(cx, target, &keyboard_event, flags.into())
    }

    /// <https://html.spec.whatwg.org/multipage/#close-request-steps>
    ///
    /// `event` is the event to fire for this close request, along with its target, if any.
    pub(crate) fn close_request_steps(
        &self,
        cx: &mut JSContext,
        event: Option<(&Event, &EventTarget)>,
    ) {
        // Step 1. If document's fullscreen element is not null:
        let document = self.window.Document();
        if document.overlay_handler().fullscreen_element().is_some() {
            // Step 1.1. Fully exit fullscreen given document's node navigable's top-level traversable's active document.
            // TODO: node navigable's top-level traversable's active document
            document.overlay_handler().fully_exit_fullscreen(cx);

            // Step 1.2. Return.
            return;
        }

        // Step 2. Optionally, skip to the step labeled alternative processing.

        // Step 3. Fire any relevant events, per UI Events or other relevant specifications. [UIEVENTS]
        if let Some((event, target)) = event {
            event.fire(cx, target);
        }

        // Step 4. Let event be null if no such events are fired, or the Event object representing one of
        // the fired events otherwise. If multiple events are fired, which one is chosen is
        // implementation-defined.
        let event = event.map(|(event, _)| event);

        // Step 5. If event is not null, and its canceled flag is set, then return.
        if event.is_some_and(|event| event.flags().contains(EventFlags::Canceled)) {
            return;
        }

        // Step 6. If document is not fully active, then return.
        if !document.is_fully_active() {
            return;
        }

        // Step 7. Let closedSomething be the result of processing close watchers on document's
        // relevant global object.
        self.window.process_close_watchers(cx);

        // Step 8. If closedSomething is true, then return.
        // Step 9. Alternative processing: Otherwise, there was nothing watching for a close request.
        // The user agent may instead interpret this interaction as some other action, instead of
        // interpreting it as a close request.
    }

    fn handle_ime_event(&self, cx: &mut JSContext, event: ImeEvent) -> InputEventResult {
        let document = self.window.Document();
        // spec: https://w3c.github.io/uievents/#compositionstart
        // spec: https://w3c.github.io/uievents/#compositionupdate
        // spec: https://w3c.github.io/uievents/#compositionend
        // > Event.target : focused element processing the composition
        let focused_element = {
            let focused_area = document.focus_handler().focused_area();
            let Some(element) = focused_area.element() else {
                // Event is only dispatched if there is a focused element.
                return Default::default();
            };
            // Root the focused element. This is to prevent a double borrow if the focused
            // area is changed during a composition event.
            DomRoot::from_ref(element)
        };
        let editing_host = document.editing_context(cx.no_gc(), focused_element.upcast());
        let mut result = InputEventResult::empty();
        match &event {
            // Special case: committing text without a prior composition. We should turn this
            // into an InsertText.
            ImeEvent::Commit(string) if !editing_host.has_active_composition() => {
                if editing_host
                    .perform_editing_action(cx, EditingAction::InsertText(string.clone()))
                {
                    result |= InputEventResult::Consumed;
                }
            },
            // Filter out empty update events when there is no ongoing composition, which some
            // embedders send.
            ImeEvent::Update(string, _)
                if string.is_empty() && !editing_host.has_active_composition() => {},
            ImeEvent::Update(string, _) | ImeEvent::Commit(string) => {
                if !editing_host.has_active_composition() &&
                    editing_host.perform_editing_action(cx, EditingAction::StartComposition)
                {
                    result |= InputEventResult::Consumed;
                }
                if editing_host.perform_editing_action(
                    cx,
                    EditingAction::InsertCompositionText(string.clone()),
                ) {
                    result |= InputEventResult::Consumed;
                }
                // Perform EndComposition if the event marks the end of a composition sequence
                if event.is_terminating() &&
                    editing_host.perform_editing_action(cx, EditingAction::EndComposition)
                {
                    result |= InputEventResult::Consumed;
                }

                if let ImeEvent::Update(_, cursor) = &event {
                    // Set composition cursor if possible.
                    editing_host
                        .perform_editing_action(cx, EditingAction::SetCompositionCursor(*cursor));
                }
            },
            ImeEvent::DeleteSurrounding { before, after } => {
                let deleted_after = *after > 0 &&
                    editing_host.perform_editing_action(
                        cx,
                        EditingAction::DeleteSurroundingAfter(*after),
                    );
                let deleted_before = *before > 0 &&
                    editing_host.perform_editing_action(
                        cx,
                        EditingAction::DeleteSurroundingBefore(*before),
                    );
                if deleted_before || deleted_after {
                    result |= InputEventResult::Consumed;
                }
            },
            ImeEvent::Dismissed => {
                document
                    .focus_handler()
                    .focus(cx, &FocusableArea::Viewport, FocusTrigger::Script);
            },
        }
        result
    }

    fn handle_wheel_event(
        &self,
        cx: &mut JSContext,
        event: EmbedderWheelEvent,
        input_event: &ConstellationInputEvent,
    ) -> InputEventResult {
        // Ignore all incoming events without a hit test.
        let flags = HitTestFlags::empty();
        let Some(hit_test_result) = self
            .window
            .hit_test_from_input_event(cx, flags, input_event)
        else {
            return Default::default();
        };

        let Some(el) = hit_test_result
            .node
            .inclusive_ancestors(ShadowIncluding::Yes)
            .find_map(DomRoot::downcast::<Element>)
        else {
            return Default::default();
        };

        let pointer_lock_element = self
            .window
            .script_thread()
            .get_pointer_lock_element(self.window.webview_id());
        let node = match &pointer_lock_element {
            Some(element) => element.upcast::<Node>(),
            None => el.upcast::<Node>(),
        };
        debug!(
            "wheel: on {:?} at {:?}",
            node.debug_str(),
            hit_test_result.point_in_frame
        );

        let event_type = "wheel".into();

        let cancelable = EventCancelable::from(
            self.window
                .upcast::<EventTarget>()
                .has_non_passive_listener(&event_type) ||
                node.inclusive_ancestors(ShadowIncluding::Yes)
                    .any(|target| {
                        target
                            .upcast::<EventTarget>()
                            .has_non_passive_listener(&event_type)
                    }),
        );
        // https://w3c.github.io/uievents/#event-wheelevents
        let dom_event = WheelEvent::new(
            cx,
            &self.window,
            event_type,
            EventBubbles::Bubbles,
            cancelable,
            Some(&self.window),
            0i32,
            hit_test_result.point_in_frame.to_i32(),
            hit_test_result.point_in_frame.to_i32(),
            hit_test_result
                .point_relative_to_initial_containing_block
                .to_i32(),
            input_event.active_keyboard_modifiers,
            MouseButton::Primary,
            input_event.pressed_mouse_buttons,
            None,
            None,
            // winit defines positive wheel delta values as revealing more content left/up.
            // https://docs.rs/winit-gtk/latest/winit/event/enum.MouseScrollDelta.html
            // This is the opposite of wheel delta in uievents
            // https://w3c.github.io/uievents/#dom-wheeleventinit-deltaz
            Finite::wrap(-event.delta.x),
            Finite::wrap(-event.delta.y),
            Finite::wrap(-event.delta.z),
            event.delta.mode as u32,
        );

        let dom_event = dom_event.upcast::<Event>();
        dom_event.set_trusted(true);
        dom_event.set_composed(true);
        dom_event.fire(cx, node.upcast());

        dom_event.flags().into()
    }

    #[cfg(feature = "gamepad")]
    fn handle_gamepad_event(&self, gamepad_event: EmbedderGamepadEvent) {
        match gamepad_event {
            EmbedderGamepadEvent::Connected(index, name, bounds, supported_haptic_effects) => {
                self.handle_gamepad_connect(
                    index.0,
                    name,
                    bounds.axis_bounds,
                    bounds.button_bounds,
                    supported_haptic_effects,
                );
            },
            EmbedderGamepadEvent::Disconnected(index) => {
                self.handle_gamepad_disconnect(index.0);
            },
            EmbedderGamepadEvent::Updated(index, update_type) => {
                self.receive_new_gamepad_button_or_axis(index.0, update_type);
            },
        };
    }

    /// <https://www.w3.org/TR/gamepad/#dfn-gamepadconnected>
    #[cfg(feature = "gamepad")]
    fn handle_gamepad_connect(
        &self,
        // As the spec actually defines how to set the gamepad index, the GilRs index
        // is currently unused, though in practice it will almost always be the same.
        // More infra is currently needed to track gamepads across windows.
        _index: usize,
        name: String,
        axis_bounds: (f64, f64),
        button_bounds: (f64, f64),
        supported_haptic_effects: GamepadSupportedHapticEffects,
    ) {
        // Step 1. Let document be the current global object's associated Document; otherwise null.
        let doc = self.window.Document();

        // Step 2. If document is not null and is not allowed to use the "gamepad" permission,
        //         then abort these steps.
        if !doc.allowed_to_use_feature(PermissionName::Gamepad) {
            return;
        }

        let trusted_window = Trusted::new(&*self.window);

        // Step 3. Queue a global task on the gamepad task source with the current global object
        //         to perform the following steps:
        self.window
            .upcast::<GlobalScope>()
            .task_manager()
            .gamepad_task_source()
            .queue(task!(gamepad_connected: move |cx| {
                let window = trusted_window.root();

                // Step 3.1. Let gamepad be a new Gamepad representing the gamepad.
                // Step 3.2. Let navigator be gamepad's relevant global object's Navigator object.
                let navigator = window.Navigator(cx);
                let selected_index = navigator.select_gamepad_index();
                let gamepad = Gamepad::new(
                    cx,
                    &window,
                    selected_index,
                    name,
                    GamepadMappingType::Standard,
                    axis_bounds,
                    button_bounds,
                    supported_haptic_effects,
                    false,
                );

                // Step 3.3. Set navigator.[[gamepads]][gamepad.index] to gamepad.
                navigator.set_gamepad(selected_index as usize, Some(&gamepad));

                // Step 3.4. If navigator.[[hasGamepadGesture]] is true:
                if navigator.has_gamepad_gesture() {
                    // Step 3.4.1. Set gamepad.[[exposed]] to true.
                    gamepad.set_exposed(true);
                    // Step 3.4.2. If document is not null and is fully active, then fire an
                    //            event named gamepadconnected at gamepad's relevant global
                    //            object using GamepadEvent with its gamepad attribute
                    //            initialized to gamepad.
                    if window.Document().is_fully_active() {
                        gamepad.notify_event(cx, GamepadEventType::Connected);
                    }
                }
            }));
    }

    /// <https://www.w3.org/TR/gamepad/#dfn-gamepaddisconnected>
    #[cfg(feature = "gamepad")]
    fn handle_gamepad_disconnect(&self, index: usize) {
        // Step 1. Let gamepad be the Gamepad representing the unavailable device.
        // Step 2. Queue a global task on the gamepad task source with
        //         gamepad's relevant global object to perform the following steps:
        let trusted_window = Trusted::new(&*self.window);
        self.window
            .upcast::<GlobalScope>()
            .task_manager()
            .gamepad_task_source()
            .queue(task!(gamepad_disconnected: move |cx| {
                let window = trusted_window.root();
                let navigator = window.Navigator(cx);

                if let Some(gamepad) = navigator.get_gamepad(index) {
                    // Step 2.1. Set gamepad.[[connected]] to false.
                    gamepad.update_connected(false);
                    // Step 2.2. Let document be gamepad's relevant global object's
                    //           associated Document; otherwise null.
                    // Step 2.3. If gamepad.[[exposed]] is true and document is not null
                    //           and is fully active, then fire an event named
                    //           gamepaddisconnected at gamepad's relevant global object
                    //           using GamepadEvent with its gamepad attribute
                    //           initialized to gamepad.
                    if gamepad.exposed() && window.Document().is_fully_active() {
                        gamepad.notify_event(cx, GamepadEventType::Disconnected);
                    }
                }

                // Step 2.4. Let navigator be gamepad's relevant global object's
                //           Navigator object.
                // Step 2.5. Set navigator.[[gamepads]][gamepad.index] to null.
                navigator.set_gamepad(index, None);
                // Step 2.6. While navigator.[[gamepads]] is not empty and the last item of
                //           navigator.[[gamepads]] is null, remove the last item of navigator.[[gamepads]].
                navigator.shrink_gamepads_list();
            }));
    }

    /// <https://www.w3.org/TR/gamepad/#receiving-inputs>
    #[cfg(feature = "gamepad")]
    fn receive_new_gamepad_button_or_axis(&self, index: usize, update_type: GamepadUpdateType) {
        // Step 1. Let gamepad be the Gamepad object representing the device that received
        //         new button or axis input values.
        let trusted_window = Trusted::new(&*self.window);

        // Step 2. Queue a global task on the gamepad task source with gamepad's
        //         relevant global object to update gamepad state for gamepad.
        self.window
            .upcast::<GlobalScope>()
            .task_manager()
            .gamepad_task_source()
            .queue(task!(update_gamepad_state: move |cx| {
                let window = trusted_window.root();
                let document = window.Document();
                document.event_handler().update_gamepad_state(cx, index, update_type);
            }));
    }

    /// <https://w3c.github.io/gamepad/#dfn-update-gamepad-state>
    #[cfg(feature = "gamepad")]
    fn update_gamepad_state(
        &self,
        cx: &mut JSContext,
        gamepad_index: usize,
        update_type: GamepadUpdateType,
    ) {
        use script_bindings::codegen::GenericBindings::PerformanceBinding::PerformanceMethods;
        // Step 1. Let now be the current high resolution time given
        //         gamepad's relevant global object.
        let now = *self.window.Performance(cx).Now();

        // Step 6. Let navigator be gamepad's relevant global object's
        //         Navigator object.
        let navigator = self.window.Navigator(cx);

        if let Some(gamepad) = navigator.get_gamepad(gamepad_index) {
            // Step 2. Set gamepad.[[timestamp]] to now.
            gamepad.update_timestamp(now);
            // Step 3. Run the steps to map and normalize axes for gamepad.
            // Step 4. Run the steps to map and normalize buttons for gamepad.
            match update_type {
                GamepadUpdateType::Axis(axis_index, value) => {
                    gamepad.map_and_normalize_axes(axis_index, value);
                },
                GamepadUpdateType::Button(button_index, value) => {
                    gamepad.map_and_normalize_buttons(button_index, value);
                },
            };
            // TODO Step 5. Run the steps to record touches for gamepad.

            // Step 7. If navigator.[[hasGamepadGesture]] is false and
            //         gamepad contains a gamepad user gesture:
            if !navigator.has_gamepad_gesture() && contains_user_gesture(update_type) {
                // Step 7.1. Set navigator.[[hasGamepadGesture]] to true.
                navigator.set_has_gamepad_gesture(true);
                // Step 7.2. For each connectedGamepad of navigator.[[gamepads]]:
                navigator
                    .get_connected_gamepad()
                    .iter()
                    .for_each(|connected_gamepad| {
                        // Step 7.2.1. Set connectedGamepad.[[exposed]] to true.
                        connected_gamepad.set_exposed(true);
                        // Step 7.2.2. Set connectedGamepad.[[timestamp]] to now.
                        connected_gamepad.update_timestamp(now);
                        // Step 7.2.3. Let document be gamepad's relevant global
                        //             object's associated Document; otherwise null.
                        // Step 7.2.4. If document is not null and is fully active,
                        //             then queue a global task on the gamepad task
                        //             source to fire an event named gamepadconnected
                        //             at gamepad's relevant global object.
                        let trusted_gamepad = Trusted::new(&**connected_gamepad);
                        if self.window.Document().is_fully_active() {
                            self.window
                                .upcast::<GlobalScope>()
                                .task_manager()
                                .gamepad_task_source()
                                .queue(task!(fire_gamepad_connected: move |cx| {
                                    let gamepad = trusted_gamepad.root();
                                    gamepad.notify_event(cx, GamepadEventType::Connected);
                                }));
                        }
                    });
            }
        }
    }

    /// <https://drafts.csswg.org/cssom-view/#scrolling-events>
    #[expect(unsafe_code)]
    pub(crate) fn handle_embedder_scroll_event(&self, scrolled_node: ExternalScrollId) {
        // If it is a viewport scroll.
        let document = self.window.Document();
        if scrolled_node.is_root() {
            document.handle_viewport_scroll_event();
        } else {
            // Otherwise, check whether it is for a relevant element within the document. For a `::before` or `::after`
            // pseudo element we follow Gecko or Chromium's behavior to ensure that the event reaches the originating
            // node.
            let node_id = node_id_from_scroll_id(scrolled_node.0 as usize);
            let node = unsafe {
                node::from_untrusted_node_address(UntrustedNodeAddress::from_id(node_id))
            };
            let Some(element) = node
                .inclusive_ancestors(ShadowIncluding::Yes)
                .find_map(DomRoot::downcast::<Element>)
            else {
                return;
            };

            element.handle_scroll_event();
        }
    }

    /// <https://w3c.github.io/uievents/#keydown>
    ///
    /// > If the key is the Enter or (Space) key and the current focus is on a state-changing element,
    /// > the default action MUST be to dispatch a click event, and a DOMActivate event if that event
    /// > type is supported by the user agent.
    pub(crate) fn maybe_dispatch_simulated_click(
        &self,
        cx: &mut JSContext,
        node: &Node,
        event: &KeyboardEvent,
    ) {
        if event.key() != Key::Named(NamedKey::Enter) && event.original_code() != Some(Code::Space)
        {
            return;
        }

        // Check whether this node is a state-changing element. Note that the specification doesn't
        // seem to have a good definition of what "state-changing" means, so we merely check to
        // see if the element is activatable here.
        //
        // However, an input that is text or password is activatable (to be able to click on it),
        // but hitting enter should be processed as a character rather than trigger a click. Hence
        // we ignore those
        if node
            .downcast::<Element>()
            .and_then(Element::as_maybe_activatable)
            .is_none() ||
            node.downcast::<HTMLInputElement>()
                .is_some_and(|input| input.is_textual_or_password())
        {
            return;
        }

        node.fire_synthetic_pointer_event_not_trusted(cx, atom!("click"));
        event.upcast::<Event>().mark_as_handled();
    }

    pub(crate) fn run_default_keydown_handler(
        &self,
        cx: &mut JSContext,
        event_target: &EventTarget,
        event: &EmbedderKeyboardEvent,
        input_event_result: InputEventResult,
    ) -> InputEventResult {
        let document = self.window.Document();
        let node = event_target
            .downcast::<Node>()
            .unwrap_or_else(|| document.upcast());

        let event = &event.event;
        if let Some(editing_action) = editing_action_from_keyboard_event(event) {
            let editing_host = document.editing_context(cx.no_gc(), node);
            if editing_host.perform_editing_action(cx, editing_action) {
                return input_event_result | InputEventResult::Consumed;
            }
        }

        if self.maybe_handle_accesskey(cx, event) {
            return input_event_result | InputEventResult::Consumed;
        }

        let mut is_space = false;
        let scroll = match &event.key {
            Key::Named(NamedKey::ArrowDown) => KeyboardScroll::Down,
            Key::Named(NamedKey::ArrowLeft) => KeyboardScroll::Left,
            Key::Named(NamedKey::ArrowRight) => KeyboardScroll::Right,
            Key::Named(NamedKey::ArrowUp) => KeyboardScroll::Up,
            Key::Named(NamedKey::End) => KeyboardScroll::End,
            Key::Named(NamedKey::Home) => KeyboardScroll::Home,
            Key::Named(NamedKey::PageDown) => KeyboardScroll::PageDown,
            Key::Named(NamedKey::PageUp) => KeyboardScroll::PageUp,
            Key::Character(string) if string == " " => {
                is_space = true;
                if event.modifiers.contains(Modifiers::SHIFT) {
                    KeyboardScroll::PageUp
                } else {
                    KeyboardScroll::PageDown
                }
            },
            Key::Named(NamedKey::Tab) => {
                // From <https://w3c.github.io/uievents/#keydown>:
                //
                // > If the key is the Tab key, the default action MUST be to shift the document focus
                // > from the currently focused element (if any) to the new focused element, as
                // > described in Focus Event Types
                self.window
                    .Document()
                    .focus_handler()
                    .sequential_focus_navigation_via_keyboard_event(cx, event);
                return input_event_result | InputEventResult::Consumed;
            },
            _ => return input_event_result,
        };

        if !event.modifiers.is_empty() && !is_space {
            return input_event_result;
        }

        self.do_keyboard_scroll(cx, scroll);
        input_event_result | InputEventResult::Consumed
    }

    pub(crate) fn do_keyboard_scroll(&self, cx: &mut JSContext, scroll: KeyboardScroll) {
        let scroll_axis = match scroll {
            KeyboardScroll::Left | KeyboardScroll::Right => ScrollingBoxAxis::X,
            _ => ScrollingBoxAxis::Y,
        };

        let document = self.window.Document();
        let mut scrolling_box = document
            .focus_handler()
            .focused_area()
            .element()
            .or(self.most_recently_clicked_element.get().as_deref())
            .and_then(|element| element.scrolling_box(cx, ScrollContainerQueryFlags::Inclusive))
            .unwrap_or_else(|| {
                document.viewport_scrolling_box(cx, ScrollContainerQueryFlags::Inclusive)
            });

        while !scrolling_box.can_keyboard_scroll_in_axis(cx, scroll_axis) {
            // Always fall back to trying to scroll the entire document.
            if scrolling_box.is_viewport() {
                break;
            }
            let parent = scrolling_box.parent(cx).unwrap_or_else(|| {
                document.viewport_scrolling_box(cx, ScrollContainerQueryFlags::Inclusive)
            });
            scrolling_box = parent;
        }

        let calculate_current_scroll_offset_and_delta = |cx: &mut JSContext| {
            const LINE_HEIGHT: f32 = 76.0;
            const LINE_WIDTH: f32 = 76.0;

            let current_scroll_offset = scrolling_box.scroll_position(cx);
            (
                current_scroll_offset,
                match scroll {
                    KeyboardScroll::Home => Vector2D::new(0.0, -current_scroll_offset.y),
                    KeyboardScroll::End => Vector2D::new(
                        0.0,
                        -current_scroll_offset.y + scrolling_box.content_size(cx).height -
                            scrolling_box.size(cx).height,
                    ),
                    KeyboardScroll::PageDown => {
                        Vector2D::new(0.0, scrolling_box.size(cx).height - 2.0 * LINE_HEIGHT)
                    },
                    KeyboardScroll::PageUp => {
                        Vector2D::new(0.0, 2.0 * LINE_HEIGHT - scrolling_box.size(cx).height)
                    },
                    KeyboardScroll::Up => Vector2D::new(0.0, -LINE_HEIGHT),
                    KeyboardScroll::Down => Vector2D::new(0.0, LINE_HEIGHT),
                    KeyboardScroll::Left => Vector2D::new(-LINE_WIDTH, 0.0),
                    KeyboardScroll::Right => Vector2D::new(LINE_WIDTH, 0.0),
                },
            )
        };

        // If trying to scroll the viewport of this `Window` and this is the root `Document`
        // of the `WebView`, then send the srolling operation to the renderer, so that it
        // can properly pan any pinch zoom viewport.
        let parent_pipeline = self.window.parent_info();
        if scrolling_box.is_viewport() && parent_pipeline.is_none() {
            let (_, delta) = calculate_current_scroll_offset_and_delta(cx);
            self.window
                .paint_api()
                .scroll_viewport_by_delta(self.window.webview_id(), delta);
        }

        // If this is the viewport and we cannot scroll, try to ask a parent viewport to scroll,
        // if we are inside an `<iframe>`.
        if !scrolling_box.can_keyboard_scroll_in_axis(cx, scroll_axis) {
            assert!(scrolling_box.is_viewport());

            let window_proxy = document.window().window_proxy();
            if let Some(iframe) = window_proxy.frame_element() {
                // When the `<iframe>` is local (in this ScriptThread), we can
                // synchronously chain up the keyboard scrolling event.
                let iframe_window = iframe.owner_window();
                let mut realm = enter_auto_realm(cx, &*iframe_window);
                let cx = &mut realm;
                iframe_window
                    .Document()
                    .event_handler()
                    .do_keyboard_scroll(cx, scroll);
            } else if let Some(parent_pipeline) = parent_pipeline {
                // Otherwise, if we have a parent (presumably from a different origin)
                // asynchronously ask the Constellation to forward the event to the parent
                // pipeline, if we have one.
                document.window().send_to_constellation(
                    ScriptToConstellationMessage::ForwardKeyboardScroll(parent_pipeline, scroll),
                );
            };
            return;
        }

        let (current_scroll_offset, delta) = calculate_current_scroll_offset_and_delta(cx);
        scrolling_box.scroll_to(cx, delta + current_scroll_offset, ScrollBehavior::Auto);
    }

    /// Get or create a pointer ID for the given touch identifier.
    /// Returns the pointer ID to use for this touch.
    fn get_or_create_pointer_id_for_touch(&self, touch_id: i32) -> i32 {
        let mut active_pointer_ids = self.active_pointer_ids.borrow_mut();

        if let Some(&pointer_id) = active_pointer_ids.get(&touch_id) {
            return pointer_id;
        }

        let pointer_id = self.next_touch_pointer_id.get();
        active_pointer_ids.insert(touch_id, pointer_id);
        self.next_touch_pointer_id.set(pointer_id + 1);
        pointer_id
    }

    /// Remove the pointer ID mapping for the given touch identifier.
    fn remove_pointer_id_for_touch(&self, touch_id: i32) {
        self.active_pointer_ids.borrow_mut().remove(&touch_id);
    }

    /// Check if this is the primary pointer (for touch events).
    /// The first touch to make contact is the primary pointer.
    fn is_primary_pointer(&self, pointer_id: i32) -> bool {
        // For touch, the primary pointer is the one with the smallest pointer ID
        // that is still active.
        self.active_pointer_ids
            .borrow()
            .values()
            .min()
            .is_some_and(|primary_pointer| *primary_pointer == pointer_id)
    }

    /// Fire pointerenter events hierarchically from topmost ancestor to target element.
    /// Fire pointerleave events hierarchically from target element to topmost ancestor.
    /// Used for touch devices that don't support hover.
    #[expect(clippy::too_many_arguments)]
    fn fire_pointer_event_for_touch(
        &self,
        cx: &mut JSContext,
        target_element: &Element,
        touch: &Touch,
        pointer_id: i32,
        event_name: &str,
        is_primary: bool,
        pointer_type: &str,
        input_event: &ConstellationInputEvent,
        hit_test_result: &HitTestResult,
    ) {
        let mut targets: Vec<_> = target_element
            .upcast::<Node>()
            .inclusive_ancestors_in_flat_tree_unrooted(cx.no_gc())
            .map(|node| node.as_rooted())
            .collect();

        // Reverse to dispatch from topmost ancestor to target
        if event_name == "pointerenter" {
            targets.reverse();
        }

        for target in targets {
            let pointer_event = touch.to_pointer_event(
                cx,
                &self.window,
                event_name,
                pointer_id,
                is_primary,
                pointer_type,
                input_event.active_keyboard_modifiers,
                false,
                Some(hit_test_result.point_in_node),
            );
            pointer_event.upcast::<Event>().fire(cx, target.upcast());
        }
    }

    pub(crate) fn has_assigned_access_key(&self, element: &HTMLElement) -> bool {
        self.access_key_handlers
            .borrow()
            .values()
            .any(|value| &**value == element)
    }

    pub(crate) fn unassign_access_key(&self, element: &HTMLElement) {
        self.access_key_handlers
            .borrow_mut()
            .retain(|_, value| &**value != element)
    }

    pub(crate) fn assign_access_key(&self, element: &HTMLElement, code: Code) {
        let mut access_key_handlers = self.access_key_handlers.borrow_mut();
        // If an element is already assigned this access key, ignore the request.
        access_key_handlers
            .entry(code.into())
            .or_insert(Dom::from_ref(element));
    }

    fn maybe_handle_accesskey(&self, cx: &mut JSContext, event: &KeyboardTypesEvent) -> bool {
        #[cfg(target_os = "macos")]
        let access_key_modifiers = Modifiers::CONTROL | Modifiers::ALT;
        #[cfg(not(target_os = "macos"))]
        let access_key_modifiers = Modifiers::SHIFT | Modifiers::ALT;

        if event.modifiers != access_key_modifiers {
            return false;
        }

        let Some(html_element) = self
            .access_key_handlers
            .borrow()
            .get(&event.code.into())
            .map(|html_element| html_element.as_rooted())
        else {
            return false;
        };

        // From <https://html.spec.whatwg.org/multipage/#the-accesskey-attribute>:
        // > When the user presses the key combination corresponding to the assigned access key for
        // > an element, if the element defines a command, the command's Hidden State facet is false
        // > (visible), the command's Disabled State facet is also false (enabled), the element is in
        // > a document that has a non-null browsing context, and neither the element nor any of its
        // > ancestors has a hidden attribute specified, then the user agent must trigger the Action
        // > of the command.
        let Ok(command) = InteractiveElementCommand::try_from(&*html_element) else {
            return false;
        };

        if command.disabled(cx) || command.hidden() {
            return false;
        }

        let node = html_element.upcast::<Node>();
        if !node.is_connected() {
            return false;
        }

        for node in node.inclusive_ancestors_unrooted(cx.no_gc(), ShadowIncluding::Yes) {
            if node
                .downcast::<HTMLElement>()
                .is_some_and(|html_element| html_element.Hidden())
            {
                return false;
            }
        }

        // This behavior is unspecified, but all browsers do this. When activating the element it is
        // focused and scrolled into view.
        self.focus_and_scroll_to_element_for_key_event(cx, html_element.upcast());
        command.perform_action(cx);
        true
    }

    pub(crate) fn focus_and_scroll_to_element_for_key_event(
        &self,
        cx: &mut JSContext,
        element: &Element,
    ) {
        element
            .upcast::<Node>()
            .run_the_focusing_steps(cx, None, FocusTrigger::Keyboard);
        let scroll_axis = ScrollAxisState {
            position: ScrollLogicalPosition::Center,
            requirement: ScrollRequirement::IfNotVisible,
        };
        element.scroll_into_view_with_options(
            cx,
            ScrollBehavior::Auto,
            scroll_axis,
            scroll_axis,
            None,
            None,
        );
    }

    /// Check if a pointer ID corresponds to an active pointer.
    /// <https://w3c.github.io/pointerevents/#dfn-active-pointer>
    pub(crate) fn is_active_pointer(&self, pointer_id: i32) -> bool {
        if pointer_id == PointerId::Mouse as i32 {
            // Mouse is active when buttons are down
            !self.mouse_button_state.get().is_empty()
        } else {
            // Touch pointers are tracked in active_pointer_ids
            self.active_pointer_ids
                .borrow()
                .values()
                .any(|&id| id == pointer_id)
        }
    }

    /// Set the pending pointer capture target override for a pointer.
    /// <https://w3c.github.io/pointerevents/#setting-pointer-capture>
    pub(crate) fn set_pending_pointer_capture(&self, pointer_id: i32, element: &Element) {
        self.pending_pointer_capture
            .borrow_mut()
            .insert(pointer_id, Dom::from_ref(element));
    }

    /// Clear the pending pointer capture target override for a pointer.
    /// <https://w3c.github.io/pointerevents/#releasing-pointer-capture>
    pub(crate) fn clear_pending_pointer_capture(&self, pointer_id: i32) {
        self.pending_pointer_capture
            .borrow_mut()
            .remove(&pointer_id);
    }

    /// Check if an element has pointer capture for a given pointer ID.
    /// <https://w3c.github.io/pointerevents/#dom-element-haspointercapture>
    pub(crate) fn has_pointer_capture(&self, pointer_id: i32, element: &Element) -> bool {
        self.pending_pointer_capture
            .borrow()
            .get(&pointer_id)
            .is_some_and(|el| &**el == element)
    }

    /// Get the current pointer capture target for event dispatch.
    /// Returns the capture target if set and connected, otherwise None.
    /// This returns the actual/current target (pointer_capture_target),
    /// not the pending target that will be applied after process_pending.
    fn get_pointer_capture_target(&self, pointer_id: i32) -> Option<DomRoot<Element>> {
        self.pointer_capture_target
            .borrow()
            .get(&pointer_id)
            .map(|el| DomRoot::from_ref(&**el))
            .filter(|el| el.upcast::<Node>().is_connected())
    }

    /// Check if the capture target is disconnected and release it if so.
    /// This fires lostpointercapture at the document per spec.
    /// Must be called before firing any pointer event.
    /// Returns true if a disconnected capture was released.
    /// <https://w3c.github.io/pointerevents/#process-pending-pointer-capture>
    fn release_disconnected_pointer_capture(
        &self,
        cx: &mut JSContext,
        pointer_id: i32,
        pointer_type: &str,
        is_primary: bool,
    ) -> bool {
        let capture_target = self
            .pointer_capture_target
            .borrow()
            .get(&pointer_id)
            .map(|el| DomRoot::from_ref(&**el));
        if let Some(capture_element) = capture_target &&
            !capture_element.upcast::<Node>().is_connected()
        {
            // Fire lostpointercapture at the document, not the disconnected element.
            let document = self.window.Document();
            self.fire_pointer_capture_event_at_target(
                cx,
                "lostpointercapture",
                pointer_id,
                pointer_type,
                is_primary,
                document.upcast::<EventTarget>(),
            );
            // Clear both pending and current capture
            self.pending_pointer_capture
                .safe_borrow_mut(cx.no_gc())
                .remove(&pointer_id);
            self.pointer_capture_target
                .safe_borrow_mut(cx.no_gc())
                .remove(&pointer_id);
            return true;
        }
        false
    }

    /// Fire a gotpointercapture or lostpointercapture event at an Element.
    /// <https://w3c.github.io/pointerevents/#the-gotpointercapture-and-lostpointercapture-events>
    fn fire_pointer_capture_event(
        &self,
        cx: &mut JSContext,
        event_type: &str,
        pointer_id: i32,
        pointer_type: &str,
        is_primary: bool,
        target: &Element,
    ) {
        self.fire_pointer_capture_event_at_target(
            cx,
            event_type,
            pointer_id,
            pointer_type,
            is_primary,
            target.upcast::<EventTarget>(),
        );
    }

    /// Fire a pointer capture event at a specific EventTarget (e.g., the document).
    fn fire_pointer_capture_event_at_target(
        &self,
        cx: &mut JSContext,
        event_type: &str,
        pointer_id: i32,
        pointer_type: &str,
        is_primary: bool,
        target: &EventTarget,
    ) {
        let pointer_event = PointerEvent::new(
            cx,
            &self.window,
            event_type.into(),
            EventBubbles::Bubbles,
            EventCancelable::NotCancelable,
            Some(&self.window),
            0,
            Point2D::new(0, 0),
            Point2D::new(0, 0),
            Point2D::new(0, 0),
            Modifiers::empty(),
            MouseButton::Primary,
            MouseButtons::empty(),
            None,
            None,
            pointer_id,
            1,
            1,
            0.0,
            0.0,
            0,
            0,
            0,
            PI / 2.0,
            0.0,
            DOMString::from(pointer_type),
            is_primary,
            &[],
            &[],
            0.,
            0.,
        );
        pointer_event.upcast::<Event>().set_composed(true);
        pointer_event.upcast::<Event>().fire(cx, target);
    }

    /// Fire a single boundary `PointerEvent` (`pointerout`/`pointerleave`/
    /// `pointerover`/`pointerenter`) at `target`, with `related_target` set to
    /// the element being entered from or left to.
    #[expect(clippy::too_many_arguments)]
    fn fire_pointer_boundary_event(
        &self,
        cx: &mut JSContext,
        event_type: &str,
        bubbles: EventBubbles,
        pointer_id: i32,
        pointer_type: &str,
        is_primary: bool,
        target: &Element,
        related_target: Option<&Element>,
    ) {
        let pointer_event = PointerEvent::new(
            cx,
            &self.window,
            event_type.into(),
            bubbles,
            EventCancelable::NotCancelable,
            Some(&self.window),
            0,
            Point2D::new(0, 0),
            Point2D::new(0, 0),
            Point2D::new(0, 0),
            Modifiers::empty(),
            MouseButton::None,
            self.mouse_button_state.get(),
            related_target.map(|el| el.upcast::<EventTarget>()),
            None,
            pointer_id,
            1,
            1,
            0.0,
            0.0,
            0,
            0,
            0,
            PI / 2.0,
            0.0,
            DOMString::from(pointer_type),
            is_primary,
            &[],
            &[],
            0.,
            0.,
        );
        pointer_event.upcast::<Event>().set_composed(true);
        pointer_event.upcast::<Event>().fire(cx, target.upcast());
    }

    /// Fire the pointer boundary events that accompany a pointer-capture
    /// transition from `old_target` to `new_target` for hoverable pointers.
    /// Per spec, only fired for pointer types that support hover (mouse, pen
    /// with hover); touch is skipped.
    fn fire_pointer_capture_boundary_transition(
        &self,
        cx: &mut JSContext,
        pointer_id: i32,
        pointer_type: &str,
        is_primary: bool,
        old_target: &Element,
        new_target: &Element,
    ) {
        if pointer_type != "mouse" {
            return;
        }
        if old_target == new_target {
            return;
        }
        self.fire_pointer_boundary_event(
            cx,
            "pointerout",
            EventBubbles::Bubbles,
            pointer_id,
            pointer_type,
            is_primary,
            old_target,
            Some(new_target),
        );
        self.fire_pointer_boundary_event(
            cx,
            "pointerleave",
            EventBubbles::DoesNotBubble,
            pointer_id,
            pointer_type,
            is_primary,
            old_target,
            Some(new_target),
        );
        self.fire_pointer_boundary_event(
            cx,
            "pointerover",
            EventBubbles::Bubbles,
            pointer_id,
            pointer_type,
            is_primary,
            new_target,
            Some(old_target),
        );
        self.fire_pointer_boundary_event(
            cx,
            "pointerenter",
            EventBubbles::DoesNotBubble,
            pointer_id,
            pointer_type,
            is_primary,
            new_target,
            Some(old_target),
        );
    }

    /// Implicitly release pointer capture when pointer is lifted or canceled.
    /// <https://w3c.github.io/pointerevents/#implicit-release-of-pointer-capture>
    fn implicit_release_pointer_capture(
        &self,
        cx: &mut JSContext,
        pointer_id: i32,
        pointer_type: &str,
        is_primary: bool,
    ) {
        let capture_element = self
            .pointer_capture_target
            .borrow()
            .get(&pointer_id)
            .map(|el| DomRoot::from_ref(&**el));
        if let Some(capture_element) = capture_element {
            if capture_element.upcast::<Node>().is_connected() {
                self.fire_pointer_capture_event(
                    cx,
                    "lostpointercapture",
                    pointer_id,
                    pointer_type,
                    is_primary,
                    &capture_element,
                );
                // Boundary events: transition hover from released capture
                // target back to the actual hover target.
                if let Some(hover_target) = self.current_hover_target.get() {
                    self.fire_pointer_capture_boundary_transition(
                        cx,
                        pointer_id,
                        pointer_type,
                        is_primary,
                        &capture_element,
                        &hover_target,
                    );
                }
            } else {
                let document = self.window.Document();
                self.fire_pointer_capture_event_at_target(
                    cx,
                    "lostpointercapture",
                    pointer_id,
                    pointer_type,
                    is_primary,
                    document.upcast::<EventTarget>(),
                );
            }
        }
        self.pending_pointer_capture
            .safe_borrow_mut(cx.no_gc())
            .remove(&pointer_id);
        self.pointer_capture_target
            .safe_borrow_mut(cx.no_gc())
            .remove(&pointer_id);
    }

    /// Process pending pointer capture before dispatching a pointer event.
    /// Fires gotpointercapture/lostpointercapture as needed.
    /// <https://w3c.github.io/pointerevents/#process-pending-pointer-capture>
    fn process_pending_pointer_capture(
        &self,
        cx: &mut JSContext,
        pointer_id: i32,
        pointer_type: &str,
        is_primary: bool,
    ) {
        let pending = self
            .pending_pointer_capture
            .borrow()
            .get(&pointer_id)
            .map(|el| DomRoot::from_ref(&**el));
        let current = self
            .pointer_capture_target
            .borrow()
            .get(&pointer_id)
            .map(|el| DomRoot::from_ref(&**el));

        // Disconnected capture targets are handled by release_disconnected_pointer_capture
        // before any pointer event fires; by the time we get here they have been released.
        let pending_connected = pending
            .as_ref()
            .is_some_and(|el| el.upcast::<Node>().is_connected());

        // If the pointer is no longer active (e.g., last button just released), we should
        // not fire gotpointercapture for new captures.
        let pointer_is_active = self.is_active_pointer(pointer_id);

        match (&pending, &current) {
            (Some(pending_el), None) if pending_connected => {
                if pointer_is_active {
                    // Boundary events: transition hover from current hover target
                    // to the new capture target, before firing gotpointercapture.
                    if let Some(hover_target) = self.current_hover_target.get() {
                        self.fire_pointer_capture_boundary_transition(
                            cx,
                            pointer_id,
                            pointer_type,
                            is_primary,
                            &hover_target,
                            pending_el,
                        );
                    }
                    self.fire_pointer_capture_event(
                        cx,
                        "gotpointercapture",
                        pointer_id,
                        pointer_type,
                        is_primary,
                        pending_el,
                    );
                    self.pointer_capture_target
                        .safe_borrow_mut(cx.no_gc())
                        .insert(pointer_id, Dom::from_ref(pending_el));
                } else {
                    self.pending_pointer_capture
                        .safe_borrow_mut(cx.no_gc())
                        .remove(&pointer_id);
                }
            },
            (Some(pending_el), Some(current_el))
                if pending_connected && pending_el != current_el =>
            {
                self.fire_pointer_capture_event(
                    cx,
                    "lostpointercapture",
                    pointer_id,
                    pointer_type,
                    is_primary,
                    current_el,
                );
                if pointer_is_active {
                    self.fire_pointer_capture_boundary_transition(
                        cx,
                        pointer_id,
                        pointer_type,
                        is_primary,
                        current_el,
                        pending_el,
                    );
                    self.fire_pointer_capture_event(
                        cx,
                        "gotpointercapture",
                        pointer_id,
                        pointer_type,
                        is_primary,
                        pending_el,
                    );
                    self.pointer_capture_target
                        .safe_borrow_mut(cx.no_gc())
                        .insert(pointer_id, Dom::from_ref(pending_el));
                } else {
                    self.pending_pointer_capture
                        .safe_borrow_mut(cx.no_gc())
                        .remove(&pointer_id);
                    self.pointer_capture_target
                        .safe_borrow_mut(cx.no_gc())
                        .remove(&pointer_id);
                }
            },
            (None, Some(current_el)) | (Some(_), Some(current_el)) if !pending_connected => {
                self.fire_pointer_capture_event(
                    cx,
                    "lostpointercapture",
                    pointer_id,
                    pointer_type,
                    is_primary,
                    current_el,
                );
                // Boundary events: transition hover from released capture
                // target back to the actual hover target.
                if let Some(hover_target) = self.current_hover_target.get() {
                    self.fire_pointer_capture_boundary_transition(
                        cx,
                        pointer_id,
                        pointer_type,
                        is_primary,
                        current_el,
                        &hover_target,
                    );
                }
                self.pointer_capture_target
                    .safe_borrow_mut(cx.no_gc())
                    .remove(&pointer_id);
                if !pending_connected {
                    self.pending_pointer_capture
                        .safe_borrow_mut(cx.no_gc())
                        .remove(&pointer_id);
                }
            },
            _ => {},
        }
    }

    #[cfg_attr(crown, expect(crown::unrooted_must_root))]
    pub(crate) fn install_drag_gesture(&self, drag_gesture: DragGesture) {
        *self.drag_gesture.borrow_mut() = Some(drag_gesture);
    }

    /// Maybe activate a link in this node or one of its ancestors when it is the target
    /// of an auxiliary click.
    fn maybe_activate_link_due_to_auxiliary_click(&self, cx: &mut JSContext, node: &Node) {
        let no_gc = cx.no_gc();
        let Some(url) = node
            .inclusive_ancestors_unrooted(no_gc, ShadowIncluding::Yes)
            .find_map(|node| {
                node.downcast::<Element>()
                    .and_then(|element| element.as_maybe_hyperlink())
                    .and_then(|hyperlink| hyperlink.full_href_url_for_user_interface())
            })
        else {
            return;
        };
        self.open_url_in_new_webview(cx, url);
    }

    /// Open the URL in a new WebView, if possible.
    ///
    /// TODO: This should be sending a referrer and not setting `noopener`.
    pub(crate) fn open_url_in_new_webview(&self, cx: &mut JSContext, url: ServoUrl) {
        let Some(browsing_context) = self.window.document_unrooted(cx.no_gc()).browsing_context()
        else {
            return;
        };
        let (browsing_context, window_open_type) = browsing_context.choose_a_navigable(
            cx,
            &DOMString::from_static("_blank"),
            true, /* noopener */
        );
        let Some(browsing_context) = browsing_context else {
            return;
        };
        assert!(window_open_type != WindowOpenType::ExistingOrNone);
        let Some(target_document) = browsing_context.document() else {
            return;
        };

        let target_window = target_document.window();
        let target = Trusted::new(target_window);
        let load_data = LoadData::new_for_new_unrelated_webview(url);
        let task = task!(open_link_in_new_webview: move |cx| {
            navigate(cx, &target.root(), NavigationHistoryBehavior::Replace, false, load_data);
        });
        target_document
            .owner_global()
            .task_manager()
            .dom_manipulation_task_source()
            .queue(task);
    }

    fn fire_pointer_event(
        &self,
        cx: &mut JSContext,
        pointer_event: &PointerEvent,
        target: &EventTarget,
    ) -> bool {
        let result = pointer_event.upcast::<Event>().fire(cx, target);
        Self::light_dismiss_activities(cx, pointer_event, target);
        result
    }

    /// <https://html.spec.whatwg.org/multipage/#run-light-dismiss-activities>
    ///
    /// target is passed explicitly, because it might not be set on event
    fn light_dismiss_activities(cx: &mut JSContext, event: &PointerEvent, target: &EventTarget) {
        // Step 1. Run light dismiss open popovers with event.
        target.light_dismiss_open_popovers(cx, event);

        // Step 2. Run light dismiss open dialogs with event.
        HTMLDialogElement::light_dismiss_open_dialogs(cx, event, target);
    }
}

/// Whether a given [`EmbedderKeyboardEvent`] should trigger a `keypress` event.
///
/// From <https://w3c.github.io/uievents/#keypress>:
/// > If supported by a user agent, this event MUST be dispatched when a key is pressed
/// > down, if and only if that key normally produces a character value. The keypress event
/// > type is device dependent and relies on the capabilities of the input devices and how
/// > they are mapped in the operating system.
fn keyboard_event_fires_keypress_event(keyboard_event: &EmbedderKeyboardEvent) -> bool {
    let is_character_value_key = matches!(
        keyboard_event.event.key,
        Key::Character(_) | Key::Named(NamedKey::Enter)
    );
    keyboard_event.event.state == KeyState::Down &&
        is_character_value_key &&
        !keyboard_event.event.is_composing
}

pub(crate) fn character_to_code(character: char) -> Option<Code> {
    Some(match character.to_ascii_lowercase() {
        '`' => Code::Backquote,
        '\\' => Code::Backslash,
        '[' | '{' => Code::BracketLeft,
        ']' | '}' => Code::BracketRight,
        ',' | '<' => Code::Comma,
        '0' => Code::Digit0,
        '1' => Code::Digit1,
        '2' => Code::Digit2,
        '3' => Code::Digit3,
        '4' => Code::Digit4,
        '5' => Code::Digit5,
        '6' => Code::Digit6,
        '7' => Code::Digit7,
        '8' => Code::Digit8,
        '9' => Code::Digit9,
        '=' => Code::Equal,
        'a' => Code::KeyA,
        'b' => Code::KeyB,
        'c' => Code::KeyC,
        'd' => Code::KeyD,
        'e' => Code::KeyE,
        'f' => Code::KeyF,
        'g' => Code::KeyG,
        'h' => Code::KeyH,
        'i' => Code::KeyI,
        'j' => Code::KeyJ,
        'k' => Code::KeyK,
        'l' => Code::KeyL,
        'm' => Code::KeyM,
        'n' => Code::KeyN,
        'o' => Code::KeyO,
        'p' => Code::KeyP,
        'q' => Code::KeyQ,
        'r' => Code::KeyR,
        's' => Code::KeyS,
        't' => Code::KeyT,
        'u' => Code::KeyU,
        'v' => Code::KeyV,
        'w' => Code::KeyW,
        'x' => Code::KeyX,
        'y' => Code::KeyY,
        'z' => Code::KeyZ,
        '-' => Code::Minus,
        '.' => Code::Period,
        '\'' | '"' => Code::Quote,
        ';' => Code::Semicolon,
        '/' => Code::Slash,
        ' ' => Code::Space,
        _ => return None,
    })
}
