/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use dom_struct::dom_struct;
use js::context::JSContext;
use js::rust::MutableHandleValue;
use script_bindings::reflector::{Reflector, reflect_dom_object};
use servo_url::ServoUrl;

use crate::dom::bindings::codegen::Bindings::NavigationDestinationBinding::NavigationDestinationMethods;
use crate::dom::bindings::codegen::Bindings::NavigationHistoryEntryBinding::NavigationHistoryEntryMethods;
use crate::dom::bindings::error::Fallible;
use crate::dom::bindings::reflector::DomGlobal;
use crate::dom::bindings::root::{Dom, DomRoot};
use crate::dom::bindings::str::{DOMString, USVString};
use crate::dom::navigation::{NavigationApiState, deserialize_navigation_api_state};
use crate::dom::navigationhistoryentry::NavigationHistoryEntry;
use crate::dom::window::Window;

/// <https://html.spec.whatwg.org/multipage/#the-navigationdestination-interface>
#[dom_struct]
pub(crate) struct NavigationDestination {
    reflector_: Reflector,
    /// <https://html.spec.whatwg.org/multipage/#concept-navigationdestination-url>
    #[no_trace]
    url: ServoUrl,
    /// <https://html.spec.whatwg.org/multipage/#concept-navigationdestination-entry>
    entry: Option<Dom<NavigationHistoryEntry>>,
    /// <https://html.spec.whatwg.org/multipage/#concept-navigationdestination-state>
    state: NavigationApiState,
    /// <https://html.spec.whatwg.org/multipage/#concept-navigationdestination-samedocument>
    is_same_document: bool,
}

impl NavigationDestination {
    pub(crate) fn new(
        cx: &mut JSContext,
        window: &Window,
        url: ServoUrl,
        entry: Option<&NavigationHistoryEntry>,
        state: NavigationApiState,
        is_same_document: bool,
    ) -> DomRoot<NavigationDestination> {
        reflect_dom_object(
            cx,
            Box::new(NavigationDestination {
                reflector_: Reflector::new(),
                url,
                entry: entry.map(Dom::from_ref),
                state,
                is_same_document,
            }),
            window,
        )
    }

    pub(crate) fn url(&self) -> &ServoUrl {
        &self.url
    }

    pub(crate) fn is_same_document(&self) -> bool {
        self.is_same_document
    }
}

impl NavigationDestinationMethods<crate::DomTypeHolder> for NavigationDestination {
    /// <https://html.spec.whatwg.org/multipage/#dom-navigationdestination-url>
    fn Url(&self) -> USVString {
        USVString(self.url.to_string())
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-navigationdestination-key>
    fn Key(&self) -> DOMString {
        self.entry
            .as_ref()
            .map_or_else(DOMString::new, |entry| entry.Key())
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-navigationdestination-id>
    fn Id(&self) -> DOMString {
        self.entry
            .as_ref()
            .map_or_else(DOMString::new, |entry| entry.Id())
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-navigationdestination-index>
    fn Index(&self) -> i64 {
        self.entry.as_ref().map_or(-1, |entry| entry.Index())
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-navigationdestination-samedocument>
    fn SameDocument(&self) -> bool {
        self.is_same_document
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-navigationdestination-getstate>
    fn GetState(&self, cx: &mut JSContext, retval: MutableHandleValue) -> Fallible<()> {
        deserialize_navigation_api_state(cx, &self.global(), &self.state, retval)
    }
}
