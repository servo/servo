/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use dom_struct::dom_struct;
use js::context::JSContext;
use js::rust::HandleValue;
use script_bindings::callback::{RootedCallback, TracedCallback};
use script_bindings::reflector::{DomObject, Reflector, reflect_dom_object};
use strum::AsRefStr;

use crate::dom::Window;
use crate::dom::bindings::callback::ExceptionHandling;
use crate::dom::bindings::codegen::Bindings::SanitizerBinding::{
    Sanitizer, SanitizerConfig, SetHTMLUnsafeOptions,
};
use crate::dom::bindings::codegen::Bindings::TrustedTypePolicyBinding::TrustedTypePolicyMethods;
use crate::dom::bindings::codegen::Bindings::TrustedTypePolicyFactoryBinding::{
    CreateHTMLCallback, CreateParserOptionsCallback, CreateScriptCallback, CreateScriptURLCallback,
    TrustedTypePolicyOptions,
};
use crate::dom::bindings::codegen::UnionTypes::{
    SanitizerOrSanitizerConfigOrSanitizerPresets,
    TrustedHTMLOrTrustedScriptOrTrustedScriptURLOrString as TrustedTypeOrString,
};
use crate::dom::bindings::error::Error::Type;
use crate::dom::bindings::error::Fallible;
use crate::dom::bindings::reflector::DomGlobal;
use crate::dom::bindings::root::DomRoot;
use crate::dom::bindings::str::DOMString;
use crate::dom::globalscope::GlobalScope;
use crate::dom::trustedtypes::trustedhtml::TrustedHTML;
use crate::dom::trustedtypes::trustedhtmlparseroptions::TrustedHTMLParserOptions;
use crate::dom::trustedtypes::trustedscript::TrustedScript;
use crate::dom::trustedtypes::trustedscripturl::TrustedScriptURL;

#[dom_struct]
#[cfg_attr(crown, crown::unrooted_must_root_lint::must_root)]
pub struct TrustedTypePolicy {
    reflector_: Reflector,

    name: String,

    create_html: Option<TracedCallback<CreateHTMLCallback>>,
    create_script: Option<TracedCallback<CreateScriptCallback>>,
    create_script_url: Option<TracedCallback<CreateScriptURLCallback>>,
    create_parser_options: Option<TracedCallback<CreateParserOptionsCallback>>,
}

#[derive(AsRefStr, Clone)]
pub(crate) enum TrustedType {
    TrustedHTML,
    TrustedScript,
    TrustedScriptURL,
}

impl TrustedType {
    pub(crate) fn matches_idl_trusted_type(&self, idl_trusted_type: &TrustedTypeOrString) -> bool {
        match self {
            TrustedType::TrustedHTML => {
                matches!(idl_trusted_type, TrustedTypeOrString::TrustedHTML(_))
            },
            TrustedType::TrustedScript => {
                matches!(idl_trusted_type, TrustedTypeOrString::TrustedScript(_))
            },
            TrustedType::TrustedScriptURL => {
                matches!(idl_trusted_type, TrustedTypeOrString::TrustedScriptURL(_))
            },
        }
    }
}

impl TrustedTypePolicy {
    fn new_inherited(name: String, options: &TrustedTypePolicyOptions) -> Self {
        Self {
            reflector_: Reflector::new(),
            name,
            create_html: options.createHTML.clone(),
            create_script: options.createScript.clone(),
            create_script_url: options.createScriptURL.clone(),
            create_parser_options: options.createParserOptions.clone(),
        }
    }

    pub(crate) fn new(
        cx: &mut JSContext,
        name: String,
        options: &TrustedTypePolicyOptions,
        global: &GlobalScope,
    ) -> DomRoot<Self> {
        reflect_dom_object(cx, Box::new(Self::new_inherited(name, options)), global)
    }

    /// <https://w3c.github.io/trusted-types/dist/spec/#get-trusted-type-policy-value-algorithm>
    fn check_callback_if_missing<T>(throw_if_missing: bool) -> Fallible<Option<T>> {
        // Step 3.1: If throwIfMissing throw a TypeError.
        if throw_if_missing {
            Err(Type(c"Cannot find type".to_owned()))
        } else {
            // Step 3.2: Else return null.
            Ok(None)
        }
    }

