/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use malloc_size_of_derive::MallocSizeOf;

/// <https://webaudio.github.io/web-speech-api/#speechsynthesisvoice>
#[derive(Clone, MallocSizeOf)]
pub struct Voice {
    /// <https://webaudio.github.io/web-speech-api/#dom-speechsynthesisvoice-voiceuri>
    pub uri: String,
    /// <https://webaudio.github.io/web-speech-api/#dom-speechsynthesisvoice-name>
    pub name: String,
    /// <https://webaudio.github.io/web-speech-api/#dom-speechsynthesisvoice-lang>
    pub lang: String,
    /// <https://webaudio.github.io/web-speech-api/#dom-speechsynthesisvoice-localservice>
    pub local_service: bool,
    /// <https://webaudio.github.io/web-speech-api/#dom-speechsynthesisvoice-default>
    pub default: bool,
}

/// <https://webaudio.github.io/web-speech-api/#speechsynthesisutterance>
#[derive(Clone, MallocSizeOf)]
pub struct Utterance {
    /// <https://webaudio.github.io/web-speech-api/#dom-speechsynthesisutterance-text>
    pub text: String,
    /// <https://webaudio.github.io/web-speech-api/#dom-speechsynthesisutterance-lang>
    ///
    /// When empty, the language of the document's root element is used instead.
    pub lang: String,
    /// <https://webaudio.github.io/web-speech-api/#dom-speechsynthesisutterance-volume>
    pub volume: f32,
    /// <https://webaudio.github.io/web-speech-api/#dom-speechsynthesisutterance-rate>
    pub rate: f32,
    /// <https://webaudio.github.io/web-speech-api/#dom-speechsynthesisutterance-pitch>
    pub pitch: f32,
}

impl Default for Utterance {
    fn default() -> Self {
        Utterance {
            text: String::new(),
            lang: String::new(),
            volume: 1.0,
            rate: 1.0,
            pitch: 1.0,
        }
    }
}
