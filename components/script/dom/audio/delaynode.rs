/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use dom_struct::dom_struct;
use js::context::JSContext;
use js::rust::HandleObject;
use script_bindings::codegen::GenericBindings::DelayNodeBinding::{DelayNodeMethods, DelayOptions};
use script_bindings::reflector::reflect_dom_object_with_proto;
use servo_media::audio::audio_node::{AudioNodeInit, AudioNodeType};
use servo_media::audio::delay_node::DelayNodeOptions;
use servo_media::audio::graph::NodeId;
use servo_media::audio::param::ParamType;

use crate::conversions::Convert;
use crate::dom::audio::audionode::AudioNodeOptionsHelper;
use crate::dom::audio::audioparam::AudioParam;
use crate::dom::audio::baseaudiocontext::BaseAudioContext;
use crate::dom::audionode::UnwrappedAudioNodeOptions;
use crate::dom::bindings::codegen::Bindings::AudioNodeBinding::{
    ChannelCountMode, ChannelInterpretation,
};
use crate::dom::bindings::codegen::Bindings::AudioParamBinding::AutomationRate;
use crate::dom::bindings::error::{Error, Fallible};
use crate::dom::bindings::root::{Dom, DomRoot};
use crate::dom::types::AudioNode;
use crate::dom::window::Window;

#[dom_struct]
pub(crate) struct DelayNode {
    source_node: AudioNode,
    /// <https://webaudio.github.io/web-audio-api/#dom-delaynode-delaytime>
    delay_time: Dom<AudioParam>,
}

impl DelayNode {
    fn new_inherited(
        node_id: Option<NodeId>,
        context: &BaseAudioContext,
        node_options: UnwrappedAudioNodeOptions,
        delay_time: &AudioParam,
    ) -> Self {
        DelayNode {
            source_node: AudioNode::new_inherited(node_id, context, node_options, 1, 1),
            delay_time: Dom::from_ref(delay_time),
        }
    }
}

impl DelayNodeMethods<crate::DomTypeHolder> for DelayNode {
    /// <https://webaudio.github.io/web-audio-api/#dom-delaynode-delaynode>
    fn Constructor(
        cx: &mut JSContext,
        window: &Window,
        proto: Option<HandleObject>,
        context: &BaseAudioContext,
        options: &DelayOptions,
    ) -> Fallible<DomRoot<DelayNode>> {
        let node_options =
            options
                .parent
                .unwrap_or(2, ChannelCountMode::Max, ChannelInterpretation::Speakers);

        if AudioNode::channel_count_check(node_options.count) {
            return Err(Error::NotSupported(Some(String::from(
                "Channel count not supported",
            ))));
        }

        let delay_time = *options.delayTime;
        let max_delay_time = *options.maxDelayTime;
        // <https://webaudio.github.io/web-audio-api/#dom-delayoptions-maxdelaytime>
        // Specifies the maximum delay time in seconds allowed for the delay line.
        // If specified, this value MUST be greater than zero and less than three minutes.
        if max_delay_time <= 0. || max_delay_time >= 180. {
            return Err(Error::NotSupported(Some(String::from(
                "maxDelayTime is not within 0 - 3 minutes",
            ))));
        }

        let audio_node_init = AudioNodeInit::DelayNode(options.convert());
        let node_id =
            AudioNode::generate_audio_node_id(cx, &node_options, audio_node_init, context);

        let delay_time = AudioParam::new(
            cx,
            window,
            context,
            node_id,
            AudioNodeType::OscillatorNode,
            ParamType::DelayTime,
            AutomationRate::A_rate,
            delay_time as f32,
            0.,
            max_delay_time as f32,
        );

        Ok(reflect_dom_object_with_proto(
            cx,
            Box::new(DelayNode::new_inherited(
                node_id,
                context,
                node_options,
                &delay_time,
            )),
            window,
            proto,
        ))
    }

    /// <https://webaudio.github.io/web-audio-api/#dom-delaynode-delaytime>
    fn DelayTime(&self) -> DomRoot<AudioParam> {
        DomRoot::from_ref(&self.delay_time)
    }
}

impl Convert<DelayNodeOptions> for DelayOptions {
    fn convert(self) -> DelayNodeOptions {
        DelayNodeOptions {
            max_delay_time: *self.maxDelayTime,
            delay_time: *self.delayTime,
        }
    }
}
