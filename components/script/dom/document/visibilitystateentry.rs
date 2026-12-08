/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::ops::Deref;

use dom_struct::dom_struct;
use js::context::JSContext;
use script_bindings::reflector::reflect_dom_object;
use servo_base::cross_process_instant::CrossProcessInstant;
use time::Duration;

use crate::dom::bindings::codegen::Bindings::DocumentBinding::DocumentVisibilityState;
use crate::dom::bindings::codegen::Bindings::PerformanceEntryBinding::PerformanceEntryMethods;
use crate::dom::bindings::codegen::Bindings::VisibilityStateEntryBinding::VisibilityStateEntryMethods;
use crate::dom::bindings::num::Finite;
use crate::dom::bindings::root::DomRoot;
use crate::dom::bindings::str::DOMString;
use crate::dom::globalscope::GlobalScope;
use crate::dom::performance::performanceentry::{EntryType, PerformanceEntry};

#[dom_struct]
pub(crate) struct VisibilityStateEntry {
    entry: PerformanceEntry,
}

impl VisibilityStateEntry {
    fn new_inherited(
        state: DocumentVisibilityState,
        timestamp: CrossProcessInstant,
        navigation_id: u64,
    ) -> VisibilityStateEntry {
        let name = match state {
            DocumentVisibilityState::Visible => DOMString::from_static("visible"),
            DocumentVisibilityState::Hidden => DOMString::from_static("hidden"),
        };
        VisibilityStateEntry {
            entry: PerformanceEntry::new_inherited(
                name.into(),
                EntryType::VisibilityState,
                Some(timestamp),
                Duration::ZERO,
                navigation_id,
            ),
        }
    }

    pub(crate) fn new(
        cx: &mut JSContext,
        global: &GlobalScope,
        state: DocumentVisibilityState,
        timestamp: CrossProcessInstant,
    ) -> DomRoot<VisibilityStateEntry> {
        reflect_dom_object(
            cx,
            Box::new(VisibilityStateEntry::new_inherited(
                state,
                timestamp,
                global.navigation_id(),
            )),
            global,
        )
    }
}

impl VisibilityStateEntryMethods<crate::DomTypeHolder> for VisibilityStateEntry {
    /// <https://html.spec.whatwg.org/multipage/#visibilitystateentry-name>
    fn Name(&self) -> DOMString {
        self.entry.Name()
    }

    /// <https://html.spec.whatwg.org/multipage/#visibilitystateentry-entrytype>
    fn EntryType(&self) -> DOMString {
        self.entry.EntryType()
    }

    /// <https://html.spec.whatwg.org/multipage/#visibilitystateentry-starttime>
    fn StartTime(&self, cx: &mut JSContext) -> Finite<f64> {
        self.entry.StartTime(cx)
    }

    /// <https://html.spec.whatwg.org/multipage/#visibilitystateentry-duration>
    fn Duration(&self, cx: &mut JSContext) -> u32 {
        *self.entry.Duration(cx).deref() as u32
    }
}
