/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

mod common;

use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU16, Ordering};

use base64::prelude::*;
use servo::{ImageCodec, ImageFrame, ImageMetadata, PixelFormat, Preferences, WebViewBuilder};
use url::Url;

use crate::common::{
    ServoTest, WebViewDelegateImpl, show_webview_and_wait_for_rendering_to_be_ready,
};

const TESTIMAGE: &str = "testimage";
const PNG_START_BYTES: [u8; 8] = [0x89 as u8, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];

/// Only test that it gets the correct images
struct DummyImageDecoder {
    decoded_image_count: Arc<AtomicU16>,
    decoded_bytes: Vec<u8>,
}

impl ImageCodec for DummyImageDecoder {
    fn decode_image(&self, buffer: &[u8]) -> Option<servo::DecodedRasterImage> {
        let decoded_image_count = self.decoded_image_count.fetch_add(1, Ordering::SeqCst);
        if decoded_image_count == 0 {
            assert_eq!(buffer, self.decoded_bytes);
        }
        // We need this as otherwise the rendering will fail
        Some(servo::DecodedRasterImage {
            metadata: ImageMetadata {
                width: 1,
                height: 1,
            },
            format: PixelFormat::BGRA8,
            bytes: PNG_START_BYTES.to_vec(),
            frames: vec![ImageFrame {
                delay: None,
                byte_range: 0..PNG_START_BYTES.len(),
                width: 1,
                height: 1,
            }],
            is_opaque: true,
            loop_count: None,
        })
    }
}

