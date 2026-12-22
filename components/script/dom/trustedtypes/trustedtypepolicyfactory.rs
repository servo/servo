/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */
use std::cell::RefCell;

use dom_struct::dom_struct;
use html5ever::{LocalName, Namespace, QualName, local_name, ns};
use js::context::JSContext;
use js::conversions::ToJSValConvertible;
use js::jsval::NullValue;
use js::rust::HandleValue;
use script_bindings::callback::ExceptionHandling;
use script_bindings::reflector::{Reflector, reflect_dom_object};

use crate::conversions::Convert;
use crate::dom::Document;
use crate::dom::bindings::codegen::Bindings::SanitizerBinding::{
    SanitizerConfig, SetHTMLUnsafeOptions,
};
use crate::dom::bindings::codegen::Bindings::TrustedTypePolicyFactoryBinding::{
    TrustedTypePolicyFactoryMethods, TrustedTypePolicyOptions,
};
use crate::dom::bindings::codegen::Bindings::WindowBinding::WindowMethods;
use crate::dom::bindings::codegen::Bindings::WorkerGlobalScopeBinding::WorkerGlobalScopeMethods;
use crate::dom::bindings::codegen::UnionTypes::{
    SanitizerOrSanitizerConfigOrSanitizerPresets, SetHTMLUnsafeOptionsOrTrustedHTMLParserOptions,
    TrustedHTMLOrString,
    TrustedHTMLOrTrustedScriptOrTrustedScriptURLOrString as TrustedTypeOrString,
};
use crate::dom::bindings::conversions::root_from_handlevalue;
use crate::dom::bindings::error::{Error, Fallible};
use crate::dom::bindings::inheritance::Castable;
use crate::dom::bindings::reflector::DomGlobal;
use crate::dom::bindings::root::{DomRoot, MutNullableDom};
use crate::dom::bindings::str::DOMString;
use crate::dom::csp::CspReporting;
use crate::dom::eventtarget::EventTarget;
use crate::dom::globalscope::GlobalScope;
use crate::dom::trustedtypes::trustedhtml::TrustedHTML;
use crate::dom::trustedtypes::trustedhtmlparseroptions::TrustedHTMLParserOptions;
use crate::dom::trustedtypes::trustedscript::TrustedScript;
use crate::dom::trustedtypes::trustedscripturl::TrustedScriptURL;
use crate::dom::trustedtypes::trustedtypepolicy::{
    TrustedType, TrustedTypePolicy, create_parser_options_callback_argument,
    get_sanitizer_config_copy_from_dictionary,
};
use crate::dom::types::WorkerGlobalScope;
use crate::dom::window::Window;

#[dom_struct]
pub struct TrustedTypePolicyFactory {
    reflector_: Reflector,

    default_policy: MutNullableDom<TrustedTypePolicy>,
    policy_names: RefCell<Vec<String>>,
}

pub(crate) static DEFAULT_SCRIPT_SINK_GROUP: &str = "'script'";

// We currently always clone the result, so keep the `clone()` in the trait
// for now to keep the caller side clean
impl Convert<DOMString> for TrustedTypeOrString {
    fn convert(self) -> DOMString {
        match self {
            TrustedTypeOrString::TrustedHTML(trusted_html) => trusted_html.data().clone().root(),
            TrustedTypeOrString::TrustedScript(trusted_script) => {
                trusted_script.data().clone().root()
            },
            TrustedTypeOrString::TrustedScriptURL(trusted_script_url) => {
                trusted_script_url.data().clone().root()
            },
            TrustedTypeOrString::String(str_) => str_,
        }
    }
}

impl TrustedTypePolicyFactory {
    fn new_inherited() -> Self {
        Self {
            reflector_: Reflector::new(),
            default_policy: Default::default(),
            policy_names: RefCell::new(vec![]),
        }
    }

    pub(crate) fn new(cx: &mut JSContext, global: &GlobalScope) -> DomRoot<Self> {
        reflect_dom_object(cx, Box::new(Self::new_inherited()), global)
    }

