/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! Tests for when `WebView::take_screenshot` calls its callback.
mod common;

use std::cell::RefCell;
use std::rc::Rc;

use servo::{ScreenshotCaptureError, WebView, WebViewBuilder, WebViewDelegate};
use url::Url;

use crate::common::{
    ServoTest, WebViewDelegateImpl, show_webview_and_wait_for_rendering_to_be_ready,
};

fn create_webview(servo_test: &ServoTest) -> WebView {
    let delegate = Rc::new(WebViewDelegateImpl::default());
    let webview = WebViewBuilder::new(servo_test.servo(), servo_test.rendering_context.clone())
        .delegate(delegate.clone())
        .url(Url::parse("data:text/html,<body></body>").unwrap())
        .build();
    show_webview_and_wait_for_rendering_to_be_ready(servo_test, &webview, &delegate);
    webview
}

#[test]
fn test_take_screenshot_from_its_callback() {
    let servo_test = ServoTest::new();
    let webview = create_webview(&servo_test);

    let next_result = Rc::new(RefCell::new(None));
    let (callback_next_result, callback_webview) = (next_result.clone(), webview.clone());
    webview.take_screenshot(None, move |result| {
        assert!(result.is_ok(), "the first screenshot failed: {result:?}");
        callback_webview.take_screenshot(None, move |result| {
            *callback_next_result.borrow_mut() = Some(result.map(|_| ()));
        });
    });
    servo_test.spin(|| next_result.borrow().is_none());
    assert_eq!(next_result.take(), Some(Ok(())));
}

#[test]
fn test_take_screenshot_of_removed_webview() {
    let servo_test = ServoTest::new();
    let webview = create_webview(&servo_test);
    let other_webview = create_webview(&servo_test);

    let result = Rc::new(RefCell::new(None));
    let other_result = Rc::new(RefCell::new(None));
    let (callback_result, callback_other_result) = (result.clone(), other_result.clone());
    let callback_other_webview = other_webview.clone();
    webview.take_screenshot(None, move |screenshot_result| {
        *callback_result.borrow_mut() = Some(screenshot_result.map(|_| ()));
        callback_other_webview.take_screenshot(None, move |screenshot_result| {
            *callback_other_result.borrow_mut() = Some(screenshot_result.map(|_| ()));
        });
    });

    // Removing the `WebView` answers the request before returning, rather than leaving it
    // waiting forever.
    drop(webview);
    assert_eq!(
        result.take(),
        Some(Err(ScreenshotCaptureError::WebViewDoesNotExist))
    );
    servo_test.spin(|| other_result.borrow().is_none());
    assert_eq!(other_result.take(), Some(Ok(())));
}

/// Lets go of the last handle to its `WebView` once that has a new frame, so that the `WebView` is
/// removed while Servo is spinning its event loop.
#[derive(Default)]
struct ReleasingWebViewDelegate {
    webview: RefCell<Option<WebView>>,
}

impl WebViewDelegate for ReleasingWebViewDelegate {
    fn notify_new_frame_ready(&self, _webview: WebView) {
        self.webview.take();
    }
}

#[test]
fn test_take_screenshot_of_webview_removed_while_spinning() {
    let servo_test = ServoTest::new();
    let other_webview = create_webview(&servo_test);

    let delegate = Rc::new(ReleasingWebViewDelegate::default());
    let webview = WebViewBuilder::new(servo_test.servo(), servo_test.rendering_context.clone())
        .delegate(delegate.clone())
        .url(Url::parse("data:text/html,<body></body>").unwrap())
        .build();

    let result = Rc::new(RefCell::new(None));
    let created_webview = Rc::new(RefCell::new(None));
    let other_result = Rc::new(RefCell::new(None));
    let (callback_result, callback_created_webview, callback_other_result) = (
        result.clone(),
        created_webview.clone(),
        other_result.clone(),
    );
    let (servo, rendering_context, callback_other_webview) = (
        servo_test.servo().clone(),
        servo_test.rendering_context.clone(),
        other_webview.clone(),
    );
    webview.take_screenshot(None, move |screenshot_result| {
        *callback_result.borrow_mut() = Some(screenshot_result.map(|_| ()));
        *callback_created_webview.borrow_mut() =
            Some(WebViewBuilder::new(&servo, rendering_context).build());
        callback_other_webview.take_screenshot(None, move |screenshot_result| {
            *callback_other_result.borrow_mut() = Some(screenshot_result.map(|_| ()));
        });
    });
    delegate.webview.replace(Some(webview));

    servo_test.spin(|| result.borrow().is_none());
    assert_eq!(
        result.take(),
        Some(Err(ScreenshotCaptureError::WebViewDoesNotExist))
    );
    assert!(created_webview.borrow().is_some());
    servo_test.spin(|| other_result.borrow().is_none());
    assert_eq!(other_result.take(), Some(Ok(())));
}
