/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! WebView API unit tests.
mod common;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::atomic::AtomicUsize;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use dpi::PhysicalSize;
use embedder_traits::{NamedCursor, RefreshDriver, UrlRequest};
use euclid::default::Size2D as UntypedSize2D;
use euclid::{Point2D, Size2D};
use http::{HeaderMap, HeaderName, HeaderValue, StatusCode};
use http_body_util::combinators::BoxBody;
use hyper::body::{Bytes, Incoming};
use hyper::{Request as HyperRequest, Response as HyperResponse};
use image::RgbaImage;
use itertools::Itertools;
use net::test_util::{make_body, make_never_ending_body, make_server, replace_host_table};
use servo::JSValue::Boolean;
use servo::profile_traits::mem::MemoryReportResult;
use servo::{
    CreateNewWebViewRequest, Cursor, EmbedderControl, InputEvent, InputMethodType, JSValue,
    LoadStatus, MouseButton, MouseLeftViewportEvent, MouseMoveEvent, PrefValue, RenderingContext,
    Scroll, SimpleDialog, Theme, WebView, WebViewBuilder, WebViewDelegate, WebViewPoint,
    WebViewVector,
};
use servo_base::generic_channel::GenericCallback;
use servo_config::prefs::Preferences;
use servo_url::ServoUrl;
use surfman::{Error, Surface, SurfaceTexture};
use url::Url;
use webrender_api::units::{DeviceIntRect, DeviceIntSize, DevicePoint, DeviceVector2D};

use crate::common::{
    ServoTest, SimpleClipboardDelegate, WebViewDelegateImpl, click_at_point, evaluate_javascript,
    show_webview_and_wait_for_rendering_to_be_ready, wait_for_webview_scene_to_be_up_to_date,
};

/// The size of the display lists WebRender is holding.
fn retained_display_list_bytes(servo_test: &ServoTest) -> usize {
    let report: Arc<Mutex<Option<MemoryReportResult>>> = Arc::default();
    let report_from_callback = report.clone();
    let callback = GenericCallback::new(move |result| {
        if let Ok(result) = result {
            *report_from_callback.lock().unwrap() = Some(result);
        }
    })
    .expect("Should be able to create a memory report callback");
    servo_test.servo().create_memory_report(callback);

    let waiting = report.clone();
    servo_test.spin(move || waiting.lock().unwrap().is_none());

    let result = report
        .lock()
        .unwrap()
        .take()
        .expect("Should have a memory report once the spin loop ends");
    result
        .results
        .iter()
        .flat_map(|process| process.reports.iter())
        .filter(|report| report.path == ["webrender", "display-list"])
        .map(|report| report.size)
        .sum()
}

#[test]
fn test_create_webview() {
    let servo_test = ServoTest::new();
    let delegate = Rc::new(WebViewDelegateImpl::default());
    let webview = WebViewBuilder::new(servo_test.servo(), servo_test.rendering_context.clone())
        .delegate(delegate.clone())
        .build();

    servo_test.spin(move || !delegate.url_changed.get());

    let url = webview.url();
    assert!(url.is_some());
    assert_eq!(url.unwrap().to_string(), "about:blank");
}

/// A [`RenderingContext`] that provides no surfman connection, which the trait
/// permits: `connection()` returns `None`. Every other method must forward to the
/// inner context; a defaulted `prepare_for_rendering` would bind no framebuffer.
struct ConnectionlessRenderingContext(Rc<dyn RenderingContext>);

impl RenderingContext for ConnectionlessRenderingContext {
    fn prepare_for_rendering(&self) {
        self.0.prepare_for_rendering();
    }

    fn read_to_image(&self, source_rectangle: DeviceIntRect) -> Option<RgbaImage> {
        self.0.read_to_image(source_rectangle)
    }

    fn size(&self) -> PhysicalSize<u32> {
        self.0.size()
    }

    fn resize(&self, size: PhysicalSize<u32>) {
        self.0.resize(size);
    }

    fn present(&self) {
        self.0.present();
    }

    fn make_current(&self) -> Result<(), Error> {
        self.0.make_current()
    }

    fn gleam_gl_api(&self) -> Rc<dyn gleam::gl::Gl> {
        self.0.gleam_gl_api()
    }

    fn glow_gl_api(&self) -> Arc<glow::Context> {
        self.0.glow_gl_api()
    }

    fn create_texture(
        &self,
        surface: Surface,
    ) -> Option<(SurfaceTexture, u32, UntypedSize2D<i32>)> {
        self.0.create_texture(surface)
    }

    fn destroy_texture(&self, surface_texture: SurfaceTexture) -> Option<Surface> {
        self.0.destroy_texture(surface_texture)
    }

    fn refresh_driver(&self) -> Option<Rc<dyn RefreshDriver>> {
        self.0.refresh_driver()
    }
}

#[test]
fn test_create_webview_without_surfman_connection() {
    let servo_test = ServoTest::new();
    let rendering_context = Rc::new(ConnectionlessRenderingContext(
        servo_test.rendering_context.clone(),
    ));
    let delegate = Rc::new(WebViewDelegateImpl::default());
    let webview = WebViewBuilder::new(servo_test.servo(), rendering_context)
        .delegate(delegate.clone())
        .build();

    servo_test.spin(move || !delegate.url_changed.get());

    let url = webview.url();
    assert!(url.is_some());
    assert_eq!(url.unwrap().to_string(), "about:blank");
}

#[test]
fn test_create_webview_http() {
    let servo_test = ServoTest::new();

    static MESSAGE: &'static [u8] = b"<!DOCTYPE html>\nHello";
    let handler =
        move |_: HyperRequest<Incoming>,
              response: &mut HyperResponse<BoxBody<Bytes, hyper::Error>>| {
            *response.body_mut() = make_body(MESSAGE.to_vec());
        };
    let (server, url) = make_server(handler);

    let delegate = Rc::new(WebViewDelegateImpl::default());

    let webview = WebViewBuilder::new(servo_test.servo(), servo_test.rendering_context.clone())
        .delegate(delegate.clone())
        .url(url.as_url().clone())
        .build();

    servo_test.spin(move || !delegate.url_changed.get());

    let _ = server.close();

    let url = webview.url();
    assert!(url.is_some());
    let url = url.unwrap();
    assert_eq!(url.scheme(), "http");
    let host = url.host_str();
    assert!(host.is_some());
    assert_eq!(host.unwrap(), "localhost");
}

#[test]
fn test_create_webview_http_custom_host() {
    let servo_test = ServoTest::new();

    static MESSAGE: &'static [u8] = b"<!DOCTYPE html>\n<title>Hello</title>";
    let handler =
        move |_: HyperRequest<Incoming>,
              response: &mut HyperResponse<BoxBody<Bytes, hyper::Error>>| {
            *response.body_mut() = make_body(MESSAGE.to_vec());
        };
    let (server, url) = make_server(handler);
    let port = url.port().unwrap();

    let ip = "127.0.0.1".parse().unwrap();
    let mut host_table = HashMap::new();
    host_table.insert("www.example.com".to_owned(), ip);

    replace_host_table(host_table);

    let custom_url = ServoUrl::parse(&format!("http://www.example.com:{}", port)).unwrap();

    let delegate = Rc::new(WebViewDelegateImpl::default());

    let webview = WebViewBuilder::new(servo_test.servo(), servo_test.rendering_context.clone())
        .delegate(delegate.clone())
        .url(custom_url.clone().into_url())
        .build();

    servo_test.spin(move || !delegate.load_status_changed.get() || !delegate.url_changed.get());

    let _ = server.close();

    let page_title = webview.page_title();
    assert!(page_title.is_some());
    assert_eq!(page_title.unwrap(), "Hello");

    let url = webview.url();
    assert!(url.is_some());
    assert_eq!(url.unwrap(), custom_url.into_url());
}

