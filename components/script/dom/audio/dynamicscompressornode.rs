/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */
use std::sync::mpsc;

use dom_struct::dom_struct;
use js::context::JSContext;
use js::gc::HandleObject;
use script_bindings::codegen::GenericBindings::AudioNodeBinding::{
    ChannelCountMode, ChannelInterpretation,
};
use script_bindings::codegen::GenericBindings::AudioParamBinding::AutomationRate;
use script_bindings::codegen::GenericBindings::DynamicsCompressorNodeBinding::{
    DynamicsCompressorNodeMethods, DynamicsCompressorOptions, MakeupGainOptions,
};
use script_bindings::codegen::GenericUnionTypes::FloatOrMakeupGainOptions;
use script_bindings::num::Finite;
use script_bindings::reflector::reflect_dom_object_with_proto;
use servo_media::audio::audio_node::{AudioNodeInit, AudioNodeMessage, AudioNodeType};
use servo_media::audio::dynamics_compressor_node::{
    DynamicsCompressorNodeMessage, DynamicsCompressorNodeOptions,
    MakeupGainOptions as ServoMakeupGainOptions,
};
use servo_media::audio::graph::NodeId;
use servo_media::audio::param::ParamType;

use crate::conversions::Convert;
use crate::dom::audio::audioparam::AudioParam;
use crate::dom::audio::baseaudiocontext::BaseAudioContext;
use crate::dom::audionode::{AudioNode, AudioNodeOptionsHelper, UnwrappedAudioNodeOptions};
use crate::dom::bindings::error::{Error, Fallible};
use crate::dom::bindings::root::{Dom, DomRoot};
use crate::dom::window::Window;

#[dom_struct]
pub(crate) struct DynamicsCompressorNode {
    source_node: AudioNode,
    /// <https://webaudio.github.io/web-audio-api/#dom-dynamicscompressornode-threshold>
    threshold: Dom<AudioParam>,
    /// <https://webaudio.github.io/web-audio-api/#dom-dynamicscompressornode-knee>
    knee: Dom<AudioParam>,
    /// <https://webaudio.github.io/web-audio-api/#dom-dynamicscompressornode-ratio>
    ratio: Dom<AudioParam>,
    /// <https://webaudio.github.io/web-audio-api/#dom-dynamicscompressornode-attack>
    attack: Dom<AudioParam>,
    /// <https://webaudio.github.io/web-audio-api/#dom-dynamicscompressornode-makeupgain>
    makeup_gain: Dom<AudioParam>,
    /// <https://webaudio.github.io/web-audio-api/#dom-dynamicscompressornode-release>
    release: Dom<AudioParam>,
}

impl DynamicsCompressorNode {
    fn new_inherited(
        node_id: Option<NodeId>,
        context: &BaseAudioContext,
        node_options: UnwrappedAudioNodeOptions,
        audio_params: [&AudioParam; 6],
    ) -> Self {
        DynamicsCompressorNode {
            source_node: AudioNode::new_inherited(
                node_id,
                context,
                node_options,
                1, // inputs
                1, // outputs
            ),
            threshold: Dom::from_ref(audio_params[0]),
            knee: Dom::from_ref(audio_params[1]),
            ratio: Dom::from_ref(audio_params[2]),
            attack: Dom::from_ref(audio_params[3]),
            release: Dom::from_ref(audio_params[4]),
            makeup_gain: Dom::from_ref(audio_params[5]),
        }
    }
}

