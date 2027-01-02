/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::sync::atomic::{AtomicUsize, Ordering};

use bitflags::bitflags;
use euclid::Vector2D;
use keyboard_types::{Code, Key, KeyState, Location, Modifiers};
use malloc_size_of_derive::MallocSizeOf;
use serde::{Deserialize, Serialize};
use servo_geometry::DeviceIndependentPixel;

use crate::WebViewPoint;

/// An opaque id for an [`InputEvent`].
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, MallocSizeOf, PartialEq, Serialize)]
pub struct InputEventId(usize);

static INPUT_EVENT_ID: AtomicUsize = AtomicUsize::new(0);

impl InputEventId {
    fn new() -> Self {
        Self(INPUT_EVENT_ID.fetch_add(1, Ordering::Relaxed))
    }
}

impl From<InputEventId> for u64 {
    fn from(id: InputEventId) -> Self {
        id.0 as u64
    }
}

bitflags! {
    /// Flags representing the state of an [`InputEvent`] after Servo has handled it.
    #[derive(Clone, Copy, Default, Deserialize, PartialEq, Serialize)]
    pub struct InputEventResult: u8 {
        /// Whether or not this input event's default behavior was prevented via script.
        const DefaultPrevented = 1 << 0;
        /// Whether or not the WebView handled this event. Some events have default handlers in
        /// Servo, such as keyboard events that insert characters in `<input>` areas. When these
        /// handlers are triggered, this flag is included. This can be used to prevent triggering
        /// behavior (such as keybindings) when the WebView has already consumed the event for its
        /// own purpose.
        const Consumed = 1 << 1;
        /// Whether or not the input event failed to dispatch. This can happen when an event
        /// is sent while Servo is shutting down or when it is in an intermediate state.
        /// Typically these events should be considered to be consumed.
        const DispatchFailed = 1 << 2;
    }
}

#[derive(Deserialize, Serialize)]
pub struct InputEventOutcome {
    pub id: InputEventId,
    pub result: InputEventResult,
}

/// An input event that is sent from the embedder to Servo.
#[derive(Clone, Debug, Deserialize, MallocSizeOf, Serialize)]
pub enum InputEvent {
    EditingAction(ClipboardAction),
    #[cfg(feature = "gamepad")]
    Gamepad(GamepadEvent),
    Ime(ImeEvent),
    Keyboard(KeyboardEvent),
    MouseButton(MouseButtonEvent),
    MouseLeftViewport(MouseLeftViewportEvent),
    MouseMove(MouseMoveEvent),
    Touch(TouchEvent),
    Wheel(WheelEvent),
}

#[derive(Clone, Debug, Deserialize, MallocSizeOf, Serialize)]
pub struct InputEventAndId {
    pub event: InputEvent,
    pub id: InputEventId,
}

impl From<InputEvent> for InputEventAndId {
    fn from(event: InputEvent) -> Self {
        Self {
            event,
            id: InputEventId::new(),
        }
    }
}

/// A direction for an [`EditingAction`].
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
pub enum EditingDirection {
    Forward,
    Backward,
}

/// Describes a unit of movement for an [`EditingAction`].
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
pub enum EditingMotion {
    Character,
    Grapheme,
    Word,
    Line,
    LineStartOrEnd,
    Page,
    DocumentStartOrEnd,
}

/// Whether the selection should follow cursor motion when doing an editing action.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
pub enum ModifySelection {
    Yes,
    No,
}

/// Which type of clipboard operation should be performed for an [`EditingAction::Clipboard`].
#[derive(Clone, Copy, Debug, Deserialize, MallocSizeOf, PartialEq, Serialize)]
pub enum ClipboardAction {
    Copy,
    Cut,
    Paste,
}

/// An action to perform in an [`EditingContext`].
///
/// This is public because it is used in external unit tests.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub enum EditingAction {
    Backspace(EditingMotion),
    Clipboard(ClipboardAction),
    Delete,
    DeleteSurroundingBefore(usize),
    DeleteSurroundingAfter(usize),
    EndComposition,
    InsertCompositionText(String),
    InsertNewline,
    InsertParagraph,
    InsertText(String),
    MoveCursor(EditingDirection, EditingMotion, ModifySelection),
    SelectAll,
    SetCompositionCursor(Option<(usize, usize)>),
    StartComposition,
}

