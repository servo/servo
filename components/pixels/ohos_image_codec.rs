/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! The codec for OpenHarmonys using its system libraries.
//! The main interfacing with C code happens in [`OhosImageDecoder`] and [`OhosAnimationIterator`]
//! We use the image-rs [`ImageRsImageDecoder`] and [`ImageRsAnimationDecoder`] trait as main implementation guideline.
//! We start with constructing a [`Decoder`] which is a small wrapper around [`RustIcoDecoder`] or [`OhosImageDecoder`].

use std::collections::VecDeque;
use std::io::Cursor;
use std::num::NonZeroU32;
use std::{ptr, slice};

use image::error::ImageFormatHint;
use image::metadata::{LoopCount, Orientation};
use image::{
    AnimationDecoder as ImageRsAnimationDecoder, Frame, Frames,
    ImageDecoder as ImageRsImageDecoder, ImageError, ImageResult, RgbaImage,
};
use ohos_image_kit_sys::native_image::common::{Image_String, ImageResult as OhosImageResult};
use ohos_image_kit_sys::native_image::image_source::{
    OH_DecodingOptions, OH_DecodingOptions_Create, OH_DecodingOptions_Release,
    OH_DecodingOptions_SetPixelFormat, OH_ImageSource_Info, OH_ImageSourceInfo_Create,
    OH_ImageSourceInfo_GetHeight, OH_ImageSourceInfo_GetWidth, OH_ImageSourceInfo_Release,
    OH_ImageSourceNative, OH_ImageSourceNative_CreateFromDataWithUserBuffer,
    OH_ImageSourceNative_CreatePixelmap, OH_ImageSourceNative_CreatePixelmapList,
    OH_ImageSourceNative_GetDelayTimeList, OH_ImageSourceNative_GetFrameCount,
    OH_ImageSourceNative_GetImageInfo, OH_ImageSourceNative_GetImageProperty,
    OH_ImageSourceNative_Release,
};
use ohos_image_kit_sys::native_image::pixelmap::{
    OH_PixelmapNative, OH_PixelmapNative_GetByteCount, OH_PixelmapNative_ReadPixels,
    OH_PixelmapNative_Release, PIXEL_FORMAT,
};

use crate::ImageCodec;
use crate::cur_decoder::RustIcoDecoder;

/// We need to handle Ico separately as this is independent of image-rs
enum Decoder<'a> {
    Ico(RustIcoDecoder),
    Other(OhosImageDecoder<'a>),
}

impl<'a> Decoder<'a> {
    fn new(data: &'a [u8]) -> Result<Self, ()> {
        if crate::is_cur(data) {
            let decoder = RustIcoDecoder::new(Cursor::new(data)).map_err(|_| ())?;
            Ok(Decoder::Ico(decoder))
        } else {
            Ok(Decoder::Other(OhosImageDecoder::new(data)?))
        }
    }

    fn is_animated(&self) -> bool {
        match self {
            Decoder::Ico(_) => false,
            Decoder::Other(ohos_image_decoder) => ohos_image_decoder.is_animated(),
        }
    }

    fn should_premultiply_alpha(&self) -> bool {
        match self {
            Decoder::Ico(_) => true,
            Decoder::Other(_) => false,
        }
    }
}

/// Main Decoder for OpenHarmony
struct OhosImageDecoder<'a> {
    /// The data needs to be alive according to documentation
    /// on `OH_ImageSourceNative_CreateFromDataWithUserBuffer`.
    _data: &'a [u8],
    image_source: *mut OH_ImageSourceNative,
    decoding_option: *mut OH_DecodingOptions,
    image_info: *mut OH_ImageSource_Info,
}

