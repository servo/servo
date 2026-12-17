/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::sync::{Arc, OnceLock};

use dom_struct::dom_struct;
use js::context::{JSContext, NoGC};
use js::rust::{CustomAutoRooterGuard, HandleObject};
use js::typedarray::{Float32Array, Uint8Array};
use script_bindings::cell::DomRefCell;
use script_bindings::reflector::reflect_dom_object_with_proto;
use servo_base::generic_channel::GenericCallback;
use servo_media::audio::analyser_node::AnalysisEngine;
use servo_media::audio::audio_node::AudioNodeInit;
use servo_media::audio::block::Block;
use servo_media::audio::graph::NodeId;

use crate::dom::audio::audionode::{AudioNode, AudioNodeOptionsHelper};
use crate::dom::audio::baseaudiocontext::BaseAudioContext;
use crate::dom::audionode::UnwrappedAudioNodeOptions;
use crate::dom::bindings::codegen::Bindings::AnalyserNodeBinding::{
    AnalyserNodeMethods, AnalyserOptions,
};
use crate::dom::bindings::codegen::Bindings::AudioNodeBinding::{
    ChannelCountMode, ChannelInterpretation,
};
use crate::dom::bindings::error::{Error, Fallible};
use crate::dom::bindings::num::Finite;
use crate::dom::bindings::refcounted::Trusted;
use crate::dom::bindings::root::DomRoot;
use crate::dom::window::Window;

#[dom_struct]
pub(crate) struct AnalyserNode {
    node: AudioNode,
    #[no_trace]
    engine: DomRefCell<AnalysisEngine>,
}

impl AnalyserNode {
    fn new_inherited(
        node_id: Option<NodeId>,
        context: &BaseAudioContext,
        node_options: UnwrappedAudioNodeOptions,
        engine: AnalysisEngine,
    ) -> AnalyserNode {
        AnalyserNode {
            node: AudioNode::new_inherited(
                node_id,
                context,
                node_options,
                1, // inputs
                1, // outputs
            ),
            engine: DomRefCell::new(engine),
        }
    }

    pub(crate) fn push_block(&self, block: Block) {
        self.engine.borrow_mut().push(block)
    }
}

impl AnalyserNodeMethods<crate::DomTypeHolder> for AnalyserNode {
    /// <https://webaudio.github.io/web-audio-api/#dom-analysernode-analysernode>
    fn Constructor(
        cx: &mut JSContext,
        window: &Window,
        proto: Option<HandleObject>,
        context: &BaseAudioContext,
        options: &AnalyserOptions,
    ) -> Fallible<DomRoot<AnalyserNode>> {
        let node_options =
            options
                .parent
                .unwrap_or(2, ChannelCountMode::Max, ChannelInterpretation::Speakers);
        if AudioNode::channel_count_check(node_options.count) {
            return Err(Error::NotSupported(Some(String::from(
                "Channel count not supported",
            ))));
        }

        if options.fftSize > 32768 ||
            options.fftSize < 32 ||
            (options.fftSize & (options.fftSize - 1) != 0)
        {
            return Err(Error::IndexSize(Some(
                "fftSize must be a power of two between 32 and 32768".into(),
            )));
        }

        if *options.maxDecibels <= *options.minDecibels {
            return Err(Error::IndexSize(Some(
                "maxDecibels must be greater than minDecibels".into(),
            )));
        }

        if *options.smoothingTimeConstant < 0. || *options.smoothingTimeConstant > 1. {
            return Err(Error::IndexSize(Some(
                "smoothingTimeConstant must be between 0 and 1".into(),
            )));
        }
        let callback_oncelock = Arc::new(OnceLock::new());
        let audio_node_init = AudioNodeInit::AnalyserNode(callback_oncelock.clone());
        let node_id =
            AudioNode::generate_audio_node_id(cx, &node_options, audio_node_init, context);

        let engine = AnalysisEngine::new(
            options.fftSize as usize,
            *options.smoothingTimeConstant,
            *options.minDecibels,
            *options.maxDecibels,
        );
        let node = reflect_dom_object_with_proto(
            cx,
            Box::new(AnalyserNode::new_inherited(
                node_id,
                context,
                node_options,
                engine,
            )),
            window,
            proto,
        );
        let task_source = window
            .as_global_scope()
            .task_manager()
            .dom_manipulation_task_source()
            .to_sendable();
        let this = Trusted::new(&*node);

        let callback = GenericCallback::new(move |block| {
            let this = this.clone();
            task_source.queue(task!(append_analysis_block: move || {
                let this = this.root();
                this.push_block(block.unwrap())
            }));
        })
        .unwrap();
        if callback_oncelock.set(callback).is_err() {
            log::error!("AnalyzerNode callback is already set. Not setting it again");
        }
        Ok(node)
    }

