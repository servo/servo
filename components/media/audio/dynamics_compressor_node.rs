/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::any::Any;
use std::sync::mpsc::Sender;

use malloc_size_of_derive::MallocSizeOf;

use crate::audio_node::{AudioNodeEngine, AudioNodeType, BlockInfo, ChannelInfo};
use crate::block::{Chunk, FRAMES_PER_BLOCK_USIZE, Tick};
use crate::delay_node::{DelayNode, DelayNodeOptions};
use crate::param::{Param, ParamType};

// <https://webaudio.github.io/web-audio-api/#DynamicsCompressorOptions-processing>
// > const delay = new DelayNode(context, {delayTime: 0.006});
const DELAY_TIME: f64 = 0.006;

#[derive(Clone, Debug, MallocSizeOf)]
pub enum DynamicsCompressorNodeMessage {
    GetAutomaticMakeupGain(Sender<bool>),
    GetReduction(Sender<f32>),
}

#[derive(Copy, Clone, MallocSizeOf)]
pub enum MakeupGainOptions {
    Automatic,
    F32(f32),
}

#[derive(Copy, Clone, MallocSizeOf)]
pub struct DynamicsCompressorNodeOptions {
    pub attack: f32,
    pub knee: f32,
    pub makeup_gain: MakeupGainOptions,
    pub ratio: f32,
    pub release: f32,
    pub threshold: f32,
}

#[derive(AudioNodeCommon)]
pub(crate) struct DynamicsCompressorNode {
    channel_info: ChannelInfo,
    threshold: Param,
    knee: Param,
    ratio: Param,
    // <https://webaudio.github.io/web-audio-api/#dom-dynamicscompressornode-internal-reduction-slot>
    reduction: f32,
    attack: Param,
    makeup_gain: Param,
    // <https://webaudio.github.io/web-audio-api/#dom-dynamicscompressornode-automatic-makeup-gain-slot>
    automatic_makeup_gain: bool,
    release: Param,
    delay_node: DelayNode,
}

impl DynamicsCompressorNode {
    pub fn new(options: DynamicsCompressorNodeOptions, channel_info: ChannelInfo) -> Self {
        let makeup_gain = match options.makeup_gain {
            MakeupGainOptions::Automatic => Param::new_krate(0.),
            MakeupGainOptions::F32(makeup_gain) => Param::new_krate(makeup_gain),
        };
        let automatic_makeup_gain = matches!(options.makeup_gain, MakeupGainOptions::Automatic);
        let delay_node = DelayNode::new(
            DelayNodeOptions {
                max_delay_time: 1.,
                delay_time: DELAY_TIME,
            },
            channel_info,
        );
        DynamicsCompressorNode {
            channel_info,
            threshold: Param::new_krate(options.threshold),
            knee: Param::new_krate(options.knee),
            ratio: Param::new_krate(options.ratio),
            reduction: 0.,
            attack: Param::new_krate(options.attack),
            makeup_gain,
            automatic_makeup_gain,
            release: Param::new_krate(options.release),
            delay_node,
        }
    }

    pub fn update_parameters(&mut self, info: &BlockInfo, tick: Tick) -> bool {
        let (
            threshold_updated,
            knee_updated,
            ratio_updated,
            attack_updated,
            makeup_gain_updated,
            release_updated,
        ) = (
            self.threshold.update(info, tick),
            self.knee.update(info, tick),
            self.ratio.update(info, tick),
            self.attack.update(info, tick),
            if !self.automatic_makeup_gain {
                self.makeup_gain.update(info, tick)
            } else {
                false
            },
            self.release.update(info, tick),
        );
        threshold_updated ||
            knee_updated ||
            ratio_updated ||
            attack_updated ||
            makeup_gain_updated ||
            release_updated
    }

    fn handle_dynamics_compressor_message(
        &self,
        message: DynamicsCompressorNodeMessage,
        _sample_rate: f32,
    ) {
        match message {
            DynamicsCompressorNodeMessage::GetAutomaticMakeupGain(tx) => {
                let _ = tx.send(self.automatic_makeup_gain);
            },
            DynamicsCompressorNodeMessage::GetReduction(tx) => {
                let _ = tx.send(self.reduction);
            },
        }
    }
}

impl AudioNodeEngine for DynamicsCompressorNode {
    fn node_type(&self) -> AudioNodeType {
        AudioNodeType::DynamicsCompressorNode
    }

    // TODO: This is not doing any compression.
    // Due to lack of WPT tests for the DynamicsCompressorNode, this PR will be focused on
    // implementing the API.
    // The dynamic compression processing will be implemented in a subsequent PR,
    // with more robust testing included.
    fn process(&mut self, inputs: Chunk, info: &BlockInfo) -> Chunk {
        debug_assert!(inputs.len() == 1);

        // Parameters are constrained to be k-rate, so we only need to update at beginning of block.
        self.update_parameters(info, Tick(0));

        // Now process the signal with the internal delay node.
        let mut delay_output = self.delay_node.process(inputs, info);

        // TODO: Gain reduction per frame will be calculated based on Chromium implementation.
        // https://chromium.googlesource.com/chromium/src/+/HEAD/third_party/blink/renderer/platform/audio/dynamics_compressor.cc
        // See https://github.com/WebAudio/web-audio-api/issues/2670 for a discussion where the
        // Chromium implementation is considered the source of truth for web audio dynamic compression.
        let gain_reduction = Vec::with_capacity(FRAMES_PER_BLOCK_USIZE);

        // Now apply gain reduction to the output from the delay node.
        if delay_output.blocks[0].is_silence() {
            return delay_output;
        }

        {
            let mut iter = delay_output.blocks[0].iter();
            let mut gain_iter = gain_reduction.into_iter();

            while let Some(mut frame) = iter.next() {
                let gain = gain_iter.next().unwrap_or(1.);
                frame.mutate_with(|sample, _| *sample *= gain as f32);
            }
        }
        delay_output
    }

    fn get_param(&mut self, id: ParamType) -> &mut Param {
        match id {
            ParamType::Threshold => &mut self.threshold,
            ParamType::Knee => &mut self.knee,
            ParamType::Ratio => &mut self.ratio,
            ParamType::Attack => &mut self.attack,
            ParamType::MakeupGain => &mut self.makeup_gain,
            ParamType::Release => &mut self.release,
            _ => panic!("Unknown param {:?} for DynamicsCompressorNode", id),
        }
    }

    fn into_any(self: Box<Self>) -> Box<dyn Any> {
        self
    }

    make_message_handler!(
        DynamicsCompressorNode: handle_dynamics_compressor_message
    );
}
