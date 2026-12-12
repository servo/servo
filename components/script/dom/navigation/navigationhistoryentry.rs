/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use dom_struct::dom_struct;
use js::context::JSContext;
use js::rust::MutableHandleValue;
use script_bindings::cell::DomRefCell;
use script_bindings::reflector::reflect_dom_object;
use servo_url::ServoUrl;
use uuid::Uuid;

use crate::dom::bindings::codegen::Bindings::NavigationHistoryEntryBinding::NavigationHistoryEntryMethods;
use crate::dom::bindings::codegen::Bindings::WindowBinding::WindowMethods;
use crate::dom::bindings::error::Fallible;
use crate::dom::bindings::reflector::DomGlobal;
use crate::dom::bindings::root::{Dom, DomRoot};
use crate::dom::bindings::str::{DOMString, USVString};
use crate::dom::eventtarget::EventTarget;
use crate::dom::navigation::{NavigationApiState, deserialize_navigation_api_state};
use crate::dom::window::Window;

/// <https://html.spec.whatwg.org/multipage/#the-navigationhistoryentry-interface>
///
/// Every `NavigationHistoryEntry` currently corresponds to a session history entry of its own
/// `Document`, so the relevant parts of that session history entry are stored inline.
#[dom_struct]
pub(crate) struct NavigationHistoryEntry {
    eventtarget: EventTarget,
    window: Dom<Window>,
    /// The session history entry's URL.
    #[no_trace]
    url: ServoUrl,
    /// <https://html.spec.whatwg.org/multipage/#she-navigation-api-key>
    key: DOMString,
    /// <https://html.spec.whatwg.org/multipage/#she-navigation-api-id>
    id: DOMString,
    /// <https://html.spec.whatwg.org/multipage/#she-navigation-api-state>
    state: DomRefCell<NavigationApiState>,
}

impl NavigationHistoryEntry {
    fn new_inherited(
        window: &Window,
        url: ServoUrl,
        key: Option<DOMString>,
        state: NavigationApiState,
    ) -> NavigationHistoryEntry {
        NavigationHistoryEntry {
            eventtarget: EventTarget::new_inherited(),
            window: Dom::from_ref(window),
            url,
            key: key.unwrap_or_else(|| Uuid::new_v4().to_string().into()),
            id: Uuid::new_v4().to_string().into(),
            state: DomRefCell::new(state),
        }
    }

    pub(crate) fn new(
        cx: &mut JSContext,
        window: &Window,
        url: ServoUrl,
        key: Option<DOMString>,
        state: NavigationApiState,
    ) -> DomRoot<NavigationHistoryEntry> {
        reflect_dom_object(
            cx,
            Box::new(NavigationHistoryEntry::new_inherited(
                window, url, key, state,
            )),
            window,
        )
    }

    pub(crate) fn key(&self) -> &DOMString {
        &self.key
    }

    pub(crate) fn state(&self) -> NavigationApiState {
        self.state.borrow().clone()
    }

    pub(crate) fn set_state(&self, state: NavigationApiState) {
        *self.state.borrow_mut() = state;
    }

    fn is_fully_active(&self) -> bool {
        self.window.Document().is_fully_active()
    }
}

impl NavigationHistoryEntryMethods<crate::DomTypeHolder> for NavigationHistoryEntry {
    /// <https://html.spec.whatwg.org/multipage/#dom-navigationhistoryentry-url>
    fn GetUrl(&self) -> Option<USVString> {
        // Step 1. Let document be this's relevant global object's associated Document.
        // Step 2. If document is not fully active, then return the empty string.
        if !self.is_fully_active() {
            return Some(USVString::default());
        }
        // Step 3. Let she be this's session history entry.
        // Step 4. If she's document does not equal document, and she's document state's request
        // referrer policy is "no-referrer" or "origin", then return null.
        // Note: every entry currently belongs to this document.
        // Step 5. Return she's URL, serialized.
        Some(USVString(self.url.to_string()))
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-navigationhistoryentry-key>
    fn Key(&self) -> DOMString {
        if !self.is_fully_active() {
            return DOMString::new();
        }
        self.key.clone()
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-navigationhistoryentry-id>
    fn Id(&self) -> DOMString {
        if !self.is_fully_active() {
            return DOMString::new();
        }
        self.id.clone()
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-navigationhistoryentry-index>
    fn Index(&self) -> i64 {
        if !self.is_fully_active() {
            return -1;
        }
        self.window
            .navigation_if_exists()
            .and_then(|navigation| navigation.entry_index(self))
            .map_or(-1, |index| index as i64)
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-navigationhistoryentry-samedocument>
    fn SameDocument(&self) -> bool {
        // Note: every entry currently belongs to this document.
        self.is_fully_active()
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-navigationhistoryentry-getstate>
    fn GetState(&self, cx: &mut JSContext, retval: MutableHandleValue) -> Fallible<()> {
        // Step 1. If this's relevant global object's associated Document is not fully active,
        // then return undefined.
        if !self.is_fully_active() {
            return Ok(());
        }
        // Step 2. Return StructuredDeserialize(this's session history entry's navigation API
        // state). Rethrow any exceptions.
        deserialize_navigation_api_state(cx, &self.global(), &self.state.borrow(), retval)
    }

    // <https://html.spec.whatwg.org/multipage/#handler-navigationhistoryentry-ondispose>
    event_handler!(dispose, GetOndispose, SetOndispose);
}
