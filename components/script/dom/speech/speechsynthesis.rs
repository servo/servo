/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::cell::Cell;
use std::collections::VecDeque;
use std::time::Instant;

use dom_struct::dom_struct;
use embedder_traits::{
    EmbedderMsg, SpeechSynthesisBoundary, SpeechSynthesisErrorCode as EmbedderErrorCode,
    SpeechSynthesisProgress, SpeechSynthesisRequestId, SpeechSynthesisVoiceData,
};
use js::context::JSContext;
use script_bindings::cell::DomRefCell;
use script_bindings::reflector::reflect_dom_object;
use script_bindings::root::{Dom, DomRoot};
use servo_base::generic_channel::GenericCallback;
use stylo_atoms::Atom;

use crate::dom::bindings::codegen::Bindings::SpeechSynthesisBinding::SpeechSynthesisMethods;
use crate::dom::bindings::codegen::Bindings::SpeechSynthesisErrorEventBinding::SpeechSynthesisErrorCode;
use crate::dom::bindings::codegen::Bindings::WindowBinding::WindowMethods;
use crate::dom::bindings::inheritance::Castable;
use crate::dom::bindings::refcounted::Trusted;
use crate::dom::bindings::reflector::DomGlobal;
use crate::dom::event::Event;
use crate::dom::eventtarget::EventTarget;
use crate::dom::speech::speechsynthesiserrorevent::SpeechSynthesisErrorEvent;
use crate::dom::speech::speechsynthesisevent::{SpeechSynthesisEvent, SpeechSynthesisEventDetails};
use crate::dom::speech::speechsynthesisutterance::SpeechSynthesisUtterance;
use crate::dom::speech::speechsynthesisvoice::SpeechSynthesisVoice;
use crate::dom::types::Window;

#[derive(MallocSizeOf)]
struct CurrentUtterance {
    id: SpeechSynthesisRequestId,
    started_at: Option<Instant>,
}

/// <https://webaudio.github.io/web-speech-api/#speechsynthesis>
#[dom_struct]
pub(crate) struct SpeechSynthesis {
    eventtarget: EventTarget,
    queue: DomRefCell<VecDeque<Dom<SpeechSynthesisUtterance>>>,
    #[no_trace]
    current: DomRefCell<Option<CurrentUtterance>>,
    /// <https://webaudio.github.io/web-speech-api/#dom-speechsynthesis-paused>
    paused: Cell<bool>,
    /// Used to generate a unique [`SpeechSynthesisRequestId`] for each spoken utterance.
    next_request_index: Cell<u32>,
    /// The voices last reported by the embedder.
    voices: DomRefCell<Vec<Dom<SpeechSynthesisVoice>>>,
    voices_requested: Cell<bool>,
}

impl SpeechSynthesis {
    fn new_inherited() -> SpeechSynthesis {
        SpeechSynthesis {
            eventtarget: EventTarget::new_inherited(),
            queue: Default::default(),
            current: Default::default(),
            paused: Cell::new(false),
            next_request_index: Cell::new(0),
            voices: Default::default(),
            voices_requested: Cell::new(false),
        }
    }

    pub(crate) fn new(cx: &mut JSContext, global: &Window) -> DomRoot<SpeechSynthesis> {
        reflect_dom_object(cx, Box::new(SpeechSynthesis::new_inherited()), global)
    }

    pub(crate) fn shutdown(&self) {
        self.queue.borrow_mut().clear();
        self.cancel_current();
    }

    fn window(&self) -> DomRoot<Window> {
        DomRoot::downcast(self.global()).expect("SpeechSynthesis is only exposed on Window")
    }

    fn speaking(&self) -> bool {
        self.current
            .borrow()
            .as_ref()
            .is_some_and(|current| current.started_at.is_some())
    }

    fn cancel_current(&self) {
        if let Some(current) = self.current.borrow_mut().take() {
            self.global()
                .send_to_embedder(EmbedderMsg::CancelUtterance(current.id));
        }
    }

    fn send_to_current_utterance(&self, message: fn(SpeechSynthesisRequestId) -> EmbedderMsg) {
        if let Some(current) = self.current.borrow().as_ref() {
            self.global().send_to_embedder(message(current.id));
        }
    }

