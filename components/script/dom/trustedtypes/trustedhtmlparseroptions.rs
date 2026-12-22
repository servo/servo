/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use dom_struct::dom_struct;
use js::context::JSContext;
use script_bindings::reflector::{Reflector, reflect_dom_object};

use crate::dom::bindings::codegen::Bindings::SanitizerBinding::SanitizerConfig;
use crate::dom::bindings::root::DomRoot;
use crate::dom::globalscope::GlobalScope;

#[dom_struct]
pub struct TrustedHTMLParserOptions {
    reflector_: Reflector,

    /// <https://www.w3.org/TR/trusted-types/#trustedhtmlparseroptions-runscripts>
    run_scripts: bool,
    /// <https://www.w3.org/TR/trusted-types/#trustedhtmlparseroptions-sanitizer-configuration>
    sanitizer_configuration: Option<SanitizerConfig>,
}

impl TrustedHTMLParserOptions {
    fn new_inherited(run_scripts: bool, sanitizer_configuration: Option<SanitizerConfig>) -> Self {
        Self {
            reflector_: Reflector::new(),
            run_scripts,
            sanitizer_configuration,
        }
    }

    pub(crate) fn new(
        cx: &mut JSContext,
        run_scripts: bool,
        sanitizer_configuration: Option<SanitizerConfig>,
        global: &GlobalScope,
    ) -> DomRoot<Self> {
        reflect_dom_object(
            cx,
            Box::new(Self::new_inherited(run_scripts, sanitizer_configuration)),
            global,
        )
    }

    pub(crate) fn run_scripts(&self) -> bool {
        self.run_scripts
    }

    pub(crate) fn sanitizer_configuration(&self) -> Option<&SanitizerConfig> {
        self.sanitizer_configuration.as_ref()
    }
}
