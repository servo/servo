/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::cell::Cell;

use dom_struct::dom_struct;
use js::context::JSContext;
use log::warn;
use script_bindings::codegen::InheritTypes::{
    AudioNodeTypeId, AudioScheduledSourceNodeTypeId, EventTargetTypeId,
};
use servo_media::audio::audio_node::{
    AudioNodeInit, AudioNodeMessage, ChannelCountMode as ServoMediaChannelCountMode, ChannelInfo,
    ChannelInterpretation as ServoMediaChannelInterpretation,
};
use servo_media::audio::graph::NodeId;

use crate::conversions::Convert;
use crate::dom::audio::audioparam::AudioParam;
use crate::dom::audio::baseaudiocontext::BaseAudioContext;
use crate::dom::bindings::codegen::Bindings::AudioNodeBinding::{
    AudioNodeMethods, AudioNodeOptions, ChannelCountMode, ChannelInterpretation,
};
use crate::dom::bindings::error::{Error, ErrorResult, Fallible};
use crate::dom::bindings::inheritance::Castable;
use crate::dom::bindings::reflector::DomGlobal;
use crate::dom::bindings::root::{Dom, DomRoot};
use crate::dom::console::Console;
use crate::dom::eventtarget::EventTarget;

// 32 is the minimum required by the spec for createBuffer() and the deprecated
// createScriptProcessor() and matches what is used by Blink and Gecko.
// The limit protects against large memory allocations.
pub(crate) const MAX_CHANNEL_COUNT: u32 = 32;

#[dom_struct]
pub(crate) struct AudioNode {
    eventtarget: EventTarget,
    #[no_trace]
    node_id: Option<NodeId>,
    context: Dom<BaseAudioContext>,
    number_of_inputs: u32,
    number_of_outputs: u32,
    channel_count: Cell<u32>,
    channel_count_mode: Cell<ChannelCountMode>,
    channel_interpretation: Cell<ChannelInterpretation>,
}

impl AudioNode {
    pub(crate) fn new_inherited(
        node_id: Option<NodeId>,
        context: &BaseAudioContext,
        options: UnwrappedAudioNodeOptions,
        number_of_inputs: u32,
        number_of_outputs: u32,
    ) -> AudioNode {
        AudioNode {
            eventtarget: EventTarget::new_inherited(),
            node_id,
            context: Dom::from_ref(context),
            number_of_inputs,
            number_of_outputs,
            channel_count: Cell::new(options.count),
            channel_count_mode: Cell::new(options.mode),
            channel_interpretation: Cell::new(options.interpretation),
        }
    }

    /// <https://webaudio.github.io/web-audio-api/#dom-audionode-channelcount>
    /// > If this value is set to zero or to a value greater than the implementation’s
    /// > maximum number of channels the implementation MUST throw a NotSupportedError exception.
    pub(crate) fn channel_count_check(count: u32) -> bool {
        count == 0 || count > MAX_CHANNEL_COUNT
    }

    pub(crate) fn generate_audio_node_id(
        cx: &mut JSContext,
        node_options: &UnwrappedAudioNodeOptions,
        audio_node_init: AudioNodeInit,
        context: &BaseAudioContext,
    ) -> Option<NodeId> {
        let ch = ChannelInfo {
            count: node_options.count as u8,
            mode: node_options.mode.convert(),
            interpretation: node_options.interpretation.convert(),
            context_channel_count: context.channel_count() as u8,
        };
        let node_id = context
            .audio_context_impl()
            .lock()
            .unwrap()
            .create_node(audio_node_init, ch);
        if node_id.is_none() {
            // Follow Chromuim and Gecko, we just warn and create an inert AudioNode.
            const MESSAGE: &str =
                "Failed to create an AudioNode backend. The constructed AudioNode will be inert.";
            warn!("{MESSAGE}");
            Console::internal_warn(cx, &context.global(), MESSAGE.to_string());
        }
        node_id
    }

    pub(crate) fn message(&self, message: AudioNodeMessage) {
        if let Some(node_id) = self.node_id {
            self.context
                .audio_context_impl()
                .lock()
                .unwrap()
                .message_node(node_id, message);
        }
    }

    pub(crate) fn node_id(&self) -> Option<NodeId> {
        self.node_id
    }
}