impl<'a> OhosImageDecoder<'a> {
    fn new(data: &'a [u8]) -> Result<Self, ()> {
        unsafe {
            let mut image_source_native = ptr::null_mut();
            let result = OH_ImageSourceNative_CreateFromDataWithUserBuffer(
                data.as_ptr().cast_mut(),
                data.len(),
                &raw mut image_source_native,
            );
            if result != OhosImageResult::SUCCESS || image_source_native.is_null() {
                log::error!("Something wrong with CreateFromData");
                return Err(());
            }
            let mut decoding_options = ptr::null_mut();
            let result = OH_DecodingOptions_Create(&raw mut decoding_options);
            if result != OhosImageResult::SUCCESS || decoding_options.is_null() {
                log::error!("Something wrong with doing decoding options");
                OH_ImageSourceNative_Release(image_source_native);
                return Err(());
            }
            OH_DecodingOptions_SetPixelFormat(
                decoding_options,
                PIXEL_FORMAT::PIXEL_FORMAT_RGBA_8888.0 as i32,
            );

            let mut image_info = ptr::null_mut();
            let result = OH_ImageSourceInfo_Create(&raw mut image_info);
            if result != OhosImageResult::SUCCESS || image_info.is_null() {
                log::error!("Could not get image info");
                OH_DecodingOptions_Release(decoding_options);
                OH_ImageSourceNative_Release(image_source_native);
                return Err(());
            }

            if OH_ImageSourceNative_GetImageInfo(image_source_native, 0, image_info) !=
                OhosImageResult::SUCCESS
            {
                log::error!("Could not populate image info");
                OH_ImageSourceInfo_Release(image_info);
                OH_DecodingOptions_Release(decoding_options);
                OH_ImageSourceNative_Release(image_source_native);
                return Err(());
            }

            Ok(OhosImageDecoder {
                _data: data,
                image_source: image_source_native,
                decoding_option: decoding_options,
                image_info,
            })
        }
    }

    fn is_animated(&self) -> bool {
        let mut frame_count = 0;
        unsafe {
            if OH_ImageSourceNative_GetFrameCount(self.image_source, &mut frame_count) !=
                OhosImageResult::SUCCESS
            {
                log::error!("Frame call failed. Just going to abort");
                return false;
            }
        }
        frame_count > 1
    }
}

impl<'a> Drop for OhosImageDecoder<'a> {
    fn drop(&mut self) {
        unsafe {
            if OH_DecodingOptions_Release(self.decoding_option) != OhosImageResult::SUCCESS {
                log::error!("Cleaning up of decoding options failed");
            }
            if OH_ImageSourceNative_Release(self.image_source) != OhosImageResult::SUCCESS {
                log::error!("Cleaning up of ImageSourceNative failed");
            }
            if OH_ImageSourceInfo_Release(self.image_info) != OhosImageResult::SUCCESS {
                log::error!("Cleaning up of ImageSourceInfo failed");
            }
        }
    }
}

impl<'a> ImageRsImageDecoder for OhosImageDecoder<'a> {
    fn dimensions(&self) -> (u32, u32) {
        unsafe {
            let mut width = 0;
            if OH_ImageSourceInfo_GetWidth(self.image_info, &raw mut width) !=
                OhosImageResult::SUCCESS
            {
                log::error!("Could not get width");
                return (0, 0);
            }
            let mut height = 0;
            if OH_ImageSourceInfo_GetHeight(self.image_info, &raw mut height) !=
                OhosImageResult::SUCCESS
            {
                log::error!("Could not get height");
                return (0, 0);
            }
            (width, height)
        }
    }

    fn color_type(&self) -> image::ColorType {
        // Fixed by setup
        image::ColorType::Rgba8
    }

    fn read_image(self, buf: &mut [u8]) -> ImageResult<()>
    where
        Self: Sized,
    {
        unsafe {
            let mut pixmap = ptr::null_mut();
            let result = OH_ImageSourceNative_CreatePixelmap(
                self.image_source,
                self.decoding_option,
                &raw mut pixmap,
            );
            if result != OhosImageResult::SUCCESS || pixmap.is_null() {
                log::error!("Could not create pixmap");
                return Err(ImageError::Unsupported(ImageFormatHint::Unknown.into()));
            }

            if write_pixmap_to_buffer(pixmap, buf).is_err() {
                log::error!("Could not decode pixmap");
                OH_PixelmapNative_Release(pixmap);
                return Err(ImageError::Unsupported(ImageFormatHint::Unknown.into()));
            }

            if OH_PixelmapNative_Release(pixmap) != OhosImageResult::SUCCESS {
                log::error!("Could not release pixmap");
            }
        }
        Ok(())
    }