    /// <https://webaudio.github.io/web-audio-api/#dom-analysernode-getfloatfrequencydata>
    fn GetFloatFrequencyData(&self, no_gc: &NoGC, mut array: CustomAutoRooterGuard<Float32Array>) {
        // Invariant to maintain: No JS code that may touch the array should
        // run whilst we're writing to it
        let dest = array.as_mut_slice_safe(no_gc);
        self.engine
            .safe_borrow_mut(no_gc)
            .fill_frequency_data(dest.unwrap_or(&mut []));
    }

    /// <https://webaudio.github.io/web-audio-api/#dom-analysernode-getbytefrequencydata>
    fn GetByteFrequencyData(&self, no_gc: &NoGC, mut array: CustomAutoRooterGuard<Uint8Array>) {
        // Invariant to maintain: No JS code that may touch the array should
        // run whilst we're writing to it
        let dest = array.as_mut_slice_safe(no_gc);
        self.engine
            .safe_borrow_mut(no_gc)
            .fill_byte_frequency_data(dest.unwrap_or(&mut []));
    }

    /// <https://webaudio.github.io/web-audio-api/#dom-analysernode-getfloattimedomaindata>
    fn GetFloatTimeDomainData(&self, no_gc: &NoGC, mut array: CustomAutoRooterGuard<Float32Array>) {
        // Invariant to maintain: No JS code that may touch the array should
        // run whilst we're writing to it
        let dest = array.as_mut_slice_safe(no_gc);
        self.engine
            .borrow()
            .fill_time_domain_data(dest.unwrap_or(&mut []));
    }

    /// <https://webaudio.github.io/web-audio-api/#dom-analysernode-getbytetimedomaindata>
    fn GetByteTimeDomainData(&self, no_gc: &NoGC, mut array: CustomAutoRooterGuard<Uint8Array>) {
        // Invariant to maintain: No JS code that may touch the array should
        // run whilst we're writing to it
        let dest = array.as_mut_slice_safe(no_gc);
        self.engine
            .borrow()
            .fill_byte_time_domain_data(dest.unwrap_or(&mut []));
    }

    /// <https://webaudio.github.io/web-audio-api/#dom-analysernode-fftsize>
    fn SetFftSize(&self, no_gc: &NoGC, value: u32) -> Fallible<()> {
        if !(32..=32768).contains(&value) || (value & (value - 1) != 0) {
            return Err(Error::IndexSize(Some(
                "fftSize must be a power of two between 32 and 32768".into(),
            )));
        }
        self.engine
            .safe_borrow_mut(no_gc)
            .set_fft_size(value as usize);
        Ok(())
    }

    /// <https://webaudio.github.io/web-audio-api/#dom-analysernode-fftsize>
    fn FftSize(&self) -> u32 {
        self.engine.borrow().get_fft_size() as u32
    }

    /// <https://webaudio.github.io/web-audio-api/#dom-analysernode-frequencybincount>
    fn FrequencyBinCount(&self) -> u32 {
        self.FftSize() / 2
    }

    /// <https://webaudio.github.io/web-audio-api/#dom-analysernode-mindecibels>
    fn MinDecibels(&self) -> Finite<f64> {
        Finite::wrap(self.engine.borrow().get_min_decibels())
    }

    /// <https://webaudio.github.io/web-audio-api/#dom-analysernode-mindecibels>
    fn SetMinDecibels(&self, no_gc: &NoGC, value: Finite<f64>) -> Fallible<()> {
        if *value >= self.engine.borrow().get_max_decibels() {
            return Err(Error::IndexSize(Some(
                "minDecibels must be less than maxDecibels".into(),
            )));
        }
        self.engine.safe_borrow_mut(no_gc).set_min_decibels(*value);
        Ok(())
    }

    /// <https://webaudio.github.io/web-audio-api/#dom-analysernode-maxdecibels>
    fn MaxDecibels(&self) -> Finite<f64> {
        Finite::wrap(self.engine.borrow().get_max_decibels())
    }

    /// <https://webaudio.github.io/web-audio-api/#dom-analysernode-maxdecibels>
    fn SetMaxDecibels(&self, no_gc: &NoGC, value: Finite<f64>) -> Fallible<()> {
        if *value <= self.engine.borrow().get_min_decibels() {
            return Err(Error::IndexSize(Some(
                "maxDecibels must be greater than minDecibels".into(),
            )));
        }
        self.engine.safe_borrow_mut(no_gc).set_max_decibels(*value);
        Ok(())
    }

    /// <https://webaudio.github.io/web-audio-api/#dom-analysernode-smoothingtimeconstant>
    fn SmoothingTimeConstant(&self) -> Finite<f64> {
        Finite::wrap(self.engine.borrow().get_smoothing_constant())
    }

    /// <https://webaudio.github.io/web-audio-api/#dom-analysernode-smoothingtimeconstant>
    fn SetSmoothingTimeConstant(&self, no_gc: &NoGC, value: Finite<f64>) -> Fallible<()> {
        if *value < 0. || *value > 1. {
            return Err(Error::IndexSize(Some(
                "smoothingTimeConstant must be between 0 and 1".into(),
            )));
        }
        self.engine
            .safe_borrow_mut(no_gc)
            .set_smoothing_constant(*value);
        Ok(())
    }
}
