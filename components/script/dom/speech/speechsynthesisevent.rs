/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use dom_struct::dom_struct;
use js::context::JSContext;
use js::rust::HandleObject;
use script_bindings::domstring::TracedDOMString;
use script_bindings::num::Finite;
use script_bindings::reflector::{reflect_dom_object, reflect_dom_object_with_proto};
use stylo_atoms::Atom;

use crate::dom::bindings::codegen::Bindings::EventBinding::EventMethods;
use crate::dom::bindings::codegen::Bindings::SpeechSynthesisEventBinding::{
    SpeechSynthesisEventInit, SpeechSynthesisEventMethods,
};
use crate::dom::bindings::inheritance::Castable;
use crate::dom::bindings::root::{Dom, DomRoot};
use crate::dom::bindings::str::DOMString;
use crate::dom::event::Event;
use crate::dom::speech::speechsynthesisutterance::SpeechSynthesisUtterance;
use crate::dom::window::Window;

/// <https://webaudio.github.io/web-speech-api/#speechsynthesisevent>
#[dom_struct]
pub(crate) struct SpeechSynthesisEvent {
    event: Event,
    utterance: Dom<SpeechSynthesisUtterance>,
    char_index: u32,
    char_length: u32,
    elapsed_time: f32,
    name: TracedDOMString,
}

#[derive(Default)]
pub(crate) struct SpeechSynthesisEventDetails {
    pub(crate) char_index: u32,
    pub(crate) char_length: u32,
    pub(crate) elapsed_time: f32,
    pub(crate) name: DOMString,
}

impl From<&SpeechSynthesisEventInit> for SpeechSynthesisEventDetails {
    fn from(init: &SpeechSynthesisEventInit) -> Self {
        Self {
            char_index: init.charIndex,
            char_length: init.charLength,
            elapsed_time: *init.elapsedTime,
            name: init.name.clone(),
        }
    }
}

impl SpeechSynthesisEvent {
    pub(crate) fn new_inherited(
        utterance: &SpeechSynthesisUtterance,
        details: SpeechSynthesisEventDetails,
    ) -> Self {
        Self {
            event: Event::new_inherited(),
            utterance: Dom::from_ref(utterance),
            char_index: details.char_index,
            char_length: details.char_length,
            elapsed_time: details.elapsed_time,
            name: details.name.traced(),
        }
    }

    /// <https://webaudio.github.io/web-speech-api/#utterance-events>
    pub(crate) fn new(
        cx: &mut JSContext,
        window: &Window,
        type_: Atom,
        utterance: &SpeechSynthesisUtterance,
        details: SpeechSynthesisEventDetails,
    ) -> DomRoot<Self> {
        let event = reflect_dom_object(
            cx,
            Box::new(Self::new_inherited(utterance, details)),
            window,
        );
        event.upcast::<Event>().init_event(type_, false, false);
        event
    }
}

impl SpeechSynthesisEventMethods<crate::DomTypeHolder> for SpeechSynthesisEvent {
    /// <https://webaudio.github.io/web-speech-api/#dom-speechsynthesisevent-speechsynthesisevent>
    fn Constructor(
        cx: &mut JSContext,
        window: &Window,
        proto: Option<HandleObject>,
        type_: DOMString,
        init: &SpeechSynthesisEventInit,
    ) -> DomRoot<Self> {
        let event = reflect_dom_object_with_proto(
            cx,
            Box::new(Self::new_inherited(&init.utterance, init.into())),
            window,
            proto,
        );
        event.upcast::<Event>().init_event(
            Atom::from(type_),
            init.parent.bubbles,
            init.parent.cancelable,
        );
        event
    }

    /// <https://webaudio.github.io/web-speech-api/#dom-speechsynthesisevent-utterance>
    fn Utterance(&self) -> DomRoot<SpeechSynthesisUtterance> {
        DomRoot::from_ref(&self.utterance)
    }

    /// <https://webaudio.github.io/web-speech-api/#dom-speechsynthesisevent-charindex>
    fn CharIndex(&self) -> u32 {
        self.char_index
    }

    /// <https://webaudio.github.io/web-speech-api/#dom-speechsynthesisevent-charlength>
    fn CharLength(&self) -> u32 {
        self.char_length
    }

    /// <https://webaudio.github.io/web-speech-api/#dom-speechsynthesisevent-elapsedtime>
    fn ElapsedTime(&self) -> Finite<f32> {
        Finite::wrap(self.elapsed_time)
    }

    /// <https://webaudio.github.io/web-speech-api/#dom-speechsynthesisevent-name>
    fn Name(&self) -> DOMString {
        self.name.clone().root()
    }

    /// <https://dom.spec.whatwg.org/#dom-event-istrusted>
    fn IsTrusted(&self) -> bool {
        self.event.IsTrusted()
    }
}