    /// <https://w3c.github.io/trusted-types/dist/spec/#get-trusted-type-policy-value-algorithm>
    ///
    /// This variant is used for trusted types with string values.
    pub(crate) fn get_trusted_type_policy_value(
        &self,
        cx: &mut JSContext,
        expected_type: TrustedType,
        input: DOMString,
        arguments: Vec<HandleValue>,
        throw_if_missing: bool,
    ) -> Fallible<Option<DOMString>> {
        // Step 1: Let functionName be a function name for the given trustedTypeName, based on the following table:
        match expected_type {
            TrustedType::TrustedHTML => match &self.create_html {
                // Step 3: If function is null, then:
                None => TrustedTypePolicy::check_callback_if_missing(throw_if_missing),
                // Step 2: Let function be policy’s options[functionName].
                Some(callback) => {
                    // Step 4: Let policyValue be the result of invoking function with value as a first argument,
                    // items of arguments as subsequent arguments, and callback **this** value set to undefined,
                    // rethrowing any exceptions.
                    callback.Call__(cx, input, arguments, ExceptionHandling::Rethrow)
                },
            },
            TrustedType::TrustedScript => match &self.create_script {
                // Step 3: If function is null, then:
                None => TrustedTypePolicy::check_callback_if_missing(throw_if_missing),
                // Step 2: Let function be policy’s options[functionName].
                Some(callback) => {
                    // Step 4: Let policyValue be the result of invoking function with value as a first argument,
                    // items of arguments as subsequent arguments, and callback **this** value set to undefined,
                    // rethrowing any exceptions.
                    callback.Call__(cx, input, arguments, ExceptionHandling::Rethrow)
                },
            },
            TrustedType::TrustedScriptURL => match &self.create_script_url {
                // Step 3: If function is null, then:
                None => TrustedTypePolicy::check_callback_if_missing(throw_if_missing),
                // Step 2: Let function be policy’s options[functionName].
                Some(callback) => {
                    // Step 4: Let policyValue be the result of invoking function with value as a first argument,
                    // items of arguments as subsequent arguments, and callback **this** value set to undefined,
                    // rethrowing any exceptions.
                    callback
                        .Call__(cx, input, arguments, ExceptionHandling::Rethrow)
                        .map(|result| result.map(DOMString::from))
                },
            },
        }
    }

    pub(crate) fn create_parser_options(
        &self,
        cx: &mut JSContext,
    ) -> Option<RootedCallback<CreateParserOptionsCallback>> {
        self.create_parser_options
            .clone()
            .map(|create_parser_options| create_parser_options.root(cx))
    }

    /// <https://w3c.github.io/trusted-types/dist/spec/#get-trusted-type-policy-value-algorithm>
    ///
    /// This variant is used for TrustedHTMLParserOptions.
    pub(crate) fn get_parser_options_policy_value(
        &self,
        cx: &mut JSContext,
        options: &SetHTMLUnsafeOptions,
        arguments: Vec<HandleValue>,
        throw_if_missing: bool,
    ) -> Fallible<Option<SetHTMLUnsafeOptions>> {
        // Step 1: Let functionName be "createParserOptions".
        // Step 2: Let function be policy’s options[functionName].
        let Some(callback) = &self.create_parser_options else {
            // Step 3: If function is null, then:
            return TrustedTypePolicy::check_callback_if_missing(throw_if_missing);
        };

        // Step 4: If trustedTypeName is "TrustedHTMLParserOptions":
        // Step 4.1: Set value to the result of creating a parser options callback argument given
        // policy’s relevant realm and value.
        let options =
            create_parser_options_callback_argument(cx, self.global().as_window(), options)?;

        // Step 5: Let args be « value ».
        // Step 6: For each argument in arguments, append argument to args.
        // Step 7: Let policyValue be the result of invoking function with args and "rethrow".
        let policy_value = callback.Call__(cx, &options, arguments, ExceptionHandling::Rethrow);

        // Step 8: Return policyValue.
        policy_value
    }

