/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! Types used to speak text through a speech synthesis engine provided by the embedding layer.
//!
//! See <https://webaudio.github.io/web-speech-api/#tts-section>.

use malloc_size_of_derive::MallocSizeOf;
use serde::{Deserialize, Serialize};
use servo_base::id::{PipelineId, WebViewId};

/// A voice that a speech synthesis engine can speak with.
///
/// <https://webaudio.github.io/web-speech-api/#speechsynthesisvoice>
#[derive(Clone, Debug, Deserialize, MallocSizeOf, PartialEq, Serialize)]
pub struct SpeechSynthesisVoiceData {
    /// URI that uniquely identifies this voice.
    pub uri: String,
    /// human-readable name
    pub name: String,
    /// BCP 47 language tag
    pub lang: String,
    pub local_service: bool,
    pub default: bool,
}

/// <https://webaudio.github.io/web-speech-api/#speechsynthesisutterance>
#[derive(Clone, Debug, Deserialize, MallocSizeOf, Serialize)]
pub struct SpeechSynthesisUtteranceData {
    /// May be an SSML document.
    pub text: String,
    /// BCP 47 language tag, or an empty string if unknown.
    pub lang: String,
    /// The [`SpeechSynthesisVoiceData::uri`] of the voice to use, or `None` to use the default
    /// voice for [`Self::lang`].
    pub voice_uri: Option<String>,
    /// Between 0 and 1.
    pub volume: f32,
    /// Relative to the default rate of the voice, where 2 is twice as fast.
    pub rate: f32,
    /// Between 0 and 2, where 1 is the default pitch of the voice.
    pub pitch: f32,
}

impl Default for SpeechSynthesisUtteranceData {
    fn default() -> Self {
        Self {
            text: String::new(),
            lang: String::new(),
            voice_uri: None,
            volume: 1.0,
            rate: 1.0,
            pitch: 1.0,
        }
    }
}

/// Identifies an utterance that is being spoken. Each `Document` speaks at most one utterance at
/// a time.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, MallocSizeOf, PartialEq, Serialize)]
pub struct SpeechSynthesisRequestId {
    #[doc(hidden)]
    pub webview_id: WebViewId,
    #[doc(hidden)]
    pub pipeline_id: PipelineId,
    #[doc(hidden)]
    pub index: u32,
}

/// The kind of boundary reached by an utterance.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
pub enum SpeechSynthesisBoundary {
    Word,
    Sentence,
}

/// The reason an utterance could not be spoken.
///
/// <https://webaudio.github.io/web-speech-api/#enumdef-speechsynthesiserrorcode>
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
pub enum SpeechSynthesisErrorCode {
    Canceled,
    Interrupted,
    AudioBusy,
    AudioHardware,
    Network,
    SynthesisUnavailable,
    SynthesisFailed,
    LanguageUnavailable,
    VoiceUnavailable,
    TextTooLong,
    InvalidArgument,
    NotAllowed,
}

/// Progress of an utterance, as reported by the speech synthesis engine.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub enum SpeechSynthesisProgress {
    Started,
    Paused,
    /// The utterance was resumed after being paused mid-utterance.
    Resumed,
    /// The utterance reached a word or sentence boundary.
    Boundary {
        kind: SpeechSynthesisBoundary,
        char_index: u32,
        char_length: u32,
    },
    /// The utterance reached an SSML `<mark>` element.
    Mark {
        name: String,
        char_index: u32,
    },
    Ended,
    Error(SpeechSynthesisErrorCode),
}