#[test]
fn test_stop_navigation_in_webview() {
    let servo_test = ServoTest::new();

    let handler =
        move |request: HyperRequest<Incoming>,
              response: &mut HyperResponse<BoxBody<Bytes, hyper::Error>>| {
            if request.uri().path() == "/hang.js" {
                *response.body_mut() = make_never_ending_body();
                return;
            }

            response.headers_mut().insert(
                http::header::CONTENT_TYPE,
                HeaderValue::from_static("text/html"),
            );
            *response.body_mut() = make_body(
                b"<!DOCTYPE html> \
                    <div id=\"expected\">expected</div> \
                    <script src=\"hang.js\"></script> \
                    <div id=\"unexpected\">expected</div> \
                "
                .to_vec(),
            );
        };
    let (server, url) = make_server(handler);

    let delegate = Rc::new(WebViewDelegateImpl::default());
    let webview = WebViewBuilder::new(servo_test.servo(), servo_test.rendering_context.clone())
        .delegate(delegate.clone())
        .url(url.as_url().clone())
        .build();

    servo_test.spin(|| webview.load_status() != LoadStatus::HeadParsed);
    webview.stop();
    servo_test.spin(|| webview.load_status() != LoadStatus::Stopped);

    // The content of the page up to the `<script>` tag should be processed.
    assert_eq!(
        evaluate_javascript(
            &servo_test,
            webview.clone(),
            "document.getElementById('expected') != undefined"
        ),
        Ok(JSValue::Boolean(true))
    );

    // The content of the page after the `<script>` tag should not be processed.
    assert_eq!(
        evaluate_javascript(
            &servo_test,
            webview.clone(),
            "document.getElementById('unexpected') == undefined"
        ),
        Ok(JSValue::Boolean(true))
    );

    let _ = server.close();
}

#[test]
fn test_create_webview_and_immediately_drop_webview_before_shutdown() {
    let servo_test = ServoTest::new();
    WebViewBuilder::new(servo_test.servo(), servo_test.rendering_context.clone()).build();
}

#[test]
#[cfg_attr(
    target_os = "windows",
    ignore = "the scene is only observable through a memory report, which aborts \
              the process on Windows (#37238)"
)]
fn test_closing_a_webview_removes_its_pipelines_from_the_scene() {
    let servo_test = ServoTest::new();
    let page_url = Url::parse(
        "data:text/html,<!DOCTYPE html>\
            <style>div{width:100px;height:20px;background:red;margin:2px}</style>\
            <div></div><div></div><div></div><div></div><div></div>",
    )
    .unwrap();

    // Both `WebView`s share the rendering context:
    // `Paint::remove_webview` drops the painter after last `WebView` is gone,
    // so a closed `WebView`'s state is only observable while another is alive.
    let kept_delegate = Rc::new(WebViewDelegateImpl::default());
    let kept = WebViewBuilder::new(servo_test.servo(), servo_test.rendering_context.clone())
        .delegate(kept_delegate.clone())
        .url(page_url.clone())
        .build();
    show_webview_and_wait_for_rendering_to_be_ready(&servo_test, &kept, &kept_delegate);
    wait_for_webview_scene_to_be_up_to_date(&servo_test, &kept);

    let baseline = retained_display_list_bytes(&servo_test);

    let closed_delegate = Rc::new(WebViewDelegateImpl::default());
    let closed = WebViewBuilder::new(servo_test.servo(), servo_test.rendering_context.clone())
        .delegate(closed_delegate.clone())
        .url(page_url)
        .build();
    show_webview_and_wait_for_rendering_to_be_ready(&servo_test, &closed, &closed_delegate);
    wait_for_webview_scene_to_be_up_to_date(&servo_test, &closed);

    let with_both = retained_display_list_bytes(&servo_test);
    assert!(
        with_both > baseline,
        "A second loaded WebView should add retained display lists \
         ({baseline} bytes to {with_both} bytes)"
    );

    drop(closed);
    wait_for_webview_scene_to_be_up_to_date(&servo_test, &kept);

    // Compare against the baseline rather than `with_both`: the root display
    // list is rebuilt on removal, so a plain decrease would pass even if the
    // closed WebView's pipelines were never removed.
    let after = retained_display_list_bytes(&servo_test);
    assert!(
        after.abs_diff(baseline) < with_both.abs_diff(baseline) / 2,
        "Closing a WebView should return the scene to its single-WebView size \
         (baseline {baseline}, with both {with_both}, after closing {after} bytes)"
    );
}

#[test]
fn test_theme_change() {
    let servo_test = ServoTest::new();
    let delegate = Rc::new(WebViewDelegateImpl::default());
    let webview = WebViewBuilder::new(servo_test.servo(), servo_test.rendering_context.clone())
        .delegate(delegate.clone())
        .url(Url::parse("data:text/html,page one").unwrap())
        .build();

    let is_dark_theme_script = "window.matchMedia('(prefers-color-scheme: dark)').matches";

    // The default theme is "light".
    let result = evaluate_javascript(&servo_test, webview.clone(), is_dark_theme_script);
    assert_eq!(result, Ok(JSValue::Boolean(false)));

    // Changing the theme updates the current page.
    webview.notify_theme_change(Theme::Dark);
    let result = evaluate_javascript(&servo_test, webview.clone(), is_dark_theme_script);
    assert_eq!(result, Ok(JSValue::Boolean(true)));

    delegate.reset();
    webview.load(Url::parse("data:text/html,page two").unwrap());
    servo_test.spin(move || !delegate.url_changed.get());

    // The theme persists after a navigation.
    let result = evaluate_javascript(&servo_test, webview.clone(), is_dark_theme_script);
    assert_eq!(result, Ok(JSValue::Boolean(true)));

    // Now test the same thing, but setting the theme immediately after creating the WebView.
    let delegate = Rc::new(WebViewDelegateImpl::default());
    let webview = WebViewBuilder::new(servo_test.servo(), servo_test.rendering_context.clone())
        .delegate(delegate.clone())
        .url(Url::parse("data:text/html,page one").unwrap())
        .build();
    webview.notify_theme_change(Theme::Dark);
    let result = evaluate_javascript(&servo_test, webview.clone(), is_dark_theme_script);
    assert_eq!(result, Ok(JSValue::Boolean(true)));
}