    fn speak_next_utterance(&self) {
        if self.paused.get() || self.current.borrow().is_some() {
            return;
        }
        let Some(utterance) = self
            .queue
            .borrow()
            .front()
            .map(|utterance| utterance.as_rooted())
        else {
            return;
        };

        let window = self.window();
        let index = self.next_request_index.get();
        self.next_request_index.set(index + 1);
        let id = SpeechSynthesisRequestId {
            webview_id: window.webview_id(),
            pipeline_id: window.pipeline_id(),
            index,
        };

        let this = Trusted::new(self);
        let task_source = window
            .task_manager()
            .dom_manipulation_task_source()
            .to_sendable();
        let callback = GenericCallback::new(move |progress| {
            let progress = progress.unwrap_or_else(|error| {
                warn!("Failed to receive speech synthesis progress ({error:?}).");
                SpeechSynthesisProgress::Error(EmbedderErrorCode::SynthesisFailed)
            });
            let this = this.clone();
            task_source.queue(task!(speech_synthesis_progress: move |cx| {
                this.root().handle_progress(cx, id, progress);
            }));
        })
        .expect("Could not create callback in script.");

        *self.current.borrow_mut() = Some(CurrentUtterance {
            id,
            started_at: None,
        });
        window.send_to_embedder(EmbedderMsg::SpeakUtterance(
            id,
            utterance.data(&window.Document()),
            callback,
        ));
    }

    fn handle_progress(
        &self,
        cx: &mut JSContext,
        id: SpeechSynthesisRequestId,
        progress: SpeechSynthesisProgress,
    ) {
        let elapsed_time = {
            let mut current = self.current.borrow_mut();
            let Some(current) = current.as_mut().filter(|current| current.id == id) else {
                // The utterance has been cancelled.
                return;
            };
            if progress == SpeechSynthesisProgress::Started {
                current.started_at = Some(Instant::now());
            }
            current
                .started_at
                .map_or(0.0, |started_at| started_at.elapsed().as_secs_f32())
        };
        let Some(utterance) = self
            .queue
            .borrow()
            .front()
            .map(|utterance| utterance.as_rooted())
        else {
            return;
        };
        let details = |char_index, char_length, name: &str| SpeechSynthesisEventDetails {
            char_index,
            char_length,
            elapsed_time,
            name: name.into(),
        };

        let (type_, details) = match progress {
            SpeechSynthesisProgress::Started => ("start", details(0, 0, "")),
            SpeechSynthesisProgress::Paused => {
                self.paused.set(true);
                ("pause", details(0, 0, ""))
            },
            SpeechSynthesisProgress::Resumed => {
                self.paused.set(false);
                ("resume", details(0, 0, ""))
            },
            SpeechSynthesisProgress::Boundary {
                kind,
                char_index,
                char_length,
            } => {
                let name = match kind {
                    SpeechSynthesisBoundary::Word => "word",
                    SpeechSynthesisBoundary::Sentence => "sentence",
                };
                ("boundary", details(char_index, char_length, name))
            },
            SpeechSynthesisProgress::Mark { name, char_index } => {
                ("mark", details(char_index, 0, &name))
            },
            SpeechSynthesisProgress::Ended => {
                self.finish_current_utterance();
                ("end", details(0, 0, ""))
            },
            SpeechSynthesisProgress::Error(error) => {
                self.finish_current_utterance();
                self.fire_error_event(cx, &utterance, error_code(error));
                self.speak_next_utterance();
                return;
            },
        };

        let window = self.window();
        SpeechSynthesisEvent::new(cx, &window, Atom::from(type_), &utterance, details)
            .upcast::<Event>()
            .fire(cx, utterance.upcast());
        if type_ == "end" {
            self.speak_next_utterance();
        }
    }

    fn finish_current_utterance(&self) {
        self.current.borrow_mut().take();
        self.queue.borrow_mut().pop_front();
    }

    fn fire_error_event(
        &self,
        cx: &mut JSContext,
        utterance: &SpeechSynthesisUtterance,
        error: SpeechSynthesisErrorCode,
    ) {
        SpeechSynthesisErrorEvent::new(cx, &self.window(), utterance, error)
            .upcast::<Event>()
            .fire(cx, utterance.upcast());
    }

    fn request_voices(&self) {
        if self.voices_requested.replace(true) {
            return;
        }
        let window = self.window();
        let this = Trusted::new(self);
        let task_source = window
            .task_manager()
            .dom_manipulation_task_source()
            .to_sendable();
        let callback = GenericCallback::new(move |voices| {
            let voices = voices.unwrap_or_else(|error| {
                warn!("Failed to receive speech synthesis voices ({error:?}).");
                Vec::new()
            });
            let this = this.clone();
            task_source.queue(task!(speech_synthesis_voices: move |cx| {
                this.root().set_voices(cx, voices);
            }));
        })
        .expect("Could not create callback in script.");
        window.send_to_embedder(EmbedderMsg::GetSpeechSynthesisVoices(
            window.webview_id(),
            callback,
        ));
    }

    /// <https://webaudio.github.io/web-speech-api/#eventdef-speechsynthesis-voiceschanged>
    fn set_voices(&self, cx: &mut JSContext, voices: Vec<SpeechSynthesisVoiceData>) {
        if voices.is_empty() {
            return;
        }
        let global = self.global();
        *self.voices.borrow_mut() = voices
            .into_iter()
            .map(|voice| Dom::from_ref(&*SpeechSynthesisVoice::new(cx, &global, voice)))
            .collect();
        self.upcast::<EventTarget>()
            .fire_event(cx, Atom::from("voiceschanged"));
    }
}

