/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::cell::OnceCell;
use std::thread;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, RecvTimeoutError, Sender};
use embedder_traits::{
    SpeechSynthesisErrorCode, SpeechSynthesisProgress, SpeechSynthesisRequestId,
    SpeechSynthesisUtteranceData, SpeechSynthesisVoiceData,
};
use rustc_hash::FxHashMap;
use servo_base::generic_channel::GenericCallback;
use servo_config::pref;

use crate::WebView;

/// A requested utterance
pub struct UtteranceRequest {
    id: SpeechSynthesisRequestId,
    utterance: SpeechSynthesisUtteranceData,
    progress_sender: GenericCallback<SpeechSynthesisProgress>,
    finished: bool,
}

impl UtteranceRequest {
    pub(crate) fn new(
        id: SpeechSynthesisRequestId,
        utterance: SpeechSynthesisUtteranceData,
        progress_sender: GenericCallback<SpeechSynthesisProgress>,
    ) -> Self {
        Self {
            id,
            utterance,
            progress_sender,
            finished: false,
        }
    }

    /// Unique identifier of the utterance
    pub fn id(&self) -> SpeechSynthesisRequestId {
        self.id
    }

    /// See [`SpeechSynthesisUtteranceData`]
    pub fn utterance(&self) -> &SpeechSynthesisUtteranceData {
        &self.utterance
    }

    /// Report progress to the script thread via [`SpeechSynthesisProgress`] in a callback
    pub fn report(&mut self, progress: SpeechSynthesisProgress) {
        if self.finished {
            return;
        }
        self.finished = matches!(
            progress,
            SpeechSynthesisProgress::Ended | SpeechSynthesisProgress::Error(_)
        );
        let _ = self.progress_sender.send(progress);
    }
}

impl Drop for UtteranceRequest {
    fn drop(&mut self) {
        self.report(SpeechSynthesisProgress::Error(
            SpeechSynthesisErrorCode::SynthesisFailed,
        ));
    }
}

pub trait SpeechSynthesisDelegate {
    fn voices(&self, _webview: WebView) -> Vec<SpeechSynthesisVoiceData> {
        Vec::new()
    }

    fn speak(&self, _webview: WebView, mut request: UtteranceRequest) {
        request.report(SpeechSynthesisProgress::Error(
            SpeechSynthesisErrorCode::SynthesisUnavailable,
        ));
    }

    fn pause(&self, _webview: WebView, _id: SpeechSynthesisRequestId) {}

    fn resume(&self, _webview: WebView, _id: SpeechSynthesisRequestId) {}

    fn cancel(&self, _webview: WebView, _id: SpeechSynthesisRequestId) {}
}

#[derive(Default)]
pub(crate) struct DefaultSpeechSynthesisDelegate {
    fake_engine: OnceCell<Sender<FakeEngineMessage>>,
}

impl DefaultSpeechSynthesisDelegate {
    fn fake_engine(&self) -> Option<&Sender<FakeEngineMessage>> {
        if !pref!(dom_speech_synthesis_testing_enabled) {
            // FIXME: Add engines
            return None;
        }
        Some(self.fake_engine.get_or_init(FakeEngine::spawn))
    }

    fn send(&self, message: FakeEngineMessage) {
        if let Some(engine) = self.fake_engine() {
            let _ = engine.send(message);
        }
    }
}

impl SpeechSynthesisDelegate for DefaultSpeechSynthesisDelegate {
    fn voices(&self, _webview: WebView) -> Vec<SpeechSynthesisVoiceData> {
        if !pref!(dom_speech_synthesis_testing_enabled) {
            return Vec::new();
        }
        vec![SpeechSynthesisVoiceData {
            uri: "servo:fake-voice".into(),
            name: "Servo Fake Voice".into(),
            lang: "en-US".into(),
            local_service: true,
            default: true,
        }]
    }

