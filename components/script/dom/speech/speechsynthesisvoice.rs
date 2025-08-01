/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use dom_struct::dom_struct;
use js::context::JSContext;
use script_bindings::reflector::{Reflector, reflect_dom_object};
use script_bindings::root::DomRoot;
use script_bindings::str::DOMString;
use speech_traits::synthesis::Voice;

use crate::dom::bindings::codegen::Bindings::SpeechSynthesisVoiceBinding::SpeechSynthesisVoiceMethods;
use crate::dom::globalscope::GlobalScope;

#[dom_struct]
pub struct SpeechSynthesisVoice {
    reflector_: Reflector,
    #[no_trace]
    inner: Voice,
}

impl SpeechSynthesisVoice {
    pub fn new_inherited(inner: Voice) -> Self {
        Self {
            reflector_: Reflector::new(),
            inner,
        }
    }

    pub fn new(cx: &mut JSContext, global: &GlobalScope, inner: Voice) -> DomRoot<Self> {
        reflect_dom_object(cx, Box::new(Self::new_inherited(inner)), global)
    }

    pub fn inner(&self) -> &Voice {
        &self.inner
    }
}

impl SpeechSynthesisVoiceMethods<crate::DomTypeHolder> for SpeechSynthesisVoice {
    /// <https://webaudio.github.io/web-speech-api/#dom-speechsynthesisvoice-voiceuri>
    fn VoiceURI(&self) -> DOMString {
        DOMString::from(self.inner.uri.clone())
    }

    /// <https://webaudio.github.io/web-speech-api/#dom-speechsynthesisvoice-name>
    fn Name(&self) -> DOMString {
        DOMString::from(self.inner.name.clone())
    }

    /// <https://webaudio.github.io/web-speech-api/#dom-speechsynthesisvoice-lang>
    fn Lang(&self) -> DOMString {
        DOMString::from(self.inner.lang.clone())
    }

    /// <https://webaudio.github.io/web-speech-api/#dom-speechsynthesisvoice-localservice>
    fn LocalService(&self) -> bool {
        self.inner.local_service
    }

    /// <https://webaudio.github.io/web-speech-api/#dom-speechsynthesisvoice-default>
    fn Default(&self) -> bool {
        self.inner.default
    }
}