    /// <https://www.w3.org/TR/trusted-types/#create-trusted-type-policy-algorithm>
    fn create_trusted_type_policy(
        &self,
        cx: &mut JSContext,
        policy_name: String,
        options: &TrustedTypePolicyOptions,
        global: &GlobalScope,
    ) -> Fallible<DomRoot<TrustedTypePolicy>> {
        // Avoid double borrow on policy_names
        {
            // Step 1: Let allowedByCSP be the result of executing Should Trusted Type policy creation be blocked by
            // Content Security Policy? algorithm with global, policyName and factory’s created policy names value.
            let policy_names = self.policy_names.borrow();
            let policy_names: Vec<&str> = policy_names.iter().map(String::as_ref).collect();
            let allowed_by_csp = global.call_on_csp_list(|csp_list| {
                csp_list.is_trusted_type_policy_creation_allowed(
                    cx,
                    global,
                    &policy_name,
                    &policy_names,
                )
            });

            // Step 2: If allowedByCSP is "Blocked", throw a TypeError and abort further steps.
            if !allowed_by_csp {
                return Err(Error::Type(c"Not allowed by CSP".to_owned()));
            }
        }

        // Step 3: If policyName is default and the factory’s default policy value is not null, throw a TypeError
        // and abort further steps.
        if policy_name == "default" && self.default_policy.get().is_some() {
            return Err(Error::Type(
                c"Already set default policy for factory".to_owned(),
            ));
        }

        // Step 4: Let policy be a new TrustedTypePolicy object.
        // Step 5: Set policy’s name property value to policyName.
        // Step 6: Set policy’s options value to «[ "createHTML" -> options["createHTML"],
        // "createScript" -> options["createScript"], "createScriptURL" -> options["createScriptURL"],
        // "createParserOptions" -> options["createParserOptions"] ]».
        let policy = TrustedTypePolicy::new(cx, policy_name.clone(), options, global);
        // Step 7: If the policyName is default, set the factory’s default policy value to policy.
        if policy_name == "default" {
            self.default_policy.set(Some(&policy))
        }
        // Step 8: Append policyName to factory’s created policy names.
        self.policy_names.borrow_mut().push(policy_name);
        // Step 9: Return policy.
        Ok(policy)
    }

    /// <https://w3c.github.io/trusted-types/dist/spec/#abstract-opdef-get-trusted-type-data-for-attribute>
    #[expect(clippy::if_same_then_else)]
    fn get_trusted_type_data_for_attribute(
        element_namespace: &Namespace,
        element_name: &LocalName,
        attribute: &str,
        attribute_namespace: Option<&Namespace>,
    ) -> Option<(TrustedType, String)> {
        // Step 1: Let data be null.
        //
        // We return the if directly
        // Step 2: If attributeNs is null, « HTML namespace, SVG namespace, MathML namespace » contains
        // element’s namespace, and attribute is the name of an event handler content attribute:
        if attribute_namespace.is_none() &&
            matches!(*element_namespace, ns!(html) | ns!(svg) | ns!(mathml)) &&
            EventTarget::is_content_event_handler(attribute)
        {
            // Step 2.1. Return (Element, null, attribute, TrustedScript, "Element " + attribute).
            return Some((
                TrustedType::TrustedScript,
                "Element ".to_owned() + attribute,
            ));
        }
        // Step 3: Find the row in the following table, where element is in the first column,
        // attributeNs is in the second column, and attribute is in the third column.
        // If a matching row is found, set data to that row.
        // Step 4: Return data.
        if *element_namespace == ns!(html) &&
            *element_name == local_name!("iframe") &&
            attribute_namespace.is_none() &&
            attribute == "srcdoc"
        {
            Some((
                TrustedType::TrustedHTML,
                "HTMLIFrameElement srcdoc".to_owned(),
            ))
        } else if *element_namespace == ns!(html) &&
            *element_name == local_name!("script") &&
            attribute_namespace.is_none() &&
            attribute == "src"
        {
            Some((
                TrustedType::TrustedScriptURL,
                "HTMLScriptElement src".to_owned(),
            ))
        } else if *element_namespace == ns!(svg) &&
            *element_name == local_name!("script") &&
            attribute_namespace.is_none() &&
            attribute == "href"
        {
            Some((
                TrustedType::TrustedScriptURL,
                "SVGScriptElement href".to_owned(),
            ))
        } else if *element_namespace == ns!(svg) &&
            *element_name == local_name!("script") &&
            attribute_namespace == Some(&ns!(xlink)) &&
            attribute == "href"
        {
            Some((
                TrustedType::TrustedScriptURL,
                "SVGScriptElement href".to_owned(),
            ))
        } else {
            None
        }
    }