impl AudioNodeMethods<crate::DomTypeHolder> for AudioNode {
    /// <https://webaudio.github.io/web-audio-api/#dom-audionode-connect>
    fn Connect(
        &self,
        destination: &AudioNode,
        output: u32,
        input: u32,
    ) -> Fallible<DomRoot<AudioNode>> {
        if self.context != destination.context {
            return Err(Error::InvalidAccess(Some(
                "Destination node belongs to a different AudioContext".into(),
            )));
        }

        if output >= self.NumberOfOutputs() || input >= destination.NumberOfInputs() {
            return Err(Error::IndexSize(Some(
                "Output or input index is out of range".into(),
            )));
        }

        // servo-media takes care of ignoring duplicated connections.

        let Some(source_id) = self.node_id() else {
            return Ok(DomRoot::from_ref(destination));
        };
        let Some(dest_id) = destination.node_id() else {
            return Ok(DomRoot::from_ref(destination));
        };

        self.context
            .audio_context_impl()
            .lock()
            .unwrap()
            .connect_ports(source_id.output(output), dest_id.input(input));

        Ok(DomRoot::from_ref(destination))
    }

    /// <https://webaudio.github.io/web-audio-api/#dom-audionode-connect-destinationparam-output>
    fn Connect_(&self, dest: &AudioParam, output: u32) -> Fallible<()> {
        if self.context != dest.context() {
            return Err(Error::InvalidAccess(Some(
                "Destination AudioParam belongs to a different AudioContext".into(),
            )));
        }

        if output >= self.NumberOfOutputs() {
            return Err(Error::IndexSize(Some(
                "Output index is out of range".into(),
            )));
        }

        // servo-media takes care of ignoring duplicated connections.

        let Some(source_id) = self.node_id() else {
            return Ok(());
        };
        let Some(param_node) = dest.node_id() else {
            return Ok(());
        };

        dest.check_automatic_makeup_gain()?;

        self.context
            .audio_context_impl()
            .lock()
            .unwrap()
            .connect_ports(
                source_id.output(output),
                param_node.param(dest.param_type()),
            );

        Ok(())
    }

    /// <https://webaudio.github.io/web-audio-api/#dom-audionode-disconnect>
    fn Disconnect(&self) -> ErrorResult {
        if let Some(node_id) = self.node_id() {
            self.context
                .audio_context_impl()
                .lock()
                .unwrap()
                .disconnect_all_from(node_id);
        }
        Ok(())
    }

    /// <https://webaudio.github.io/web-audio-api/#dom-audionode-disconnect-output>
    fn Disconnect_(&self, out: u32) -> ErrorResult {
        if let Some(node_id) = self.node_id() {
            self.context
                .audio_context_impl()
                .lock()
                .unwrap()
                .disconnect_output(node_id.output(out));
        }
        Ok(())
    }

    /// <https://webaudio.github.io/web-audio-api/#dom-audionode-disconnect-destinationnode>
    fn Disconnect__(&self, to: &AudioNode) -> ErrorResult {
        if let (Some(from_node), Some(to_node)) = (self.node_id(), to.node_id()) {
            self.context
                .audio_context_impl()
                .lock()
                .unwrap()
                .disconnect_between(from_node, to_node);
        }
        Ok(())
    }

    /// <https://webaudio.github.io/web-audio-api/#dom-audionode-disconnect-destinationnode-output>
    fn Disconnect___(&self, to: &AudioNode, out: u32) -> ErrorResult {
        if let (Some(from_node), Some(to_node)) = (self.node_id(), to.node_id()) {
            self.context
                .audio_context_impl()
                .lock()
                .unwrap()
                .disconnect_output_between(from_node.output(out), to_node);
        }
        Ok(())
    }

    /// <https://webaudio.github.io/web-audio-api/#dom-audionode-disconnect-destinationnode-output-input>
    fn Disconnect____(&self, to: &AudioNode, out: u32, inp: u32) -> ErrorResult {
        if let (Some(from_node), Some(to_node)) = (self.node_id(), to.node_id()) {
            self.context
                .audio_context_impl()
                .lock()
                .unwrap()
                .disconnect_output_between_to(from_node.output(out), to_node.input(inp));
        }
        Ok(())
    }

    /// <https://webaudio.github.io/web-audio-api/#dom-audionode-disconnect>
    fn Disconnect_____(&self, param: &AudioParam) -> ErrorResult {
        if let (Some(from_node), Some(param_node)) = (self.node_id(), param.node_id()) {
            self.context
                .audio_context_impl()
                .lock()
                .unwrap()
                .disconnect_to(from_node, param_node.param(param.param_type()));
        }
        Ok(())
    }

