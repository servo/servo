/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use dom_struct::dom_struct;
use js::context::JSContext;
use js::rust::HandleObject;
use script_bindings::reflector::{reflect_dom_object, reflect_dom_object_with_proto};
use stylo_atoms::Atom;

use crate::dom::bindings::codegen::Bindings::EventBinding::EventMethods;
use crate::dom::bindings::codegen::Bindings::SpeechSynthesisErrorEventBinding::{
    SpeechSynthesisErrorCode, SpeechSynthesisErrorEventInit, SpeechSynthesisErrorEventMethods,
};
use crate::dom::bindings::inheritance::Castable;
use crate::dom::bindings::root::DomRoot;
use crate::dom::bindings::str::DOMString;
use crate::dom::event::Event;
use crate::dom::speech::speechsynthesisevent::SpeechSynthesisEvent;
use crate::dom::speech::speechsynthesisutterance::SpeechSynthesisUtterance;
use crate::dom::window::Window;

/// <https://webaudio.github.io/web-speech-api/#speechsynthesiserrorevent>
#[dom_struct]
pub(crate) struct SpeechSynthesisErrorEvent {
    event: SpeechSynthesisEvent,
    error: SpeechSynthesisErrorCode,
}

impl SpeechSynthesisErrorEvent {
    /// <https://webaudio.github.io/web-speech-api/#eventdef-speechsynthesisutterance-error>
    pub(crate) fn new(
        cx: &mut JSContext,
        window: &Window,
        utterance: &SpeechSynthesisUtterance,
        error: SpeechSynthesisErrorCode,
    ) -> DomRoot<Self> {
        let event = reflect_dom_object(
            cx,
            Box::new(Self {
                event: SpeechSynthesisEvent::new_inherited(utterance, Default::default()),
                error,
            }),
            window,
        );
        event
            .upcast::<Event>()
            .init_event(atom!("error"), false, false);
        event
    }
}

impl SpeechSynthesisErrorEventMethods<crate::DomTypeHolder> for SpeechSynthesisErrorEvent {
    /// <https://webaudio.github.io/web-speech-api/#dom-speechsynthesiserrorevent-speechsynthesiserrorevent>
    fn Constructor(
        cx: &mut JSContext,
        window: &Window,
        proto: Option<HandleObject>,
        type_: DOMString,
        init: &SpeechSynthesisErrorEventInit,
    ) -> DomRoot<Self> {
        let event = reflect_dom_object_with_proto(
            cx,
            Box::new(Self {
                event: SpeechSynthesisEvent::new_inherited(
                    &init.parent.utterance,
                    (&init.parent).into(),
                ),
                error: init.error,
            }),
            window,
            proto,
        );
        let parent = &init.parent.parent;
        event
            .upcast::<Event>()
            .init_event(Atom::from(type_), parent.bubbles, parent.cancelable);
        event
    }

    /// <https://webaudio.github.io/web-speech-api/#dom-speechsynthesiserrorevent-error>
    fn Error(&self) -> SpeechSynthesisErrorCode {
        self.error
    }

    /// <https://dom.spec.whatwg.org/#dom-event-istrusted>
    fn IsTrusted(&self) -> bool {
        self.upcast::<Event>().IsTrusted()
    }
}