    /// This does not take all arguments as specified. That's because the return type of the
    /// trusted type function and object are not the same. 2 of the 3 string callbacks return
    /// a DOMString, while the other one returns an USVString. Additionally, all three callbacks
    /// have a unique type signature in WebIDL.
    ///
    /// To circumvent these type problems, rather than implementing the full functionality here,
    /// part of the algorithm is implemented on the caller side. There, we only call the callback
    /// and create the object. The rest of the machinery is ensuring the right values pass through
    /// to the relevant callbacks.
    ///
    /// <https://w3c.github.io/trusted-types/dist/spec/#create-a-trusted-type-algorithm>
    fn create_trusted_type<R, TrustedTypeCallback>(
        &self,
        cx: &mut JSContext,
        expected_type: TrustedType,
        input: DOMString,
        arguments: Vec<HandleValue>,
        trusted_type_creation_callback: TrustedTypeCallback,
    ) -> Fallible<DomRoot<R>>
    where
        R: DomObject,
        TrustedTypeCallback: FnOnce(&mut JSContext, DOMString) -> DomRoot<R>,
    {
        // Step 1: Let policyValue be the result of executing Get Trusted Type policy value
        // with the same arguments as this algorithm and additionally true as throwIfMissing.
        let policy_value =
            self.get_trusted_type_policy_value(cx, expected_type, input, arguments, true);
        match policy_value {
            // Step 2: If the algorithm threw an error, rethrow the error and abort the following steps.
            Err(error) => Err(error),
            Ok(policy_value) => {
                // Step 3: If trustedTypeName is "TrustedHTMLParserOptions":
                //
                // This algorithm only operates on strings.

                // Step 4: Let dataString be the result of stringifying policyValue.
                let data_string = match policy_value {
                    Some(value) => value,
                    // Step 5: If policyValue is null or undefined, set dataString to the empty string.
                    None => DOMString::new(),
                };

                // Step 6: Return a new instance of an interface with a type name trustedTypeName,
                // with its associated data value set to dataString.
                Ok(trusted_type_creation_callback(cx, data_string))
            },
        }
    }
    /// <https://w3c.github.io/trusted-types/dist/spec/#create-a-trusted-type-algorithm>
    ///
    /// The variant of the algorithm for TrustedHTMLParserOptions
    fn create_trusted_html_parser_options(
        &self,
        cx: &mut JSContext,
        input: &SetHTMLUnsafeOptions,
        arguments: Vec<HandleValue>,
    ) -> Fallible<DomRoot<TrustedHTMLParserOptions>> {
        // Step 1: Let policyValue be the result of executing get trusted type policy value with the
        // same arguments as this algorithm and additionally true as throwIfMissing.
        let policy_value = self.get_parser_options_policy_value(cx, input, arguments, true);

        match policy_value {
            // Step 2: If the algorithm threw an error, rethrow the error and abort the following steps.
            Err(error) => Err(error),
            // Step 3: If trustedTypeName is "TrustedHTMLParserOptions":
            Ok(policy_value) => {
                // Step 3.1: If policyValue is null, throw a TypeError.
                let Some(policy_value) = policy_value else {
                    return Err(Type(c"createParserOptions returned null".to_owned()));
                };

                // Step 3.2: Let sanitizerConfig be the result of getting a sanitizer configuration
                // from policy’s relevant realm and policyValue.
                let sanitizer_config = get_sanitizer_config_copy_from_dictionary(
                    cx,
                    self.global().as_window(),
                    &policy_value,
                )?;

                // Step 3.3: Let runScripts be policyValue["runScripts"] with default false.
                let run_scripts = policy_value.runScripts;

                // Step 3.4: Return a new instance of TrustedHTMLParserOptions in policy’s relevant
                // realm with its sanitizer configuration set to sanitizerConfig, and its runScripts
                // set to runScripts.
                Ok(TrustedHTMLParserOptions::new(
                    cx,
                    run_scripts,
                    sanitizer_config,
                    &self.global(),
                ))
            },
        }
    }
}