    /// <https://w3c.github.io/trusted-types/dist/spec/#validate-attribute-mutation>
    pub(crate) fn get_trusted_types_compliant_attribute_value(
        cx: &mut JSContext,
        element_namespace: &Namespace,
        element_name: &LocalName,
        attribute: &str,
        attribute_namespace: Option<&Namespace>,
        new_value: TrustedTypeOrString,
        global: &GlobalScope,
    ) -> Fallible<DOMString> {
        // Step 1. If attributeNs is the empty string, set attributeNs to null.
        let attribute_namespace = attribute_namespace.filter(|a| **a != ns!());
        // Step 2. Set attributeData to the result of Get Trusted Type data for attribute algorithm,
        // with the following arguments:
        let Some(attribute_data) = Self::get_trusted_type_data_for_attribute(
            element_namespace,
            element_name,
            attribute,
            attribute_namespace,
        ) else {
            // Step 3. If attributeData is null, then:
            // Step 3.1. If newValue is a string, return newValue.
            // Step 3.2. Assert: newValue is TrustedHTML or TrustedScript or TrustedScriptURL.
            // Step 3.3. Return value’s associated data.
            return Ok(new_value.convert());
        };
        // Step 4. Let expectedType be the value of the fourth member of attributeData.
        // Step 5. Let sink be the value of the fifth member of attributeData.
        let (expected_type, sink) = attribute_data;
        let new_value = if let TrustedTypeOrString::String(str_) = new_value {
            str_
        } else {
            // If the type was already trusted, we should return immediately as
            // all callers of `get_trusted_type_compliant_string` implement this
            // check themselves. However, we should only do this if it matches
            // the expected type.
            if expected_type.matches_idl_trusted_type(&new_value) {
                return Ok(new_value.convert());
            }
            new_value.convert()
        };
        // Step 6. Return the result of executing Get Trusted Type compliant string with the following arguments:
        // If the algorithm threw an error, rethrow the error.
        Self::get_trusted_type_compliant_string(
            cx,
            expected_type,
            global,
            new_value,
            &sink,
            DEFAULT_SCRIPT_SINK_GROUP,
        )
    }

    /// <https://www.w3.org/TR/trusted-types/#process-value-with-a-default-policy>
    pub(crate) fn process_value_with_default_policy(
        cx: &mut JSContext,
        expected_type: TrustedType,
        global: &GlobalScope,
        input: TrustedTypeOrString,
        sink: &str,
    ) -> Fallible<Option<DOMString>> {
        // Step 1: Let defaultPolicy be the value of global’s trusted type policy factory's default policy.
        let global_policy_factory = global.trusted_types(cx);
        let default_policy = match global_policy_factory.default_policy.get() {
            None => return Ok(None),
            Some(default_policy) => default_policy,
        };

        // Step 2: Let policyValue be the result of executing Get Trusted Type policy value,
        // with the following arguments:
        rooted!(&in(cx) let mut trusted_type_name_value = NullValue());
        expected_type
            .as_ref()
            .to_jsval(cx, trusted_type_name_value.handle_mut());

        rooted!(&in(cx) let mut sink_value = NullValue());
        sink.to_jsval(cx, sink_value.handle_mut());

        let arguments = vec![trusted_type_name_value.handle(), sink_value.handle()];
        let policy_value = default_policy.get_trusted_type_policy_value(
            cx,
            expected_type,
            input.convert(),
            arguments,
            false,
        );
        #[expect(clippy::question_mark, reason = "better match the spec")]
        let data_string = match policy_value {
            // Step 3: If the algorithm threw an error, rethrow the error and abort the following steps.
            Err(error) => return Err(error),
            Ok(policy_value) => match policy_value {
                // Step 4: If policyValue is null or undefined, return policyValue.
                None => return Ok(None),
                // Step 5: Let dataString be the result of stringifying policyValue.
                Some(policy_value) => policy_value,
            },
        };
        Ok(Some(data_string))
    }

