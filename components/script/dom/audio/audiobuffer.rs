/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::cmp::min;
use std::sync::Arc;

use dom_struct::dom_struct;
use js::context::{JSContext, NoGC};
use js::rust::{CustomAutoRooterGuard, HandleObject};
use js::typedarray::{Float32, Float32Array, HeapFloat32Array};
use script_bindings::cell::DomRefCell;
use script_bindings::reflector::{Reflector, reflect_dom_object_with_proto};
use script_bindings::trace::RootedTraceableBox;
use servo_media::audio::buffer_source_node::AudioBuffer as ServoMediaAudioBuffer;

use crate::dom::audio::audionode::MAX_CHANNEL_COUNT;
use crate::dom::bindings::buffer_source::HeapBufferSource;
use crate::dom::bindings::codegen::Bindings::AudioBufferBinding::{
    AudioBufferMethods, AudioBufferOptions,
};
use crate::dom::bindings::error::{Error, Fallible};
use crate::dom::bindings::num::Finite;
use crate::dom::bindings::root::DomRoot;
use crate::dom::window::Window;
use crate::realms::enter_auto_realm;

// Spec mandates at least [8000, 96000], we use [8000, 192000] to match Firefox
// https://webaudio.github.io/web-audio-api/#dom-baseaudiocontext-createbuffer
pub(crate) const MIN_SAMPLE_RATE: f32 = 8000.;
pub(crate) const MAX_SAMPLE_RATE: f32 = 192000.;

/// The AudioBuffer keeps its data either in js_channels
/// or in shared_channels if js_channels buffers are detached.
///
/// js_channels buffers are (re)attached right before calling GetChannelData
/// and remain attached until its contents are needed by some other API
/// implementation. Follow <https://webaudio.github.io/web-audio-api/#acquire-the-content>
/// to know in which situations js_channels buffers must be detached.
///
#[dom_struct]
pub(crate) struct AudioBuffer {
    reflector_: Reflector,
    /// Float32Arrays returned by calls to GetChannelData.
    #[ignore_malloc_size_of = "mozjs"]
    js_channels: DomRefCell<Vec<HeapBufferSource<Float32>>>,
    /// Aggregates the data from js_channels.
    /// This is `Some<T>` iff the buffers in js_channels are detached.
    #[no_trace]
    #[conditional_malloc_size_of]
    shared_channels: DomRefCell<Option<Arc<ServoMediaAudioBuffer>>>,
    /// <https://webaudio.github.io/web-audio-api/#dom-audiobuffer-samplerate>
    sample_rate: f32,
    /// <https://webaudio.github.io/web-audio-api/#dom-audiobuffer-length>
    length: u32,
    /// <https://webaudio.github.io/web-audio-api/#dom-audiobuffer-duration>
    duration: f64,
    /// <https://webaudio.github.io/web-audio-api/#dom-audiobuffer-numberofchannels>
    number_of_channels: u32,
}

impl AudioBuffer {
    #[cfg_attr(crown, expect(crown::unrooted_must_root))]
    pub(crate) fn new_inherited(
        number_of_channels: u32,
        length: u32,
        sample_rate: f32,
    ) -> AudioBuffer {
        let vec = (0..number_of_channels)
            .map(|_| HeapBufferSource::default())
            .collect();
        AudioBuffer {
            reflector_: Reflector::new(),
            js_channels: DomRefCell::new(vec),
            shared_channels: DomRefCell::new(None),
            sample_rate,
            length,
            duration: length as f64 / sample_rate as f64,
            number_of_channels,
        }
    }

    pub(crate) fn new(
        cx: &mut JSContext,
        global: &Window,
        number_of_channels: u32,
        length: u32,
        sample_rate: f32,
        initial_data: Option<&[Vec<f32>]>,
    ) -> DomRoot<AudioBuffer> {
        Self::new_with_proto(
            cx,
            global,
            None,
            number_of_channels,
            length,
            sample_rate,
            initial_data,
        )
    }

    /// Initialize a buffer by taking ownership of already rendered channel data.
    #[cfg_attr(crown, expect(crown::unrooted_must_root))]
    pub(crate) fn new_with_channel_data(
        cx: &mut JSContext,
        global: &Window,
        length: u32,
        sample_rate: f32,
        channels: Vec<Vec<f32>>,
    ) -> DomRoot<AudioBuffer> {
        let buffer = AudioBuffer::new_inherited(channels.len() as u32, length, sample_rate);
        let buffer = reflect_dom_object_with_proto(cx, Box::new(buffer), global, None);
        *buffer.shared_channels.safe_borrow_mut(cx.no_gc()) = Some(Arc::new(
            ServoMediaAudioBuffer::from_buffers(channels, sample_rate),
        ));
        buffer
    }

