/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::cell::Cell;

use dom_struct::dom_struct;
use js::context::JSContext;
use js::rust::HandleObject;
use script_bindings::reflector::reflect_dom_object_with_proto;
use servo_media::audio::audio_node::{AudioNodeInit, AudioNodeMessage, AudioNodeType};
use servo_media::audio::graph::NodeId;
use servo_media::audio::panner_node::{
    DistanceModel, PannerNodeMessage, PannerNodeOptions, PanningModel,
};
use servo_media::audio::param::{ParamDir, ParamType};

use crate::conversions::Convert;
use crate::dom::audio::audionode::{AudioNode, AudioNodeOptionsHelper};
use crate::dom::audio::audioparam::AudioParam;
use crate::dom::audio::baseaudiocontext::BaseAudioContext;
use crate::dom::audionode::UnwrappedAudioNodeOptions;
use crate::dom::bindings::codegen::Bindings::AudioNodeBinding::{
    ChannelCountMode, ChannelInterpretation,
};
use crate::dom::bindings::codegen::Bindings::AudioParamBinding::{
    AudioParamMethods, AutomationRate,
};
use crate::dom::bindings::codegen::Bindings::PannerNodeBinding::{
    DistanceModelType, PannerNodeMethods, PannerOptions, PanningModelType,
};
use crate::dom::bindings::error::{Error, Fallible};
use crate::dom::bindings::inheritance::Castable;
use crate::dom::bindings::num::Finite;
use crate::dom::bindings::root::{Dom, DomRoot};
use crate::dom::window::Window;

#[dom_struct]
pub(crate) struct PannerNode {
    node: AudioNode,
    position_x: Dom<AudioParam>,
    position_y: Dom<AudioParam>,
    position_z: Dom<AudioParam>,
    orientation_x: Dom<AudioParam>,
    orientation_y: Dom<AudioParam>,
    orientation_z: Dom<AudioParam>,
    #[no_trace]
    panning_model: Cell<PanningModel>,
    #[no_trace]
    distance_model: Cell<DistanceModel>,
    ref_distance: Cell<f64>,
    max_distance: Cell<f64>,
    rolloff_factor: Cell<f64>,
    cone_inner_angle: Cell<f64>,
    cone_outer_angle: Cell<f64>,
    cone_outer_gain: Cell<f64>,
}

impl PannerNode {
    fn new_inherited(
        node_id: Option<NodeId>,
        context: &BaseAudioContext,
        node_options: UnwrappedAudioNodeOptions,
        audio_params: [&AudioParam; 6],
        options: PannerNodeOptions,
    ) -> Self {
        PannerNode {
            node: AudioNode::new_inherited(
                node_id,
                context,
                node_options,
                1, // inputs
                1, // outputs
            ),
            position_x: Dom::from_ref(audio_params[0]),
            position_y: Dom::from_ref(audio_params[1]),
            position_z: Dom::from_ref(audio_params[2]),
            orientation_x: Dom::from_ref(audio_params[3]),
            orientation_y: Dom::from_ref(audio_params[4]),
            orientation_z: Dom::from_ref(audio_params[5]),
            panning_model: Cell::new(options.panning_model),
            distance_model: Cell::new(options.distance_model),
            ref_distance: Cell::new(options.ref_distance),
            max_distance: Cell::new(options.max_distance),
            rolloff_factor: Cell::new(options.rolloff_factor),
            cone_inner_angle: Cell::new(options.cone_inner_angle),
            cone_outer_angle: Cell::new(options.cone_outer_angle),
            cone_outer_gain: Cell::new(options.cone_outer_gain),
        }
    }
}