    fn read_image_boxed(self: Box<Self>, buffer: &mut [u8]) -> ImageResult<()> {
        // the dereference here is important.
        (*self).read_image(buffer)
    }

    /// Returns the orientation. As not every image as an orientation,
    /// we fallback to `Orientation::NoTransform` for any error.
    fn orientation(&mut self) -> ImageResult<image::metadata::Orientation> {
        let mut orientation_string = "Orientation".to_owned();
        let mut key_string = Image_String {
            data: orientation_string.as_mut_ptr(),
            size: orientation_string.len(),
        };

        let mut orientation = Image_String {
            data: ptr::null_mut(),
            size: 0,
        };

        unsafe {
            if OH_ImageSourceNative_GetImageProperty(
                self.image_source,
                &raw mut key_string,
                &raw mut orientation,
            ) != OhosImageResult::SUCCESS
            {
                return ImageResult::Ok(Orientation::NoTransforms);
            }
        }

        if orientation.data.is_null() || orientation.size == 0 {
            return ImageResult::Ok(Orientation::NoTransforms);
        }

        let orientation_string = String::from_utf8_lossy(unsafe {
            slice::from_raw_parts(orientation.data, orientation.size)
        });

        // https://developer.huawei.com/consumer/cn/doc/doccenter-references/api/arkts-apis-image-e
        let orientation_value = match &*orientation_string {
            "Top-left" => Some(Orientation::NoTransforms),
            "Top-right" => Some(Orientation::FlipHorizontal),
            "Bottom-right" => Some(Orientation::Rotate180),
            "Bottom-left" => Some(Orientation::FlipVertical),
            "Left-top" => Some(Orientation::Rotate90FlipH),
            "Right-top" => Some(Orientation::Rotate90),
            "Right-bottom" => Some(Orientation::Rotate270FlipH),
            "Left-bottom" => Some(Orientation::Rotate270),
            _ => None,
        };
        unsafe {
            libc::free(orientation.data as *mut libc::c_void);
        }

        if let Some(orientation) = orientation_value {
            ImageResult::Ok(orientation)
        } else {
            ImageResult::Ok(Orientation::NoTransforms)
        }
    }
}

impl<'a> ImageRsImageDecoder for Decoder<'a> {
    fn dimensions(&self) -> (u32, u32) {
        match self {
            Decoder::Ico(rust_ico_decoder) => rust_ico_decoder.dimensions(),
            Decoder::Other(ohos_image_decoder) => ohos_image_decoder.dimensions(),
        }
    }

    fn color_type(&self) -> image::ColorType {
        match self {
            Decoder::Ico(rust_ico_decoder) => rust_ico_decoder.color_type(),
            Decoder::Other(ohos_image_decoder) => ohos_image_decoder.color_type(),
        }
    }

    fn read_image(self, buf: &mut [u8]) -> ImageResult<()>
    where
        Self: Sized,
    {
        match self {
            Decoder::Ico(rust_ico_decoder) => rust_ico_decoder.read_image(buf),
            Decoder::Other(ohos_image_decoder) => ohos_image_decoder.read_image(buf),
        }
    }

    fn read_image_boxed(self: Box<Self>, buf: &mut [u8]) -> ImageResult<()> {
        match *self {
            Decoder::Ico(rust_ico_decoder) => Box::new(rust_ico_decoder).read_image(buf),
            Decoder::Other(ohos_image_decoder) => Box::new(ohos_image_decoder).read_image(buf),
        }
    }

    fn original_color_type(&self) -> image::ExtendedColorType {
        match self {
            Decoder::Ico(rust_ico_decoder) => rust_ico_decoder.original_color_type(),
            Decoder::Other(ohos_image_decoder) => ohos_image_decoder.original_color_type(),
        }
    }