    /// <https://www.w3.org/TR/trusted-types/#get-trusted-type-compliant-input-algorithm>
    pub(crate) fn get_trusted_type_compliant_input(
        cx: &mut JSContext,
        global: &GlobalScope,
        input: TrustedHTMLOrString,
        options: SetHTMLUnsafeOptionsOrTrustedHTMLParserOptions,
        sink: &str,
        document_type: Option<DocumentType>,
        options_from_author: Option<bool>,
    ) -> Fallible<(DOMString, SetHTMLUnsafeOptionsOrTrustedHTMLParserOptions)> {
        // > an optional "html" or "xml" documentType (default "html")
        let document_type = document_type.unwrap_or(DocumentType::Html);
        // > optional boolean optionsFromAuthor (default true)
        let options_from_author = options_from_author.unwrap_or(true);

        // Step 1. Let compliantOptions be options.
        let mut compliant_options = options;

        // Step 2. If documentType is "html":
        if document_type == DocumentType::Html {
            // Step 2.1. Set compliantOptions to the result of calling get trusted type compliant parser
            // options, passing global, options, false, sink, and optionsFromAuthor.
            compliant_options = Self::get_trusted_type_compliant_parser_options(
                cx,
                global,
                compliant_options,
                false,
                sink,
                options_from_author,
            )?;

            // Step 2.2. If compliantOptions is an instance of TrustedHTMLParserOptions, return
            // (stringified input, compliantOptions).
            if matches!(
                compliant_options,
                SetHTMLUnsafeOptionsOrTrustedHTMLParserOptions::TrustedHTMLParserOptions(_)
            ) {
                let input = match input {
                    TrustedHTMLOrString::String(string) => string,
                    TrustedHTMLOrString::TrustedHTML(trusted_html) => {
                        trusted_html.data().clone().root()
                    },
                };
                return Ok((input, compliant_options));
            }
        }

        // Step 3. Let compliantHTML be the result of calling get trusted type compliant string,
        // passing TrustedHTML, global, input, sink, and "script".
        // Step 4. If the algorithm threw an error, rethrow the error.
        let compliant_html =
            TrustedHTML::get_trusted_type_compliant_string(cx, global, input, sink)?;

        // Step 5. Return (compliantHTML, compliantOptions).
        Ok((compliant_html, compliant_options))
    }

    /// Step 1 is implemented by the caller
    /// <https://www.w3.org/TR/trusted-types/#get-trusted-type-compliant-string>
    pub(crate) fn get_trusted_type_compliant_string(
        cx: &mut JSContext,
        expected_type: TrustedType,
        global: &GlobalScope,
        input: DOMString,
        sink: &str,
        sink_group: &str,
    ) -> Fallible<DOMString> {
        // Step 2: Let requireTrustedTypes be the result of executing Does sink type require trusted types?
        // algorithm, passing global, sinkGroup, and true.
        let require_trusted_types = global.call_on_csp_list(|csp_list| {
            csp_list.does_sink_type_require_trusted_types(sink_group, true)
        });

        // Step 3: If requireTrustedTypes is false, return stringified input and abort these steps.
        if !require_trusted_types {
            return Ok(input);
        }

        // Step 4: Let convertedInput be the result of executing Process value with a default policy
        // with the same arguments as this algorithm.
        // Step 5: If the algorithm threw an error, rethrow the error and abort the following steps.
        let converted_input = TrustedTypePolicyFactory::process_value_with_default_policy(
            cx,
            expected_type,
            global,
            TrustedTypeOrString::String(input.clone()),
            sink,
        )?;

        // Step 6: If convertedInput is null or undefined, execute the following steps:
        let Some(converted_input) = converted_input else {
            // Step 6.1: Let disposition be the result of executing Should sink type mismatch violation
            // be blocked by Content Security Policy? algorithm, passing global,
            // stringified input as source, sinkGroup and sink.
            let is_blocked = global.call_on_csp_list(|csp_list| {
                csp_list.should_sink_type_mismatch_violation_be_blocked_by_csp(
                    cx,
                    global,
                    sink,
                    sink_group,
                    &input.str(),
                )
            });

            // Step 6.2: If disposition is “Allowed”, return stringified input and abort further steps.
            if !is_blocked {
                return Ok(input);
            }

            // Step 6.3: Throw a TypeError and abort further steps.
            return Err(Error::Type(
                c"Cannot set value, expected trusted type".to_owned(),
            ));
        };

        // Step 7: Assert: convertedInput is an instance of expectedType.
        // TODO(https://github.com/w3c/trusted-types/issues/566): Implement when spec is resolved

        // Step 8. Return stringified convertedInput.
        Ok(converted_input)
    }

