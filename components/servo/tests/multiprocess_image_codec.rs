/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! Unit tests exercising Servo API functionality with multiprocess mode enabled.
//!
//! Since all Servo tests must run serially on the same thread, it is important
//! that tests never panic. In order to ensure this, use `anyhow::ensure!` instead
//! of `assert!` for test assertions. `ensure!` will produce a `Result::Err` in
//! place of panicking.

mod common;

use std::rc::Rc;
use std::sync::Arc;

use base64::prelude::*;
use common::{ServoTest, WebViewDelegateImpl};
use servo::{
    ContentProcessParameters, ImageCodec, ImageEncodeError, ImageFrame, ImageMetadata, PixelFormat,
    WebViewBuilder, run_content_process,
};
use servo_config::opts;
use url::Url;

use crate::common::show_webview_and_wait_for_rendering_to_be_ready;

const TESTIMAGE: &str = "testimage";
const PNG_START_BYTES: [u8; 8] = [0x89 as u8, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];

/// Only test that it gets the correct images
struct DummyImageDecoder {}

impl ImageCodec for DummyImageDecoder {
    fn decode_image(&self, buffer: &[u8]) -> Option<servo::DecodedRasterImage> {
        let mut decoded_bytes = PNG_START_BYTES.to_vec();
        decoded_bytes.append(&mut TESTIMAGE.to_owned().into_bytes());
        assert_eq!(buffer, decoded_bytes);

        // We need this as otherwise the rendering will fail
        Some(servo::DecodedRasterImage {
            metadata: ImageMetadata {
                width: 1,
                height: 1,
            },
            format: PixelFormat::BGRA8,
            bytes: vec![0; 4 * 2],
            frames: vec![ImageFrame {
                delay: None,
                byte_range: 0..1,
                width: 1,
                height: 1,
            }],
            is_opaque: true,
            loop_count: None,
        })
    }

    fn encode_image(
        &self,
        _buffer: &[u8],
        _image_type: &pixels::EncodedImageType,
        _size: euclid::Size2D<u32, euclid::UnknownUnit>,
    ) -> Result<Vec<u8>, ImageEncodeError> {
        panic!("Should not be called");
    }
}

/// Because this is in multiprocess mdoe we cannot really test that we really decoded the pictures.
fn test_multiprocess_image_codec() {
    let mut decoded_bytes = PNG_START_BYTES.to_vec();
    decoded_bytes.append(&mut TESTIMAGE.to_owned().into_bytes());

    let image_codec = Arc::new(DummyImageDecoder {});
    let base64_encoded = BASE64_STANDARD.encode(decoded_bytes);

    let servo_test = ServoTest::new_with_builder(|builder| {
        let mut opts = opts::Opts::default();
        opts.multiprocess = true;
        builder.opts(opts).image_decoder(image_codec)
    });

    let delegate = Rc::new(WebViewDelegateImpl::default());
    let webview = WebViewBuilder::new(servo_test.servo(), servo_test.rendering_context.clone())
        .delegate(delegate.clone())
        .url(
            Url::parse(&format!(
                "data:text/html,\
                     <!DOCTYPE html>\
                     <image id=\"myImg\" src=\"data:image/png;base64,{}\"/>",
                base64_encoded,
            ))
            .unwrap(),
        )
        .build();

    show_webview_and_wait_for_rendering_to_be_ready(&servo_test, &webview, &delegate);
    webview.evaluate_javascript("document.getElementById('myImg').height", |value| {
        assert_eq!(value, Ok(servo::JSValue::Number(1.0)));
    });
}

fn main() {
    let mut token = None;
    let mut take_next = false;
    for arg in std::env::args() {
        if take_next {
            token = Some(arg);
            break;
        }
        if arg == "--content-process" {
            take_next = true;
        }
    }

    if let Some(token) = token {
        return run_content_process(
            token,
            ContentProcessParameters {
                image_decoder: Arc::new(DummyImageDecoder {}),
            },
        );
    }

    // See nextest custom test harness requirements:
    // <https://nexte.st/docs/design/custom-test-harnesses/>
    let args = std::env::args().collect::<Vec<_>>();

    // If there are no ignored tests or if the test harness doesn't support ignored tests,
    // the output MUST be empty
    if args.contains(&String::from("--ignored")) {
        return;
    }

    // Expected output:
    // ```
    // my-test-1: test
    // my-test-2: test
    // ```
    if args.contains(&String::from("--list")) {
        println!("test_multiprocess_image_codec: test");
        return;
    }

    test_multiprocess_image_codec();
}