impl SpeechSynthesisMethods<crate::DomTypeHolder> for SpeechSynthesis {
    /// <https://webaudio.github.io/web-speech-api/#dom-speechsynthesis-pending>
    fn Pending(&self) -> bool {
        self.queue.borrow().len() > usize::from(self.speaking())
    }

    /// <https://webaudio.github.io/web-speech-api/#dom-speechsynthesis-speaking>
    fn Speaking(&self) -> bool {
        self.speaking()
    }

    /// <https://webaudio.github.io/web-speech-api/#dom-speechsynthesis-paused>
    fn Paused(&self) -> bool {
        self.paused.get()
    }

    // https://webaudio.github.io/web-speech-api/#dom-speechsynthesis-onvoiceschanged
    event_handler!(voiceschanged, GetOnvoiceschanged, SetOnvoiceschanged);

    /// <https://webaudio.github.io/web-speech-api/#dom-speechsynthesis-speak>
    fn Speak(&self, utterance: &SpeechSynthesisUtterance) {
        self.queue.borrow_mut().push_back(Dom::from_ref(utterance));
        self.speak_next_utterance();
    }

    /// <https://webaudio.github.io/web-speech-api/#dom-speechsynthesis-cancel>
    fn Cancel(&self) {
        let speaking = self.speaking();
        self.cancel_current();
        let utterances: Vec<_> = self
            .queue
            .borrow()
            .iter()
            .map(|utterance| Trusted::new(&**utterance))
            .collect();
        if utterances.is_empty() {
            return;
        }
        self.queue.borrow_mut().clear();

        let this = Trusted::new(self);
        self.global()
            .task_manager()
            .dom_manipulation_task_source()
            .queue(task!(speech_synthesis_cancel: move |cx| {
                let this = this.root();
                for (index, utterance) in utterances.into_iter().enumerate() {
                    let error = if index == 0 && speaking {
                        SpeechSynthesisErrorCode::Interrupted
                    } else {
                        SpeechSynthesisErrorCode::Canceled
                    };
                    this.fire_error_event(cx, &utterance.root(), error);
                }
            }));
    }

    /// <https://webaudio.github.io/web-speech-api/#dom-speechsynthesis-pause>
    fn Pause(&self) {
        if self.paused.get() {
            return;
        }
        if self.current.borrow().is_none() {
            self.paused.set(true);
            return;
        }
        self.send_to_current_utterance(EmbedderMsg::PauseUtterance);
    }

    /// <https://webaudio.github.io/web-speech-api/#dom-speechsynthesis-resume>
    fn Resume(&self) {
        if !self.paused.get() {
            return;
        }
        if self.current.borrow().is_some() {
            self.send_to_current_utterance(EmbedderMsg::ResumeUtterance);
            return;
        }
        self.paused.set(false);
        self.speak_next_utterance();
    }

    /// <https://webaudio.github.io/web-speech-api/#dom-speechsynthesis-getvoices>
    fn GetVoices(&self) -> Vec<DomRoot<SpeechSynthesisVoice>> {
        self.request_voices();
        self.voices
            .borrow()
            .iter()
            .map(|voice| voice.as_rooted())
            .collect()
    }
}

fn error_code(error: EmbedderErrorCode) -> SpeechSynthesisErrorCode {
    match error {
        EmbedderErrorCode::Canceled => SpeechSynthesisErrorCode::Canceled,
        EmbedderErrorCode::Interrupted => SpeechSynthesisErrorCode::Interrupted,
        EmbedderErrorCode::AudioBusy => SpeechSynthesisErrorCode::Audio_busy,
        EmbedderErrorCode::AudioHardware => SpeechSynthesisErrorCode::Audio_hardware,
        EmbedderErrorCode::Network => SpeechSynthesisErrorCode::Network,
        EmbedderErrorCode::SynthesisUnavailable => SpeechSynthesisErrorCode::Synthesis_unavailable,
        EmbedderErrorCode::SynthesisFailed => SpeechSynthesisErrorCode::Synthesis_failed,
        EmbedderErrorCode::LanguageUnavailable => SpeechSynthesisErrorCode::Language_unavailable,
        EmbedderErrorCode::VoiceUnavailable => SpeechSynthesisErrorCode::Voice_unavailable,
        EmbedderErrorCode::TextTooLong => SpeechSynthesisErrorCode::Text_too_long,
        EmbedderErrorCode::InvalidArgument => SpeechSynthesisErrorCode::Invalid_argument,
        EmbedderErrorCode::NotAllowed => SpeechSynthesisErrorCode::Not_allowed,
    }
}