    /// <https://www.w3.org/TR/trusted-types/#get-trusted-type-compliant-parser-options>
    fn get_trusted_type_compliant_parser_options(
        cx: &mut JSContext,
        global: &GlobalScope,
        input: SetHTMLUnsafeOptionsOrTrustedHTMLParserOptions,
        throw_if_missing: bool,
        sink: &str,
        options_from_author: bool,
    ) -> Fallible<SetHTMLUnsafeOptionsOrTrustedHTMLParserOptions> {
        // Step 1. If input is an instance of TrustedHTMLParserOptions, return input.
        let input = match input {
            SetHTMLUnsafeOptionsOrTrustedHTMLParserOptions::TrustedHTMLParserOptions(_) => {
                return Ok(input);
            },
            SetHTMLUnsafeOptionsOrTrustedHTMLParserOptions::SetHTMLUnsafeOptions(input) => input,
        };

        // Step 2. Let requireTrustedTypes be the result of executing Does sink type require trusted
        // types? algorithm, passing global, "script", and true.
        let require_trusted_types = global.call_on_csp_list(|csp_list| {
            csp_list.does_sink_type_require_trusted_types(DEFAULT_SCRIPT_SINK_GROUP, true)
        });

        // Step 3. If requireTrustedTypes is false, return input.
        if !require_trusted_types {
            return Ok(SetHTMLUnsafeOptionsOrTrustedHTMLParserOptions::SetHTMLUnsafeOptions(input));
        }

        // Step 4. Let requirePolicy be throwIfMissing.
        let mut require_policy = throw_if_missing;

        // Step 5. If optionsFromAuthor is true and input needs vetting, set requirePolicy to true.
        if options_from_author && Self::needs_vetting(&input) {
            require_policy = true;
        };

        // Step 6. Let defaultPolicy be the value of global’s trusted type policy factory’s default policy.
        let default_policy = global.trusted_types(cx).default_policy.get();

        // Step 7. If defaultPolicy is null:
        let Some(default_policy) = default_policy else {
            // Step 7.1. If requirePolicy is true:
            if require_policy {
                // Step 7.1.1. Let disposition be the result of executing should sink type mismatch
                // violation be blocked by content security policy? algorithm, passing global, sink,
                // "script", and the empty string as source.
                let disposition = global.call_on_csp_list(|csp_list| {
                    csp_list.should_sink_type_mismatch_violation_be_blocked_by_csp(
                        cx,
                        global,
                        sink,
                        DEFAULT_SCRIPT_SINK_GROUP,
                        "",
                    )
                });

                // Step 7.1.2. If disposition is “Allowed”, return input.
                if !disposition {
                    return Ok(
                        SetHTMLUnsafeOptionsOrTrustedHTMLParserOptions::SetHTMLUnsafeOptions(input),
                    );
                }

                // Step 7.1.3. Throw a TypeError.
                return Err(Error::Type(
                    c"Sink type mismatch violation blocked by CSP".to_owned(),
                ));
            }

            // Step 7.2. Return input.
            return Ok(SetHTMLUnsafeOptionsOrTrustedHTMLParserOptions::SetHTMLUnsafeOptions(input));
        };

        // Step 8. Let function be defaultPolicy’s options["createParserOptions"].
        let function = default_policy.create_parser_options(cx);

        // Step 9. If function is null:
        let Some(function) = function else {
            // Step 9.1. If requirePolicy is true:
            if require_policy {
                // Step 9.1.1. Let disposition be the result of executing should sink type mismatch
                // violation be blocked by content security policy? algorithm, passing global, sink,
                // "script", and the empty string as source.
                let disposition = global.call_on_csp_list(|csp_list| {
                    csp_list.should_sink_type_mismatch_violation_be_blocked_by_csp(
                        cx,
                        global,
                        sink,
                        DEFAULT_SCRIPT_SINK_GROUP,
                        "",
                    )
                });

                // Step 9.1.2. If disposition is “Allowed”, return input.
                if !disposition {
                    return Ok(
                        SetHTMLUnsafeOptionsOrTrustedHTMLParserOptions::SetHTMLUnsafeOptions(input),
                    );
                }

                // Step 9.1.3. Throw a TypeError.
                return Err(Error::Type(
                    c"Sink type mismatch violation blocked by CSP".to_owned(),
                ));
            }

            // Step 9.2. Return input.
            return Ok(SetHTMLUnsafeOptionsOrTrustedHTMLParserOptions::SetHTMLUnsafeOptions(input));
        };

        // Step 10. Let argument be the result of creating a parser options callback argument given
        // global’s relevant realm and input.
        let argument = create_parser_options_callback_argument(cx, global.as_window(), &input)?;

        // Step 11. Let policyValue be the result of invoking function with « argument,
        // "TrustedHTMLParserOptions", sink » and "rethrow".
        // Step 12. If the algorithm threw an error, rethrow the error and abort the following steps.
        rooted!(&in(cx) let mut trusted_type_name_value = NullValue());
        "TrustedHTMLParserOptions".to_jsval(cx, trusted_type_name_value.handle_mut());
        rooted!(&in(cx) let mut sink_value = NullValue());
        sink.to_jsval(cx, sink_value.handle_mut());
        let arguments = vec![trusted_type_name_value.handle(), sink_value.handle()];
        let policy_value = function.Call__(cx, &argument, arguments, ExceptionHandling::Rethrow)?;

        // Step 13. If policyValue is null or undefined:
        let Some(policy_value) = policy_value else {
            // Step 13.1. Let disposition be the result of executing should sink type mismatch
            // violation be blocked by content security policy? algorithm, passing global, sink,
            // "script", and the empty string as source.
            let disposition = global.call_on_csp_list(|csp_list| {
                csp_list.should_sink_type_mismatch_violation_be_blocked_by_csp(
                    cx,
                    global,
                    sink,
                    DEFAULT_SCRIPT_SINK_GROUP,
                    "",
                )
            });

            // Step 13.2. If disposition is “Allowed”, return input.
            if !disposition {
                return Ok(
                    SetHTMLUnsafeOptionsOrTrustedHTMLParserOptions::SetHTMLUnsafeOptions(input),
                );
            }

            // Step 13.3. Throw a TypeError.
            return Err(Error::Type(
                c"Sink type mismatch violation blocked by CSP".to_owned(),
            ));
        };

        // Step 14. Let runScripts be policyValue["runScripts"], with default false.
        let run_scripts = policy_value.runScripts;

        // Step 15. Return a new TrustedHTMLParserOptions in global’s relevant realm whose sanitizer
        // configuration is set to the result of getting a sanitizer configuration from global’s
        // relevant realm and policyValue, and whose runScripts is set to runScripts.
        let configuration =
            get_sanitizer_config_copy_from_dictionary(cx, global.as_window(), &policy_value)?;
        Ok(
            SetHTMLUnsafeOptionsOrTrustedHTMLParserOptions::TrustedHTMLParserOptions(
                TrustedHTMLParserOptions::new(cx, run_scripts, configuration, global),
            ),
        )
    }