#[test]
fn test_theme_change_media_query_event() {
    let servo_test = ServoTest::new();
    let delegate = Rc::new(WebViewDelegateImpl::default());
    let webview = WebViewBuilder::new(servo_test.servo(), servo_test.rendering_context.clone())
        .delegate(delegate.clone())
        .url(
            Url::parse(
                r#"data:text/html,<!DOCTYPE html><html><script>
            let mediaQueryChanges = 0;
            const mediaQueryList = window.matchMedia('(prefers-color-scheme: dark)');
            mediaQueryList.addEventListener('change', () => {
                mediaQueryChanges += 1;
                console.log(mediaQueryChanges);
            });
            </script></html>"#,
            )
            .unwrap(),
        )
        .build();

    // Check that we increment mediaQueryChanges each time the theme changes.

    show_webview_and_wait_for_rendering_to_be_ready(&servo_test, &webview, &delegate);
    let result = evaluate_javascript(&servo_test, webview.clone(), "mediaQueryChanges");
    assert_eq!(result, Ok(JSValue::Number(0.0)));

    webview.notify_theme_change(Theme::Dark);

    show_webview_and_wait_for_rendering_to_be_ready(&servo_test, &webview, &delegate);
    let result = evaluate_javascript(&servo_test, webview.clone(), "mediaQueryChanges");
    assert_eq!(result, Ok(JSValue::Number(1.0)));

    webview.notify_theme_change(Theme::Light);

    show_webview_and_wait_for_rendering_to_be_ready(&servo_test, &webview, &delegate);
    let result = evaluate_javascript(&servo_test, webview.clone(), "mediaQueryChanges");
    assert_eq!(result, Ok(JSValue::Number(2.0)));
}

#[test]
fn test_cursor_change() {
    let servo_test = ServoTest::new();
    let delegate = Rc::new(WebViewDelegateImpl::default());
    let webview = WebViewBuilder::new(servo_test.servo(), servo_test.rendering_context.clone())
        .delegate(delegate.clone())
        .url(
            Url::parse(
                "data:text/html,<!DOCTYPE html><style> html { cursor: crosshair; margin: 0}</style><body>hello</body>",
            )
            .unwrap(),
        )
        .build();

    show_webview_and_wait_for_rendering_to_be_ready(&servo_test, &webview, &delegate);

    webview.notify_input_event(InputEvent::MouseMove(MouseMoveEvent::new(
        DevicePoint::new(10., 10.).into(),
    )));

    servo_test.spin(|| !delegate.cursor_changed.get());
    assert_eq!(webview.cursor(), Cursor::Named(NamedCursor::Crosshair));

    delegate.reset();
    webview.notify_input_event(InputEvent::MouseLeftViewport(
        MouseLeftViewportEvent::default(),
    ));

    servo_test.spin(|| !delegate.cursor_changed.get());
    assert_eq!(webview.cursor(), Cursor::default());
}

// A test to ensure that the cursor doesn't change when hovering over a input with type color
#[test]
fn test_cursor_unchanged_input_color() {
    let servo_test = ServoTest::new();
    let delegate = Rc::new(WebViewDelegateImpl::default());
    let webview = WebViewBuilder::new(servo_test.servo(), servo_test.rendering_context.clone())
        .delegate(delegate.clone())
        .url(
            Url::parse(
                "data:text/html,<!DOCTYPE html><body><input type=\"color\"><p>Test text for Cursor change</p></body>",
            )
            .unwrap(),
        )
        .build();

    show_webview_and_wait_for_rendering_to_be_ready(&servo_test, &webview, &delegate);

    webview.notify_input_event(InputEvent::MouseMove(MouseMoveEvent::new(
        DevicePoint::new(20., 65.).into(),
    )));

    let captured_delegate = delegate.clone();
    servo_test.spin(move || !captured_delegate.cursor_changed.get());
    assert_eq!(webview.cursor(), Cursor::Named(NamedCursor::Text));

    delegate.reset();
    webview.notify_input_event(InputEvent::MouseMove(MouseMoveEvent::new(
        DevicePoint::new(20., 25.).into(),
    )));

    let captured_delegate = delegate.clone();
    servo_test.spin(move || !captured_delegate.cursor_changed.get());
    assert_eq!(webview.cursor(), Cursor::default());
}

#[test]
fn test_cursor_vertical_writing_modes() {
    let servo_test = ServoTest::new_with_builder(|builder| {
        let mut preferences = Preferences::default();
        preferences.layout_css_writing_mode_enabled = true;
        builder.preferences(preferences)
    });

    let delegate = Rc::new(WebViewDelegateImpl::default());
    let webview = WebViewBuilder::new(servo_test.servo(), servo_test.rendering_context.clone())
        .delegate(delegate.clone())
        .url(
            Url::parse(
                "data:text/html,<!DOCTYPE html> \
                    <div style=\"width: 100px; height: 100px; writing-mode: vertical-rl; cursor: text;\"></div>
                ",
            )
            .unwrap(),
        )
        .build();
    show_webview_and_wait_for_rendering_to_be_ready(&servo_test, &webview, &delegate);
    webview.notify_input_event(InputEvent::MouseMove(MouseMoveEvent::new(
        DevicePoint::new(50., 50.).into(),
    )));
    let captured_delegate = delegate.clone();
    servo_test.spin(move || !captured_delegate.cursor_changed.get());
    assert_eq!(webview.cursor(), Cursor::Named(NamedCursor::VerticalText));
}

/// A test that ensure that negative resize requests do not get passed to the embedder.
#[test]
fn test_negative_resize_to_request() {
    let servo_test = ServoTest::new();
    struct WebViewResizeTestDelegate {
        rendering_context: Rc<dyn RenderingContext>,
        popup: RefCell<Option<WebView>>,
        resize_request: Cell<Option<DeviceIntSize>>,
    }

    impl WebViewDelegate for WebViewResizeTestDelegate {
        fn request_create_new(&self, parent_webview: WebView, request: CreateNewWebViewRequest) {
            let webview = request
                .builder(self.rendering_context.clone())
                .delegate(parent_webview.delegate())
                .build();
            self.popup.borrow_mut().replace(webview.clone());
        }

        fn request_resize_to(&self, _: WebView, requested_outer_size: DeviceIntSize) {
            self.resize_request.set(Some(requested_outer_size));
        }
    }

    let delegate = Rc::new(WebViewResizeTestDelegate {
        rendering_context: servo_test.rendering_context.clone(),
        popup: None.into(),
        resize_request: None.into(),
    });

    let webview = WebViewBuilder::new(servo_test.servo(), servo_test.rendering_context.clone())
        .delegate(delegate.clone())
        .url(
            Url::parse(
                "data:text/html,<!DOCTYPE html><script>\
                    let popup = window.open('about:blank');\
                    popup.resizeTo(-100, -100);\
                </script></body>",
            )
            .unwrap(),
        )
        .build();

    let load_webview = webview.clone();
    let _ = servo_test.spin(move || load_webview.load_status() != LoadStatus::Complete);

    let popup = delegate
        .popup
        .borrow()
        .clone()
        .expect("Should have created popup");

    let load_webview = popup.clone();
    let _ = servo_test.spin(move || load_webview.load_status() != LoadStatus::Complete);

    // Resize requests should be floored to 1.
    assert_eq!(
        delegate.resize_request.get(),
        Some(DeviceIntSize::new(1, 1))
    );

    // Ensure that the popup WebView is released before the end of the test.
    *delegate.popup.borrow_mut() = None;
}

/// This test verifies that trying to set the WebView size to a negative value does
/// not crash Servo.
#[test]
fn test_resize_webview_zero() {
    let servo_test = ServoTest::new();
    let delegate = Rc::new(WebViewDelegateImpl::default());
    let webview = WebViewBuilder::new(servo_test.servo(), servo_test.rendering_context.clone())
        .delegate(delegate.clone())
        .url(Url::parse("data:text/html,<!DOCTYPE html><body>hello</body>").unwrap())
        .build();
    webview.resize(PhysicalSize::new(0, 0));

    let load_webview = webview.clone();
    let _ = servo_test.spin(move || load_webview.load_status() != LoadStatus::Complete);

    // Reset the WebView size for other tests.
    webview.resize(PhysicalSize::new(500, 500));
}

