/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::cell::Cell;
use std::sync::mpsc;

use dom_struct::dom_struct;
use js::context::JSContext;
use script_bindings::cformat;
use script_bindings::reflector::{Reflector, reflect_dom_object};
use servo_media::audio::audio_node::{AudioNodeMessage, AudioNodeType};
use servo_media::audio::dynamics_compressor_node::DynamicsCompressorNodeMessage;
use servo_media::audio::graph::NodeId;
use servo_media::audio::param::{ParamRate, ParamType, RampKind, UserAutomationEvent};

use crate::conversions::Convert;
use crate::dom::audio::baseaudiocontext::BaseAudioContext;
use crate::dom::bindings::codegen::Bindings::AudioParamBinding::{
    AudioParamMethods, AutomationRate,
};
use crate::dom::bindings::error::{Error, Fallible};
use crate::dom::bindings::num::Finite;
use crate::dom::bindings::root::{Dom, DomRoot};
use crate::dom::window::Window;

#[dom_struct]
pub(crate) struct AudioParam {
    reflector_: Reflector,
    context: Dom<BaseAudioContext>,
    #[no_trace]
    node: Option<NodeId>,
    #[no_trace]
    node_type: AudioNodeType,
    #[no_trace]
    param: ParamType,
    automation_rate: Cell<AutomationRate>,
    /// The last value reported by the rendering thread, returned if that thread has gone away.
    last_value: Cell<f32>,
    default_value: f32,
    min_value: f32,
    max_value: f32,
}

impl AudioParam {
    #[expect(clippy::too_many_arguments)]
    pub(crate) fn new_inherited(
        context: &BaseAudioContext,
        node: Option<NodeId>,
        node_type: AudioNodeType,
        param: ParamType,
        automation_rate: AutomationRate,
        default_value: f32,
        min_value: f32,
        max_value: f32,
    ) -> AudioParam {
        AudioParam {
            reflector_: Reflector::new(),
            context: Dom::from_ref(context),
            node,
            node_type,
            param,
            automation_rate: Cell::new(automation_rate),
            last_value: Cell::new(default_value),
            default_value,
            min_value,
            max_value,
        }
    }

    #[expect(clippy::too_many_arguments)]
    #[cfg_attr(crown, expect(crown::unrooted_must_root))]
    pub(crate) fn new(
        cx: &mut JSContext,
        window: &Window,
        context: &BaseAudioContext,
        node: Option<NodeId>,
        node_type: AudioNodeType,
        param: ParamType,
        automation_rate: AutomationRate,
        default_value: f32,
        min_value: f32,
        max_value: f32,
    ) -> DomRoot<AudioParam> {
        let audio_param = AudioParam::new_inherited(
            context,
            node,
            node_type,
            param,
            automation_rate,
            default_value,
            min_value,
            max_value,
        );
        // Update the value range
        audio_param.message_node(AudioNodeMessage::SetParamRange(
            audio_param.param,
            (min_value, max_value),
        ));
        reflect_dom_object(cx, Box::new(audio_param), window)
    }

    fn message_node(&self, message: AudioNodeMessage) {
        if let Some(node_id) = self.node {
            self.context
                .audio_context_impl()
                .lock()
                .unwrap()
                .message_node(node_id, message);
        }
    }

    /// <https://webaudio.github.io/web-audio-api/#dom-dynamicscompressornode-makeupgain>
    /// > If [[automatic makeup gain]] is true, this AudioParam cannot be modified;
    /// > an InvalidStateError MUST be thrown if its value attribute is set,
    /// > if any automation method, cancelScheduledValues(), or cancelAndHoldAtTime() is called on it,
    /// > or if an AudioNode is connected to it.
    pub(crate) fn check_automatic_makeup_gain(&self) -> Fallible<()> {
        if self.node_type == AudioNodeType::DynamicsCompressorNode &&
            self.param == ParamType::MakeupGain
        {
            let (tx, rx) = mpsc::channel();
            self.message_node(AudioNodeMessage::DynamicsCompressorNode(
                DynamicsCompressorNodeMessage::GetAutomaticMakeupGain(tx),
            ));
            if rx.recv().unwrap() {
                return Err(Error::InvalidState(Some(
                    "makeupGain cannot be modified if automatic makeup gain is true".into(),
                )));
            }
        }
        Ok(())
    }

    pub(crate) fn context(&self) -> &BaseAudioContext {
        &self.context
    }

    pub(crate) fn node_id(&self) -> Option<NodeId> {
        self.node
    }

    pub(crate) fn param_type(&self) -> ParamType {
        self.param
    }
}