    /// <https://www.w3.org/TR/trusted-types/#parser-options-need-vetting>
    fn needs_vetting(options: &SetHTMLUnsafeOptions) -> bool {
        // > A SetHTMLUnsafeOptions or ParseHTMLUnsafeOptions options needs vetting if options["runScripts"]
        // > exists and is true, or if options["sanitizer"] exists and is not an empty SanitizerConfig.
        options.runScripts ||
            matches!(options.sanitizer.as_ref(), Some(SanitizerOrSanitizerConfigOrSanitizerPresets::SanitizerConfig(sanitizer_config)) if !Self::sanitizer_config_is_empty(sanitizer_config))
    }

    fn sanitizer_config_is_empty(sanitizer_config: &SanitizerConfig) -> bool {
        sanitizer_config.attributes.is_none() &&
            sanitizer_config.comments.is_none() &&
            sanitizer_config.dataAttributes.is_none() &&
            sanitizer_config.elements.is_none() &&
            sanitizer_config.javascriptURLs.is_none() &&
            sanitizer_config.processingInstructions.is_none() &&
            sanitizer_config.removeAttributes.is_none() &&
            sanitizer_config.removeElements.is_none() &&
            sanitizer_config.removeProcessingInstructions.is_none() &&
            sanitizer_config.replaceWithChildrenElements.is_none()
    }