    /// <https://webaudio.github.io/web-audio-api/#dom-audionode-disconnect>
    fn Disconnect______(&self, param: &AudioParam, out: u32) -> ErrorResult {
        if let (Some(from_node), Some(param_node)) = (self.node_id(), param.node_id()) {
            self.context
                .audio_context_impl()
                .lock()
                .unwrap()
                .disconnect_output_between_to(
                    from_node.output(out),
                    param_node.param(param.param_type()),
                );
        }
        Ok(())
    }

    /// <https://webaudio.github.io/web-audio-api/#dom-audionode-context>
    fn Context(&self) -> DomRoot<BaseAudioContext> {
        DomRoot::from_ref(&self.context)
    }

    /// <https://webaudio.github.io/web-audio-api/#dom-audionode-numberofinputs>
    fn NumberOfInputs(&self) -> u32 {
        self.number_of_inputs
    }

    /// <https://webaudio.github.io/web-audio-api/#dom-audionode-numberofoutputs>
    fn NumberOfOutputs(&self) -> u32 {
        self.number_of_outputs
    }

    /// <https://webaudio.github.io/web-audio-api/#dom-audionode-channelcount>
    fn ChannelCount(&self) -> u32 {
        self.channel_count.get()
    }

    /// <https://webaudio.github.io/web-audio-api/#dom-audionode-channelcount>
    fn SetChannelCount(&self, value: u32) -> ErrorResult {
        match self.upcast::<EventTarget>().type_id() {
            EventTargetTypeId::AudioNode(AudioNodeTypeId::AudioDestinationNode) => {
                if self.context.is_offline() {
                    return Err(Error::InvalidState(Some(
                        "Cannot change channel count".into(),
                    )));
                } else if !(1..=MAX_CHANNEL_COUNT).contains(&value) {
                    return Err(Error::IndexSize(Some(
                        "Channel count is out of range".into(),
                    )));
                }
            },
            EventTargetTypeId::AudioNode(AudioNodeTypeId::PannerNode) if value > 2 => {
                return Err(Error::NotSupported(Some(
                    "PannerNode channel count cannot be greater than 2".into(),
                )));
            },
            EventTargetTypeId::AudioNode(AudioNodeTypeId::AudioScheduledSourceNode(
                AudioScheduledSourceNodeTypeId::StereoPannerNode,
            )) if value > 2 => {
                return Err(Error::NotSupported(Some(
                    "StereoPannerNode channel count cannot be greater than 2".into(),
                )));
            },
            EventTargetTypeId::AudioNode(AudioNodeTypeId::ChannelMergerNode) => {
                return Err(Error::InvalidState(Some(
                    "Cannot change channel count of a ChannelMergerNode".into(),
                )));
            },
            EventTargetTypeId::AudioNode(AudioNodeTypeId::ChannelSplitterNode) => {
                return Err(Error::InvalidState(Some(
                    "Cannot change channel count of a ChannelSplitterNode".into(),
                )));
            },
            // XXX We do not support any of the other AudioNodes with
            // constraints yet. Add more cases here as we add support
            // for new AudioNodes.
            _ => (),
        };

        if value == 0 || value > MAX_CHANNEL_COUNT {
            return Err(Error::NotSupported(Some(
                "Channel count is out of range".into(),
            )));
        }

        self.channel_count.set(value);
        self.message(AudioNodeMessage::SetChannelCount(value as u8));
        Ok(())
    }

    /// <https://webaudio.github.io/web-audio-api/#dom-audionode-channelcountmode>
    fn ChannelCountMode(&self) -> ChannelCountMode {
        self.channel_count_mode.get()
    }