    #[cfg_attr(crown, expect(crown::unrooted_must_root))]
    fn new_with_proto(
        cx: &mut JSContext,
        global: &Window,
        proto: Option<HandleObject>,
        number_of_channels: u32,
        length: u32,
        sample_rate: f32,
        initial_data: Option<&[Vec<f32>]>,
    ) -> DomRoot<AudioBuffer> {
        let buffer = AudioBuffer::new_inherited(number_of_channels, length, sample_rate);
        let buffer = reflect_dom_object_with_proto(cx, Box::new(buffer), global, proto);
        buffer.set_initial_data(cx.no_gc(), initial_data);
        buffer
    }

    // Initialize the underlying channels data with initial data provided by
    // the user or silence otherwise.
    fn set_initial_data(&self, no_gc: &NoGC, initial_data: Option<&[Vec<f32>]>) {
        let mut channels = ServoMediaAudioBuffer::new(
            self.number_of_channels as u8,
            self.length as usize,
            self.sample_rate,
        );
        for channel in 0..self.number_of_channels {
            channels.buffers[channel as usize] = match initial_data {
                Some(data) => data[channel as usize].clone(),
                None => vec![0.; self.length as usize],
            };
        }
        *self.shared_channels.safe_borrow_mut(no_gc) = Some(Arc::new(channels));
    }

    fn restore_js_channel_data(&self, cx: &mut JSContext) -> bool {
        let mut realm = enter_auto_realm(cx, self);
        let cx = &mut realm.current_realm();
        for (i, channel) in self.js_channels.borrow().iter().enumerate() {
            if channel.is_initialized() {
                // Already have data in JS array.
                continue;
            }

            if let Some(ref shared_channels) = *self.shared_channels.borrow() {
                // Step 4. of
                // https://webaudio.github.io/web-audio-api/#acquire-the-content
                // "Attach ArrayBuffers containing copies of the data to the AudioBuffer,
                // to be returned by the next call to getChannelData()".
                if channel.set_data(cx, &shared_channels.buffers[i]).is_err() {
                    return false;
                }
            }
        }

        *self.shared_channels.safe_borrow_mut(cx.no_gc()) = None;

        true
    }

    /// <https://webaudio.github.io/web-audio-api/#acquire-the-content>
    fn acquire_contents(&self, cx: &mut JSContext) -> Option<ServoMediaAudioBuffer> {
        let mut result = ServoMediaAudioBuffer::new(
            self.number_of_channels as u8,
            self.length as usize,
            self.sample_rate,
        );
        for (i, channel) in self.js_channels.borrow().iter().enumerate() {
            // Step 1.
            if !channel.is_initialized() {
                return None;
            }

            // <https://webaudio.github.io/web-audio-api/#acquire-the-content>
            // > If any of the AudioBuffer’s ArrayBuffers are detached, return true,
            // > abort these steps, and return a zero-length channel data buffer to the invoker.
            if channel.is_detached_buffer(cx) {
                return Some(ServoMediaAudioBuffer::new(
                    self.number_of_channels as u8,
                    0,
                    self.sample_rate,
                ));
            }
            // Step 3.
            result.buffers[i] = channel.acquire_data(cx).ok()?;
        }

        Some(result)
    }

    pub(crate) fn get_channels(&self, cx: &mut JSContext) -> Option<Arc<ServoMediaAudioBuffer>> {
        if self.shared_channels.borrow().is_none() {
            let channels = self.acquire_contents(cx).map(Arc::new);
            if channels.is_some() {
                *self.shared_channels.safe_borrow_mut(cx.no_gc()) = channels;
            }
        }
        self.shared_channels.borrow().clone()
    }
}

impl AudioBufferMethods<crate::DomTypeHolder> for AudioBuffer {
    /// <https://webaudio.github.io/web-audio-api/#dom-audiobuffer-audiobuffer>
    fn Constructor(
        cx: &mut JSContext,
        window: &Window,
        proto: Option<HandleObject>,
        options: &AudioBufferOptions,
    ) -> Fallible<DomRoot<AudioBuffer>> {
        if options.length == 0 ||
            options.numberOfChannels == 0 ||
            options.numberOfChannels > MAX_CHANNEL_COUNT ||
            *options.sampleRate < MIN_SAMPLE_RATE ||
            *options.sampleRate > MAX_SAMPLE_RATE
        {
            return Err(Error::NotSupported(Some(
                "Invalid number of channels, length or sample rate".into(),
            )));
        }
        Ok(AudioBuffer::new_with_proto(
            cx,
            window,
            proto,
            options.numberOfChannels,
            options.length,
            *options.sampleRate,
            None,
        ))
    }

    /// <https://webaudio.github.io/web-audio-api/#dom-audiobuffer-samplerate>
    fn SampleRate(&self) -> Finite<f32> {
        Finite::wrap(self.sample_rate)
    }

