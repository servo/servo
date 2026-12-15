/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use dom_struct::dom_struct;
use embedder_traits::SpeechSynthesisVoiceData;
use js::context::JSContext;
use script_bindings::domstring::TracedDOMString;
use script_bindings::reflector::{Reflector, reflect_dom_object};
use script_bindings::root::DomRoot;
use script_bindings::str::DOMString;

use crate::dom::bindings::codegen::Bindings::SpeechSynthesisVoiceBinding::SpeechSynthesisVoiceMethods;
use crate::dom::globalscope::GlobalScope;

/// <https://webaudio.github.io/web-speech-api/#speechsynthesisvoice>
#[dom_struct]
pub(crate) struct SpeechSynthesisVoice {
    reflector_: Reflector,
    voice_uri: TracedDOMString,
    name: TracedDOMString,
    lang: TracedDOMString,
    local_service: bool,
    default: bool,
}

impl SpeechSynthesisVoice {
    fn new_inherited(voice: SpeechSynthesisVoiceData) -> Self {
        Self {
            reflector_: Reflector::new(),
            voice_uri: voice.uri.into(),
            name: voice.name.into(),
            lang: voice.lang.into(),
            local_service: voice.local_service,
            default: voice.default,
        }
    }

    pub(crate) fn new(
        cx: &mut JSContext,
        global: &GlobalScope,
        voice: SpeechSynthesisVoiceData,
    ) -> DomRoot<Self> {
        reflect_dom_object(cx, Box::new(Self::new_inherited(voice)), global)
    }

    pub(crate) fn uri(&self) -> String {
        self.voice_uri.to_string()
    }
}

impl SpeechSynthesisVoiceMethods<crate::DomTypeHolder> for SpeechSynthesisVoice {
    /// <https://webaudio.github.io/web-speech-api/#dom-speechsynthesisvoice-voiceuri>
    fn VoiceURI(&self) -> DOMString {
        self.voice_uri.clone().root()
    }

    /// <https://webaudio.github.io/web-speech-api/#dom-speechsynthesisvoice-name>
    fn Name(&self) -> DOMString {
        self.name.clone().root()
    }

    /// <https://webaudio.github.io/web-speech-api/#dom-speechsynthesisvoice-lang>
    fn Lang(&self) -> DOMString {
        self.lang.clone().root()
    }

    /// <https://webaudio.github.io/web-speech-api/#dom-speechsynthesisvoice-localservice>
    fn LocalService(&self) -> bool {
        self.local_service
    }

    /// <https://webaudio.github.io/web-speech-api/#dom-speechsynthesisvoice-default>
    fn Default(&self) -> bool {
        self.default
    }
}