impl PannerNodeMethods<crate::DomTypeHolder> for PannerNode {
    /// <https://webaudio.github.io/web-audio-api/#dom-pannernode-pannernode>
    fn Constructor(
        cx: &mut JSContext,
        window: &Window,
        proto: Option<HandleObject>,
        context: &BaseAudioContext,
        options: &PannerOptions,
    ) -> Fallible<DomRoot<PannerNode>> {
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
        if node_options.mode == ChannelCountMode::Max {
            return Err(Error::NotSupported(Some(
                "Channel count mode cannot be \"max\"".into(),
            )));
        }
        if node_options.count > 2 || node_options.count == 0 {
            return Err(Error::NotSupported(Some(
                "Channel count must be 1 or 2".into(),
            )));
        }
        if *options.maxDistance <= 0. {
            return Err(Error::Range(c"maxDistance should be positive".into()));
        }
        if *options.refDistance < 0. {
            return Err(Error::Range(c"refDistance should be non-negative".into()));
        }
        if *options.rolloffFactor < 0. {
            return Err(Error::Range(c"rolloffFactor should be non-negative".into()));
        }
        if *options.coneOuterGain < 0. || *options.coneOuterGain > 1. {
            return Err(Error::InvalidState(Some(
                "coneOuterGain must be between 0 and 1".into(),
            )));
        }
        let options = options.convert();
        let audio_node_init = AudioNodeInit::PannerNode(options);
        let node_id =
            AudioNode::generate_audio_node_id(cx, &node_options, audio_node_init, context);

        // <https://webaudio.github.io/web-audio-api/#dom-pannernode-positionx>
        let position_x = AudioParam::new(
            cx,
            window,
            context,
            node_id,
            AudioNodeType::PannerNode,
            ParamType::Position(ParamDir::X),
            AutomationRate::A_rate,
            options.position_x, // default value
            f32::MIN,           // min value
            f32::MAX,           // max value
        );
        // <https://webaudio.github.io/web-audio-api/#dom-pannernode-positiony>
        let position_y = AudioParam::new(
            cx,
            window,
            context,
            node_id,
            AudioNodeType::PannerNode,
            ParamType::Position(ParamDir::Y),
            AutomationRate::A_rate,
            options.position_y, // default value
            f32::MIN,           // min value
            f32::MAX,           // max value
        );
        // <https://webaudio.github.io/web-audio-api/#dom-pannernode-positionz>
        let position_z = AudioParam::new(
            cx,
            window,
            context,
            node_id,
            AudioNodeType::PannerNode,
            ParamType::Position(ParamDir::Z),
            AutomationRate::A_rate,
            options.position_z, // default value
            f32::MIN,           // min value
            f32::MAX,           // max value
        );
        // <https://webaudio.github.io/web-audio-api/#dom-pannernode-orientationx>
        let orientation_x = AudioParam::new(
            cx,
            window,
            context,
            node_id,
            AudioNodeType::PannerNode,
            ParamType::Orientation(ParamDir::X),
            AutomationRate::A_rate,
            options.orientation_x, // default value
            f32::MIN,              // min value
            f32::MAX,              // max value
        );
        // <https://webaudio.github.io/web-audio-api/#dom-pannernode-orientationy>
        let orientation_y = AudioParam::new(
            cx,
            window,
            context,
            node_id,
            AudioNodeType::PannerNode,
            ParamType::Orientation(ParamDir::Y),
            AutomationRate::A_rate,
            options.orientation_y, // default value
            f32::MIN,              // min value
            f32::MAX,              // max value
        );
        // <https://webaudio.github.io/web-audio-api/#dom-pannernode-orientationz>
        let orientation_z = AudioParam::new(
            cx,
            window,
            context,
            node_id,
            AudioNodeType::PannerNode,
            ParamType::Orientation(ParamDir::Z),
            AutomationRate::A_rate,
            options.orientation_z, // default value
            f32::MIN,              // min value
            f32::MAX,              // max value
        );
        Ok(reflect_dom_object_with_proto(
            cx,
            Box::new(PannerNode::new_inherited(
                node_id,
                context,
                node_options,
                [
                    &position_x,
                    &position_y,
                    &position_z,
                    &orientation_x,
                    &orientation_y,
                    &orientation_z,
                ],
                options,
            )),
            window,
            proto,
        ))
    }

    /// <https://webaudio.github.io/web-audio-api/#dom-pannernode-positionx>
    fn PositionX(&self) -> DomRoot<AudioParam> {
        DomRoot::from_ref(&self.position_x)
    }
    /// <https://webaudio.github.io/web-audio-api/#dom-pannernode-positiony>
    fn PositionY(&self) -> DomRoot<AudioParam> {
        DomRoot::from_ref(&self.position_y)
    }
    /// <https://webaudio.github.io/web-audio-api/#dom-pannernode-positionz>
    fn PositionZ(&self) -> DomRoot<AudioParam> {
        DomRoot::from_ref(&self.position_z)
    }