    fn icc_profile(&mut self) -> ImageResult<Option<Vec<u8>>> {
        match self {
            Decoder::Ico(rust_ico_decoder) => rust_ico_decoder.icc_profile(),
            Decoder::Other(ohos_image_decoder) => ohos_image_decoder.icc_profile(),
        }
    }

    fn exif_metadata(&mut self) -> ImageResult<Option<Vec<u8>>> {
        match self {
            Decoder::Ico(rust_ico_decoder) => rust_ico_decoder.exif_metadata(),
            Decoder::Other(ohos_image_decoder) => ohos_image_decoder.exif_metadata(),
        }
    }

    fn xmp_metadata(&mut self) -> ImageResult<Option<Vec<u8>>> {
        match self {
            Decoder::Ico(rust_ico_decoder) => rust_ico_decoder.xmp_metadata(),
            Decoder::Other(ohos_image_decoder) => ohos_image_decoder.xmp_metadata(),
        }
    }

    fn iptc_metadata(&mut self) -> ImageResult<Option<Vec<u8>>> {
        match self {
            Decoder::Ico(rust_ico_decoder) => rust_ico_decoder.iptc_metadata(),
            Decoder::Other(ohos_image_decoder) => ohos_image_decoder.iptc_metadata(),
        }
    }
}

impl<'a> ImageRsAnimationDecoder<'a> for OhosImageDecoder<'a> {
    fn loop_count(&self) -> LoopCount {
        let mut loop_count_str = "GIFLoopCount".to_owned();
        let mut image_string = Image_String {
            data: loop_count_str.as_mut_ptr(),
            size: loop_count_str.len(),
        };

        let mut image_string_target = Image_String {
            data: ptr::null_mut(),
            size: 0,
        };

        let image_slice = unsafe {
            if OH_ImageSourceNative_GetImageProperty(
                self.image_source,
                &raw mut image_string,
                &raw mut image_string_target,
            ) != OhosImageResult::SUCCESS ||
                image_string_target.data.is_null()
            {
                log::info!("Could not decode loop count");
                return LoopCount::Finite(NonZeroU32::new(1).unwrap());
            }

            slice::from_raw_parts(image_string_target.data, image_string_target.size)
        };
        let string = String::from_utf8_lossy(image_slice);

        unsafe {
            libc::free(image_string_target.data as *mut libc::c_void);
        }
        if let Ok(loop_count) = string.parse::<u32>() {
            if loop_count == 0 {
                LoopCount::Infinite
            } else {
                LoopCount::Finite(NonZeroU32::new(loop_count).unwrap())
            }
        } else {
            LoopCount::Finite(NonZeroU32::new(1).unwrap())
        }
    }

    fn into_frames(self) -> Frames<'a> {
        unsafe {
            let (width, height) = self.dimensions();
            let mut frame_count = 0;
            if OH_ImageSourceNative_GetFrameCount(self.image_source, &mut frame_count) !=
                OhosImageResult::SUCCESS
            {
                log::error!("Could not get frame count");
            }
            let mut result_pixmap_vector = vec![ptr::null_mut(); frame_count as usize];
            let result_pixmap_ptr = result_pixmap_vector.as_mut_ptr();
            if OH_ImageSourceNative_CreatePixelmapList(
                self.image_source,
                self.decoding_option,
                result_pixmap_ptr,
                frame_count as usize,
            ) != OhosImageResult::SUCCESS
            {
                log::error!("Something wrong with creating pixmap list");
            }

            // Collect into native object that will free the allocation automatically if the vector drops
            let pixmap_vector = result_pixmap_vector
                .into_iter()
                .map(OHPixelmapNative)
                .collect();

            // find dealys
            let mut delay_time_list = vec![0; frame_count as usize];
            if OH_ImageSourceNative_GetDelayTimeList(
                self.image_source,
                delay_time_list.as_mut_ptr(),
                delay_time_list.len(),
            ) != OhosImageResult::SUCCESS
            {
                log::error!("Could not get delay times");
            }

            let frame_iterator = Box::new(OhosAnimationIterator {
                inner_vector: pixmap_vector,
                width,
                height,
                delay_time_list,
                count: 0,
            });

            Frames::new(frame_iterator)
        }
    }
}