/// This test ensure's that when a `WebView` is resize, input event are handled properly in the newly
/// exposed region.
#[test]
fn test_webview_resize_interactivity() {
    let servo_test = ServoTest::new();
    let delegate = Rc::new(WebViewDelegateImpl::default());
    let webview = WebViewBuilder::new(servo_test.servo(), servo_test.rendering_context.clone())
        .delegate(delegate.clone())
        .url(
            Url::parse(
                "data:text/html,<!DOCTYPE html>\
                <style>\
                    html { margin: 0; }\
                    div { margin-top: 500px; width: 100px; height: 100px; cursor: crosshair; }\
                </style>\
                <body><div></div></body>",
            )
            .unwrap(),
        )
        .build();

    show_webview_and_wait_for_rendering_to_be_ready(&servo_test, &webview, &delegate);

    // Resize the WebView to expose the `<div>`.
    assert_eq!(webview.size(), Size2D::new(500., 500.));
    webview.resize(PhysicalSize::new(600, 600));

    wait_for_webview_scene_to_be_up_to_date(&servo_test, &webview);

    webview.notify_input_event(InputEvent::MouseMove(MouseMoveEvent::new(
        DevicePoint::new(20., 520.).into(),
    )));

    let captured_delegate = delegate.clone();
    servo_test.spin(move || !captured_delegate.cursor_changed.get());
    assert_eq!(webview.cursor(), Cursor::Named(NamedCursor::Crosshair));
}

const CURSOR_HTML: &str = "data:text/html,<!DOCTYPE html>\
    <style>\
        div {\
            width: 100px;\
            height: 100px;\
            cursor: url(\"data:image/x-icon;base64,AAACAAEAICAAAAoACgDoAgAAFgAAACgAAAAgAAAAQAAAAAEABAAAAAAAgAIAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAACAAACAAAAAgIAAgAAAAIAAgACAgAAAgICAAMDAwAAAAP8AAP8AAAD//wD/AAAA/wD/AP//AAD///8AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAOYAAAAAAAAAAAAAAAAAAA7mYAAAAAAAAAAAAAAAAADu5mYAAAAAAAAAAAAAAAAO7uZmYAAAAAAAAAAAAAAAZmZmZmYAAAAAAAAAAAAAAAAG5gAAAAAAAAAAAAAAAGAABuYAAGYAAAAAAAAAAAZgAAbmAABmYAAAAAAAAABmYAAG5gAAZmYAAAAAAAAGZmBmZuZmZmZmYAAAAAAAbu7g7u7u7u5u7uAAAAAAAAbu4GZm5mZmbu4AAAAAAAAAbuAABuYAAG7gAAAAAAAAAAbgAAbmAABuAAAAAAAAAAAAYAAG5gAAYAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAbu7mZmAAAAAAAAAAAAAAAAbu5mYAAAAAAAAAAAAAAAAAbuZgAAAAAAAAAAAAAAAAAAbmAAAAAAAAAAAAAAAAAAAAYAAAAAAAAAAAAAD//////////////////////////////////////////////////////8////+H////A////gH///wA///8AP//84c//+OHH//Dhw//gAAH/wAAA/8AAAP/gAAH/8OHD//jhx//84c///wA///8AP///gH///8D////h////8///w==\"), default;\
        }\
    </style>\
    <body><div></div></body>\
";

/// This test tests that moving a cursor into a custom cursor area will change to a custom cursor.
/// It then confirms that moving out of the area will revert to the default cursor.
#[test]
fn test_webview_custom_cursor() {
    let servo_test = ServoTest::new();
    let delegate = Rc::new(WebViewDelegateImpl::default());
    let webview = WebViewBuilder::new(servo_test.servo(), servo_test.rendering_context.clone())
        .delegate(delegate.clone())
        .url(Url::parse(CURSOR_HTML).unwrap())
        .build();

    show_webview_and_wait_for_rendering_to_be_ready(&servo_test, &webview, &delegate);

    // First put the mouse an area not covered by the cursor. The WebView is initialized to have
    // Pointer as the cursor. The hit test will return a default cursor, so need to detect this
    // cursor change.
    webview.notify_input_event(InputEvent::MouseMove(MouseMoveEvent::new(
        DevicePoint::new(150., 100.).into(),
    )));
    let captured_delegate = delegate.clone();
    servo_test.spin(move || !captured_delegate.cursor_changed.get());
    assert!(matches!(
        webview.cursor(),
        Cursor::Named(NamedCursor::Default)
    ));

    // Now move into the cursor area
    delegate.cursor_changed.set(false);
    webview.notify_input_event(InputEvent::MouseMove(MouseMoveEvent::new(
        DevicePoint::new(50., 50.).into(),
    )));

    // Wait until cursor changes to custom
    let captured_delegate = delegate.clone();
    servo_test.spin(move || !captured_delegate.cursor_changed.get());
    assert!(matches!(webview.cursor(), Cursor::Image(_)));
    // Confirm hotspot coordinates have been read from the image
    if let Cursor::Image(cursor) = &webview.cursor() {
        assert_eq!(cursor.metadata().hotspot, (10, 10));
    }

    // Move back to non-cursor area
    delegate.cursor_changed.set(false);
    webview.notify_input_event(InputEvent::MouseMove(MouseMoveEvent::new(
        DevicePoint::new(150., 100.).into(),
    )));
    let captured_delegate = delegate.clone();
    servo_test.spin(move || !captured_delegate.cursor_changed.get());
    assert!(matches!(
        webview.cursor(),
        Cursor::Named(NamedCursor::Default)
    ));
}

/// This test checks if we correctly handle moving the cursor out of the custom cursor area before
/// the custom cursor image fetch is finished.
#[test]
fn test_webview_custom_cursor_quick_move_out_of_cursor_area() {
    let servo_test = ServoTest::new();
    let delegate = Rc::new(WebViewDelegateImpl::default());
    let webview = WebViewBuilder::new(servo_test.servo(), servo_test.rendering_context.clone())
        .delegate(delegate.clone())
        .url(Url::parse(CURSOR_HTML).unwrap())
        .build();

    show_webview_and_wait_for_rendering_to_be_ready(&servo_test, &webview, &delegate);

    webview.notify_input_event(InputEvent::MouseMove(MouseMoveEvent::new(
        DevicePoint::new(100., 100.).into(),
    )));

    webview.notify_input_event(InputEvent::MouseMove(MouseMoveEvent::new(
        DevicePoint::new(150., 100.).into(),
    )));

    // Spin until the cursor is set to the default cursor.
    let captured_delegate = delegate.clone();
    servo_test.spin(move || !captured_delegate.cursor_changed.get());

    // Spin for 100 milliseconds to make sure we didn't switch back to the custom cursor.
    for _ in 0..100 {
        servo_test.servo.spin_event_loop();
        std::thread::sleep(Duration::from_millis(1));
    }

    assert!(matches!(
        webview.cursor(),
        Cursor::Named(NamedCursor::Default)
    ));

    // Move cursor back into the cursor area
    delegate.cursor_changed.set(false);
    webview.notify_input_event(InputEvent::MouseMove(MouseMoveEvent::new(
        DevicePoint::new(100., 100.).into(),
    )));

    let captured_delegate = delegate.clone();
    servo_test.spin(move || !captured_delegate.cursor_changed.get());
    assert!(matches!(webview.cursor(), Cursor::Image(_)));
}