impl InputEvent {
    pub fn point(&self) -> Option<WebViewPoint> {
        match self {
            InputEvent::EditingAction(..) => None,
            #[cfg(feature = "gamepad")]
            InputEvent::Gamepad(..) => None,
            InputEvent::Ime(..) => None,
            InputEvent::Keyboard(..) => None,
            InputEvent::MouseButton(event) => Some(event.point),
            InputEvent::MouseMove(event) => Some(event.point),
            InputEvent::MouseLeftViewport(_) => None,
            InputEvent::Touch(event) => Some(event.point),
            InputEvent::Wheel(event) => Some(event.point),
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, MallocSizeOf, Serialize)]
pub struct KeyboardEvent {
    pub event: ::keyboard_types::KeyboardEvent,
}

impl KeyboardEvent {
    pub fn new(keyboard_event: ::keyboard_types::KeyboardEvent) -> Self {
        Self {
            event: keyboard_event,
        }
    }

    #[expect(clippy::fn_params_excessive_bools)]
    pub fn new_without_event(
        state: KeyState,
        key: Key,
        code: Code,
        location: Location,
        modifiers: Modifiers,
        repeat: bool,
        is_composing: bool,
    ) -> Self {
        Self::new(::keyboard_types::KeyboardEvent {
            state,
            key,
            code,
            location,
            modifiers,
            repeat,
            is_composing,
        })
    }

    pub fn from_state_and_key(state: KeyState, key: Key) -> Self {
        Self::new(::keyboard_types::KeyboardEvent {
            state,
            key,
            ..::keyboard_types::KeyboardEvent::default()
        })
    }
}

#[derive(Clone, Copy, Debug, Deserialize, MallocSizeOf, Serialize)]
pub struct MouseButtonEvent {
    pub action: MouseButtonAction,
    pub button: MouseButton,
    pub point: WebViewPoint,
    #[doc(hidden)]
    // An internal flag marking a compatibility mouse event synthesized for a
    // touch/pen tap. Such events must not generate pointer events.
    pub is_compatibility_event_for_touch: bool,
}

impl MouseButtonEvent {
    pub fn new(action: MouseButtonAction, button: MouseButton, point: WebViewPoint) -> Self {
        Self {
            action,
            button,
            point,
            is_compatibility_event_for_touch: false,
        }
    }

    #[doc(hidden)]
    pub fn new_compatibility_for_touch(
        action: MouseButtonAction,
        button: MouseButton,
        point: WebViewPoint,
    ) -> Self {
        Self {
            action,
            button,
            point,
            is_compatibility_event_for_touch: true,
        }
    }
}

/// The types of mouse buttons.
///
/// <https://w3c.github.io/pointerevents/#the-button-property>
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, MallocSizeOf, PartialEq, Serialize)]
pub enum MouseButton {
    #[doc(hidden)]
    None,
    Primary,
    Auxiliary,
    Secondary,
    Back,
    Forward,
    Other(u16),
}

impl<T: Into<i128>> From<T> for MouseButton {
    fn from(value: T) -> Self {
        let value = value.into();
        match value {
            -1 => MouseButton::None,
            0 => MouseButton::Primary,
            1 => MouseButton::Auxiliary,
            2 => MouseButton::Secondary,
            3 => MouseButton::Back,
            4 => MouseButton::Forward,
            _ => MouseButton::Other(value as u16),
        }
    }
}

impl From<MouseButton> for i16 {
    fn from(value: MouseButton) -> Self {
        match value {
            MouseButton::None => -1,
            MouseButton::Primary => 0,
            MouseButton::Auxiliary => 1,
            MouseButton::Secondary => 2,
            MouseButton::Back => 3,
            MouseButton::Forward => 4,
            MouseButton::Other(value) => value as i16,
        }
    }
}

/// The types of mouse events.
#[derive(Clone, Copy, Debug, Deserialize, MallocSizeOf, PartialEq, Serialize)]
pub enum MouseButtonAction {
    /// Mouse button down.
    Down,
    /// Mouse button up.
    Up,
}

#[derive(Clone, Copy, Debug, Deserialize, MallocSizeOf, Serialize)]
pub struct MouseMoveEvent {
    pub point: WebViewPoint,
    pub movement: Vector2D<f32, DeviceIndependentPixel>,
    #[doc(hidden)]
    // An internal flag used to avoid refreshing the cursor in response to move
    // events for touch devices since they are simulated in Servo using mouse events.
    pub is_compatibility_event_for_touch: bool,
}