impl AudioParamMethods<crate::DomTypeHolder> for AudioParam {
    /// <https://webaudio.github.io/web-audio-api/#dom-audioparam-automationrate>
    fn AutomationRate(&self) -> AutomationRate {
        self.automation_rate.get()
    }

    /// <https://webaudio.github.io/web-audio-api/#dom-audioparam-automationrate>
    fn SetAutomationRate(&self, automation_rate: AutomationRate) -> Fallible<()> {
        // > AudioBufferSourceNode
        // > The AudioParams playbackRate and detune MUST be "k-rate". An InvalidStateError must be
        // > thrown if the rate is changed to "a-rate".
        //
        // > DynamicsCompressorNode
        // > The AudioParams threshold, knee, ratio, attack, release, and makeupGain MUST be "k-rate".
        // > An InvalidStateError must be thrown if the rate is changed to "a-rate".
        if automation_rate == AutomationRate::A_rate &&
            ((self.node_type == AudioNodeType::AudioBufferSourceNode &&
                (self.param == ParamType::Detune || self.param == ParamType::PlaybackRate)) ||
                (self.node_type == AudioNodeType::DynamicsCompressorNode &&
                    (self.param == ParamType::Threshold ||
                        self.param == ParamType::Knee ||
                        self.param == ParamType::Ratio ||
                        self.param == ParamType::Attack ||
                        self.param == ParamType::Release ||
                        self.param == ParamType::MakeupGain)))
        {
            return Err(Error::InvalidState(Some(
                "This AudioParam must be \"k-rate\"".into(),
            )));
        }

        self.automation_rate.set(automation_rate);
        self.message_node(AudioNodeMessage::SetParamRate(
            self.param,
            automation_rate.convert(),
        ));

        Ok(())
    }

    /// <https://webaudio.github.io/web-audio-api/#dom-audioparam-value>
    fn Value(&self) -> Finite<f32> {
        if self.node.is_none() {
            return Finite::wrap(self.default_value);
        }
        let (tx, rx) = mpsc::channel();
        self.message_node(AudioNodeMessage::GetParamValue(self.param, tx));
        // The rendering thread is gone if the context was closed or the thread panicked.
        // Keep returning the last value it reported instead of panicking.
        if let Ok(value) = rx.recv() {
            self.last_value.set(value);
        }
        Finite::wrap(self.last_value.get())
    }

    /// <https://webaudio.github.io/web-audio-api/#dom-audioparam-value>
    fn SetValue(&self, value: Finite<f32>) -> Fallible<()> {
        self.check_automatic_makeup_gain()?;
        self.message_node(AudioNodeMessage::SetParam(
            self.param,
            UserAutomationEvent::SetValue(*value),
        ));
        Ok(())
    }

    /// <https://webaudio.github.io/web-audio-api/#dom-audioparam-defaultvalue>
    fn DefaultValue(&self) -> Finite<f32> {
        Finite::wrap(self.default_value)
    }

    /// <https://webaudio.github.io/web-audio-api/#dom-audioparam-minvalue>
    fn MinValue(&self) -> Finite<f32> {
        Finite::wrap(self.min_value)
    }

    /// <https://webaudio.github.io/web-audio-api/#dom-audioparam-maxvalue>
    fn MaxValue(&self) -> Finite<f32> {
        Finite::wrap(self.max_value)
    }

    /// <https://webaudio.github.io/web-audio-api/#dom-audioparam-setvalueattime>
    fn SetValueAtTime(
        &self,
        value: Finite<f32>,
        start_time: Finite<f64>,
    ) -> Fallible<DomRoot<AudioParam>> {
        self.check_automatic_makeup_gain()?;
        if *start_time < 0. {
            return Err(Error::Range(cformat!(
                "start time {} should not be negative",
                *start_time
            )));
        }
        self.message_node(AudioNodeMessage::SetParam(
            self.param,
            UserAutomationEvent::SetValueAtTime(*value, *start_time),
        ));
        Ok(DomRoot::from_ref(self))
    }

    /// <https://webaudio.github.io/web-audio-api/#dom-audioparam-linearramptovalueattime>
    fn LinearRampToValueAtTime(
        &self,
        value: Finite<f32>,
        end_time: Finite<f64>,
    ) -> Fallible<DomRoot<AudioParam>> {
        self.check_automatic_makeup_gain()?;
        if *end_time < 0. {
            return Err(Error::Range(cformat!(
                "end time {} should not be negative",
                *end_time
            )));
        }
        self.message_node(AudioNodeMessage::SetParam(
            self.param,
            UserAutomationEvent::RampToValueAtTime(RampKind::Linear, *value, *end_time),
        ));
        Ok(DomRoot::from_ref(self))
    }