#[test]
fn test_page_zoom() {
    let servo_test = ServoTest::new();
    let delegate = Rc::new(WebViewDelegateImpl::default());
    let webview = WebViewBuilder::new(servo_test.servo(), servo_test.rendering_context.clone())
        .delegate(delegate.clone())
        .build();

    // Default zoom should be 1.0
    assert_eq!(webview.page_zoom(), 1.0);

    webview.set_page_zoom(1.5);
    assert_eq!(webview.page_zoom(), 1.5);

    webview.set_page_zoom(0.5);
    assert_eq!(webview.page_zoom(), 0.5);

    // Should clamp to minimum
    webview.set_page_zoom(-1.0);
    assert_eq!(webview.page_zoom(), 0.1);

    // Should clamp to maximum
    webview.set_page_zoom(100.0);
    assert_eq!(webview.page_zoom(), 10.0);
}

#[test]
fn test_viewport_meta_tag_initial_scale() {
    let servo_test = ServoTest::new_with_builder(|builder| {
        let mut preferences = Preferences::default();
        preferences.viewport_meta_enabled = true;
        preferences.dom_visual_viewport_enabled = true;
        builder.preferences(preferences)
    });

    let initial_scale: f64 = 2.0;

    let delegate = Rc::new(WebViewDelegateImpl::default());
    let webview = WebViewBuilder::new(servo_test.servo(), servo_test.rendering_context.clone())
        .delegate(delegate.clone())
        .url(
            Url::parse(
                format!(
                    "data:text/html,\
                    <!DOCTYPE html>\
                    <meta name=viewport content=\"initial-scale={}\">",
                    initial_scale
                )
                .as_str(),
            )
            .unwrap(),
        )
        .build();

    // Initially HiDPI should be 1.0
    assert_eq!(webview.hidpi_scale_factor().get(), 1.0);

    show_webview_and_wait_for_rendering_to_be_ready(&servo_test, &webview, &delegate);

    // HiDPI should be same after parsing the viewport meta from page.
    assert_eq!(webview.hidpi_scale_factor().get(), 1.0);

    // devicePixelRatio should be unaffected by Meta Tag.
    assert_eq!(
        Ok(JSValue::Number(webview.hidpi_scale_factor().get() as f64)),
        evaluate_javascript(&servo_test, webview.clone(), "window.devicePixelRatio;")
    );

    // Meta Tag should affect VisualViewport Scale.
    assert_eq!(
        Ok(JSValue::Number(initial_scale)),
        evaluate_javascript(&servo_test, webview.clone(), "window.visualViewport.scale;")
    );
}

#[test]
fn test_show_and_hide_ime() {
    let servo_test = ServoTest::new();

    let delegate = Rc::new(WebViewDelegateImpl::default());
    let webview = WebViewBuilder::new(servo_test.servo(), servo_test.rendering_context.clone())
        .delegate(delegate.clone())
        .url(
            Url::parse(
                "data:text/html,<!DOCTYPE html> \
                <input type=\"text\" value=\"servo\" style=\"width: 200px; height: 200px;\">",
            )
            .unwrap(),
        )
        .build();

    show_webview_and_wait_for_rendering_to_be_ready(&servo_test, &webview, &delegate);
    click_at_point(&webview, Point2D::new(150., 150.), MouseButton::Primary);

    // The form control should be shown.
    let captured_delegate = delegate.clone();
    servo_test.spin(move || captured_delegate.number_of_controls_shown.get() != 1);

    {
        let controls = delegate.controls_shown.borrow();
        assert_eq!(controls.len(), 1);
        let EmbedderControl::InputMethod(ime) = &controls[0] else {
            unreachable!("Expected embedder control to be an IME");
        };

        assert_eq!(ime.input_method_type(), InputMethodType::Text);
        assert_eq!(ime.text(), "servo");
        assert_eq!(ime.insertion_point(), Some(5));
    }

    click_at_point(&webview, Point2D::new(300., 300.), MouseButton::Primary);

    // The form control should be hidden when the field no longer has focus.
    let captured_delegate = delegate.clone();
    servo_test.spin(move || captured_delegate.number_of_controls_hidden.get() != 1);
}

#[test]
fn test_alert_dialog() {
    test_simple_dialog("window.alert('Alert');", |dialog| {
        let SimpleDialog::Alert(..) = dialog else {
            unreachable!("Expected dialog to be a SimpleDialog::Alert");
        };
        assert_eq!(dialog.message(), "Alert");
    });
}

#[test]
fn test_prompt_dialog() {
    test_simple_dialog("window.prompt('Prompt');", |dialog| {
        let SimpleDialog::Prompt(..) = dialog else {
            unreachable!("Expected dialog to be a SimpleDialog::Prompt");
        };
        assert_eq!(dialog.message(), "Prompt");
    });
}

#[test]
fn test_confirm_dialog() {
    test_simple_dialog("window.confirm('Confirm');", |dialog| {
        let SimpleDialog::Confirm(..) = dialog else {
            unreachable!("Expected dialog to be a SimpleDialog::Confirm");
        };
        assert_eq!(dialog.message(), "Confirm");
    });
}

// A helper function to share code among the dialog tests.
//
// `prompt` must be a string that can be used in the `onclick` attribute and therefore must
// be escaped correctly. Use single quotes instead of double quotes for string literals.
fn test_simple_dialog(prompt: &str, validate: impl Fn(&SimpleDialog)) {
    let make_test_html = |prompt: &str| {
        let html = format!(
            "data:text/html,<!DOCTYPE html>\
            <input type=\"button\" value=\"click\" style=\"width: 200px; height: 200px;\"\
            onclick=\"{}\">",
            prompt
        );
        Url::parse(&html).unwrap()
    };

    let servo_test = ServoTest::new();
    let delegate = Rc::new(WebViewDelegateImpl::default());
    let webview = WebViewBuilder::new(servo_test.servo(), servo_test.rendering_context.clone())
        .delegate(delegate.clone())
        .url(make_test_html(prompt))
        .build();

    show_webview_and_wait_for_rendering_to_be_ready(&servo_test, &webview, &delegate);

    // The dialog should NOT be shown.
    assert!(delegate.active_dialog.borrow().is_none());

    click_at_point(&webview, Point2D::new(100., 100.), MouseButton::Primary);
    let captured_delegate = delegate.clone();
    servo_test.spin(move || captured_delegate.active_dialog.borrow().is_none());

    let active_dialog = delegate.active_dialog.borrow();
    validate(
        active_dialog
            .as_ref()
            .expect("the spin call above ensures this is not None"),
    );
}