impl MouseMoveEvent {
    pub fn new(point: WebViewPoint, movement: Vector2D<f32, DeviceIndependentPixel>) -> Self {
        Self {
            point,
            movement,
            is_compatibility_event_for_touch: false,
        }
    }

    #[doc(hidden)]
    pub fn new_compatibility_for_touch(point: WebViewPoint) -> Self {
        Self {
            point,
            movement: Vector2D::default(),
            is_compatibility_event_for_touch: true,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, MallocSizeOf, Serialize)]
pub struct MouseLeftViewportEvent {
    pub focus_moving_to_another_iframe: bool,
}

/// The type of input represented by a multi-touch event.
#[derive(Clone, Copy, Debug, Deserialize, MallocSizeOf, Serialize)]
pub enum TouchEventType {
    /// A new touch point came in contact with the screen.
    Down,
    /// An existing touch point changed location.
    Move,
    /// A touch point was removed from the screen.
    Up,
    /// The system stopped tracking a touch point.
    Cancel,
}

/// An opaque identifier for a touch point.
///
/// <http://w3c.github.io/touch-events/#widl-Touch-identifier>
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, MallocSizeOf, PartialEq, Serialize)]
pub struct TouchId(pub i32);

/// Distinguishes the kind of physical input that produced a [`TouchEvent`].
/// Servo routes both pen and finger-touch input through the touch event path,
/// but the originating subtype determines the `pointerType` reported to script.
#[derive(Clone, Copy, Debug, Deserialize, Eq, MallocSizeOf, PartialEq, Serialize)]
pub enum TouchPointerType {
    Pen,
    Touch,
}

#[derive(Clone, Copy, Debug, Deserialize, MallocSizeOf, Serialize)]
pub struct TouchEvent {
    pub event_type: TouchEventType,
    pub touch_id: TouchId,
    pub point: WebViewPoint,
    pub pointer_type: TouchPointerType,
    /// cancelable default value is true, once the first move has been processed by script disable it.
    cancelable: bool,
    #[doc(hidden)]
    // Whether this `touchend` should generate the compatibility mouse events.
    pub can_synthesize_mouse_events: bool,
    #[doc(hidden)]
    // Touch slop mechanism:
    // Whether the `touchmove` must be withheld while
    // the `pointermove` is still dispatched, unless touchstart was cancelled,
    // which is tracked in `DocumentEventHandler.touchstart_canceled`.
    pub suppress_touchmove: bool,
}

impl TouchEvent {
    pub fn new(
        event_type: TouchEventType,
        touch_id: TouchId,
        point: WebViewPoint,
        pointer_type: TouchPointerType,
    ) -> Self {
        TouchEvent {
            event_type,
            touch_id,
            point,
            pointer_type,
            cancelable: true,
            can_synthesize_mouse_events: false,
            suppress_touchmove: false,
        }
    }

    #[doc(hidden)]
    pub fn disable_cancelable(&mut self) {
        self.cancelable = false;
    }

    #[doc(hidden)]
    pub fn is_cancelable(&self) -> bool {
        self.cancelable
    }
}

/// Unit of a [`WheelDelta`].
#[derive(Clone, Copy, Debug, Deserialize, MallocSizeOf, PartialEq, Serialize)]
pub enum WheelMode {
    /// Delta values are specified in pixels.
    DeltaPixel = 0x00,
    /// Delta values are specified in lines.
    DeltaLine = 0x01,
    /// Delta values are specified in pages.
    DeltaPage = 0x02,
}

/// The wheel event deltas for every direction.
#[derive(Clone, Copy, Debug, Deserialize, MallocSizeOf, PartialEq, Serialize)]
pub struct WheelDelta {
    /// Delta in the left/right direction. A positive value means that the view scrolls left,
    /// revealing more content to the left of the current viewport.
    pub x: f64,
    /// Delta in the up/down direction. A positive value means that the view scrolls up, revealing
    /// more content above the current viewport.
    pub y: f64,
    /// Delta in the direction going into/out of the screen
    pub z: f64,
    /// Mode to measure the floats in
    pub mode: WheelMode,
}

#[derive(Clone, Copy, Debug, Deserialize, MallocSizeOf, Serialize)]
pub struct WheelEvent {
    pub delta: WheelDelta,
    pub point: WebViewPoint,
}

