/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::cell::Cell;
use std::cmp::Ordering;

use dom_struct::dom_struct;
use js::context::JSContext;
use js::jsapi::Heap;
use js::jsval::{JSVal, NullValue, UndefinedValue};
use js::rust::{HandleValue, MutableHandleValue};
use net_traits::CoreResourceMsg;
use profile_traits::generic_channel;
use script_bindings::reflector::{Reflector, reflect_dom_object};
use servo_base::generic_channel::GenericSend;
use servo_base::id::HistoryStateId;
use servo_constellation_traits::{
    HistoryTraversalSource, NavigationHistoryBehavior, ScriptToConstellationMessage,
    SessionHistoryTraversalRequest, StructuredSerializedData, TraversalDirection,
};
use servo_url::ServoUrl;

use crate::dom::bindings::codegen::Bindings::HistoryBinding::HistoryMethods;
use crate::dom::bindings::codegen::Bindings::LocationBinding::Location_Binding::LocationMethods;
use crate::dom::bindings::codegen::Bindings::WindowBinding::WindowMethods;
use crate::dom::bindings::error::{Error, ErrorResult, Fallible};
use crate::dom::bindings::inheritance::Castable;
use crate::dom::bindings::reflector::DomGlobal;
use crate::dom::bindings::root::{AsHandleValue, Dom, DomRoot};
use crate::dom::bindings::str::{DOMString, USVString};
use crate::dom::bindings::structuredclone;
use crate::dom::event::Event;
use crate::dom::eventtarget::EventTarget;
use crate::dom::hashchangeevent::HashChangeEvent;
use crate::dom::navigation::navigation_type_for;
use crate::dom::popstateevent::PopStateEvent;
use crate::dom::window::Window;

/// <https://html.spec.whatwg.org/multipage/#the-history-interface>
#[dom_struct]
pub(crate) struct History {
    reflector_: Reflector,
    window: Dom<Window>,
    #[ignore_malloc_size_of = "mozjs"]
    state: Heap<JSVal>,
    #[no_trace]
    state_id: Cell<Option<HistoryStateId>>,
}

impl History {
    pub(crate) fn new_inherited(window: &Window) -> History {
        History {
            reflector_: Reflector::new(),
            window: Dom::from_ref(window),
            state: Heap::default(),
            state_id: Cell::new(None),
        }
    }

    pub(crate) fn new(cx: &mut JSContext, window: &Window) -> DomRoot<History> {
        let dom_root = reflect_dom_object(cx, Box::new(History::new_inherited(window)), window);
        dom_root.state.set(NullValue());
        dom_root
    }
}

impl History {
    fn traverse_history(&self, direction: TraversalDirection) -> ErrorResult {
        if !self.window.Document().is_fully_active() {
            return Err(Error::Security(Some("Document is not fully active".into())));
        }
        let _ = self
            .window
            .as_global_scope()
            .script_to_constellation_chan()
            .send(ScriptToConstellationMessage::TraverseHistory(
                SessionHistoryTraversalRequest::new(
                    self.window.webview_id(),
                    direction,
                    HistoryTraversalSource::Script,
                ),
            ));
        Ok(())
    }

    /// <https://html.spec.whatwg.org/multipage/#history-traversal>
    /// Steps 5-16
    pub(crate) fn activate_state(
        &self,
        cx: &mut JSContext,
        state_id: Option<HistoryStateId>,
        url: ServoUrl,
    ) {
        // Steps 5
        let document = self.window.Document();
        let old_url = document.url();
        document.set_url(url.clone());

        // Step 6
        let hash_changed = old_url.fragment() != url.fragment();

        // Step 8
        if let Some(fragment) = url.fragment() {
            document.scroll_to_the_fragment(cx, fragment);
        }

        // Step 11
        let state_changed = state_id != self.state_id.get();
        self.state_id.set(state_id);
        let serialized_data = match state_id {
            Some(state_id) => {
                let (tx, rx) =
                    generic_channel::channel(self.global().time_profiler_chan().clone()).unwrap();
                let _ = self
                    .window
                    .as_global_scope()
                    .resource_threads()
                    .send(CoreResourceMsg::GetHistoryState(state_id, tx));
                rx.recv().unwrap()
            },
            None => None,
        };

        match serialized_data {
            Some(data) => {
                let data = StructuredSerializedData {
                    serialized: data,
                    ..Default::default()
                };
                rooted!(&in(cx) let mut state = UndefinedValue());
                if structuredclone::read(
                    cx,
                    self.window.as_global_scope(),
                    data,
                    state.handle_mut(),
                )
                .is_err()
                {
                    warn!("Error reading structuredclone data");
                }
                self.state.set(state.get());
            },
            None => {
                self.state.set(NullValue());
            },
        }

        // TODO: Queue events on DOM Manipulation task source if non-blocking flag is set.
        // Step 16.1
        if state_changed {
            PopStateEvent::dispatch_jsval(
                cx,
                self.window.upcast::<EventTarget>(),
                &self.window,
                self.state.as_handle_value(),
            );
        }

        // Step 16.3
        if hash_changed {
            let event = HashChangeEvent::new(
                cx,
                &self.window,
                atom!("hashchange"),
                false,
                false,
                old_url.into_string(),
                url.into_string(),
            );
            event
                .upcast::<Event>()
                .fire(cx, self.window.upcast::<EventTarget>());
        }
    }

