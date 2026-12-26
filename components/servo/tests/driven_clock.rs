/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! Tests for driving the clock of a `WebView` with `WebView::set_clock_time`.
mod common;

use std::rc::Rc;
use std::time::Duration;

use servo::{JSValue, LoadStatus, WebView, WebViewBuilder};
use url::Url;

use crate::common::{
    ServoTest, WebViewDelegateImpl, evaluate_javascript,
    show_webview_and_wait_for_rendering_to_be_ready,
};

// `performance.now()` has a resolution of 10 microseconds.
const RESOLUTION_MS: f64 = 0.02;

fn evaluate_number(servo_test: &ServoTest, webview: &WebView, script: &str) -> f64 {
    match evaluate_javascript(servo_test, webview.clone(), script) {
        Ok(JSValue::Number(number)) => number,
        other => panic!("{script} evaluated to {other:?} instead of a number"),
    }
}

fn create_webview() -> (ServoTest, Rc<WebViewDelegateImpl>, WebView) {
    let servo_test = ServoTest::new();
    let delegate = Rc::new(WebViewDelegateImpl::default());
    let webview = WebViewBuilder::new(servo_test.servo(), servo_test.rendering_context.clone())
        .delegate(delegate.clone())
        .build();
    (servo_test, delegate, webview)
}

#[test]
fn test_set_clock_time_drives_performance_now() {
    let (servo_test, _delegate, webview) = create_webview();

    // The document that replaces the initial one when the load completes follows the time too.
    webview.set_clock_time(Duration::from_millis(1000));
    let first = evaluate_number(&servo_test, &webview, "performance.now()");

    webview.set_clock_time(Duration::from_millis(1250));
    let second = evaluate_number(&servo_test, &webview, "performance.now()");
    assert!(
        (second - first - 250.0).abs() < RESOLUTION_MS,
        "performance.now() moved from {first} to {second} instead of by 250ms"
    );

    // The wall clock no longer moves the time.
    std::thread::sleep(Duration::from_millis(50));
    let third = evaluate_number(&servo_test, &webview, "performance.now()");
    assert_eq!(third, second);
}

#[test]
fn test_set_clock_time_drives_animation_frame_timestamps() {
    let (servo_test, delegate, webview) = create_webview();
    show_webview_and_wait_for_rendering_to_be_ready(&servo_test, &webview, &delegate);

    webview.set_clock_time(Duration::ZERO);
    let _ = evaluate_javascript(
        &servo_test,
        webview.clone(),
        "window.timestamps = []; \
         function tick(timestamp) { \
           if (window.timestamps.at(-1) !== timestamp) { \
             window.timestamps.push(timestamp); \
           } \
           requestAnimationFrame(tick); \
         } \
         requestAnimationFrame(tick);",
    );

    // Each new time produces an animation frame with that time, however many frames the
    // refresh driver starts in between.
    for milliseconds in [100, 200, 300] {
        let count = evaluate_number(&servo_test, &webview, "window.timestamps.length");
        webview.set_clock_time(Duration::from_millis(milliseconds));
        servo_test
            .spin(|| evaluate_number(&servo_test, &webview, "window.timestamps.length") == count);
    }

    let last = evaluate_number(&servo_test, &webview, "window.timestamps.at(-1)");
    let before_last = evaluate_number(&servo_test, &webview, "window.timestamps.at(-2)");
    assert!(
        (last - before_last - 100.0).abs() < RESOLUTION_MS,
        "animation frames were at {before_last} and {last} instead of 100ms apart"
    );

    // Without a new time, animation frames keep the same timestamp.
    let count = evaluate_number(&servo_test, &webview, "window.timestamps.length");
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(
        evaluate_number(&servo_test, &webview, "window.timestamps.length"),
        count
    );
}

#[test]
fn test_set_clock_time_carries_over_to_navigations() {
    let (servo_test, _delegate, webview) = create_webview();
    servo_test.spin(|| webview.load_status() != LoadStatus::Complete);
    webview.set_clock_time(Duration::from_millis(1000));

    let url = "data:text/html,<p>second page</p>";
    webview.load(Url::parse(url).unwrap());
    servo_test.spin(|| {
        evaluate_javascript(&servo_test, webview.clone(), "location.href") !=
            Ok(JSValue::String(url.into()))
    });

    // The new document follows the driven time without a new call.
    let first = evaluate_number(&servo_test, &webview, "performance.now()");
    std::thread::sleep(Duration::from_millis(50));
    let second = evaluate_number(&servo_test, &webview, "performance.now()");
    assert_eq!(first, second);

    webview.set_clock_time(Duration::from_millis(1100));
    let third = evaluate_number(&servo_test, &webview, "performance.now()");
    assert!(
        (third - second - 100.0).abs() < RESOLUTION_MS,
        "performance.now() moved from {second} to {third} instead of by 100ms"
    );
}

#[test]
fn test_reset_clock_time_follows_the_wall_clock_again() {
    let (servo_test, _delegate, webview) = create_webview();
    servo_test.spin(|| webview.load_status() != LoadStatus::Complete);

    webview.set_clock_time(Duration::from_millis(1000));
    let driven = evaluate_number(&servo_test, &webview, "performance.now()");
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(
        evaluate_number(&servo_test, &webview, "performance.now()"),
        driven
    );

    // Once reset, the wall clock moves the time again.
    webview.reset_clock_time();
    let first = evaluate_number(&servo_test, &webview, "performance.now()");
    std::thread::sleep(Duration::from_millis(50));
    let second = evaluate_number(&servo_test, &webview, "performance.now()");
    assert!(
        second - first >= 50.0,
        "performance.now() moved from {first} to {second} instead of following the wall clock"
    );

    // Driving it again picks up from the wall clock, and moves with the new times.
    webview.set_clock_time(Duration::ZERO);
    let third = evaluate_number(&servo_test, &webview, "performance.now()");
    assert!(
        third >= second,
        "performance.now() went back from {second} to {third}"
    );
    webview.set_clock_time(Duration::from_millis(100));
    let fourth = evaluate_number(&servo_test, &webview, "performance.now()");
    assert!(
        (fourth - third - 100.0).abs() < RESOLUTION_MS,
        "performance.now() moved from {third} to {fourth} instead of by 100ms"
    );
}