impl<'a> ImageRsAnimationDecoder<'a> for Decoder<'a> {
    fn into_frames(self) -> Frames<'a> {
        match self {
            Decoder::Ico(rust_ico_decoder) => rust_ico_decoder.into_frames(),
            Decoder::Other(ohos_image_decoder) => ohos_image_decoder.into_frames(),
        }
    }

    fn loop_count(&self) -> LoopCount {
        match self {
            Decoder::Ico(rust_ico_decoder) => rust_ico_decoder.loop_count(),
            Decoder::Other(ohos_image_decoder) => ohos_image_decoder.loop_count(),
        }
    }
}

/// We will only write as much data as the pixmap is given.
/// SAFETY:
/// The caller is responsible for having the buffer be large enough.
unsafe fn write_pixmap_to_buffer(
    pixmap: *mut OH_PixelmapNative,
    buffer: &mut [u8],
) -> Result<(), ()> {
    unsafe {
        let mut byte_count: u32 = 0;
        if OH_PixelmapNative_GetByteCount(pixmap, &raw mut byte_count) != OhosImageResult::SUCCESS {
            log::error!("Could not get byte count");
            return Err(());
        }

        let mut buffer_size: usize = byte_count.try_into().map_err(|_| ())?;
        if buffer.len() < buffer_size {
            log::error!("Buffer not large enough");
            return Err(());
        }
        if OH_PixelmapNative_ReadPixels(pixmap, buffer.as_mut_ptr(), &raw mut buffer_size) !=
            OhosImageResult::SUCCESS
        {
            log::error!("Could not read pixels from pixmap");
            return Err(());
        }
    }
    Ok(())
}

/// Wrapper struct for the ptr.
/// We need to be careful to release all *mut OH_PixelmapNative that are not zero.
struct OHPixelmapNative(*mut OH_PixelmapNative);

impl Drop for OHPixelmapNative {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { OH_PixelmapNative_Release(self.0) };
        }
    }
}

struct OhosAnimationIterator {
    inner_vector: VecDeque<OHPixelmapNative>,
    width: u32,
    height: u32,
    delay_time_list: Vec<i32>,
    count: usize,
}

impl Iterator for OhosAnimationIterator {
    type Item = ImageResult<Frame>;

    fn next(&mut self) -> Option<Self::Item> {
        let next_frame = self.inner_vector.pop_front()?;

        let mut buffer = vec![0_u8; 4_usize * (self.width as usize * self.height as usize)];
        unsafe {
            if write_pixmap_to_buffer(next_frame.0, &mut buffer).is_err() {
                log::error!("Could not write pixmap buffer");
                return None;
            }
        };

        let Some(rgba_image) = RgbaImage::from_raw(self.width, self.height, buffer) else {
            log::error!("failed, aborting");
            return None;
        };

        let delay = image::Delay::from_numer_denom_ms(
            self.delay_time_list
                .get(self.count)
                .and_then(|delay_time| (*delay_time).try_into().ok())
                .unwrap_or(0),
            1,
        );
        let frame = Some(Ok(Frame::from_parts(rgba_image, 0, 0, delay)));
        self.count += 1;
        frame
    }
}

/// Default Image Codec for OpenHarmony.
#[derive(Default)]
pub struct OhosImageCodec;

impl ImageCodec for OhosImageCodec {
    fn decode_image(&self, buffer: &[u8]) -> Option<crate::DecodedRasterImage> {
        let decoder = Decoder::new(buffer).ok()?;

        let should_premultiply_alpha = decoder.should_premultiply_alpha();
        if decoder.is_animated() {
            crate::default_image_codec::decode_animated_image(decoder, should_premultiply_alpha)
        } else {
            crate::default_image_codec::decode_static_image(decoder, should_premultiply_alpha)
        }
    }
}