    pub(crate) fn remove_states(&self, states: Vec<HistoryStateId>) {
        let _ = self
            .window
            .as_global_scope()
            .resource_threads()
            .send(CoreResourceMsg::RemoveHistoryStates(states));
    }

    /// <https://html.spec.whatwg.org/multipage/#shared-history-push/replace-state-steps>
    fn push_or_replace_state(
        &self,
        cx: &mut JSContext,
        data: HandleValue,
        url: Option<USVString>,
        history_handling: NavigationHistoryBehavior,
    ) -> ErrorResult {
        // Step 1. Let document be history's relevant global object's associated Document.
        let document = self.window.Document();

        // Step 2. If document is not fully active, then throw a "SecurityError" DOMException.
        if !document.is_fully_active() {
            return Err(Error::Security(Some("Document is not fully active".into())));
        }

        // Step 3. Let serializedData be StructuredSerializeForStorage(data). Rethrow any exceptions.
        let serialized_data = structuredclone::write(cx, data, None)?.serialized;

        // Step 4. Let newURL be document's URL.
        let new_url: ServoUrl = match url {
            // Step 5. If url is not null or the empty string, then:
            Some(urlstring) => {
                // Step 5.1 Set newURL to the result of encoding-parsing a URL given url,
                // relative to the relevant settings object of history.
                let Ok(url) = ServoUrl::parse_with_base(Some(&document.url()), &urlstring.0) else {
                    // Step 5.2 If newURL is failure, then throw a "SecurityError" DOMException.
                    return Err(Error::Security(Some("Invalid target URL".into())));
                };

                // Step 5.3 If document cannot have its URL rewritten to newURL,
                // then throw a "SecurityError" DOMException.
                if !document.can_have_its_url_rewritten(&url) {
                    return Err(Error::Security(Some(
                        "Document cannot have URL rewritten".into(),
                    )));
                }

                url
            },
            None => document.url(),
        };

        // Step 6. If history's relevant global object's navigable's allowed to perform a
        // navigation or history update returns blocked, then return.
        // TODO: https://github.com/servo/servo/issues/19159

        // Step 7. Let navigation be history's relevant global object's navigation API.
        // Step 8. Let continue be the result of firing a push/replace/reload navigate event at
        // navigation with navigationType set to historyHandling, isSameDocument set to true,
        // destinationURL set to newURL, and classicHistoryAPIState set to serializedData.
        // Step 9. If continue is false, then return.
        if let Some(navigation) = self.window.navigation_for_firing(cx) &&
            !navigation.fire_push_replace_reload_navigate_event(
                cx,
                navigation_type_for(history_handling),
                &new_url,
                true,
                &mut Default::default(),
                Some(serialized_data.clone()),
            )
        {
            return Ok(());
        }

        // Step 10. Run the URL and history update steps given document and newURL, with
        // serializedData set to serializedData and historyHandling set to historyHandling.
        self.url_and_history_update_steps(cx, new_url, Some(serialized_data), history_handling);
        Ok(())
    }