    /// <https://webaudio.github.io/web-audio-api/#dom-audioparam-exponentialramptovalueattime>
    fn ExponentialRampToValueAtTime(
        &self,
        value: Finite<f32>,
        end_time: Finite<f64>,
    ) -> Fallible<DomRoot<AudioParam>> {
        self.check_automatic_makeup_gain()?;
        if *end_time < 0. {
            return Err(Error::Range(cformat!(
                "end time {} should not be negative",
                *end_time
            )));
        }
        if *value == 0. {
            return Err(Error::Range(cformat!(
                "target value {} should not be 0",
                *value
            )));
        }
        self.message_node(AudioNodeMessage::SetParam(
            self.param,
            UserAutomationEvent::RampToValueAtTime(RampKind::Exponential, *value, *end_time),
        ));
        Ok(DomRoot::from_ref(self))
    }

    /// <https://webaudio.github.io/web-audio-api/#dom-audioparam-settargetattime>
    fn SetTargetAtTime(
        &self,
        target: Finite<f32>,
        start_time: Finite<f64>,
        time_constant: Finite<f32>,
    ) -> Fallible<DomRoot<AudioParam>> {
        self.check_automatic_makeup_gain()?;
        if *start_time < 0. {
            return Err(Error::Range(cformat!(
                "start time {} should not be negative",
                *start_time
            )));
        }
        if *time_constant < 0. {
            return Err(Error::Range(cformat!(
                "time constant {} should not be negative",
                *time_constant
            )));
        }
        self.message_node(AudioNodeMessage::SetParam(
            self.param,
            UserAutomationEvent::SetTargetAtTime(*target, *start_time, (*time_constant).into()),
        ));
        Ok(DomRoot::from_ref(self))
    }

    /// <https://webaudio.github.io/web-audio-api/#dom-audioparam-setvaluecurveattime>
    fn SetValueCurveAtTime(
        &self,
        values: Vec<Finite<f32>>,
        start_time: Finite<f64>,
        end_time: Finite<f64>,
    ) -> Fallible<DomRoot<AudioParam>> {
        self.check_automatic_makeup_gain()?;
        if *start_time < 0. {
            return Err(Error::Range(cformat!(
                "start time {} should not be negative",
                *start_time
            )));
        }
        if values.len() < 2. as usize {
            return Err(Error::InvalidState(Some(
                "Values must contain at least 2 elements".into(),
            )));
        }

        if *end_time < 0. {
            return Err(Error::Range(cformat!(
                "end time {} should not be negative",
                *end_time
            )));
        }
        self.message_node(AudioNodeMessage::SetParam(
            self.param,
            UserAutomationEvent::SetValueCurveAtTime(
                values.into_iter().map(|v| *v).collect(),
                *start_time,
                *end_time,
            ),
        ));
        Ok(DomRoot::from_ref(self))
    }

    /// <https://webaudio.github.io/web-audio-api/#dom-audioparam-cancelscheduledvalues>
    fn CancelScheduledValues(&self, cancel_time: Finite<f64>) -> Fallible<DomRoot<AudioParam>> {
        self.check_automatic_makeup_gain()?;
        if *cancel_time < 0. {
            return Err(Error::Range(cformat!(
                "cancel time {} should not be negative",
                *cancel_time
            )));
        }
        self.message_node(AudioNodeMessage::SetParam(
            self.param,
            UserAutomationEvent::CancelScheduledValues(*cancel_time),
        ));
        Ok(DomRoot::from_ref(self))
    }

    /// <https://webaudio.github.io/web-audio-api/#dom-audioparam-cancelandholdattime>
    fn CancelAndHoldAtTime(&self, cancel_time: Finite<f64>) -> Fallible<DomRoot<AudioParam>> {
        self.check_automatic_makeup_gain()?;
        if *cancel_time < 0. {
            return Err(Error::Range(cformat!(
                "cancel time {} should not be negative",
                *cancel_time
            )));
        }
        self.message_node(AudioNodeMessage::SetParam(
            self.param,
            UserAutomationEvent::CancelAndHoldAtTime(*cancel_time),
        ));
        Ok(DomRoot::from_ref(self))
    }
}

// https://webaudio.github.io/web-audio-api/#enumdef-automationrate
impl Convert<ParamRate> for AutomationRate {
    fn convert(self) -> ParamRate {
        match self {
            AutomationRate::A_rate => ParamRate::ARate,
            AutomationRate::K_rate => ParamRate::KRate,
        }
    }
}