    /// <https://webaudio.github.io/web-audio-api/#dom-audionode-channelcountmode>
    fn SetChannelCountMode(&self, value: ChannelCountMode) -> ErrorResult {
        // Channel count mode has no effect for nodes with no inputs.
        if self.number_of_inputs == 0 {
            return Ok(());
        }

        match self.upcast::<EventTarget>().type_id() {
            EventTargetTypeId::AudioNode(AudioNodeTypeId::AudioDestinationNode)
                if self.context.is_offline() =>
            {
                return Err(Error::InvalidState(Some(
                    "Cannot change channel count mode".into(),
                )));
            },
            EventTargetTypeId::AudioNode(AudioNodeTypeId::PannerNode)
                if value == ChannelCountMode::Max =>
            {
                return Err(Error::NotSupported(Some(
                    "PannerNode channel count mode cannot be \"max\"".into(),
                )));
            },
            EventTargetTypeId::AudioNode(AudioNodeTypeId::AudioScheduledSourceNode(
                AudioScheduledSourceNodeTypeId::StereoPannerNode,
            )) if value == ChannelCountMode::Max => {
                return Err(Error::NotSupported(Some(
                    "StereoPannerNode channel count mode cannot be \"max\"".into(),
                )));
            },
            EventTargetTypeId::AudioNode(AudioNodeTypeId::ChannelMergerNode) => {
                return Err(Error::InvalidState(Some(
                    "Cannot change channel count mode of a ChannelMergerNode".into(),
                )));
            },
            EventTargetTypeId::AudioNode(AudioNodeTypeId::ChannelSplitterNode) => {
                return Err(Error::InvalidState(Some(
                    "Cannot change channel count mode of a ChannelSplitterNode".into(),
                )));
            },
            // XXX We do not support any of the other AudioNodes with
            // constraints yet. Add more cases here as we add support
            // for new AudioNodes.
            _ => (),
        };

        self.channel_count_mode.set(value);
        self.message(AudioNodeMessage::SetChannelMode(value.convert()));
        Ok(())
    }

    /// <https://webaudio.github.io/web-audio-api/#dom-audionode-channelinterpretation>
    fn ChannelInterpretation(&self) -> ChannelInterpretation {
        self.channel_interpretation.get()
    }

    /// <https://webaudio.github.io/web-audio-api/#dom-audionode-channelinterpretation>
    fn SetChannelInterpretation(&self, value: ChannelInterpretation) -> ErrorResult {
        // Channel interpretation mode has no effect for nodes with no inputs.
        if self.number_of_inputs == 0 {
            return Ok(());
        }

        if let EventTargetTypeId::AudioNode(AudioNodeTypeId::ChannelSplitterNode) =
            self.upcast::<EventTarget>().type_id()
        {
            return Err(Error::InvalidState(Some(
                "Cannot change channel interpretation of a ChannelSplitterNode".into(),
            )));
        };

        self.channel_interpretation.set(value);
        self.message(AudioNodeMessage::SetChannelInterpretation(value.convert()));
        Ok(())
    }
}

impl Convert<ServoMediaChannelCountMode> for ChannelCountMode {
    fn convert(self) -> ServoMediaChannelCountMode {
        match self {
            ChannelCountMode::Max => ServoMediaChannelCountMode::Max,
            ChannelCountMode::Clamped_max => ServoMediaChannelCountMode::ClampedMax,
            ChannelCountMode::Explicit => ServoMediaChannelCountMode::Explicit,
        }
    }
}

impl Convert<ServoMediaChannelInterpretation> for ChannelInterpretation {
    fn convert(self) -> ServoMediaChannelInterpretation {
        match self {
            ChannelInterpretation::Discrete => ServoMediaChannelInterpretation::Discrete,
            ChannelInterpretation::Speakers => ServoMediaChannelInterpretation::Speakers,
        }
    }
}

pub(crate) trait AudioNodeOptionsHelper {
    fn unwrap_or(
        &self,
        count: u32,
        mode: ChannelCountMode,
        interpretation: ChannelInterpretation,
    ) -> UnwrappedAudioNodeOptions;
}

impl AudioNodeOptionsHelper for AudioNodeOptions {
    fn unwrap_or(
        &self,
        count: u32,
        mode: ChannelCountMode,
        interpretation: ChannelInterpretation,
    ) -> UnwrappedAudioNodeOptions {
        UnwrappedAudioNodeOptions {
            count: self.channelCount.unwrap_or(count),
            mode: self.channelCountMode.unwrap_or(mode),
            interpretation: self.channelInterpretation.unwrap_or(interpretation),
        }
    }
}

/// Each node has a set of defaults, so this lets us work with them
/// easily without having to deal with the Options
pub(crate) struct UnwrappedAudioNodeOptions {
    pub(crate) count: u32,
    pub(crate) mode: ChannelCountMode,
    pub(crate) interpretation: ChannelInterpretation,
}

impl Default for UnwrappedAudioNodeOptions {
    fn default() -> Self {
        UnwrappedAudioNodeOptions {
            count: 2,
            mode: ChannelCountMode::Max,
            interpretation: ChannelInterpretation::Speakers,
        }
    }
}
