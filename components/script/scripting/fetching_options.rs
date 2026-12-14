/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use js::context::JSContext;
use js::jsval::UndefinedValue;
use js::rust::wrappers2::JS_GetScriptedCallerPrivate;
use net_traits::ReferrerPolicy;
use net_traits::request::{CredentialsMode, ParserMetadata};
use script_bindings::str::DOMString;
use servo_url::ServoUrl;

use crate::dom::globalscope::GlobalScope;
use crate::scripting::script_module::module_script_from_reference_private;

#[derive(Clone, Debug, Default, MallocSizeOf)]
pub(crate) enum ScriptFetchPriority {
    High,
    Low,
    #[default]
    Auto,
}

impl From<DOMString> for ScriptFetchPriority {
    fn from(value: DOMString) -> Self {
        match_domstring_ascii!(value,
            "high" => ScriptFetchPriority::High,
            "low" => ScriptFetchPriority::Low,
            "auto" => ScriptFetchPriority::Auto,
            _ => unreachable!(),
        )
    }
}

impl From<&str> for ScriptFetchPriority {
    fn from(value: &str) -> Self {
        match value {
            "high" => ScriptFetchPriority::High,
            "low" => ScriptFetchPriority::Low,
            "auto" => ScriptFetchPriority::Auto,
            _ => Default::default(),
        }
    }
}

#[derive(Clone, Debug, MallocSizeOf)]
/// <https://html.spec.whatwg.org/multipage/#script-fetch-options>
pub(crate) struct ScriptFetchOptions {
    /// <https://html.spec.whatwg.org/multipage/#concept-script-fetch-options-integrity>
    pub(crate) integrity_metadata: String,
    /// <https://html.spec.whatwg.org/multipage/#concept-script-fetch-options-credentials>
    pub(crate) credentials_mode: CredentialsMode,
    /// <https://html.spec.whatwg.org/multipage/#concept-script-fetch-options-nonce>
    pub(crate) cryptographic_nonce: String,
    /// <https://html.spec.whatwg.org/multipage/#concept-script-fetch-options-parser>
    pub(crate) parser_metadata: ParserMetadata,
    /// <https://html.spec.whatwg.org/multipage/#concept-script-fetch-options-referrer-policy>
    pub(crate) referrer_policy: ReferrerPolicy,
    /// <https://html.spec.whatwg.org/multipage/#concept-script-fetch-options-render-blocking>
    pub(crate) render_blocking: bool,
    /// <https://html.spec.whatwg.org/multipage/#concept-script-fetch-options-fetch-priority>
    pub(crate) fetch_priority: ScriptFetchPriority,
}

impl ScriptFetchOptions {
    /// <https://html.spec.whatwg.org/multipage/#default-script-fetch-options>
    pub(crate) fn default_classic_script() -> ScriptFetchOptions {
        // > The default script fetch options are a script fetch options whose
        // > cryptographic nonce is the empty string,
        // > integrity metadata is the empty string,
        // > parser metadata is "not-parser-inserted",
        // > credentials mode is "same-origin",
        // > referrer policy is the empty string,
        // > and fetch priority is "auto".
        Self {
            cryptographic_nonce: String::new(),
            integrity_metadata: String::new(),
            parser_metadata: ParserMetadata::NotParserInserted,
            credentials_mode: CredentialsMode::CredentialsSameOrigin,
            referrer_policy: ReferrerPolicy::EmptyString,
            render_blocking: false,
            fetch_priority: Default::default(),
        }
    }

    /// <https://html.spec.whatwg.org/multipage/#get-the-descendant-script-fetch-options>
    pub(crate) fn descendant_fetch_options(
        &self,
        url: &ServoUrl,
        global: &GlobalScope,
    ) -> ScriptFetchOptions {
        // Step 2. Let integrity be the result of resolving a module integrity metadata with url and settingsObject.
        let integrity = global.import_map().resolve_a_module_integrity_metadata(url);

        // Step 1. Let newOptions be a copy of originalOptions.
        // Step 5. Return newOptions.
        Self {
            // Step 3. Set newOptions's integrity metadata to integrity.
            integrity_metadata: integrity,
            cryptographic_nonce: self.cryptographic_nonce.clone(),
            credentials_mode: self.credentials_mode,
            parser_metadata: self.parser_metadata,
            referrer_policy: self.referrer_policy,
            render_blocking: self.render_blocking,
            // Step 4. Set newOptions's fetch priority to "auto".
            fetch_priority: Default::default(),
        }
    }
}

// A private value used by classic and javascript module scripts, to fetch dependencies, resolve
// dynamic imports and module specifiers.
#[derive(MallocSizeOf)]
pub(crate) struct BaseScript {
    pub(crate) base_url: ServoUrl,
    pub(crate) options: ScriptFetchOptions,
}

impl BaseScript {
    pub(crate) fn new(base_url: ServoUrl, options: ScriptFetchOptions) -> Self {
        BaseScript { base_url, options }
    }
}

#[expect(unsafe_code)]
/// <https://html.spec.whatwg.org/multipage/#timer-initialisation-steps>
pub(crate) fn active_script_fetch_info(cx: &mut JSContext) -> Option<BaseScript> {
    rooted!(&in(cx) let mut value = UndefinedValue());
    unsafe { JS_GetScriptedCallerPrivate(cx, value.handle_mut()) };

    // Step 7. Let initiating script be the active script.
    let initiating_script = unsafe { module_script_from_reference_private(value.handle()) }?;

    // Step 9.8.4. If initiating script is not null, then:

    // Step 9.8.4.1. Set fetch options to a script fetch options whose
    let fetch_options = ScriptFetchOptions {
        // cryptographic nonce is initiating script's fetch options's cryptographic nonce,
        cryptographic_nonce: initiating_script.options.cryptographic_nonce.clone(),
        // integrity metadata is the empty string,
        integrity_metadata: String::new(),
        // parser metadata is "not-parser-inserted",
        parser_metadata: ParserMetadata::NotParserInserted,
        // credentials mode is initiating script's fetch options's credentials mode,
        credentials_mode: initiating_script.options.credentials_mode,
        // referrer policy is initiating script's fetch options's referrer policy,
        referrer_policy: initiating_script.options.referrer_policy,
        // and fetch priority is "auto".
        fetch_priority: Default::default(),
        render_blocking: false,
    };

    // Step 9.8.4.2. Set base URL to initiating script's base URL.
    let base_url = initiating_script.base_url.clone();

    Some(BaseScript::new(base_url, fetch_options))
}