    /// <https://html.spec.whatwg.org/multipage/#url-and-history-update-steps>
    pub(crate) fn url_and_history_update_steps(
        &self,
        cx: &mut JSContext,
        new_url: ServoUrl,
        serialized_data: Option<Vec<u8>>,
        history_handling: NavigationHistoryBehavior,
    ) {
        let document = self.window.Document();

        // Step 4. If document's is initial about:blank is true, then set historyHandling to
        // "replace".
        let history_handling = if document.is_initial_about_blank() {
            NavigationHistoryBehavior::Replace
        } else {
            history_handling
        };

        // Step 3. Let newEntry be a new session history entry, with its serialized state set to
        // serializedData if it is not null, or activeEntry's classic history API state otherwise.
        let old_state_id = self.state_id.get();
        let state_id = match history_handling {
            NavigationHistoryBehavior::Replace => old_state_id.unwrap_or_else(HistoryStateId::new),
            _ => HistoryStateId::new(),
        };
        self.state_id.set(Some(state_id));
        let state_data = match (&serialized_data, history_handling) {
            (Some(data), _) => Some(data.clone()),
            (None, NavigationHistoryBehavior::Replace) => None,
            (None, _) => old_state_id.and_then(|old_state_id| self.serialized_state(old_state_id)),
        };
        if let Some(data) = state_data {
            let _ = self
                .window
                .as_global_scope()
                .resource_threads()
                .send(CoreResourceMsg::SetHistoryState(state_id, data));
        }

        // Step 9. Set document's latest entry to newEntry.
        // Step 10. Set navigable's active session history entry to newEntry.
        // Step 12-13. Append the following session history synchronous navigation steps
        // involving navigable to traversable: Finalize a same-document navigation.
        let message = match history_handling {
            NavigationHistoryBehavior::Replace => {
                ScriptToConstellationMessage::ReplaceHistoryState(state_id, new_url.clone())
            },
            _ => ScriptToConstellationMessage::PushHistoryState(state_id, new_url.clone()),
        };
        let _ = self
            .window
            .as_global_scope()
            .script_to_constellation_chan()
            .send(message);

        // Step 7. If serializedData is not null, then restore the history object state given
        // document and newEntry.
        if let Some(data) = serialized_data {
            let data = StructuredSerializedData {
                serialized: data,
                ..Default::default()
            };
            rooted!(&in(cx) let mut state = UndefinedValue());
            if structuredclone::read(cx, self.window.as_global_scope(), data, state.handle_mut())
                .is_err()
            {
                warn!("Error reading structuredclone data");
            }
            self.state.set(state.get());
        }

        // Step 8. Set the URL given document to newURL.
        document.set_url(new_url.clone());

        // Step 11. Update the navigation API entries for a same-document navigation given
        // document's relevant global object's navigation API, newEntry, and historyHandling.
        if let Some(navigation) = self.window.navigation_for_firing(cx) {
            navigation.update_entries_for_same_document_navigation(
                cx,
                new_url,
                None,
                navigation_type_for(history_handling),
            );
        }
    }

    fn serialized_state(&self, state_id: HistoryStateId) -> Option<Vec<u8>> {
        let (sender, receiver) =
            generic_channel::channel(self.global().time_profiler_chan().clone())?;
        let _ = self
            .window
            .as_global_scope()
            .resource_threads()
            .send(CoreResourceMsg::GetHistoryState(state_id, sender));
        receiver.recv().ok().flatten()
    }
}

impl HistoryMethods<crate::DomTypeHolder> for History {
    /// <https://html.spec.whatwg.org/multipage/#dom-history-state>
    fn GetState(&self, _cx: &mut JSContext, mut retval: MutableHandleValue) -> Fallible<()> {
        if !self.window.Document().is_fully_active() {
            return Err(Error::Security(Some("Document is not fully active".into())));
        }
        retval.set(self.state.get());
        Ok(())
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-history-length>
    fn GetLength(&self) -> Fallible<u32> {
        if !self.window.Document().is_fully_active() {
            return Err(Error::Security(Some("Document is not fully active".into())));
        }

        let Some((sender, recv)) =
            generic_channel::channel(self.global().time_profiler_chan().clone())
        else {
            return Err(Error::InvalidState(Some(
                "Failed to create channel to get session history length".into(),
            )));
        };

        let msg = ScriptToConstellationMessage::JointSessionHistoryLength(sender);

        self.window
            .as_global_scope()
            .script_to_constellation_chan()
            .send(msg)
            .map_err(|_| {
                Error::InvalidState(Some("Failed to send session history length request".into()))
            })?;

        recv.recv().map_err(|_| {
            Error::InvalidState(Some("Failed to receive session history length".into()))
        })
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-history-go>
    fn Go(&self, cx: &mut JSContext, delta: i32) -> ErrorResult {
        let direction = match delta.cmp(&0) {
            Ordering::Greater => TraversalDirection::Forward(delta as usize),
            Ordering::Less => TraversalDirection::Back(-delta as usize),
            Ordering::Equal => return self.window.Location(cx).Reload(cx),
        };

        self.traverse_history(direction)
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-history-back>
    fn Back(&self) -> ErrorResult {
        self.traverse_history(TraversalDirection::Back(1))
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-history-forward>
    fn Forward(&self) -> ErrorResult {
        self.traverse_history(TraversalDirection::Forward(1))
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-history-pushstate>
    fn PushState(
        &self,
        cx: &mut JSContext,
        data: HandleValue,
        _title: DOMString,
        url: Option<USVString>,
    ) -> ErrorResult {
        self.push_or_replace_state(cx, data, url, NavigationHistoryBehavior::Push)
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-history-replacestate>
    fn ReplaceState(
        &self,
        cx: &mut JSContext,
        data: HandleValue,
        _title: DOMString,
        url: Option<USVString>,
    ) -> ErrorResult {
        self.push_or_replace_state(cx, data, url, NavigationHistoryBehavior::Replace)
    }
}
