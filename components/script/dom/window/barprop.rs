/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use dom_struct::dom_struct;
use script_bindings::codegen::GenericBindings::BarPropBinding::BarPropMethods;
use script_bindings::reflector::Reflector;

use crate::dom::bindings::reflector::DomGlobal;

#[dom_struct]
pub(crate) struct BarProp {
    reflector_: Reflector,
}

impl BarProp {
    pub(crate) fn new_inherited() -> BarProp {
        BarProp {
            reflector_: Reflector::new(),
        }
    }
}

impl BarPropMethods<crate::DomTypeHolder> for BarProp {
    fn Visible(&self) -> bool {
        self.global().as_window().window_proxy().is_popup()
    }
}