#[test]
fn test_can_go_forward_and_can_go_back() {
    let servo_test = ServoTest::new();

    let page_1_url = Url::parse("data:text/html,<!DOCTYPE html> page 1").unwrap();
    let page_2_url = Url::parse("data:text/html,<!DOCTYPE html> page 2").unwrap();

    let delegate = Rc::new(WebViewDelegateImpl::default());
    let webview = WebViewBuilder::new(servo_test.servo(), servo_test.rendering_context.clone())
        .delegate(delegate.clone())
        .url(page_1_url.clone())
        .build();

    show_webview_and_wait_for_rendering_to_be_ready(&servo_test, &webview, &delegate);

    assert!(!webview.can_go_forward());
    assert!(!webview.can_go_back());

    let load_webview = webview.clone();
    webview.load(page_2_url.clone());
    servo_test.spin(move || load_webview.url() != Some(page_2_url.clone()));

    assert!(!webview.can_go_forward());
    assert!(webview.can_go_back());

    webview.go_back(1);

    let load_webview = webview.clone();
    servo_test.spin(move || load_webview.url() != Some(page_1_url.clone()));

    assert!(webview.can_go_forward());
    assert!(!webview.can_go_back());
}

#[test]
fn test_pinch_zoom_update_dom_visual_viewport() {
    let servo_test = ServoTest::new_with_builder(|builder| {
        let mut preferences = Preferences::default();
        preferences.dom_visual_viewport_enabled = true;
        builder.preferences(preferences)
    });

    let delegate = Rc::new(WebViewDelegateImpl::default());
    let webview = WebViewBuilder::new(servo_test.servo(), servo_test.rendering_context.clone())
        .delegate(delegate.clone())
        .url(Url::parse("data:text/html,<!DOCTYPE html><body>Hello world!</body>").unwrap())
        .build();

    show_webview_and_wait_for_rendering_to_be_ready(&servo_test, &webview, &delegate);
    let eval_visual_viewport = |attribute: &str| match evaluate_javascript(
        &servo_test,
        webview.clone(),
        format!("window.visualViewport.{}", attribute),
    ) {
        Ok(JSValue::Number(number)) => Some(number),
        _ => None,
    };

    // Default value of the DOM visual viewport is initialized correctly.
    assert_eq!(eval_visual_viewport("scale"), Some(1.));
    assert_eq!(eval_visual_viewport("width"), Some(500.));
    assert_eq!(eval_visual_viewport("height"), Some(500.));
    assert_eq!(eval_visual_viewport("offsetLeft"), Some(0.));
    assert_eq!(eval_visual_viewport("offsetTop"), Some(0.));

    webview.adjust_pinch_zoom(5., DevicePoint::new(100., 100.));
    wait_for_webview_scene_to_be_up_to_date(&servo_test, &webview);

    // The visual viewport size and offset is correct after a pinch zoom.
    assert_eq!(eval_visual_viewport("scale"), Some(5.));
    assert_eq!(eval_visual_viewport("width"), Some(100.));
    assert_eq!(eval_visual_viewport("height"), Some(100.));
    assert_eq!(eval_visual_viewport("offsetLeft"), Some(80.));
    assert_eq!(eval_visual_viewport("offsetTop"), Some(80.));

    // Note that the scroll vector will be affected by the pinch zoom scale.
    webview.notify_scroll_event(
        Scroll::Delta(WebViewVector::Device(DeviceVector2D::new(100., 100.))),
        WebViewPoint::Device(DevicePoint::zero()),
    );
    wait_for_webview_scene_to_be_up_to_date(&servo_test, &webview);

    // The visual viewport size and offset is correct after the scroll event.
    assert_eq!(eval_visual_viewport("scale"), Some(5.));
    assert_eq!(eval_visual_viewport("width"), Some(100.));
    assert_eq!(eval_visual_viewport("height"), Some(100.));
    assert_eq!(eval_visual_viewport("offsetLeft"), Some(100.));
    assert_eq!(eval_visual_viewport("offsetTop"), Some(100.));
}

#[test]
fn test_webview_load_with_headers() {
    let servo_test = ServoTest::new();
    let request_count = Arc::new(AtomicUsize::new(0));
    let request_count_clone = request_count.clone();

    let mut headers = HeaderMap::new();
    headers.append(HeaderName::from_static("world"), "hello".parse().unwrap());
    headers.append(HeaderName::from_static("second"), "header".parse().unwrap());
    headers.append(
        HeaderName::from_static("accept-encoding"),
        "customzip".parse().unwrap(),
    );
    static MESSAGE: &'static [u8] = b"<!DOCTYPE html>\nHello";
    let handler =
        move |req: HyperRequest<Incoming>,
              response: &mut HyperResponse<BoxBody<Bytes, hyper::Error>>| {
            if req.uri().path() == "/favicon.ico" {
                return;
            }
            if request_count_clone.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 2 {
                let headers = req.headers();
                assert_eq!(
                    headers.get("world"),
                    Some(&HeaderValue::from_static("hello"))
                );
                assert_eq!(
                    headers.get("second"),
                    Some(&HeaderValue::from_static("header"))
                );

                // headers should be added if they already exist.
                assert!(
                    headers
                        .get_all("accept-encoding")
                        .iter()
                        .contains(&HeaderValue::from_static("customzip"))
                );
                assert!(headers.get_all("accept-encoding").iter().count() > 1);
            } else {
                *response.body_mut() = make_body(MESSAGE.to_vec());
            }
        };
    let (server, url) = make_server(handler);

    let delegate = Rc::new(WebViewDelegateImpl::default());

    let webview = WebViewBuilder::new(servo_test.servo(), servo_test.rendering_context.clone())
        .delegate(delegate.clone())
        .url(url.url().into_url())
        .build();

    {
        let delegate = delegate.clone();
        servo_test.spin(move || !delegate.url_changed.get());
    }

    let urlrequest = UrlRequest::new(url.url().into_url()).headers(headers);
    webview.load_request(urlrequest);
    {
        let request_count = request_count.clone();
        servo_test.spin(move || request_count.load(std::sync::atomic::Ordering::SeqCst) < 2);
    }
    assert_eq!(request_count.load(std::sync::atomic::Ordering::SeqCst), 2);
    server.close();
}

#[test]
fn test_console_log_and_error_ordering() {
    let servo_test = ServoTest::new();
    let delegate = Rc::new(WebViewDelegateImpl::default());

    let _webview = WebViewBuilder::new(servo_test.servo(), servo_test.rendering_context.clone())
        .delegate(delegate.clone())
        .url(
            Url::parse(
                "data:text/html,<!doctype html><script>\
                    console.log('Hello');\
                    DocumentFragment.prototype.querySelector.call(document, 'body');\
                </script>",
            )
            .unwrap(),
        )
        .build();

    // Wait until both messages have arrived through the embedder channel.
    let captured = delegate.clone();
    servo_test.spin(move || captured.console_messages.borrow().len() < 2);

    let messages = delegate.console_messages.borrow();
    assert_eq!(
        messages.len(),
        2,
        "Expected exactly 2 console messages, got: {messages:?}"
    );

    // The console.log("Hello") must arrive first.
    assert!(
        messages[0].1.contains("Hello"),
        "Expected first message to contain 'Hello', got: {:?}",
        messages[0].1
    );

    // The uncaught TypeError must arrive second.
    assert!(
        messages[1].1.contains("DocumentFragment") || messages[1].1.contains("querySelector"),
        "Expected second message to contain error info, got: {:?}",
        messages[1].1
    );
}