    /// <https://webaudio.github.io/web-audio-api/#dom-audiobuffer-length>
    fn Length(&self) -> u32 {
        self.length
    }

    /// <https://webaudio.github.io/web-audio-api/#dom-audiobuffer-duration>
    fn Duration(&self) -> Finite<f64> {
        Finite::wrap(self.duration)
    }

    /// <https://webaudio.github.io/web-audio-api/#dom-audiobuffer-numberofchannels>
    fn NumberOfChannels(&self) -> u32 {
        self.number_of_channels
    }

    /// <https://webaudio.github.io/web-audio-api/#dom-audiobuffer-getchanneldata>
    fn GetChannelData(
        &self,
        cx: &mut JSContext,
        channel: u32,
    ) -> Fallible<RootedTraceableBox<HeapFloat32Array>> {
        if channel >= self.number_of_channels {
            return Err(Error::IndexSize(Some(
                "Channel index is out of range".into(),
            )));
        }

        if !self.restore_js_channel_data(cx) {
            return Err(Error::JSFailed);
        }

        self.js_channels.borrow()[channel as usize]
            .get_typed_array()
            .map_err(|_| Error::JSFailed)
    }

    /// <https://webaudio.github.io/web-audio-api/#dom-audiobuffer-copyfromchannel>
    fn CopyFromChannel(
        &self,
        cx: &mut JSContext,
        mut destination: CustomAutoRooterGuard<Float32Array>,
        channel_number: u32,
        start_in_channel: u32,
    ) -> Fallible<()> {
        if destination.is_shared() {
            return Err(Error::Type(c"Cannot copy to shared buffer".to_owned()));
        }

        // > If channelNumber is greater than or equal to numberOfChannels, an IndexSizeError MUST
        // > be thrown.
        if channel_number >= self.number_of_channels {
            return Err(Error::IndexSize(Some(
                "Channel number is out of range".into(),
            )));
        }

        // > Let buffer be the AudioBuffer with Nb frames, let Nf be the number of elements in the
        // > destination array, and k be the value of bufferOffset. Then the number of frames copied
        // > from buffer to destination is max(0, min(Nb - k, Nf)).
        let count = min(
            self.length.saturating_sub(start_in_channel),
            destination.len() as u32,
        ) as usize;
        if count == 0 {
            return Ok(());
        }

        let channel_number = channel_number as usize;
        let offset = start_in_channel as usize;
        let mut dest = vec![0.0_f32; count];

        // We either copy form js_channels or shared_channels.
        let js_channel = &self.js_channels.borrow()[channel_number];
        if js_channel.is_initialized() {
            if js_channel
                .copy_data_to(cx, &mut dest, offset, offset + count)
                .is_err()
            {
                return Err(Error::IndexSize(Some("Failed to copy channel data".into())));
            }
        } else if let Some(ref shared_channels) = *self.shared_channels.borrow() &&
            let Some(shared_channel) = shared_channels.buffers.get(channel_number)
        {
            dest.copy_from_slice(&shared_channel.as_slice()[offset..offset + count]);
        }

        destination.update(&dest);

        Ok(())
    }

    /// <https://webaudio.github.io/web-audio-api/#dom-audiobuffer-copytochannel>
    fn CopyToChannel(
        &self,
        cx: &mut JSContext,
        source: CustomAutoRooterGuard<Float32Array>,
        channel_number: u32,
        start_in_channel: u32,
    ) -> Fallible<()> {
        if source.is_shared() {
            return Err(Error::Type(c"Cannot copy from shared buffer".to_owned()));
        }

        // > If channelNumber is greater than or equal to numberOfChannels, an IndexSizeError MUST
        // > be thrown.
        if channel_number >= self.number_of_channels {
            return Err(Error::IndexSize(Some(
                "Channel number is out of range".into(),
            )));
        }

        // > Let buffer be the AudioBuffer with Nb frames, let Nf be the number of elements in the
        // > source array, and k be the value of bufferOffset. Then the number of frames copied
        // > from source to the buffer is max(0, min(Nb - k, Nf)).
        let count = min(
            self.length.saturating_sub(start_in_channel),
            source.len() as u32,
        ) as usize;
        if count == 0 {
            return Ok(());
        }

        if !self.restore_js_channel_data(cx) {
            return Err(Error::JSFailed);
        }

        let js_channel = &self.js_channels.borrow()[channel_number as usize];
        if !js_channel.is_initialized() {
            // The array buffer was detached.
            return Err(Error::IndexSize(Some(
                "Channel data buffer is detached".into(),
            )));
        }

        js_channel
            .copy_data_from(cx, source, start_in_channel as usize, count)
            .map_err(|_| Error::IndexSize(Some("Failed to copy channel data".into())))
    }
}