    /// <https://www.w3.org/TR/trusted-types/#dom-trustedtypepolicyfactory-isscript>
    pub(crate) fn is_trusted_script(
        cx: &mut JSContext,
        value: HandleValue,
    ) -> Result<DomRoot<TrustedScript>, ()> {
        root_from_handlevalue::<TrustedScript>(cx, value)
    }
}

#[derive(PartialEq)]
pub(crate) enum DocumentType {
    Html,
    Xml,
}

impl Document {
    pub(crate) fn document_type(&self) -> DocumentType {
        if self.is_html_document() {
            DocumentType::Html
        } else {
            DocumentType::Xml
        }
    }
}

impl TrustedTypePolicyFactoryMethods<crate::DomTypeHolder> for TrustedTypePolicyFactory {
    /// <https://www.w3.org/TR/trusted-types/#dom-trustedtypepolicyfactory-createpolicy>
    fn CreatePolicy(
        &self,
        cx: &mut JSContext,
        policy_name: DOMString,
        options: &TrustedTypePolicyOptions,
    ) -> Fallible<DomRoot<TrustedTypePolicy>> {
        self.create_trusted_type_policy(cx, String::from(policy_name), options, &self.global())
    }
    /// <https://www.w3.org/TR/trusted-types/#dom-trustedtypepolicyfactory-ishtml>
    fn IsHTML(&self, cx: &mut JSContext, value: HandleValue) -> bool {
        root_from_handlevalue::<TrustedHTML>(cx, value).is_ok()
    }
    /// <https://www.w3.org/TR/trusted-types/#dom-trustedtypepolicyfactory-isscript>
    fn IsScript(&self, cx: &mut JSContext, value: HandleValue) -> bool {
        TrustedTypePolicyFactory::is_trusted_script(cx, value).is_ok()
    }
    /// <https://www.w3.org/TR/trusted-types/#dom-trustedtypepolicyfactory-isscripturl>
    fn IsScriptURL(&self, cx: &mut JSContext, value: HandleValue) -> bool {
        root_from_handlevalue::<TrustedScriptURL>(cx, value).is_ok()
    }
    /// <https://www.w3.org/TR/trusted-types/#dom-trustedtypepolicyfactory-emptyhtml>
    fn EmptyHTML(&self, cx: &mut JSContext) -> DomRoot<TrustedHTML> {
        TrustedHTML::new(cx, DOMString::new(), &self.global())
    }
    /// <https://www.w3.org/TR/trusted-types/#dom-trustedtypepolicyfactory-emptyscript>
    fn EmptyScript(&self, cx: &mut JSContext) -> DomRoot<TrustedScript> {
        TrustedScript::new(cx, DOMString::new(), &self.global())
    }
    /// <https://www.w3.org/TR/trusted-types/#dom-trustedtypepolicyfactory-getattributetype>
    fn GetAttributeType(
        &self,
        tag_name: DOMString,
        attribute: DOMString,
        element_namespace: Option<DOMString>,
        attribute_namespace: Option<DOMString>,
    ) -> Option<DOMString> {
        // Step 1: Set localName to tagName in ASCII lowercase.
        let local_name = tag_name.to_ascii_lowercase();
        // Step 2: Set attribute to attribute in ASCII lowercase.
        let attribute = attribute.to_ascii_lowercase();
        // Step 3: If elementNs is null or an empty string, set elementNs to HTML namespace.
        let element_namespace = match element_namespace {
            Some(namespace) if !namespace.is_empty() => Namespace::from(namespace),
            Some(_) | None => ns!(html),
        };
        // Step 4: If attrNs is an empty string, set attrNs to null.
        let attribute_namespace = match attribute_namespace {
            Some(namespace) if !namespace.is_empty() => Some(Namespace::from(namespace)),
            Some(_) | None => None,
        };
        // Step 5: Let interface be the element interface for localName and elementNs.
        // Step 6: Let expectedType be null.
        // Step 7: Set attributeData to the result of Get Trusted Type data for attribute algorithm,
        // with the following arguments: interface as element, attribute, attrNs
        // Step 8: If attributeData is not null, then set expectedType to the interface’s name of
        // the value of the fourth member of attributeData.
        // Step 9: Return expectedType.
        TrustedTypePolicyFactory::get_trusted_type_data_for_attribute(
            &element_namespace,
            &LocalName::from(local_name),
            &attribute,
            attribute_namespace.as_ref(),
        )
        .map(|tuple| DOMString::from(tuple.0.as_ref()))
    }
    /// <https://www.w3.org/TR/trusted-types/#dom-trustedtypepolicyfactory-getpropertytype>
    #[expect(clippy::if_same_then_else)]
    fn GetPropertyType(
        &self,
        tag_name: DOMString,
        property: DOMString,
        element_namespace: Option<DOMString>,
    ) -> Option<DOMString> {
        // Step 1: Set localName to tagName in ASCII lowercase.
        let local_name = tag_name.to_ascii_lowercase();
        // Step 2: If elementNs is null or an empty string, set elementNs to HTML namespace.
        let element_namespace = match element_namespace {
            Some(namespace) if !namespace.is_empty() => Namespace::from(namespace),
            Some(_) | None => ns!(html),
        };
        // Step 3: Let interface be the element interface for localName and elementNs.
        let interface = QualName::new(None, element_namespace, LocalName::from(local_name));
        // Step 4: Let expectedType be null.
        let mut expected_type = None;
        // Step 5: Find the row in the following table, where the first column is "*" or interface’s name,
        // and property is in the second column. If a matching row is found, set expectedType to
        // the interface’s name of the value of the third column.
        let property = property.str();
        if interface.ns == ns!(html) &&
            interface.local == local_name!("iframe") &&
            property == "srcdoc"
        {
            expected_type = Some(DOMString::from_static("TrustedHTML"))
        } else if interface.ns == ns!(html) &&
            interface.local == local_name!("script") &&
            property == "innerText"
        {
            expected_type = Some(DOMString::from_static("TrustedScript"))
        } else if interface.ns == ns!(html) &&
            interface.local == local_name!("script") &&
            property == "src"
        {
            expected_type = Some(DOMString::from_static("TrustedScriptURL"))
        } else if interface.ns == ns!(html) &&
            interface.local == local_name!("script") &&
            property == "text"
        {
            expected_type = Some(DOMString::from_static("TrustedScript"))
        } else if interface.ns == ns!(html) &&
            interface.local == local_name!("script") &&
            property == "textContent"
        {
            expected_type = Some(DOMString::from_static("TrustedScript"))
        } else if property == "innerHTML" {
            expected_type = Some(DOMString::from_static("TrustedHTML"))
        } else if property == "outerHTML" {
            expected_type = Some(DOMString::from_static("TrustedHTML"))
        }
        // Step 6: Return expectedType.
        expected_type
    }
    /// <https://www.w3.org/TR/trusted-types/#dom-trustedtypepolicyfactory-defaultpolicy>
    fn GetDefaultPolicy(&self) -> Option<DomRoot<TrustedTypePolicy>> {
        self.default_policy.get()
    }
}

impl GlobalScope {
    fn trusted_types(&self, cx: &mut JSContext) -> DomRoot<TrustedTypePolicyFactory> {
        if let Some(window) = self.downcast::<Window>() {
            return window.TrustedTypes(cx);
        }
        if let Some(worker) = self.downcast::<WorkerGlobalScope>() {
            return worker.TrustedTypes(cx);
        }
        unreachable!();
    }
}
