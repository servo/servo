/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use dom_struct::dom_struct;
use embedder_traits::SpeechSynthesisUtteranceData;
use js::context::JSContext;
use js::rust::HandleObject;
use script_bindings::cell::DomRefCell;
use script_bindings::num::Finite;
use script_bindings::reflector::reflect_dom_object_with_proto;
use script_bindings::str::DOMString;

use crate::dom::bindings::codegen::Bindings::DocumentBinding::DocumentMethods;
use crate::dom::bindings::codegen::Bindings::SpeechSynthesisUtteranceBinding::SpeechSynthesisUtteranceMethods;
use crate::dom::bindings::inheritance::Castable;
use crate::dom::bindings::root::{DomRoot, MutNullableDom};
use crate::dom::document::Document;
use crate::dom::eventtarget::EventTarget;
use crate::dom::node::Node;
use crate::dom::speech::speechsynthesisvoice::SpeechSynthesisVoice;
use crate::dom::window::Window;

/// <https://webaudio.github.io/web-speech-api/#speechsynthesisutterance>
#[dom_struct]
pub(crate) struct SpeechSynthesisUtterance {
    eventtarget: EventTarget,
    #[no_trace]
    inner: DomRefCell<SpeechSynthesisUtteranceData>,
    /// <https://webaudio.github.io/web-speech-api/#dom-speechsynthesisutterance-voice>
    voice: MutNullableDom<SpeechSynthesisVoice>,
}

impl SpeechSynthesisUtterance {
    fn new_inherited(inner: SpeechSynthesisUtteranceData) -> Self {
        Self {
            eventtarget: EventTarget::new_inherited(),
            inner: DomRefCell::new(inner),
            voice: Default::default(),
        }
    }

    fn new_with_proto(
        cx: &mut JSContext,
        window: &Window,
        proto: Option<HandleObject>,
        inner: SpeechSynthesisUtteranceData,
    ) -> DomRoot<Self> {
        reflect_dom_object_with_proto(cx, Box::new(Self::new_inherited(inner)), window, proto)
    }

    /// The parameters to speak this utterance with, as of the time it reaches the front of the
    /// queue of `document`'s `SpeechSynthesis`.
    pub(crate) fn data(&self, document: &Document) -> SpeechSynthesisUtteranceData {
        let mut data = self.inner.borrow().clone();
        // <https://webaudio.github.io/web-speech-api/#dom-speechsynthesisutterance-lang>
        // > If unset it remains unset for getting in script, but will default to use the language
        // > of the html document root element and associated hierarchy.
        if data.lang.is_empty() {
            data.lang = document
                .GetDocumentElement()
                .and_then(|element| element.upcast::<Node>().get_lang())
                .unwrap_or_default();
        }
        data.voice_uri = self.voice.get().map(|voice| voice.uri());
        data
    }
}

impl SpeechSynthesisUtteranceMethods<crate::DomTypeHolder> for SpeechSynthesisUtterance {
    /// <https://webaudio.github.io/web-speech-api/#dom-speechsynthesisutterance-speechsynthesisutterance>
    fn Constructor(
        cx: &mut JSContext,
        global: &Window,
        proto: Option<HandleObject>,
        text: Option<DOMString>,
    ) -> DomRoot<SpeechSynthesisUtterance> {
        let utterance = SpeechSynthesisUtteranceData {
            text: text.map(String::from).unwrap_or_default(),
            ..Default::default()
        };
        Self::new_with_proto(cx, global, proto, utterance)
    }

    /// <https://webaudio.github.io/web-speech-api/#dom-speechsynthesisutterance-text>
    fn Text(&self) -> DOMString {
        self.inner.borrow().text.clone().into()
    }

    /// <https://webaudio.github.io/web-speech-api/#dom-speechsynthesisutterance-text>
    fn SetText(&self, text: DOMString) {
        self.inner.borrow_mut().text = text.into();
    }

    /// <https://webaudio.github.io/web-speech-api/#dom-speechsynthesisutterance-lang>
    fn Lang(&self) -> DOMString {
        self.inner.borrow().lang.clone().into()
    }

    /// <https://webaudio.github.io/web-speech-api/#dom-speechsynthesisutterance-lang>
    fn SetLang(&self, lang: DOMString) {
        self.inner.borrow_mut().lang = lang.into();
    }

    /// <https://webaudio.github.io/web-speech-api/#dom-speechsynthesisutterance-voice>
    fn GetVoice(&self) -> Option<DomRoot<SpeechSynthesisVoice>> {
        self.voice.get()
    }

    /// <https://webaudio.github.io/web-speech-api/#dom-speechsynthesisutterance-voice>
    fn SetVoice(&self, voice: Option<&SpeechSynthesisVoice>) {
        self.voice.set(voice);
    }

    /// <https://webaudio.github.io/web-speech-api/#dom-speechsynthesisutterance-volume>
    fn Volume(&self) -> Finite<f32> {
        Finite::wrap(self.inner.borrow().volume)
    }

    /// <https://webaudio.github.io/web-speech-api/#dom-speechsynthesisutterance-volume>
    fn SetVolume(&self, value: Finite<f32>) {
        self.inner.borrow_mut().volume = *value;
    }

    /// <https://webaudio.github.io/web-speech-api/#dom-speechsynthesisutterance-rate>
    fn Rate(&self) -> Finite<f32> {
        Finite::wrap(self.inner.borrow().rate)
    }

    /// <https://webaudio.github.io/web-speech-api/#dom-speechsynthesisutterance-rate>
    fn SetRate(&self, value: Finite<f32>) {
        self.inner.borrow_mut().rate = *value;
    }

    /// <https://webaudio.github.io/web-speech-api/#dom-speechsynthesisutterance-pitch>
    fn Pitch(&self) -> Finite<f32> {
        Finite::wrap(self.inner.borrow().pitch)
    }

    /// <https://webaudio.github.io/web-speech-api/#dom-speechsynthesisutterance-pitch>
    fn SetPitch(&self, value: Finite<f32>) {
        self.inner.borrow_mut().pitch = *value;
    }

    // https://webaudio.github.io/web-speech-api/#dom-speechsynthesisutterance-onstart
    event_handler!(start, GetOnstart, SetOnstart);

    // https://webaudio.github.io/web-speech-api/#dom-speechsynthesisutterance-onend
    event_handler!(end, GetOnend, SetOnend);

    // https://webaudio.github.io/web-speech-api/#dom-speechsynthesisutterance-onerror
    event_handler!(error, GetOnerror, SetOnerror);

    // https://webaudio.github.io/web-speech-api/#dom-speechsynthesisutterance-onpause
    event_handler!(pause, GetOnpause, SetOnpause);

    // https://webaudio.github.io/web-speech-api/#dom-speechsynthesisutterance-onresume
    event_handler!(resume, GetOnresume, SetOnresume);

    // https://webaudio.github.io/web-speech-api/#dom-speechsynthesisutterance-onmark
    event_handler!(mark, GetOnmark, SetOnmark);

    // https://webaudio.github.io/web-speech-api/#dom-speechsynthesisutterance-onboundary
    event_handler!(boundary, GetOnboundary, SetOnboundary);
}