#[test]
fn test_preferences_change() {
    let servo_test = ServoTest::new();
    let delegate = Rc::new(WebViewDelegateImpl::default());

    let test_page =
        Url::parse("data:text/html,<div id=\"target\" style=\"backdrop-filter: sepia(1)\"></div>")
            .expect("Data URL failed to build");

    let webview = WebViewBuilder::new(servo_test.servo(), servo_test.rendering_context.clone())
        .delegate(delegate.clone())
        .url(test_page.clone())
        .build();
    show_webview_and_wait_for_rendering_to_be_ready(&servo_test, &webview, &delegate);

    assert_eq!(
        // The backdrop-filter style is feature flagged by the layout_css_backdrop_filter_enabled
        // preference, so when it is disabled, the backdrop-filter style specified in the
        // stylesheet won't parse and the computed value undefined
        Ok(JSValue::Array(vec![
            JSValue::String(String::new()),
            JSValue::String(String::new())
        ])),
        evaluate_javascript(
            &servo_test,
            webview.clone(),
            "let old_value = target.style.getPropertyValue('backdrop-filter');
            target.style.backdropFilter = 'sepia(1)';
            let new_value = target.style.getPropertyValue('backdrop-filter');
            [old_value, new_value]"
        )
    );

    servo_test
        .servo()
        .set_preference("layout_css_backdrop_filter_enabled", PrefValue::Bool(true));

    webview.reload();

    assert_eq!(
        // When layout_css_backdrop_filter_enabled is enabled, the backdrop-filter style specified
        // in the stylesheet will parse and the computed value will be that value
        Ok(JSValue::Array(vec![
            JSValue::String("sepia(1)".to_string()),
            JSValue::String("opacity(0.5)".to_string())
        ])),
        evaluate_javascript(
            &servo_test,
            webview,
            "let old_value = target.style.getPropertyValue('backdrop-filter');
            target.style.backdropFilter = 'opacity(0.5)';
            let new_value = target.style.getPropertyValue('backdrop-filter');
            [old_value, new_value]"
        )
    );
}

#[test]
fn test_fullscreen() {
    let servo_test = ServoTest::new();
    let delegate = Rc::new(WebViewDelegateImpl::default());

    let test_page = Url::parse(
        "data:text/html,\
        <button onclick='this.requestFullscreen()'>click</button>\
        <a href=about:blank>click</a>",
    )
    .expect("Data URL failed to build");

    let webview = WebViewBuilder::new(servo_test.servo(), servo_test.rendering_context.clone())
        .delegate(delegate.clone())
        .url(test_page.clone())
        .build();
    show_webview_and_wait_for_rendering_to_be_ready(&servo_test, &webview, &delegate);

    click_at_point(&webview, Point2D::new(10., 10.), MouseButton::Primary);

    let captured = delegate.clone();
    servo_test.spin(move || !captured.fullscreen.get());

    assert!(
        evaluate_javascript(
            &servo_test,
            webview.clone(),
            "document.querySelector('a').click();"
        )
        .is_ok()
    );

    let captured = delegate.clone();
    servo_test.spin(move || captured.fullscreen.get());
}

#[test]
fn test_webview_title_updates_when_document_title_is_updated() {
    let servo_test = ServoTest::new();
    let delegate = Rc::new(WebViewDelegateImpl::default());
    let test_page = Url::parse(
        "data:text/html,\
        <script>document.title='Success';</script>",
    )
    .expect("Data URL failed to build");

    let webview = WebViewBuilder::new(servo_test.servo(), servo_test.rendering_context.clone())
        .delegate(delegate.clone())
        .url(test_page.clone())
        .build();

    // Wait for the page to load
    let load_webview = webview.clone();
    servo_test.spin(move || load_webview.load_status() != LoadStatus::Complete);

    assert_eq!(webview.page_title().as_deref(), Some("Success"));
}

#[test]
fn test_webview_title_updates_when_title_element_is_created_from_javascript() {
    let servo_test = ServoTest::new();
    let delegate = Rc::new(WebViewDelegateImpl::default());
    let test_page = Url::parse(
        "data:text/html,\
        <body>\
        <script>\
        let title = document.createElement('title');\
        title.textContent = 'Success';\
        document.body.appendChild(title);\
        </script>",
    )
    .expect("Data URL failed to build");

    let webview = WebViewBuilder::new(servo_test.servo(), servo_test.rendering_context.clone())
        .delegate(delegate.clone())
        .url(test_page.clone())
        .build();

    // Wait for the page to load
    let load_webview = webview.clone();
    servo_test.spin(move || load_webview.load_status() != LoadStatus::Complete);

    assert_eq!(webview.page_title().as_deref(), Some("Success"));
}

#[test]
fn test_webview_clear_history() {
    let session_history_changed = Rc::new(Cell::new(false));
    let entries = Rc::new(RefCell::new(vec![]));
    struct MyDelegate {
        session_history_changed: Rc<Cell<bool>>,
        entries: Rc<RefCell<Vec<Url>>>,
    }
    impl WebViewDelegate for MyDelegate {
        fn notify_history_changed(&self, _webview: WebView, entries: Vec<Url>, _current: usize) {
            self.session_history_changed.set(true);
            *self.entries.borrow_mut() = entries;
        }
    }

    let servo_test = ServoTest::new();
    let delegate = Rc::new(MyDelegate {
        session_history_changed: session_history_changed.clone(),
        entries: entries.clone(),
    });

    let url_1 = Url::parse("data:text/html,<body><title>Success</title></body>").unwrap();
    let webview = WebViewBuilder::new(servo_test.servo(), servo_test.rendering_context.clone())
        .delegate(delegate.clone())
        .url(url_1)
        .build();
    {
        let webview = webview.clone();
        servo_test.spin(move || webview.page_title() != Some("Success".into()));
    }
    let second_url =
        Url::parse("data:text/html,<script>document.title='Success2';</script>").unwrap();
    webview.load(second_url.clone());
    {
        let webview = webview.clone();
        servo_test.spin(move || webview.page_title() != Some("Success2".into()));
    }

    webview.load(Url::parse("data:text/html,<script>document.title='Success3';</script>").unwrap());
    {
        let webview = webview.clone();
        servo_test.spin(move || webview.page_title() != Some("Success3".into()));
    }

    assert!(webview.can_go_back());

    webview.go_back(1);
    {
        let webview = webview.clone();
        servo_test.spin(move || webview.page_title() != Some("Success2".into()));
    }

    session_history_changed.set(false);
    entries.borrow_mut().clear();
    webview.clear_session_history();

    servo_test.spin(move || !session_history_changed.get());

    assert!(!webview.can_go_back());
    assert!(!webview.can_go_forward());
    assert_eq!(&*entries.borrow(), &vec![second_url]);
}

#[test]
fn test_hide_animating_webview() {
    let servo_test = ServoTest::new();
    let delegate = Rc::new(WebViewDelegateImpl::default());
    let webview = WebViewBuilder::new(servo_test.servo(), servo_test.rendering_context.clone())
        .delegate(delegate.clone())
        .url(Url::parse("data:text/html,<script>(function frame() { requestAnimationFrame(frame) })();</script>").unwrap())
        .build();

    // Show the WebView and wait for it to start animating.
    show_webview_and_wait_for_rendering_to_be_ready(&servo_test, &webview, &delegate);
    servo_test.spin(|| !webview.animating());

    webview.hide();
    servo_test.spin(|| webview.animating());
}