impl WheelEvent {
    /// Create a new [`WheelEvent`]. The modifiers passed should be the current set
    /// of keyboard modifiers. This is used to adjust the scroll direction with the
    /// modifiers.
    pub fn new(mut delta: WheelDelta, point: WebViewPoint, modifiers: Modifiers) -> Self {
        // If this is a purely vertical scroll, then the shift key should turn it into
        // a horizontal scroll. Some platforms might do the rotation on their on so it's
        // important not to unrotate accidentally.
        if modifiers.contains(Modifiers::SHIFT) && delta.x == 0. && delta.z == 0. {
            std::mem::swap(&mut delta.x, &mut delta.y);
        }
        WheelEvent { delta, point }
    }
}

/// The types of an input method event.
#[derive(Clone, Debug, Deserialize, MallocSizeOf, Serialize)]
pub enum ImeEvent {
    /// Update the composing text of the IME. The second parameter contains the UTF-8 byte offsets
    /// of the start and end of the selection that should be highlighted, relative to the composing
    /// text (the same value indicates a caret).
    Update(String, Option<(usize, usize)>),
    /// Commit the current state of the IME, ending the composition.
    ///
    /// Note that this can be sent without an active text composition, which treats it as a text
    /// insertion.
    Commit(String),
    /// Delete the given number of UTF-8 bytes before the start of the selection and after the end
    /// of the selection, while leaving the selection itself untouched.
    DeleteSurrounding { before: usize, after: usize },
    /// The user dismissed the IME unilaterally.
    Dismissed,
}

impl ImeEvent {
    /// Returns true if and only if the `ImeEvent` corresponds to the end of a composition session.
    pub fn is_terminating(&self) -> bool {
        match self {
            ImeEvent::Update(string, _) if string.is_empty() => true,
            ImeEvent::Commit(..) => true,
            _ => false,
        }
    }
}

#[cfg(feature = "gamepad")]
#[derive(
    Clone, Copy, Debug, Deserialize, Eq, Hash, MallocSizeOf, Ord, PartialEq, PartialOrd, Serialize,
)]
/// Index of gamepad in list of system's connected gamepads.
pub struct GamepadIndex(pub usize);

#[cfg(feature = "gamepad")]
#[derive(Clone, Debug, Deserialize, MallocSizeOf, Serialize)]
/// The minimum and maximum values that can be reported for axis or button input from this gamepad.
pub struct GamepadInputBounds {
    /// Minimum and maximum axis values.
    pub axis_bounds: (f64, f64),
    /// Minimum and maximum button values.
    pub button_bounds: (f64, f64),
}

#[cfg(feature = "gamepad")]
#[derive(Clone, Debug, Deserialize, MallocSizeOf, Serialize)]
/// The haptic effects supported by this gamepad.
pub struct GamepadSupportedHapticEffects {
    /// Whether gamepad has support for dual rumble effects.
    pub supports_dual_rumble: bool,
    /// Whether gamepad has support for trigger rumble effects.
    pub supports_trigger_rumble: bool,
}

#[cfg(feature = "gamepad")]
#[derive(Clone, Debug, Deserialize, MallocSizeOf, Serialize)]
/// The types of Gamepad event.
pub enum GamepadEvent {
    /// A new gamepad has been connected.
    ///
    /// <https://www.w3.org/TR/gamepad/#event-gamepadconnected>
    Connected(
        GamepadIndex,
        String,
        GamepadInputBounds,
        GamepadSupportedHapticEffects,
    ),
    /// An existing gamepad has been disconnected.
    ///
    /// <https://www.w3.org/TR/gamepad/#event-gamepaddisconnected>
    Disconnected(GamepadIndex),
    /// An existing gamepad has been updated.
    ///
    /// <https://www.w3.org/TR/gamepad/#receiving-inputs>
    Updated(GamepadIndex, GamepadUpdateType),
}

#[cfg(feature = "gamepad")]
#[derive(Clone, Debug, Deserialize, MallocSizeOf, Serialize)]
/// The type of Gamepad input being updated.
pub enum GamepadUpdateType {
    /// Axis index and input value.
    ///
    /// <https://www.w3.org/TR/gamepad/#dfn-represents-a-standard-gamepad-axis>
    Axis(usize, f64),
    /// Button index and input value.
    ///
    /// <https://www.w3.org/TR/gamepad/#dfn-represents-a-standard-gamepad-button>
    Button(usize, f64),
}