    /// <https://webaudio.github.io/web-audio-api/#dom-pannernode-orientationx>
    fn OrientationX(&self) -> DomRoot<AudioParam> {
        DomRoot::from_ref(&self.orientation_x)
    }
    /// <https://webaudio.github.io/web-audio-api/#dom-pannernode-orientationy>
    fn OrientationY(&self) -> DomRoot<AudioParam> {
        DomRoot::from_ref(&self.orientation_y)
    }
    /// <https://webaudio.github.io/web-audio-api/#dom-pannernode-orientationz>
    fn OrientationZ(&self) -> DomRoot<AudioParam> {
        DomRoot::from_ref(&self.orientation_z)
    }

    /// <https://webaudio.github.io/web-audio-api/#dom-pannernode-distancemodel>
    fn DistanceModel(&self) -> DistanceModelType {
        match self.distance_model.get() {
            DistanceModel::Linear => DistanceModelType::Linear,
            DistanceModel::Inverse => DistanceModelType::Inverse,
            DistanceModel::Exponential => DistanceModelType::Exponential,
        }
    }
    /// <https://webaudio.github.io/web-audio-api/#dom-pannernode-distancemodel>
    fn SetDistanceModel(&self, model: DistanceModelType) {
        self.distance_model.set(model.convert());
        let msg = PannerNodeMessage::SetDistanceModel(self.distance_model.get());
        self.upcast::<AudioNode>()
            .message(AudioNodeMessage::PannerNode(msg));
    }
    /// <https://webaudio.github.io/web-audio-api/#dom-pannernode-panningmodel>
    fn PanningModel(&self) -> PanningModelType {
        match self.panning_model.get() {
            PanningModel::EqualPower => PanningModelType::Equalpower,
            PanningModel::HRTF => PanningModelType::HRTF,
        }
    }
    /// <https://webaudio.github.io/web-audio-api/#dom-pannernode-panningmodel>
    fn SetPanningModel(&self, model: PanningModelType) {
        self.panning_model.set(model.convert());
        let msg = PannerNodeMessage::SetPanningModel(self.panning_model.get());
        self.upcast::<AudioNode>()
            .message(AudioNodeMessage::PannerNode(msg));
    }
    /// <https://webaudio.github.io/web-audio-api/#dom-pannernode-refdistance>
    fn RefDistance(&self) -> Finite<f64> {
        Finite::wrap(self.ref_distance.get())
    }
    /// <https://webaudio.github.io/web-audio-api/#dom-pannernode-refdistance>
    fn SetRefDistance(&self, val: Finite<f64>) -> Fallible<()> {
        if *val < 0. {
            return Err(Error::Range(c"value should be non-negative".into()));
        }
        self.ref_distance.set(*val);
        let msg = PannerNodeMessage::SetRefDistance(self.ref_distance.get());
        self.upcast::<AudioNode>()
            .message(AudioNodeMessage::PannerNode(msg));
        Ok(())
    }
    /// <https://webaudio.github.io/web-audio-api/#dom-pannernode-maxdistance>
    fn MaxDistance(&self) -> Finite<f64> {
        Finite::wrap(self.max_distance.get())
    }
    /// <https://webaudio.github.io/web-audio-api/#dom-pannernode-maxdistance>
    fn SetMaxDistance(&self, val: Finite<f64>) -> Fallible<()> {
        if *val <= 0. {
            return Err(Error::Range(c"value should be positive".into()));
        }
        self.max_distance.set(*val);
        let msg = PannerNodeMessage::SetMaxDistance(self.max_distance.get());
        self.upcast::<AudioNode>()
            .message(AudioNodeMessage::PannerNode(msg));
        Ok(())
    }
    /// <https://webaudio.github.io/web-audio-api/#dom-pannernode-rollofffactor>
    fn RolloffFactor(&self) -> Finite<f64> {
        Finite::wrap(self.rolloff_factor.get())
    }
    /// <https://webaudio.github.io/web-audio-api/#dom-pannernode-rollofffactor>
    fn SetRolloffFactor(&self, val: Finite<f64>) -> Fallible<()> {
        if *val < 0. {
            return Err(Error::Range(c"value should be non-negative".into()));
        }
        self.rolloff_factor.set(*val);
        let msg = PannerNodeMessage::SetRolloff(self.rolloff_factor.get());
        self.upcast::<AudioNode>()
            .message(AudioNodeMessage::PannerNode(msg));
        Ok(())
    }
    /// <https://webaudio.github.io/web-audio-api/#dom-pannernode-coneinnerangle>
    fn ConeInnerAngle(&self) -> Finite<f64> {
        Finite::wrap(self.cone_inner_angle.get())
    }
    /// <https://webaudio.github.io/web-audio-api/#dom-pannernode-coneinnerangle>
    fn SetConeInnerAngle(&self, val: Finite<f64>) {
        self.cone_inner_angle.set(*val);
        let msg = PannerNodeMessage::SetConeInner(self.cone_inner_angle.get());
        self.upcast::<AudioNode>()
            .message(AudioNodeMessage::PannerNode(msg));
    }
    /// <https://webaudio.github.io/web-audio-api/#dom-pannernode-coneouterangle>
    fn ConeOuterAngle(&self) -> Finite<f64> {
        Finite::wrap(self.cone_outer_angle.get())
    }
    /// <https://webaudio.github.io/web-audio-api/#dom-pannernode-coneouterangle>
    fn SetConeOuterAngle(&self, val: Finite<f64>) {
        self.cone_outer_angle.set(*val);
        let msg = PannerNodeMessage::SetConeOuter(self.cone_outer_angle.get());
        self.upcast::<AudioNode>()
            .message(AudioNodeMessage::PannerNode(msg));
    }
    /// <https://webaudio.github.io/web-audio-api/#dom-pannernode-coneoutergain>
    fn ConeOuterGain(&self) -> Finite<f64> {
        Finite::wrap(self.cone_outer_gain.get())
    }
    /// <https://webaudio.github.io/web-audio-api/#dom-pannernode-coneoutergain>
    fn SetConeOuterGain(&self, val: Finite<f64>) -> Fallible<()> {
        if *val < 0. || *val > 1. {
            return Err(Error::InvalidState(Some(
                "coneOuterGain must be between 0 and 1".into(),
            )));
        }
        self.cone_outer_gain.set(*val);
        let msg = PannerNodeMessage::SetConeGain(self.cone_outer_gain.get());
        self.upcast::<AudioNode>()
            .message(AudioNodeMessage::PannerNode(msg));
        Ok(())
    }