#[test]
fn test_about_memory_page_loads() {
    let servo_test = ServoTest::new();
    let delegate = Rc::new(WebViewDelegateImpl::default());
    // Create a test page containing a custom MARKER
    let test_page = Url::parse(
        "data:text/html,\
        <body>\
        <h1>MARKER</h1>\
        <script>\
        let title = document.createElement('title');\
        title.textContent = 'Success';\
        document.body.appendChild(title);\
        </script>",
    )
    .expect("Data URL failed to build");

    let webview = WebViewBuilder::new(servo_test.servo(), servo_test.rendering_context.clone())
        .delegate(delegate.clone())
        .url(test_page.clone())
        .build();

    // Wait for the page to load
    servo_test.spin(|| webview.load_status() != LoadStatus::Complete);

    let about_memory_page = Url::parse("about:memory").expect("about:memory URL failed to build");
    let about_memory_webview =
        WebViewBuilder::new(servo_test.servo(), servo_test.rendering_context.clone())
            .delegate(delegate.clone())
            .url(about_memory_page.clone())
            .build();

    // Wait for about:memory to load
    servo_test.spin(|| about_memory_webview.load_status() != LoadStatus::Complete);

    // Click the "Measure" button
    assert!(
        evaluate_javascript(
            &servo_test,
            about_memory_webview.clone(),
            "document.querySelector('#startButton').click();"
        )
        .is_ok()
    );

    // Spin until you find a report entry that contains the custom MARKER. Each report's heading
    // contains the document's URL. Since we placed the MARKER in a data: URL, it will be embedded
    // in the report's heading.
    servo_test.spin(|| {
        match evaluate_javascript(
            &servo_test,
            about_memory_webview.clone(),
            r#"Array.from(document.querySelectorAll('#reports .process h4')).some(heading => heading.textContent.includes('MARKER'))"#
        )
        .expect("failed to evaluate javascript")
        {
            Boolean(true) => false,
            Boolean(false) => true,
            value => panic!("unexpected JSValue: {value:?}"),
        }
    });
}

#[test]
fn test_about_memory_copy_button() {
    let servo_test = ServoTest::new();
    let clipboard_delegate = Rc::new(SimpleClipboardDelegate::default());
    let webview = WebViewBuilder::new(servo_test.servo(), servo_test.rendering_context.clone())
        .delegate(Rc::new(WebViewDelegateImpl::default()))
        .url(Url::parse("about:memory").unwrap())
        .clipboard_delegate(clipboard_delegate.clone())
        .build();
    evaluate_javascript(
        &servo_test,
        webview.clone(),
        "document.querySelector('#startButton').click();",
    )
    .expect("failed to click Measure");
    servo_test.spin(|| {
        evaluate_javascript(
            &servo_test,
            webview.clone(),
            "document.querySelector('#copyButton').disabled",
        ) != Ok(JSValue::Boolean(false))
    });

    evaluate_javascript(
        &servo_test,
        webview.clone(),
        "document.querySelector('#copyButton').click();",
    )
    .expect("failed to click Copy");
    servo_test.spin(|| clipboard_delegate.data().is_empty());
    assert!(clipboard_delegate.data().starts_with('['));
}

#[test]
fn test_favicon_cleared_and_restored_on_history_traversal() {
    let servo_test = ServoTest::new();
    static PAGE_WITHOUT_FAVICON: &'static [u8] = b"<!DOCTYPE html>\nPage without favicon";
    static PAGE_WITH_FAVICON: &'static [u8] = b"<!DOCTYPE html>\
        <!-- This is a 2x2 red square image -->
        <link rel=\"icon\" href=\"data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAYAAABytg0kAAAAEklEQVQIW2P8z8AARAwMjDAGACwBA/+8RVWvAAAAAElFTkSuQmCC\">
        Page with favicon";
    let handler =
        move |request: HyperRequest<Incoming>,
              response: &mut HyperResponse<BoxBody<Bytes, hyper::Error>>| {
            let body = match request.uri().path() {
                "/with-icon" => PAGE_WITH_FAVICON,
                "/without-icon" => PAGE_WITHOUT_FAVICON,
                "/favicon.ico" => {
                    *response.status_mut() = StatusCode::NOT_FOUND;
                    return;
                },
                _ => unreachable!("Asked for unknown URL"),
            };
            *response.body_mut() = make_body(body.to_vec());
        };
    let (server, url) = make_server(handler);

    let with_icon_url = url.join("/with-icon").unwrap().into_url();
    let without_icon_url = url.join("/without-icon").unwrap().into_url();

    let delegate = Rc::new(WebViewDelegateImpl::default());
    let webview = WebViewBuilder::new(servo_test.servo(), servo_test.rendering_context.clone())
        .delegate(delegate.clone())
        .url(with_icon_url.clone())
        .build();
    servo_test
        .spin(|| webview.favicon().is_none() || webview.url().as_ref() != Some(&with_icon_url));

    // Loading the page without a favicon should clear it.
    webview.load(without_icon_url.clone());
    servo_test
        .spin(|| webview.favicon().is_some() || webview.url().as_ref() != Some(&without_icon_url));

    // Traversing history to the previous page should load the icon again.
    webview.go_back(1);
    servo_test
        .spin(|| webview.favicon().is_none() || webview.url().as_ref() != Some(&with_icon_url));

    // Traversing history to the next page should clear the icon again.
    webview.go_forward(1);
    servo_test
        .spin(|| webview.favicon().is_some() || webview.url().as_ref() != Some(&without_icon_url));

    let _ = server.close();
}

#[test]
fn test_favicon_fallback_to_favicon_ico() {
    let servo_test = ServoTest::new();
    static PAGE_WITHOUT_FAVICON: &'static [u8] = b"<!DOCTYPE html>\nPage without favicon";
    static RED_SQUARE_PNG: &[u8] = &[
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00, 0x02, 0x08, 0x06, 0x00, 0x00, 0x00, 0x72,
        0xb6, 0x0d, 0x24, 0x00, 0x00, 0x00, 0x12, 0x49, 0x44, 0x41, 0x54, 0x08, 0x5b, 0x63, 0xfc,
        0xcf, 0xc0, 0x00, 0x44, 0x0c, 0x0c, 0x8c, 0x30, 0x06, 0x00, 0x2c, 0x01, 0x03, 0xff, 0xbc,
        0x45, 0x55, 0xaf, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
    ];
    let handler =
        move |request: HyperRequest<Incoming>,
              response: &mut HyperResponse<BoxBody<Bytes, hyper::Error>>| {
            let body = match request.uri().path() {
                "/without-icon" => PAGE_WITHOUT_FAVICON,
                "/favicon.ico" => {
                    *response.status_mut() = StatusCode::OK;
                    response.headers_mut().insert(
                        hyper::header::CONTENT_TYPE,
                        HeaderValue::from_static("image/png"),
                    );
                    RED_SQUARE_PNG
                },
                _ => unreachable!("Asked for unknown URL"),
            };
            *response.body_mut() = make_body(body.to_vec());
        };
    let (server, url) = make_server(handler);

    let without_icon_url = url.join("/without-icon").unwrap().into_url();

    let delegate = Rc::new(WebViewDelegateImpl::default());
    let webview = WebViewBuilder::new(servo_test.servo(), servo_test.rendering_context.clone())
        .delegate(delegate.clone())
        .url(without_icon_url.clone())
        .build();

    // The page has no <link rel="icon">, but /favicon.ico should be fetched as a fallback.
    servo_test
        .spin(|| webview.favicon().is_none() || webview.url().as_ref() != Some(&without_icon_url));
    assert!(webview.favicon().is_some());

    let _ = server.close();
}
