/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */
use std::fmt;

use dom_struct::dom_struct;
use js::context::JSContext;
use js::jsapi::CompilationType;
use js::rust::HandleValue;
use script_bindings::domstring::TracedDOMString;
use script_bindings::reflector::{Reflector, reflect_dom_object};

use crate::dom::bindings::codegen::Bindings::TrustedScriptBinding::TrustedScriptMethods;
use crate::dom::bindings::codegen::UnionTypes::TrustedScriptOrString;
use crate::dom::bindings::error::Fallible;
use crate::dom::bindings::root::DomRoot;
use crate::dom::bindings::str::DOMString;
use crate::dom::csp::CspReporting;
use crate::dom::globalscope::GlobalScope;
use crate::dom::trustedtypes::trustedtypepolicy::TrustedType;
use crate::dom::trustedtypes::trustedtypepolicyfactory::{
    DEFAULT_SCRIPT_SINK_GROUP, TrustedTypePolicyFactory,
};

#[dom_struct]
pub struct TrustedScript {
    reflector_: Reflector,

    data: TracedDOMString,
}

impl TrustedScript {
    fn new_inherited(data: DOMString) -> Self {
        Self {
            reflector_: Reflector::new(),
            data: data.traced(),
        }
    }

    pub(crate) fn new(cx: &mut JSContext, data: DOMString, global: &GlobalScope) -> DomRoot<Self> {
        reflect_dom_object(cx, Box::new(Self::new_inherited(data)), global)
    }

    pub(crate) fn get_trusted_type_compliant_string(
        cx: &mut JSContext,
        global: &GlobalScope,
        value: TrustedScriptOrString,
        sink: &str,
    ) -> Fallible<DOMString> {
        match value {
            TrustedScriptOrString::String(value) => {
                TrustedTypePolicyFactory::get_trusted_type_compliant_string(
                    cx,
                    TrustedType::TrustedScript,
                    global,
                    value,
                    sink,
                    DEFAULT_SCRIPT_SINK_GROUP,
                )
            },

            TrustedScriptOrString::TrustedScript(trusted_script) => {
                Ok(trusted_script.data.clone().root())
            },
        }
    }

    pub(crate) fn data(&self) -> &TracedDOMString {
        &self.data
    }

    /// <https://www.w3.org/TR/CSP/#can-compile-strings>
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn can_compile_string_with_trusted_type(
        cx: &mut JSContext,
        global: &GlobalScope,
        code_string: DOMString,
        compilation_type: CompilationType,
        parameter_strings: Vec<DOMString>,
        body_string: DOMString,
        parameter_args: Vec<TrustedScriptOrString>,
        body_arg: HandleValue,
    ) -> bool {
        // Step 2.1. Let compilationSink be "Function" if compilationType is "FUNCTION",
        // and "eval" otherwise.
        let compilation_sink = if compilation_type == CompilationType::Function {
            "Function"
        } else {
            "eval"
        };
        // Step 2.2. Let isTrusted be true if bodyArg implements TrustedScript,
        // and false otherwise.
        let is_trusted = match TrustedTypePolicyFactory::is_trusted_script(cx, body_arg) {
            // Step 2.3. If isTrusted is true then:
            Ok(trusted_script) => {
                // Step 2.3.1. Assert: bodyString is equal to bodyArg’s data.
                assert!(*body_string == trusted_script.data);
                // Step 2.3.2. Assert: parameterArgs’ size is equal to parameterStrings’ size.
                assert!(parameter_args.len() == parameter_strings.len());
                // Step 2.3.3. For each index of the range 0 to parameterArgs’ size:
                let mut is_trusted = true;
                for index in 0..parameter_args.len() {
                    // Step 2.3.3.1. Let arg be parameterArgs[index].
                    match &parameter_args[index] {
                        // Step 2.3.3.2. If arg implements TrustedScript, then:
                        TrustedScriptOrString::TrustedScript(trusted_script) => {
                            // Step 2.3.3.2.1. Assert: parameterStrings[index] is equal to arg’s data.
                            assert!(*parameter_strings[index] == trusted_script.data);
                        },
                        // Step 2.3.3.3. Otherwise, set isTrusted to false.
                        TrustedScriptOrString::String(_) => {
                            is_trusted = false;
                            break;
                        },
                    }
                }
                is_trusted
            },
            _ => false,
        };
        let source_string = if is_trusted {
            // Step 1. Let sourceString be codeString.
            code_string
        } else {
            // Step 2.4. If isTrusted is false, then:
            // Step 2.4.1. Set sourceString be the result of executing the
            // Get Trusted Type compliant string algorithm, with TrustedScript, realm,
            // sourceToValidate, compilationSink, and 'script'.
            match TrustedScript::get_trusted_type_compliant_string(
                cx,
                global,
                TrustedScriptOrString::String(code_string.clone()),
                compilation_sink,
            ) {
                // Step 2.4.2. If the algorithm throws an error, throw an EvalError.
                Err(_) => {
                    return false;
                },
                Ok(source_string) => {
                    // Step 2.4.3. If sourceString is not equal to codeString, throw an EvalError.
                    if source_string != code_string {
                        return false;
                    }
                    source_string
                },
            }
        };
        global.call_on_csp_list(|csp_list| {
            csp_list.is_js_evaluation_allowed(cx, global, &source_string)
        })
    }
}

impl fmt::Display for TrustedScript {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(&self.data.str())
    }
}

impl TrustedScriptMethods<crate::DomTypeHolder> for TrustedScript {
    /// <https://www.w3.org/TR/trusted-types/#trustedscript-stringification-behavior>
    fn Stringifier(&self) -> DOMString {
        self.data.clone().root()
    }

    /// <https://www.w3.org/TR/trusted-types/#dom-trustedscript-tojson>
    fn ToJSON(&self) -> DOMString {
        self.data.clone().root()
    }
}