    /// <https://webaudio.github.io/web-audio-api/#dom-pannernode-setposition>
    fn SetPosition(&self, x: Finite<f32>, y: Finite<f32>, z: Finite<f32>) {
        let _ = self.position_x.SetValue(x);
        let _ = self.position_y.SetValue(y);
        let _ = self.position_z.SetValue(z);
    }

    /// <https://webaudio.github.io/web-audio-api/#dom-pannernode-setorientation>
    fn SetOrientation(&self, x: Finite<f32>, y: Finite<f32>, z: Finite<f32>) {
        let _ = self.orientation_x.SetValue(x);
        let _ = self.orientation_y.SetValue(y);
        let _ = self.orientation_z.SetValue(z);
    }
}

impl Convert<PannerNodeOptions> for &PannerOptions {
    fn convert(self) -> PannerNodeOptions {
        PannerNodeOptions {
            panning_model: self.panningModel.convert(),
            distance_model: self.distanceModel.convert(),
            position_x: *self.positionX,
            position_y: *self.positionY,
            position_z: *self.positionZ,
            orientation_x: *self.orientationX,
            orientation_y: *self.orientationY,
            orientation_z: *self.orientationZ,
            ref_distance: *self.refDistance,
            max_distance: *self.maxDistance,
            rolloff_factor: *self.rolloffFactor,
            cone_inner_angle: *self.coneInnerAngle,
            cone_outer_angle: *self.coneOuterAngle,
            cone_outer_gain: *self.coneOuterGain,
        }
    }
}

impl Convert<DistanceModel> for DistanceModelType {
    fn convert(self) -> DistanceModel {
        match self {
            DistanceModelType::Linear => DistanceModel::Linear,
            DistanceModelType::Inverse => DistanceModel::Inverse,
            DistanceModelType::Exponential => DistanceModel::Exponential,
        }
    }
}

impl Convert<PanningModel> for PanningModelType {
    fn convert(self) -> PanningModel {
        match self {
            PanningModelType::Equalpower => PanningModel::EqualPower,
            PanningModelType::HRTF => PanningModel::HRTF,
        }
    }
}
