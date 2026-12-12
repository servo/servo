/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at http://mozilla.org/MPL/2.0/. */

//! Touch event unit tests.
mod common;

use std::rc::Rc;

use servo::{
    InputEvent, JSValue, TouchEvent, TouchEventType, TouchId, TouchPointerType, WebViewBuilder,
    WebViewPoint,
};
use url::Url;
use webrender_api::units::DevicePoint;

use crate::common::{
    ServoTest, WebViewDelegateImpl, evaluate_javascript,
    show_webview_and_wait_for_rendering_to_be_ready, wait_for_webview_scene_to_be_up_to_date,
};

const INSTALL_LISTENERS: &str = "
    window.dispatched = [];
    for (const type of ['touchstart', 'touchmove', 'touchend', 'pointermove']) {
        document.addEventListener(type, (event) => {
            window.dispatched.push(event.type);
            if (window.cancelTouchstart && event.type === 'touchstart') {
                event.preventDefault();
            }
        }, { passive: false });
    }";

/// Drags a single finger 3 pixels, which is within the touch slop, and asserts the
/// dispatched event types. The gesture is sent without waiting for the events to be
/// handled, so the reply to the `touchstart` may still be in flight when the
/// `touchmove` is decided on the paint side.
fn assert_drag_events(cancel_touchstart: bool, expected: &str) {
    let servo_test = ServoTest::new();
    let delegate = Rc::new(WebViewDelegateImpl::default());
    let webview = WebViewBuilder::new(servo_test.servo(), servo_test.rendering_context.clone())
        .delegate(delegate.clone())
        .url(Url::parse("data:text/html,page").unwrap())
        .build();
    show_webview_and_wait_for_rendering_to_be_ready(&servo_test, &webview, &delegate);
    wait_for_webview_scene_to_be_up_to_date(&servo_test, &webview);

    evaluate_javascript(
        &servo_test,
        webview.clone(),
        format!("{INSTALL_LISTENERS}\nwindow.cancelTouchstart = {cancel_touchstart};"),
    )
    .expect("JS evaluation should not fail");

    for (event_type, x) in [
        (TouchEventType::Down, 100.0),
        (TouchEventType::Move, 103.0),
        (TouchEventType::Up, 103.0),
    ] {
        webview.notify_input_event(InputEvent::Touch(TouchEvent::new(
            event_type,
            TouchId(1),
            WebViewPoint::Device(DevicePoint::new(x, 100.0)),
            TouchPointerType::Touch,
        )));
    }
    servo_test.spin(|| delegate.input_events_handled.get() < 3);

    let events = evaluate_javascript(&servo_test, webview.clone(), "window.dispatched.join(',')");
    let Ok(JSValue::String(events)) = events else {
        panic!("Should get a string from JS, got {events:?}");
    };
    assert_eq!(events, expected);
}

#[test]
fn test_no_touchmove_within_slop() {
    assert_drag_events(false, "touchstart,pointermove,touchend");
}

#[test]
fn test_cancelled_touchstart_disables_the_slop() {
    // `pointermove` is not subject to the slop, and neither is `touchmove` once script
    // takes the gesture over in `touchstart`. Blink behaves the same way.
    assert_drag_events(true, "touchstart,pointermove,touchmove,touchend");
}