/// <https://www.w3.org/TR/trusted-types/#create-a-parser-options-callback-argument>
pub(crate) fn create_parser_options_callback_argument(
    cx: &mut JSContext,
    window: &Window,
    dictionary: &SetHTMLUnsafeOptions,
) -> Fallible<SetHTMLUnsafeOptions> {
    // Step 1. Let runScriptsInput be dictionary["runScripts"], with default false.
    let run_scripts_input = dictionary.runScripts;

    // Step 3. Let sanitizerInput be the result of getting a sanitizer from realm and dictionary.
    let sanitizer_input = Sanitizer::get_sanitizer_from_dictionary(cx, window, dictionary)?;

    // Step 2. Let argument be the ordered map «[ "runScripts" → runScriptsInput ]».
    // Step 4. If sanitizerInput is not null, set argument["sanitizer"] to sanitizerInput.
    let argument = SetHTMLUnsafeOptions {
        runScripts: run_scripts_input,
        sanitizer: sanitizer_input.map(SanitizerOrSanitizerConfigOrSanitizerPresets::Sanitizer),
    };

    // Step 5. Return argument.
    Ok(argument)
}

/// <https://www.w3.org/TR/trusted-types/#get-a-sanitizer-config-copy-from-dictionary>
pub(crate) fn get_sanitizer_config_copy_from_dictionary(
    cx: &mut JSContext,
    window: &Window,
    dictionary: &SetHTMLUnsafeOptions,
) -> Fallible<Option<SanitizerConfig>> {
    // Step 1. Let sanitizer be the result of getting a sanitizer from dictionary.
    let sanitizer = Sanitizer::get_sanitizer_from_dictionary(cx, window, dictionary)?;

    // Step 2. If sanitizer is null, return null.
    let Some(sanitizer) = sanitizer else {
        return Ok(None);
    };

    // Step 3. Return sanitizer's configuration.
    Ok(Some(sanitizer.configuration()))
}

impl TrustedTypePolicyMethods<crate::DomTypeHolder> for TrustedTypePolicy {
    /// <https://www.w3.org/TR/trusted-types/#dom-trustedtypepolicy-name>
    fn Name(&self) -> DOMString {
        DOMString::from(&*self.name)
    }
    /// <https://www.w3.org/TR/trusted-types/#dom-trustedtypepolicy-createhtml>
    fn CreateHTML(
        &self,
        cx: &mut JSContext,
        input: DOMString,
        arguments: Vec<HandleValue>,
    ) -> Fallible<DomRoot<TrustedHTML>> {
        self.create_trusted_type(
            cx,
            TrustedType::TrustedHTML,
            input,
            arguments,
            |cx, data_string| TrustedHTML::new(cx, data_string, &self.global()),
        )
    }
    /// <https://www.w3.org/TR/trusted-types/#dom-trustedtypepolicy-createscript>
    fn CreateScript(
        &self,
        cx: &mut JSContext,
        input: DOMString,
        arguments: Vec<HandleValue>,
    ) -> Fallible<DomRoot<TrustedScript>> {
        self.create_trusted_type(
            cx,
            TrustedType::TrustedScript,
            input,
            arguments,
            |cx, data_string| TrustedScript::new(cx, data_string, &self.global()),
        )
    }
    /// <https://www.w3.org/TR/trusted-types/#dom-trustedtypepolicy-createscripturl>
    fn CreateScriptURL(
        &self,
        cx: &mut JSContext,
        input: DOMString,
        arguments: Vec<HandleValue>,
    ) -> Fallible<DomRoot<TrustedScriptURL>> {
        self.create_trusted_type(
            cx,
            TrustedType::TrustedScriptURL,
            input,
            arguments,
            |cx, data_string| TrustedScriptURL::new(cx, data_string, &self.global()),
        )
    }

    /// <https://www.w3.org/TR/trusted-types/#dom-trustedtypepolicy-createparseroptions>
    fn CreateParserOptions(
        &self,
        cx: &mut JSContext,
        options: &SetHTMLUnsafeOptions,
        arguments: Vec<HandleValue>,
    ) -> Fallible<DomRoot<TrustedHTMLParserOptions>> {
        self.create_trusted_html_parser_options(cx, options, arguments)
    }
}