impl DynamicsCompressorNodeMethods<crate::DomTypeHolder> for DynamicsCompressorNode {
    fn Constructor(
        cx: &mut JSContext,
        window: &Window,
        proto: Option<HandleObject>,
        context: &BaseAudioContext,
        options: &DynamicsCompressorOptions,
    ) -> Fallible<DomRoot<DynamicsCompressorNode>> {
        let node_options = options.parent.unwrap_or(
            2,
            ChannelCountMode::Clamped_max,
            ChannelInterpretation::Speakers,
        );
        if AudioNode::channel_count_check(node_options.count) {
            return Err(Error::NotSupported(Some(String::from(
                "Channel count not supported",
            ))));
        }

        // <https://webaudio.github.io/web-audio-api/#audionode-channelcountmode-constraints>
        // > The channel count mode cannot be set to "max", and a NotSupportedError exception
        // > MUST be thrown for any attempt to set it to "max".
        if node_options.mode == ChannelCountMode::Max {
            return Err(Error::NotSupported(Some(
                "Channel count mode cannot be \"max\"".into(),
            )));
        }

        // <https://webaudio.github.io/web-audio-api/#audionode-channelcount-constraints>
        // > The channel count cannot be greater than two, and a NotSupportedError exception
        // > MUST be thrown for any attempt to change it to a value greater than two.
        if node_options.count > 2 {
            return Err(Error::NotSupported(Some(String::from(
                "Channel count greater than 2 is not supported",
            ))));
        }

        let options = options.convert();
        let audio_node_init = AudioNodeInit::DynamicsCompressorNode(options);
        let node_id =
            AudioNode::generate_audio_node_id(cx, &node_options, audio_node_init, context);

        // <https://webaudio.github.io/web-audio-api/#dom-dynamicscompressornode-threshold>
        let threshold = AudioParam::new(
            cx,
            window,
            context,
            node_id,
            AudioNodeType::DynamicsCompressorNode,
            ParamType::Threshold,
            AutomationRate::K_rate,
            -24.,
            -100.,
            0.,
        );
        // <https://webaudio.github.io/web-audio-api/#dom-dynamicscompressornode-knee>
        let knee = AudioParam::new(
            cx,
            window,
            context,
            node_id,
            AudioNodeType::DynamicsCompressorNode,
            ParamType::Knee,
            AutomationRate::K_rate,
            30.,
            0.,
            40.,
        );
        // <https://webaudio.github.io/web-audio-api/#dom-dynamicscompressornode-ratio>
        let ratio = AudioParam::new(
            cx,
            window,
            context,
            node_id,
            AudioNodeType::DynamicsCompressorNode,
            ParamType::Ratio,
            AutomationRate::K_rate,
            12.,
            1.,
            20.,
        );
        // <https://webaudio.github.io/web-audio-api/#dom-dynamicscompressornode-attack>
        let attack = AudioParam::new(
            cx,
            window,
            context,
            node_id,
            AudioNodeType::DynamicsCompressorNode,
            ParamType::Attack,
            AutomationRate::K_rate,
            0.003,
            0.,
            1.,
        );
        // <https://webaudio.github.io/web-audio-api/#dom-dynamicscompressornode-release>
        let release = AudioParam::new(
            cx,
            window,
            context,
            node_id,
            AudioNodeType::DynamicsCompressorNode,
            ParamType::Release,
            AutomationRate::K_rate,
            0.25,
            0.,
            1.,
        );
        // <https://webaudio.github.io/web-audio-api/#dom-dynamicscompressornode-makeupgain>
        let makeup_gain = AudioParam::new(
            cx,
            window,
            context,
            node_id,
            AudioNodeType::DynamicsCompressorNode,
            ParamType::MakeupGain,
            AutomationRate::K_rate,
            0.,
            f32::MIN,
            20. * f32::MAX.log10(),
        );

        Ok(reflect_dom_object_with_proto(
            cx,
            Box::new(DynamicsCompressorNode::new_inherited(
                node_id,
                context,
                node_options,
                [&threshold, &knee, &ratio, &attack, &release, &makeup_gain],
            )),
            window,
            proto,
        ))
    }

    /// <https://webaudio.github.io/web-audio-api/#dom-dynamicscompressornode-threshold>
    fn Threshold(&self) -> DomRoot<AudioParam> {
        DomRoot::from_ref(&self.threshold)
    }

    /// <https://webaudio.github.io/web-audio-api/#dom-dynamicscompressornode-knee>
    fn Knee(&self) -> DomRoot<AudioParam> {
        DomRoot::from_ref(&self.knee)
    }

    /// <https://webaudio.github.io/web-audio-api/#dom-dynamicscompressornode-ratio>
    fn Ratio(&self) -> DomRoot<AudioParam> {
        DomRoot::from_ref(&self.ratio)
    }

    /// <https://webaudio.github.io/web-audio-api/#dom-dynamicscompressornode-reduction>
    fn Reduction(&self) -> Finite<f32> {
        let (tx, rx) = mpsc::channel();
        self.source_node
            .message(AudioNodeMessage::DynamicsCompressorNode(
                DynamicsCompressorNodeMessage::GetReduction(tx),
            ));
        Finite::wrap(rx.recv().unwrap())
    }

    /// <https://webaudio.github.io/web-audio-api/#dom-dynamicscompressornode-attack>
    fn Attack(&self) -> DomRoot<AudioParam> {
        DomRoot::from_ref(&self.attack)
    }

    /// <https://webaudio.github.io/web-audio-api/#dom-dynamicscompressornode-makeupgain>
    fn MakeupGain(&self) -> DomRoot<AudioParam> {
        DomRoot::from_ref(&self.makeup_gain)
    }

    /// <https://webaudio.github.io/web-audio-api/#dom-dynamicscompressornode-release>
    fn Release(&self) -> DomRoot<AudioParam> {
        DomRoot::from_ref(&self.release)
    }
}

impl Convert<DynamicsCompressorNodeOptions> for &DynamicsCompressorOptions {
    fn convert(self) -> DynamicsCompressorNodeOptions {
        DynamicsCompressorNodeOptions {
            attack: *self.attack,
            knee: *self.knee,
            makeup_gain: match self.makeupGain {
                FloatOrMakeupGainOptions::Float(float) => ServoMakeupGainOptions::F32(*float),
                FloatOrMakeupGainOptions::MakeupGainOptions(options) => match options {
                    MakeupGainOptions::Automatic => ServoMakeupGainOptions::Automatic,
                },
            },
            ratio: *self.ratio,
            release: *self.release,
            threshold: *self.threshold,
        }
    }
}