    fn speak(&self, _webview: WebView, mut request: UtteranceRequest) {
        match self.fake_engine() {
            Some(engine) => {
                let _ = engine.send(FakeEngineMessage::Speak(request));
            },
            None => request.report(SpeechSynthesisProgress::Error(
                SpeechSynthesisErrorCode::SynthesisUnavailable,
            )),
        }
    }

    fn pause(&self, _webview: WebView, id: SpeechSynthesisRequestId) {
        self.send(FakeEngineMessage::Pause(id));
    }

    fn resume(&self, _webview: WebView, id: SpeechSynthesisRequestId) {
        self.send(FakeEngineMessage::Resume(id));
    }

    fn cancel(&self, _webview: WebView, id: SpeechSynthesisRequestId) {
        self.send(FakeEngineMessage::Cancel(id));
    }
}

enum FakeEngineMessage {
    Speak(UtteranceRequest),
    Pause(SpeechSynthesisRequestId),
    Resume(SpeechSynthesisRequestId),
    Cancel(SpeechSynthesisRequestId),
}

struct FakeUtterance {
    request: UtteranceRequest,
    /// Time left, calculated by the (time per character * # of characters) - covered so far
    remaining: Duration,
    /// Time last started
    resumed_at: Option<Instant>,
}

impl FakeUtterance {
    fn deadline(&self) -> Option<Instant> {
        Some(self.resumed_at? + self.remaining)
    }
}

struct FakeEngine {
    receiver: Receiver<FakeEngineMessage>,
    utterances: FxHashMap<SpeechSynthesisRequestId, FakeUtterance>,
}

impl FakeEngine {
    const TIME_PER_CHARACTER: Duration = Duration::from_millis(10);

    fn spawn() -> Sender<FakeEngineMessage> {
        let (sender, receiver) = crossbeam_channel::unbounded();
        thread::Builder::new()
            .name("FakeSpeechSynthesis".into())
            .spawn(move || {
                FakeEngine {
                    receiver,
                    utterances: Default::default(),
                }
                .run()
            })
            .expect("Could not spawn fake speech synthesis thread");
        sender
    }

    fn run(mut self) {
        loop {
            let deadline = self
                .utterances
                .values()
                .filter_map(FakeUtterance::deadline)
                .min();
            let message = match deadline {
                Some(deadline) => self.receiver.recv_deadline(deadline),
                None => self.receiver.recv().map_err(RecvTimeoutError::from),
            };
            match message {
                Ok(message) => self.handle_message(message),
                Err(RecvTimeoutError::Timeout) => self.finish_utterances(),
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    }

    fn handle_message(&mut self, message: FakeEngineMessage) {
        match message {
            FakeEngineMessage::Speak(mut request) => {
                request.report(SpeechSynthesisProgress::Started);
                let characters = request.utterance().text.chars().count() as u32;
                self.utterances.insert(
                    request.id(),
                    FakeUtterance {
                        request,
                        remaining: Self::TIME_PER_CHARACTER * characters,
                        resumed_at: Some(Instant::now()),
                    },
                );
            },
            FakeEngineMessage::Pause(id) => {
                let Some(utterance) = self.utterances.get_mut(&id) else {
                    return;
                };
                let Some(resumed_at) = utterance.resumed_at.take() else {
                    return;
                };
                utterance.remaining = utterance.remaining.saturating_sub(resumed_at.elapsed());
                utterance.request.report(SpeechSynthesisProgress::Paused);
            },
            FakeEngineMessage::Resume(id) => {
                let Some(utterance) = self.utterances.get_mut(&id) else {
                    return;
                };
                if utterance.resumed_at.is_none() {
                    utterance.resumed_at = Some(Instant::now());
                    utterance.request.report(SpeechSynthesisProgress::Resumed);
                }
            },
            FakeEngineMessage::Cancel(id) => {
                self.utterances.remove(&id);
            },
        }
    }

    fn finish_utterances(&mut self) {
        let now = Instant::now();
        self.utterances.retain(|_, utterance| {
            if utterance.deadline().is_none_or(|deadline| deadline > now) {
                return true;
            }
            utterance.request.report(SpeechSynthesisProgress::Ended);
            false
        });
    }
}
