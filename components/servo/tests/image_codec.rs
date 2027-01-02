/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

mod common;

use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU16, Ordering};
use std::time::Duration;

use base64::prelude::*;
use servo::{
    ImageCodec, ImageEncodeError, ImageFrame, ImageMetadata, PixelFormat, Preferences,
    WebViewBuilder,
};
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

    fn encode_image(
        &self,
        _: &[u8],
        _: &pixels::EncodedImageType,
        _: euclid::Size2D<u32, euclid::UnknownUnit>,
    ) -> Result<Vec<u8>, ImageEncodeError> {
        panic!("Should not be called")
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

struct DummyImageCodec {
    sender: crossbeam_channel::Sender<()>,
}

impl ImageCodec for DummyImageCodec {
    fn decode_image(&self, _: &[u8]) -> Option<servo::DecodedRasterImage> {
        None
    }

    fn encode_image(
        &self,
        _buffer: &[u8],
        image_type: &pixels::EncodedImageType,
        _size: euclid::Size2D<u32, euclid::UnknownUnit>,
    ) -> Result<Vec<u8>, ImageEncodeError> {
        assert_eq!(image_type, &pixels::EncodedImageType::Png);
        assert!(self.sender.send(()).is_ok());
        Ok(vec![0x00, 0xab, 0xac, 0xaa])
    }
}

#[test]
/// Test if we use the provided image encoding for normal webpages.
/// This tests currently only tests that the ImageCodec is called from canvas.toBlob but not that the values are correct.
fn test_image_encoding() {
    let (sender, receiver) = crossbeam_channel::unbounded();
    let image_codec = Arc::new(DummyImageCodec { sender });
    let mut preferences = Preferences::default();
    preferences.dom_canvas_capture_enabled = true;
    preferences.dom_offscreen_canvas_enabled = true;

    let servo_test = ServoTest::new_with_builder(|builder| {
        builder.image_decoder(image_codec).preferences(preferences)
    });
    let delegate = Rc::new(WebViewDelegateImpl::default());
    let webview = WebViewBuilder::new(servo_test.servo(), servo_test.rendering_context.clone())
        .delegate(delegate.clone())
        .url(
            Url::parse(
                "data:text/html,
                <!DOCTYPE html>
                <canvas id=\"myCanvas\"/>
                <span id=\"putIn\"></span>
                <script>
                const canvas = document.getElementById(\"myCanvas\");
                ctx = canvas.getContext(\"2d\");
                ctx.beginPath();
                ctx.arc(95, 50, 40, 0, 2 * Math.PI);
                ctx.stroke();
                </script>",
            )
            .unwrap(),
        )
        .build();
    show_webview_and_wait_for_rendering_to_be_ready(&servo_test, &webview, &delegate);

    webview.evaluate_javascript(
        "document.getElementById(\"myCanvas\").toBlob((inner) => {
        document.getElementById(\"putIn\").innerText = inner;
        }, \"image/png\", 1.0);",
        move |_| {},
    );

    let time_to_stop = std::time::Instant::now() + Duration::from_secs(1);
    servo_test.spin(|| std::time::Instant::now() >= time_to_stop);
    receiver
        .recv_deadline(std::time::Instant::now() + Duration::from_secs(5))
        .expect("Deadline");
}