#[test]
/// Test if we use the provided image codec for normal webpages.
fn test_use_proper_image_codec() {
    let mut decoded_bytes = PNG_START_BYTES.to_vec();
    decoded_bytes.append(&mut TESTIMAGE.to_owned().into_bytes());

    let decoded_image_count = Arc::new(AtomicU16::new(0));
    let image_codec = Arc::new(DummyImageDecoder {
        decoded_image_count: decoded_image_count.clone(),
        decoded_bytes: decoded_bytes.clone(),
    });
    let base64_encoded = BASE64_STANDARD.encode(decoded_bytes);

    let mut preferences = Preferences::default();
    preferences.dom_canvas_capture_enabled = true;
    preferences.dom_serviceworker_enabled = true;
    preferences.dom_offscreen_canvas_enabled = true;

    let servo_test = ServoTest::new_with_builder(|builder| {
        builder.image_decoder(image_codec).preferences(preferences)
    });
    let delegate = Rc::new(WebViewDelegateImpl::default());
    let webview = WebViewBuilder::new(servo_test.servo(), servo_test.rendering_context.clone())
        .delegate(delegate.clone())
        .url(
            Url::parse(&format!(
                "data:text/html,\
                     <!DOCTYPE html>\
                     <image src=\"data:image/png;base64,{}\"/>",
                base64_encoded,
            ))
            .unwrap(),
        )
        .build();

    show_webview_and_wait_for_rendering_to_be_ready(&servo_test, &webview, &delegate);
    assert_eq!(decoded_image_count.load(Ordering::SeqCst), 1);

    // Testing normal canvas
    let webview = WebViewBuilder::new(servo_test.servo(), servo_test.rendering_context.clone())
        .delegate(delegate.clone())
        .url(
            Url::parse(
                "data:text/html,
                <!DOCTYPE html>
                <canvas id=\"myCanvas\"/>
                <script>
                const canvas = document.getElementById(\"myCanvas\");
                ctx = canvas.getContext(\"2d\");
                image = new Image();
                image.onload = () => {
                  Promise.all([
                    createImageBitmap(image, 0, 0, 32, 32),
                    createImageBitmap(image, 32, 0, 32, 32),
                  ]).then((sprites) => {
                    ctx.drawImage(sprites[0], 0, 0);
                    ctx.drawImage(sprites[1], 32, 32);
                    ctx.drawImage(sprites[2], 64, 64);
                  });
                };

                image.src = \"data:image/png;base64,iVBORw0KGgp0ZXN0aW1hZ2U=\"
                </script>",
            )
            .unwrap(),
        )
        .build();
    show_webview_and_wait_for_rendering_to_be_ready(&servo_test, &webview, &delegate);
    assert_eq!(decoded_image_count.load(Ordering::SeqCst), 2);
}

#[test]
/// Test if we use the provided image codec for service workers
/// Currently service workers do not work, hence, we cannot test the image codec.
/// When serviceworkers are implemented a test should look similar to this.
fn test_use_proper_image_codec_serviceworker() {
    /*
     use servo::opts;
    use http_body_util::combinators::BoxBody;
    use hyper::body::{Bytes, Incoming};
    use hyper::{Request as HyperRequest, Response as HyperResponse};
    use net::test_util::make_body;


    let mut decoded_bytes = PNG_START_BYTES.to_vec();
    decoded_bytes.append(&mut TESTIMAGE.to_owned().into_bytes());

    let decoded_image_count = Arc::new(AtomicU16::new(0));
    let image_codec = Arc::new(DummyImageDecoder {
        decoded_image_count: decoded_image_count.clone(),
    });

    let servo_test = ServoTest::new_with_builder(|builder| {
        let mut preferences = Preferences::default();
        preferences.dom_canvas_capture_enabled = true;
        preferences.dom_serviceworker_enabled = true;
        preferences.dom_offscreen_canvas_enabled = true;
        preferences.dom_indexeddb_enabled = true; // needed for serviceworker
        let mut opts = opts::Opts::default();
        opts.ignore_certificate_errors = true;
        builder
            .image_decoder(image_codec)
            .preferences(preferences)
            .opts(opts)
    });
    let delegate = Rc::new(WebViewDelegateImpl::default());

    let first_page_served = Arc::new(AtomicBool::new(false));
    let service_worker_served = Arc::new(AtomicBool::new(false));

    // testing workers
    let first_page_served_clone = first_page_served.clone();
    let service_worker_served_clone = service_worker_served.clone();
    let handler =
        move |request: HyperRequest<Incoming>,
              response: &mut HyperResponse<BoxBody<Bytes, hyper::Error>>| {
            println!("request.uri() {:?}", request.uri().path());
            if request.uri().path().contains("sw.js") {
                println!("FF");
                *response.body_mut() = make_body(
                    "self.addEventListener('install', event => {
                        console.log(\"foo\");
                  // delete all the caches
                  event.waitUntil(
                    caches.keys().then(function(keys) {
                      return Promise.all(
                        keys.map(function(key) {
                          return caches.delete(key);
                        })
                      );
                    })
                  );
                });
                self.addEventListener('activate', event => {
                console.log(\"activate\");
                  const currentCaches = [PRECACHE, RUNTIME];
                  event.waitUntil(
                    caches.keys().then(cacheNames => {
                      return cacheNames.filter(cacheName => !currentCaches.includes(cacheName));
                    }).then(cachesToDelete => {
                      return Promise.all(cachesToDelete.map(cacheToDelete => {
                        return caches.delete(cacheToDelete);
                      }));
                    }).then(() => self.clients.claim())
                  );
                });

                self.addEventListener('fetch', event => {
                console.log(\"fetch\");
                  // Skip cross-origin requests, like those for Google Analytics.
                  if (event.request.url.startsWith(self.location.origin)) {
                    event.respondWith(
                      caches.match(event.request).then(cachedResponse => {
                        if (cachedResponse) {
                          return cachedResponse;
                        }

                        return caches.open(RUNTIME).then(cache => {
                          return fetch(event.request).then(response => {
                            // Put a copy of the response in the runtime cache.
                            return cache.put(event.request, response.clone()).then(() => {
                              return response;
                            });
                          });
                        });
                      })
                    );
                  }
                });

                "
                    .as_bytes()
                    .to_vec(),
                );
                service_worker_served_clone.store(true, Ordering::SeqCst);
            } else {
                *response.body_mut() = make_body(
                    b"<!DOCTYPE html>
                        <script>
                        const registerServiceWorker = async () => {
                          if (\"serviceWorker\" in navigator) {
                            try {
                              const registration = await navigator.serviceWorker.register(\"/sw.js\", {
                                scope: \"/\",
                              });
                              if (registration.installing) {
                                console.log(\"installing\");
                              } else if (registration.waiting) {
                                console.log(\"waiting\");
                              } else if (registration.active) {
                                console.log(\"active\");
                              }
                            } catch (error) {
                                console.log(error);
                            }
                          }
                        };

                        registerServiceWorker();
                        </script>
                        <span id=\"foo\">empty</span>
                    "
                    .as_bytes()
                    .to_vec(),
                );
                first_page_served_clone.store(true, Ordering::SeqCst);
            }
        };
    let (server, mut url) = net::test_util::make_ssl_server(handler);

    url.as_mut_url().set_scheme("https").unwrap();
    let webview = WebViewBuilder::new(servo_test.servo(), servo_test.rendering_context.clone())
        .delegate(delegate.clone())
        .url(url.url().into_url())
        .build();
    show_webview_and_wait_for_rendering_to_be_ready(&servo_test, &webview, &delegate);

    println!("{url:?}");
    // check that serviceWorkers work
    webview.evaluate_javascript("\"serviceWorker\" in navigator", |value| {
        assert_eq!(value, Ok(JSValue::Boolean(true)));
    });

    assert_eq!(
        webview.url().as_ref().map(|url| url.scheme()),
        Some("https")
    );

    // this tries to load teh favicon and "decodes it"
    assert!(first_page_served.load(Ordering::SeqCst));
    assert_eq!(decoded_image_count.load(Ordering::SeqCst), 1);
    webview.evaluate_javascript("fetch('/tmp/').then(x => {})", |value| {
        // assert_eq!(value, Ok(JSValue::Boolean(true)));
    });

    assert!(service_worker_served.load(Ordering::SeqCst));
    let start = SystemTime::now();
    servo_test
        .spin(move || SystemTime::now().duration_since(start).unwrap() < Duration::from_secs(3));
    assert_eq!(decoded_image_count.load(Ordering::SeqCst), 2);
    let _ = server.close();
     */
}
