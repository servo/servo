/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::cell::Cell;
use std::rc::Rc;

use dom_struct::dom_struct;
use js::context::JSContext;
use js::jsapi::Heap;
use js::jsval::{JSVal, NullValue, UndefinedValue};
use js::rust::{HandleValue, MutableHandleValue};
use script_bindings::callback::ExceptionHandling;
use script_bindings::cell::DomRefCell;
use script_bindings::reflector::reflect_dom_object;
use script_bindings::settings_stack::run_a_script;
use servo_constellation_traits::{NavigationHistoryBehavior, StructuredSerializedData};
use servo_url::ServoUrl;
use stylo_atoms::Atom;
use url::Position;

use crate::dom::abortcontroller::AbortController;
use crate::dom::bindings::codegen::Bindings::NavigationBinding::{
    NavigationHistoryBehavior as IdlNavigationHistoryBehavior, NavigationMethods,
    NavigationNavigateOptions, NavigationReloadOptions, NavigationResult, NavigationType,
    NavigationUpdateCurrentEntryOptions,
};
use crate::dom::bindings::codegen::Bindings::WindowBinding::WindowMethods;
use crate::dom::bindings::error::{Error, ErrorInfo, ErrorResult, ErrorToJsval, Fallible};
use crate::dom::bindings::inheritance::Castable;
use crate::dom::bindings::refcounted::Trusted;
use crate::dom::bindings::reflector::DomGlobal;
use crate::dom::bindings::root::{AsHandleValue, Dom, DomRoot, MutNullableDom};
use crate::dom::bindings::str::USVString;
use crate::dom::bindings::structuredclone;
use crate::dom::bindings::trace::RootedTraceableBox;
use crate::dom::errorevent::ErrorEvent;
use crate::dom::event::{Event, EventBubbles, EventCancelable};
use crate::dom::eventtarget::EventTarget;
use crate::dom::formdata::FormData;
use crate::dom::globalscope::GlobalScope;
use crate::dom::navigateevent::{InterceptionState, NavigateEvent, NavigateEventInitValues};
use crate::dom::navigationcurrententrychangeevent::NavigationCurrentEntryChangeEvent;
use crate::dom::navigationdestination::NavigationDestination;
use crate::dom::navigationhistoryentry::NavigationHistoryEntry;
use crate::dom::navigationtransition::NavigationTransition;
use crate::dom::node::NodeTraits;
use crate::dom::promise::{Promise, RootedPromise, TracedPromise, wait_for_all};
use crate::dom::window::Window;
use crate::navigation::{NavigateOptions, UserNavigationInvolvement, navigate};
use crate::realms::enter_auto_realm;

/// <https://html.spec.whatwg.org/multipage/#she-navigation-api-state>
pub(crate) type NavigationApiState = Option<Vec<u8>>;

pub(crate) fn serialize_navigation_api_state(
    cx: &mut JSContext,
    value: HandleValue,
) -> Fallible<NavigationApiState> {
    if value.is_undefined() {
        return Ok(None);
    }
    Ok(Some(structuredclone::write(cx, value, None)?.serialized))
}

pub(crate) fn deserialize_navigation_api_state(
    cx: &mut JSContext,
    global: &GlobalScope,
    state: &NavigationApiState,
    mut retval: MutableHandleValue,
) -> Fallible<()> {
    let Some(serialized) = state else {
        retval.set(UndefinedValue());
        return Ok(());
    };
    let data = StructuredSerializedData {
        serialized: serialized.clone(),
        ..Default::default()
    };
    structuredclone::read(cx, global, data, retval)?;
    Ok(())
}

pub(crate) fn navigation_type_for(history_handling: NavigationHistoryBehavior) -> NavigationType {
    match history_handling {
        NavigationHistoryBehavior::Replace => NavigationType::Replace,
        NavigationHistoryBehavior::Push | NavigationHistoryBehavior::Auto => NavigationType::Push,
    }
}

/// <https://html.spec.whatwg.org/multipage/#navigation-api-method-tracker>
#[derive(JSTraceable, MallocSizeOf)]
#[cfg_attr(crown, crown::unrooted_must_root_lint::must_root)]
#[cfg_attr(crown, crown::unrooted_must_root_lint::allow_unrooted_in_rc)]
pub(crate) struct NavigationApiMethodTracker {
    /// <https://html.spec.whatwg.org/multipage/#navigation-api-method-tracker-info>
    #[ignore_malloc_size_of = "mozjs"]
    info: Heap<JSVal>,
    /// <https://html.spec.whatwg.org/multipage/#navigation-api-method-tracker-serialized-state>
    serialized_state: DomRefCell<Option<NavigationApiState>>,
    /// <https://html.spec.whatwg.org/multipage/#navigation-api-method-tracker-committed-to-entry>
    committed_to_entry: MutNullableDom<NavigationHistoryEntry>,
    /// <https://html.spec.whatwg.org/multipage/#navigation-api-method-tracker-committed-promise>
    committed_promise: TracedPromise,
    /// <https://html.spec.whatwg.org/multipage/#navigation-api-method-tracker-finished-promise>
    finished_promise: TracedPromise,
    /// <https://html.spec.whatwg.org/multipage/#navigation-api-method-tracker-pending>
    pending: Cell<bool>,
}

/// <https://html.spec.whatwg.org/multipage/#navigation-interface>
#[dom_struct]
pub(crate) struct Navigation {
    eventtarget: EventTarget,
    window: Dom<Window>,
    /// <https://html.spec.whatwg.org/multipage/#navigation-entry-list>
    entry_list: DomRefCell<Vec<Dom<NavigationHistoryEntry>>>,
    /// <https://html.spec.whatwg.org/multipage/#navigation-current-entry-index>
    current_entry_index: Cell<Option<usize>>,
    /// <https://html.spec.whatwg.org/multipage/#navigation-transition>
    transition: MutNullableDom<NavigationTransition>,
    /// <https://html.spec.whatwg.org/multipage/#ongoing-navigate-event>
    ongoing_navigate_event: MutNullableDom<NavigateEvent>,
    /// <https://html.spec.whatwg.org/multipage/#focus-changed-during-ongoing-navigation>
    focus_changed_during_ongoing_navigation: Cell<bool>,
    /// <https://html.spec.whatwg.org/multipage/#ongoing-api-method-tracker>
    #[conditional_malloc_size_of]
    ongoing_api_method_tracker: DomRefCell<Option<Rc<NavigationApiMethodTracker>>>,
}

impl Navigation {
    fn new_inherited(window: &Window) -> Navigation {
        Navigation {
            eventtarget: EventTarget::new_inherited(),
            window: Dom::from_ref(window),
            entry_list: Default::default(),
            current_entry_index: Cell::new(None),
            transition: Default::default(),
            ongoing_navigate_event: Default::default(),
            focus_changed_during_ongoing_navigation: Cell::new(false),
            ongoing_api_method_tracker: Default::default(),
        }
    }

    pub(crate) fn new(cx: &mut JSContext, window: &Window) -> DomRoot<Navigation> {
        let navigation =
            reflect_dom_object(cx, Box::new(Navigation::new_inherited(window)), window);
        navigation.initialize_entries_for_new_document(cx);
        navigation
    }

    /// <https://html.spec.whatwg.org/multipage/#initialize-the-navigation-api-entries-for-a-new-document>
    ///
    /// FIXME: The session history entries of other documents are not known to script yet, so the
    ///        entry list starts out with only the entry of the current document.
    fn initialize_entries_for_new_document(&self, cx: &mut JSContext) {
        // Step 1. Assert: navigation's entry list is empty.
        // Step 2. Assert: navigation's current entry index is −1.
        debug_assert!(self.entry_list.borrow().is_empty());
        // Step 3. If navigation has entries and events disabled, then return.
        if self.has_entries_and_events_disabled() {
            return;
        }
        // Step 4. For each newSHE of newSHEs: append a new NavigationHistoryEntry.
        let entry =
            NavigationHistoryEntry::new(cx, &self.window, self.window.get_url(), None, None);
        self.entry_list.borrow_mut().push(Dom::from_ref(&*entry));
        // Step 5. Set navigation's current entry index to the result of getting the navigation
        // API entry index of initialSHE within navigation.
        self.current_entry_index.set(Some(0));
    }

    /// <https://html.spec.whatwg.org/multipage/#has-entries-and-events-disabled>
    fn has_entries_and_events_disabled(&self) -> bool {
        // Step 1. Let document be navigation's relevant global object's associated Document.
        let document = self.window.Document();
        // Step 2. If document is not fully active, then return true.
        // Step 3. If document's is initial about:blank is true, then return true.
        // Step 4. If document's origin is opaque, then return true.
        // Step 5. Return false.
        !document.is_fully_active() ||
            document.is_initial_about_blank() ||
            !document.origin().is_tuple()
    }

    /// <https://html.spec.whatwg.org/multipage/#navigation-current-entry>
    fn current_entry(&self) -> Option<DomRoot<NavigationHistoryEntry>> {
        // Step 1. If navigation has entries and events disabled, then return null.
        if self.has_entries_and_events_disabled() {
            return None;
        }
        // Step 2. Assert: navigation's current entry index is not −1.
        // Step 3. Return navigation's entry list[navigation's current entry index].
        let index = self.current_entry_index.get()?;
        Some(self.entry_list.borrow()[index].as_rooted())
    }

    /// <https://html.spec.whatwg.org/multipage/#getting-the-navigation-api-entry-index>
    pub(crate) fn entry_index(&self, entry: &NavigationHistoryEntry) -> Option<usize> {
        self.entry_list
            .borrow()
            .iter()
            .position(|candidate| &**candidate == entry)
    }

    /// The navigation API state of the current session history entry, which is the
    /// serialization of `undefined` if there is no current entry.
    pub(crate) fn current_entry_state(&self) -> NavigationApiState {
        self.current_entry().and_then(|entry| entry.state())
    }

    pub(crate) fn set_focus_changed_during_ongoing_navigation(&self, value: bool) {
        self.focus_changed_during_ongoing_navigation.set(value);
    }

    pub(crate) fn take_focus_changed_during_ongoing_navigation(&self) -> bool {
        self.focus_changed_during_ongoing_navigation.replace(false)
    }

    /// <https://html.spec.whatwg.org/multipage/#update-the-navigation-api-entries-for-a-same-document-navigation>
    pub(crate) fn update_entries_for_same_document_navigation(
        &self,
        cx: &mut JSContext,
        url: ServoUrl,
        state: NavigationApiState,
        navigation_type: NavigationType,
    ) {
        // Step 1. If navigation has entries and events disabled, then return.
        if self.has_entries_and_events_disabled() {
            return;
        }
        // Step 2. Let oldCurrentNHE be the current entry of navigation.
        let Some(old_current_entry) = self.current_entry() else {
            return;
        };
        let Some(current_index) = self.current_entry_index.get() else {
            return;
        };
        // Step 3. Let disposedNHEs be a new empty list.
        let mut disposed_entries = vec![];
        match navigation_type {
            // Step 4. If navigationType is "traverse": ...
            // TODO: Same-document traversals do not update the entry list yet.
            NavigationType::Traverse => return,
            // Step 5. Otherwise, if navigationType is "push":
            NavigationType::Push => {
                // Step 5.1. Set navigation's current entry index to navigation's current
                // entry index + 1.
                self.current_entry_index.set(Some(current_index + 1));
                // Step 5.2-5.4. Remove all entries after the old current entry, adding them
                // to disposedNHEs.
                disposed_entries.extend(
                    self.entry_list
                        .borrow_mut()
                        .drain(current_index + 1..)
                        .map(|entry| entry.as_rooted()),
                );
            },
            // Step 6. Otherwise, if navigationType is "replace":
            NavigationType::Replace => {
                // Step 6.1. Append oldCurrentNHE to disposedNHEs.
                disposed_entries.push(old_current_entry.clone());
            },
            NavigationType::Reload => {},
        }
        // Step 7. If navigationType is "push" or "replace":
        if matches!(
            navigation_type,
            NavigationType::Push | NavigationType::Replace
        ) {
            // Note: The navigation API key is kept when the session history entry is replaced.
            let key = (navigation_type == NavigationType::Replace)
                .then(|| old_current_entry.key().clone());
            // Step 7.1. Let newNHE be a new NavigationHistoryEntry created in the relevant realm
            // of navigation.
            // Step 7.2. Set newNHE's session history entry to destinationSHE.
            let new_entry = NavigationHistoryEntry::new(cx, &self.window, url, key, state);
            // Step 7.3. Set navigation's entry list[navigation's current entry index] to newNHE.
            let mut entry_list = self.entry_list.borrow_mut();
            if navigation_type == NavigationType::Push {
                entry_list.push(Dom::from_ref(&*new_entry));
            } else {
                entry_list[current_index] = Dom::from_ref(&*new_entry);
            }
        }
        // Step 8. If navigation's ongoing API method tracker is non-null, then notify about the
        // committed-to entry given navigation's ongoing API method tracker and the current entry
        // of navigation.
        let api_method_tracker = self.ongoing_api_method_tracker.borrow().clone();
        if let (Some(tracker), Some(current_entry)) = (&api_method_tracker, self.current_entry()) {
            self.notify_about_the_committed_to_entry(cx, tracker, &current_entry);
        }
        // Step 9. Let navigateEvent be navigation's ongoing navigate event.
        let navigate_event = self.ongoing_navigate_event.get();
        // Step 10. Let apiMethodTracker be navigation's ongoing API method tracker.
        // Step 11. Prepare to run script given navigation's relevant settings object.
        let global = self.global();
        let mut realm = enter_auto_realm(cx, &*global);
        run_a_script::<crate::DomTypeHolder, _, _>(&mut realm, &global, |cx| {
            // Step 12. Fire an event named currententrychange at navigation using
            // NavigationCurrentEntryChangeEvent, with its navigationType attribute initialized
            // to navigationType and its from initialized to oldCurrentNHE.
            NavigationCurrentEntryChangeEvent::fire(
                cx,
                &self.window,
                self.upcast(),
                Some(navigation_type),
                &old_current_entry,
            );
            // Step 13. For each disposedNHE of disposedNHEs: fire an event named dispose at
            // disposedNHE.
            for entry in disposed_entries {
                Event::new(
                    cx,
                    &global,
                    Atom::from("dispose"),
                    EventBubbles::DoesNotBubble,
                    EventCancelable::NotCancelable,
                )
                .fire(cx, entry.upcast());
            }
            // Step 14. Run the navigate event intercept commit handler steps given navigation,
            // navigateEvent, and apiMethodTracker.
            if let Some(navigate_event) = navigate_event {
                self.run_intercept_commit_handler_steps(cx, &navigate_event);
            }
            // Step 15. Clean up after running script given navigation's relevant settings
            // object.
        });
    }

    /// <https://html.spec.whatwg.org/multipage/#navigate-event-intercept-commit-handler-steps>
    fn run_intercept_commit_handler_steps(&self, cx: &mut JSContext, event: &NavigateEvent) {
        let global = self.global();
        // Step 1. Let promisesList be an empty list.
        // Step 2. For each handler of event's navigation handler list: append the result of
        // invoking handler with an empty arguments list to promisesList.
        let mut promises: Vec<RootedPromise> = event
            .navigation_handlers(cx)
            .iter()
            .map(|handler| {
                handler
                    .Call__(cx, ExceptionHandling::Rethrow)
                    .unwrap_or_else(|error| {
                        let promise = Promise::new(cx, &global);
                        promise.reject_error(cx, error);
                        promise
                    })
            })
            .collect();
        // Step 3. If promisesList's size is 0, then set promisesList to « a promise resolved
        // with undefined ».
        if promises.is_empty() {
            promises.push(Promise::new_resolved(cx, &global, ()));
        }
        // Step 4. Wait for all of promisesList, with the following success steps:
        let navigation = Trusted::new(self);
        let navigate_event = Trusted::new(event);
        let success_steps = Rc::new(move |cx: &mut JSContext, _: Vec<HandleValue>| {
            let navigation = navigation.root();
            let event = navigate_event.root();
            // Step 4.1. If event's relevant global object's associated Document is not fully
            // active, then abort these steps.
            if !navigation.window.Document().is_fully_active() {
                return;
            }
            // Step 4.2. If event's abort controller's signal is aborted, then abort these steps.
            if event.is_aborted() {
                return;
            }
            // Step 4.3. Assert: event equals navigation's ongoing navigate event.
            debug_assert!(navigation.ongoing_navigate_event.get().as_deref() == Some(&*event));
            // Step 4.4. Set navigation's ongoing navigate event to null.
            navigation.ongoing_navigate_event.set(None);
            // Step 4.6. If apiMethodTracker is non-null, then resolve the finished promise for
            // apiMethodTracker.
            // Reordered per <https://github.com/whatwg/html/pull/12622>.
            let tracker = navigation.ongoing_api_method_tracker.borrow().clone();
            if let Some(tracker) = tracker {
                navigation.resolve_the_finished_promise(cx, &tracker);
            }
            // Step 4.5. Finish event given true.
            event.finish(cx, true);
            // Step 4.7. Fire an event named navigatesuccess at navigation.
            navigation
                .upcast::<EventTarget>()
                .fire_event(cx, Atom::from("navigatesuccess"));
            // Step 4.8. If navigation's transition is not null, then resolve navigation's
            // transition's finished promise with undefined.
            // Step 4.9. Set navigation's transition to null.
            if let Some(transition) = navigation.transition.take() {
                transition.finished_promise(cx).resolve_native(cx, &());
            }
        });
        // and the following failure step given reason:
        let navigation = Trusted::new(self);
        let navigate_event = Trusted::new(event);
        let failure_steps = Rc::new(move |cx: &mut JSContext, reason: HandleValue| {
            // Step 4.1. Process navigate event handler failure given event and reason.
            navigation.root().process_navigate_event_handler_failure(
                cx,
                &navigate_event.root(),
                reason,
            );
        });
        let mut realm = enter_auto_realm(cx, &*global);
        wait_for_all(
            &mut realm.current_realm(),
            &global,
            promises,
            success_steps,
            failure_steps,
        );
    }

    /// <https://html.spec.whatwg.org/multipage/#process-navigate-event-handler-failure>
    fn process_navigate_event_handler_failure(
        &self,
        cx: &mut JSContext,
        event: &NavigateEvent,
        reason: HandleValue,
    ) {
        // Step 1. If event's relevant global object's associated Document is not fully active,
        // then return.
        if !self.window.Document().is_fully_active() {
            return;
        }
        // Step 2. If event's abort controller's signal is aborted, then return.
        if event.is_aborted() {
            return;
        }
        // Step 3. Assert: event is event's relevant global object's navigation API's ongoing
        // navigate event.
        debug_assert!(self.ongoing_navigate_event.get().as_deref() == Some(event));
        // Step 4. If event's interception state is not "intercepted", then finish event given
        // false.
        if event.interception_state() != InterceptionState::Intercepted {
            event.finish(cx, false);
        }
        // Step 5. Abort event given reason.
        self.abort_navigate_event(cx, event, reason);
    }

    /// <https://html.spec.whatwg.org/multipage/#abort-the-ongoing-navigation>
    fn abort_the_ongoing_navigation(&self, cx: &mut JSContext) {
        // Step 1. Let event be navigation's ongoing navigate event.
        // Step 2. Assert: event is not null.
        let event = self
            .ongoing_navigate_event
            .get()
            .expect("Must have an ongoing navigate event");
        // Step 3. Set navigation's focus changed during ongoing navigation to false.
        self.focus_changed_during_ongoing_navigation.set(false);
        // Step 4. Set navigation's suppress normal scroll restoration during ongoing navigation
        // to false.
        // Step 5. If error was not given, then let error be a new "AbortError" DOMException
        // created in navigation's relevant realm.
        rooted!(&in(cx) let mut error = UndefinedValue());
        Error::Abort(Some("Navigation was aborted".into())).to_jsval(
            cx,
            &self.global(),
            error.handle_mut(),
        );
        // Step 6. If event's dispatch flag is set, then set event's canceled flag to true.
        let dom_event = event.upcast::<Event>();
        if dom_event.dispatching() {
            dom_event.set_canceled_flag();
        }
        // Step 7. Abort event given error.
        self.abort_navigate_event(cx, &event, error.handle());
    }

    /// <https://html.spec.whatwg.org/multipage/#abort-a-navigateevent>
    fn abort_navigate_event(&self, cx: &mut JSContext, event: &NavigateEvent, reason: HandleValue) {
        // Step 1. Let navigation be event's relevant global object's navigation API.
        // Step 2. Set navigation's ongoing navigate event to null.
        self.ongoing_navigate_event.set(None);
        // Step 5. Let apiMethodTracker be navigation's ongoing API method tracker.
        // Step 6. If apiMethodTracker is non-null, then reject the finished promise for
        // apiMethodTracker with reason.
        // Reordered per <https://github.com/whatwg/html/pull/12622>.
        let tracker = self.ongoing_api_method_tracker.borrow().clone();
        if let Some(tracker) = tracker {
            self.reject_the_finished_promise(cx, &tracker, reason);
        }
        // Step 3. Signal abort on event's abort controller given reason.
        let global = self.global();
        if let Some(abort_controller) = event.abort_controller() {
            let mut realm = enter_auto_realm(cx, &*global);
            abort_controller.signal_abort(&mut realm.current_realm(), reason);
        }
        // Step 4. Let errorInfo be the result of extracting error information from reason.
        let error_info = ErrorInfo::from_value(cx, reason);
        // Step 7. Fire an event named navigateerror at navigation using ErrorEvent, with
        // additional attributes initialized according to errorInfo.
        ErrorEvent::new(
            cx,
            &global,
            Atom::from("navigateerror"),
            EventBubbles::DoesNotBubble,
            EventCancelable::NotCancelable,
            error_info.message.into(),
            error_info.filename.into(),
            error_info.lineno,
            error_info.column,
            reason,
        )
        .upcast::<Event>()
        .fire(cx, self.upcast());
        // Step 8. If navigation's transition is null, then return.
        // Step 11. Set navigation's transition to null.
        let Some(transition) = self.transition.take() else {
            return;
        };
        // Step 9. Reject navigation's transition's committed promise with reason.
        transition.committed_promise(cx).reject(cx, reason);
        // Step 10. Reject navigation's transition's finished promise with reason.
        transition.finished_promise(cx).reject(cx, reason);
    }

    /// <https://html.spec.whatwg.org/multipage/#inform-the-navigation-api-about-aborting-navigation>
    pub(crate) fn inform_about_aborting_navigation(&self, cx: &mut JSContext) {
        // Step 2. Let navigation be navigable's active window's navigation API.
        // Step 3. While navigation's ongoing navigate event is not null: abort the ongoing
        // navigation given navigation.
        while self.ongoing_navigate_event.get().is_some() {
            self.abort_the_ongoing_navigation(cx);
        }
    }

    /// <https://html.spec.whatwg.org/multipage/#set-up-a-navigate/reload-api-method-tracker>
    fn set_up_navigate_reload_api_method_tracker(
        &self,
        cx: &mut JSContext,
        info: HandleValue,
        serialized_state: NavigationApiState,
    ) -> (Rc<NavigationApiMethodTracker>, RootedPromise, RootedPromise) {
        // Step 1. Let committedPromise and finishedPromise be new promises created in
        // navigation's relevant realm.
        let global = self.global();
        let committed_promise = Promise::new(cx, &global);
        let finished_promise = Promise::new(cx, &global);
        // Step 2. Mark as handled finishedPromise.
        finished_promise.set_promise_is_handled(cx);
        // Step 3. Return a new navigation API method tracker.
        let tracker = Rc::new(NavigationApiMethodTracker {
            info: Heap::default(),
            serialized_state: DomRefCell::new(Some(serialized_state)),
            committed_to_entry: Default::default(),
            committed_promise: committed_promise.to_traced(),
            finished_promise: finished_promise.to_traced(),
            pending: Cell::new(!self.has_entries_and_events_disabled()),
        });
        tracker.info.set(info.get());
        (tracker, committed_promise, finished_promise)
    }

    /// <https://html.spec.whatwg.org/multipage/#navigation-api-method-tracker-clean-up>
    fn clean_up_api_method_tracker(&self, tracker: &Rc<NavigationApiMethodTracker>) {
        // Step 1. Let navigation be apiMethodTracker's navigation object.
        // Step 2. If navigation's ongoing API method tracker is apiMethodTracker, then set
        // navigation's ongoing API method tracker to null.
        let mut ongoing = self.ongoing_api_method_tracker.borrow_mut();
        if ongoing
            .as_ref()
            .is_some_and(|ongoing| Rc::ptr_eq(ongoing, tracker))
        {
            *ongoing = None;
        }
        // Step 3. Otherwise: remove the upcoming traverse API method tracker.
        // TODO: Traversals are not supported yet.
    }

    /// <https://html.spec.whatwg.org/multipage/#notify-about-the-committed-to-entry>
    fn notify_about_the_committed_to_entry(
        &self,
        cx: &mut JSContext,
        tracker: &NavigationApiMethodTracker,
        entry: &NavigationHistoryEntry,
    ) {
        // Step 1. Set apiMethodTracker's committed-to entry to nhe.
        tracker.committed_to_entry.set(Some(entry));
        // Step 2. If apiMethodTracker's serialized state is not null, then set nhe's session
        // history entry's navigation API state to apiMethodTracker's serialized state.
        if let Some(state) = tracker.serialized_state.borrow_mut().take() {
            entry.set_state(state);
        }
        // Step 3. Resolve apiMethodTracker's committed promise with nhe.
        tracker
            .committed_promise
            .root(cx)
            .resolve_native(cx, &DomRoot::from_ref(entry));
    }

    /// <https://html.spec.whatwg.org/multipage/#resolve-the-finished-promise>
    fn resolve_the_finished_promise(
        &self,
        cx: &mut JSContext,
        tracker: &Rc<NavigationApiMethodTracker>,
    ) {
        // Step 1. Assert: apiMethodTracker's committed-to entry is not null.
        let entry = tracker
            .committed_to_entry
            .get()
            .expect("Must have a committed-to entry");
        // Step 2. Resolve apiMethodTracker's finished promise with its committed-to entry.
        tracker.finished_promise.root(cx).resolve_native(cx, &entry);
        // Step 3. Clean up apiMethodTracker.
        self.clean_up_api_method_tracker(tracker);
    }

    /// <https://html.spec.whatwg.org/multipage/#reject-the-finished-promise>
    fn reject_the_finished_promise(
        &self,
        cx: &mut JSContext,
        tracker: &Rc<NavigationApiMethodTracker>,
        exception: HandleValue,
    ) {
        // Step 1. Reject apiMethodTracker's committed promise with exception.
        tracker.committed_promise.root(cx).reject(cx, exception);
        // Step 2. Reject apiMethodTracker's finished promise with exception.
        tracker.finished_promise.root(cx).reject(cx, exception);
        // Step 3. Clean up apiMethodTracker.
        self.clean_up_api_method_tracker(tracker);
    }

    /// <https://html.spec.whatwg.org/multipage/#fire-a-push/replace/reload-navigate-event>
    pub(crate) fn fire_push_replace_reload_navigate_event(
        &self,
        cx: &mut JSContext,
        navigation_type: NavigationType,
        destination_url: &ServoUrl,
        is_same_document: bool,
        options: &mut NavigateOptions,
        classic_history_api_state: Option<Vec<u8>>,
    ) -> bool {
        // Step 1. Let document be navigation's relevant global object's associated Document.
        let document = self.window.Document();
        // Step 2. Inform the navigation API about aborting navigation in document's node
        // navigable.
        self.inform_about_aborting_navigation(cx);
        // Step 3. If navigation has entries and events disabled, and apiMethodTracker is not
        // null:
        if self.has_entries_and_events_disabled() &&
            let Some(tracker) = options.api_method_tracker.take()
        {
            // Step 3.1. Set apiMethodTracker's pending to false.
            tracker.pending.set(false);
            // Step 3.2. Set apiMethodTracker to null.
        }
        // Step 4. If document is not fully active, then return false.
        if !document.is_fully_active() {
            return false;
        }
        // Step 5. Let event be the result of creating an event given NavigateEvent, in
        // navigation's relevant realm.
        // Step 6. Set event's classic history API state to classicHistoryAPIState.
        // Note: the event is created in the inner navigate event firing algorithm.
        // Step 7. Let destination be a new NavigationDestination created in navigation's
        // relevant realm.
        // Step 8-11. Set destination's URL, entry, state and is same document.
        let state = match options.navigation_api_state.take() {
            Some(state) => state,
            None => {
                // The default navigation API state is StructuredSerializeForStorage(null).
                rooted!(&in(cx) let null = NullValue());
                serialize_navigation_api_state(cx, null.handle()).unwrap_or_default()
            },
        };
        let destination = NavigationDestination::new(
            cx,
            &self.window,
            destination_url.clone(),
            None,
            state,
            is_same_document,
        );
        // Step 12. Return the result of performing the inner navigate event firing algorithm
        // given navigation, navigationType, event, destination, userInvolvement, sourceElement,
        // formDataEntryList, null, and apiMethodTracker.
        self.inner_navigate_event_firing(
            cx,
            navigation_type,
            &destination,
            options,
            classic_history_api_state,
        )
    }

    /// <https://html.spec.whatwg.org/multipage/#inner-navigate-event-firing-algorithm>
    fn inner_navigate_event_firing(
        &self,
        cx: &mut JSContext,
        navigation_type: NavigationType,
        destination: &NavigationDestination,
        options: &mut NavigateOptions,
        classic_history_api_state: Option<Vec<u8>>,
    ) -> bool {
        // Step 1. If navigation has entries and events disabled, then return true.
        if self.has_entries_and_events_disabled() {
            return true;
        }
        // Step 2. Assert: navigation's ongoing API method tracker is null.
        debug_assert!(self.ongoing_api_method_tracker.borrow().is_none());
        // Step 3. If destination's entry is non-null: ...
        // TODO: Traversals do not fire navigate events yet.
        // Step 4. If apiMethodTracker is not null:
        let api_method_tracker = options.api_method_tracker.take();
        if let Some(tracker) = &api_method_tracker {
            // Step 4.1. Set navigation's ongoing API method tracker to apiMethodTracker.
            *self.ongoing_api_method_tracker.borrow_mut() = Some(tracker.clone());
            // Step 4.2. Set apiMethodTracker's pending to false.
            tracker.pending.set(false);
        }
        // Step 5. Let navigable be navigation's relevant global object's navigable.
        // Step 6. Let document be navigation's relevant global object's associated Document.
        let document = self.window.Document();
        let current_url = document.url();
        // Step 7. If document can have its URL rewritten to destination's URL, and either
        // destination's is same document is true or navigationType is not "traverse", then
        // initialize event's canIntercept to true. Otherwise, initialize it to false.
        let can_intercept = document.can_have_its_url_rewritten(destination.url()) &&
            (destination.is_same_document() || navigation_type != NavigationType::Traverse);
        // Step 8. Let traverseCanBeCanceled be ...
        // Step 9. If either navigationType is not "traverse" or traverseCanBeCanceled is true,
        // then initialize event's cancelable to true. Otherwise, initialize it to false.
        // TODO: Traversals do not fire navigate events yet.
        let cancelable = navigation_type != NavigationType::Traverse;
        // Step 13. If apiMethodTracker is not null, then initialize event's info to
        // apiMethodTracker's info. Otherwise, initialize it to undefined.
        rooted!(&in(cx) let mut info = UndefinedValue());
        if let Some(tracker) = &api_method_tracker {
            info.set(tracker.info.get());
        }
        // Step 15. If sourceElement is non-null and sourceElement's node document's origin and
        // document's origin are not same origin-domain, then set sourceElement to null.
        let source_element = options.source_element.take().filter(|element| {
            element
                .owner_document()
                .origin()
                .same_origin_domain(&document.origin())
        });
        // Step 17. Set event's abort controller to a new AbortController created in
        // navigation's relevant realm.
        let abort_controller = AbortController::new_with_proto(cx, &self.global(), None);
        // Step 19. Let currentURL be document's URL.
        // Step 20. If all of the following are true: event's classic history API state is
        // null; destination's is same document is true; destination's URL equals currentURL
        // with exclude fragments set to true; and destination's URL's fragment is not identical
        // to currentURL's fragment, then initialize event's hashChange to true.
        let hash_change = classic_history_api_state.is_none() &&
            destination.is_same_document() &&
            destination.url().as_url()[..Position::AfterQuery] ==
                current_url.as_url()[..Position::AfterQuery] &&
            destination.url().fragment() != current_url.fragment();
        // Step 21. If userInvolvement is not "none", then initialize event's userInitiated to
        // true. Otherwise, initialize it to false.
        let user_initiated = options.user_involvement != UserNavigationInvolvement::None;
        // Step 22. If formDataEntryList is not null, then initialize event's formData to a new
        // FormData created in navigation's relevant realm, associated to formDataEntryList.
        let form_data = options
            .form_data_entry_list
            .take()
            .map(|entries| FormData::new(cx, Some(entries), &self.global()));
        // Step 10-14, 16, 18. Initialize the remaining attributes of the event.
        let event = NavigateEvent::new_for_firing(
            cx,
            &self.window,
            NavigateEventInitValues {
                navigation_type,
                destination,
                can_intercept,
                cancelable,
                user_initiated,
                hash_change,
                abort_controller: &abort_controller,
                form_data: form_data.as_deref(),
                download_request: None,
                info: info.handle(),
                source_element: source_element.as_deref(),
                classic_history_api_state,
            },
        );
        // Step 23. Assert: navigation's ongoing navigate event is null.
        debug_assert!(self.ongoing_navigate_event.get().is_none());
        // Step 24. Set navigation's ongoing navigate event to event.
        self.ongoing_navigate_event.set(Some(&event));
        // Step 25. Set navigation's focus changed during ongoing navigation to false.
        self.focus_changed_during_ongoing_navigation.set(false);
        // Step 26. Set navigation's suppress normal scroll restoration during ongoing navigation
        // to false.
        // Step 27. Let dispatchResult be the result of dispatching event at navigation.
        let dispatch_result = event.upcast::<Event>().fire(cx, self.upcast());
        // Step 28. If dispatchResult is false:
        if !dispatch_result {
            // Step 28.1. If navigationType is "traverse", then consume history-action user
            // activation given navigation's relevant global object.
            // Step 28.2. If event's abort controller's signal is not aborted, then abort the
            // ongoing navigation given navigation.
            if !event.is_aborted() {
                self.abort_the_ongoing_navigation(cx);
            }
            // Step 28.3. Return false.
            return false;
        }
        // Step 29. If event's interception state is not "none":
        if event.interception_state() != InterceptionState::None {
            // Step 29.1. Let fromNHE be the current entry of navigation.
            // Step 29.2. Assert: fromNHE is not null.
            let from = self.current_entry().expect("Must have a current entry");
            // Step 29.3. Set navigation's transition to a new NavigationTransition.
            let transition =
                NavigationTransition::new(cx, &self.window, navigation_type, &from, destination);
            self.transition.set(Some(&transition));
            // Step 29.4. If event's navigation precommit handler list is empty then commit event
            // given apiMethodTracker.
            // TODO: Precommit handlers are not supported yet.
            self.commit_navigate_event(cx, &event, api_method_tracker.as_ref());
        }
        // Step 30. If event's interception state is "none", then return true.
        // Step 31. Return false.
        event.interception_state() == InterceptionState::None
    }

    /// <https://html.spec.whatwg.org/multipage/#navigateevent-commit>
    fn commit_navigate_event(
        &self,
        cx: &mut JSContext,
        event: &NavigateEvent,
        api_method_tracker: Option<&Rc<NavigationApiMethodTracker>>,
    ) {
        // Step 1. Let navigation be event's target.
        // Step 2. Let navigable be event's relevant global object's navigable.
        // Step 3. If event's relevant global object's associated Document is not fully active,
        // then return.
        let document = self.window.Document();
        if !document.is_fully_active() {
            return;
        }
        // Step 4. If event's abort controller's signal is aborted, then return.
        if event.is_aborted() {
            return;
        }
        // Step 5. Let endResultIsSameDocument be true if event's interception state is not
        // "none" or event's destination's is same document is true.
        let destination = event.destination();
        let end_result_is_same_document =
            event.interception_state() != InterceptionState::None || destination.is_same_document();
        // Step 6. Prepare to run script given navigation's relevant settings object.
        let global = self.global();
        let mut realm = enter_auto_realm(cx, &*global);
        run_a_script::<crate::DomTypeHolder, _, _>(&mut realm, &global, |cx| {
            // Step 7. If event's interception state is not "none":
            if event.interception_state() != InterceptionState::None {
                // Step 7.1. Set event's interception state to "committed".
                event.set_interception_state(InterceptionState::Committed);
                // Step 7.2. Switch on event's navigationType:
                match event.navigation_type() {
                    // "push" / "replace": Run the URL and history update steps given event's
                    // relevant global object's associated Document and event's destination's URL,
                    // with serializedData set to event's classic history API state and
                    // historyHandling set to event's navigationType.
                    navigation_type @ (NavigationType::Push | NavigationType::Replace) => {
                        let history_handling = if navigation_type == NavigationType::Push {
                            NavigationHistoryBehavior::Push
                        } else {
                            NavigationHistoryBehavior::Replace
                        };
                        document.history(cx).url_and_history_update_steps(
                            cx,
                            destination.url().clone(),
                            event.take_classic_history_api_state(),
                            history_handling,
                        );
                    },
                    // "reload": Update the navigation API entries for a same-document navigation
                    // given navigation, navigable's active session history entry, and "reload".
                    NavigationType::Reload => {
                        self.update_entries_for_same_document_navigation(
                            cx,
                            document.url(),
                            None,
                            NavigationType::Reload,
                        );
                    },
                    // "traverse": TODO: Traversals do not fire navigate events yet.
                    NavigationType::Traverse => {},
                }
            }
            // Step 8. If navigation's transition is not null, then resolve navigation's
            // transition's committed promise with undefined.
            if let Some(transition) = self.transition.get() {
                transition.committed_promise(cx).resolve_native(cx, &());
            }
            // Step 9. If endResultIsSameDocument is false and apiMethodTracker is non-null, then
            // clean up apiMethodTracker.
            if !end_result_is_same_document && let Some(tracker) = api_method_tracker {
                self.clean_up_api_method_tracker(tracker);
            }
            // Step 10. Clean up after running script given navigation's relevant settings object.
        });
    }

    /// <https://html.spec.whatwg.org/multipage/#navigation-api-method-tracker-derived-result>
    fn api_method_tracker_derived_result(
        &self,
        cx: &mut JSContext,
        tracker: &NavigationApiMethodTracker,
        committed_promise: RootedPromise,
        finished_promise: RootedPromise,
    ) -> RootedTraceableBox<NavigationResult> {
        // Step 1. If apiMethodTracker is pending, then return an early error result for an
        // "AbortError" DOMException.
        if tracker.pending.get() {
            return self
                .early_error_result(cx, Error::Abort(Some("Navigation was aborted".into())));
        }
        // Step 2. Return a NavigationResult dictionary instance given by «[ "committed" →
        // apiMethodTracker's committed promise, "finished" → apiMethodTracker's finished promise
        // ]».
        RootedTraceableBox::new(NavigationResult {
            committed: Some(committed_promise.to_traced()),
            finished: Some(finished_promise.to_traced()),
        })
    }

    /// <https://html.spec.whatwg.org/multipage/#early-error-result>
    fn early_error_result(
        &self,
        cx: &mut JSContext,
        error: Error,
    ) -> RootedTraceableBox<NavigationResult> {
        let global = self.global();
        rooted!(&in(cx) let mut exception = UndefinedValue());
        error.to_jsval(cx, &global, exception.handle_mut());
        let committed = Promise::new_rejected(cx, &global, exception.handle());
        let finished = Promise::new_rejected(cx, &global, exception.handle());
        RootedTraceableBox::new(NavigationResult {
            committed: Some(committed.to_traced()),
            finished: Some(finished.to_traced()),
        })
    }
}

impl NavigationMethods<crate::DomTypeHolder> for Navigation {
    /// <https://html.spec.whatwg.org/multipage/#dom-navigation-entries>
    fn Entries(&self) -> Vec<DomRoot<NavigationHistoryEntry>> {
        // Step 1. If this has entries and events disabled, then return the empty list.
        if self.has_entries_and_events_disabled() {
            return vec![];
        }
        // Step 2. Return this's entry list.
        self.entry_list
            .borrow()
            .iter()
            .map(|entry| entry.as_rooted())
            .collect()
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-navigation-currententry>
    fn GetCurrentEntry(&self) -> Option<DomRoot<NavigationHistoryEntry>> {
        self.current_entry()
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-navigation-updatecurrententry>
    fn UpdateCurrentEntry(
        &self,
        cx: &mut JSContext,
        options: &NavigationUpdateCurrentEntryOptions,
    ) -> ErrorResult {
        // Step 1. Let current be the current entry of this.
        // Step 2. If current is null, then throw an "InvalidStateError" DOMException.
        let Some(current) = self.current_entry() else {
            return Err(Error::InvalidState(Some("No current entry".into())));
        };
        // Step 3. Let serializedState be StructuredSerializeForStorage(options["state"]),
        // rethrowing any exceptions.
        let serialized_state = serialize_navigation_api_state(cx, options.state.as_handle_value())?;
        // Step 4. Set current's session history entry's navigation API state to
        // serializedState.
        current.set_state(serialized_state);
        // Step 5. Fire an event named currententrychange at this using
        // NavigationCurrentEntryChangeEvent, with its navigationType attribute initialized to
        // null and its from initialized to current.
        NavigationCurrentEntryChangeEvent::fire(cx, &self.window, self.upcast(), None, &current);
        Ok(())
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-navigation-transition>
    fn GetTransition(&self) -> Option<DomRoot<NavigationTransition>> {
        self.transition.get()
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-navigation-cangoback>
    fn CanGoBack(&self) -> bool {
        // Step 1. If this has entries and events disabled, then return false.
        if self.has_entries_and_events_disabled() {
            return false;
        }
        // Step 2. Assert: this's current entry index is not −1.
        // Step 3. If this's current entry index is 0, then return false.
        // Step 4. Return true.
        self.current_entry_index
            .get()
            .is_some_and(|index| index > 0)
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-navigation-cangoforward>
    fn CanGoForward(&self) -> bool {
        // Step 1. If this has entries and events disabled, then return false.
        if self.has_entries_and_events_disabled() {
            return false;
        }
        // Step 2. Assert: this's current entry index is not −1.
        // Step 3. If this's current entry index is equal to this's entry list's size − 1, then
        // return false.
        // Step 4. Return true.
        self.current_entry_index
            .get()
            .is_some_and(|index| index + 1 < self.entry_list.borrow().len())
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-navigation-navigate>
    fn Navigate(
        &self,
        cx: &mut JSContext,
        url: USVString,
        options: &NavigationNavigateOptions,
    ) -> RootedTraceableBox<NavigationResult> {
        let document = self.window.Document();
        // Step 1. Let urlRecord be the result of parsing a URL given url, relative to this's
        // relevant settings object.
        // Step 2. If urlRecord is failure, then return an early error result for a
        // "SyntaxError" DOMException.
        let Ok(url) = document.encoding_parse_a_url(&url) else {
            return self.early_error_result(cx, Error::Syntax(Some("Invalid URL".into())));
        };
        // Step 3. If urlRecord's scheme is "javascript", then return an early error result for
        // a "NotSupportedError" DOMException.
        if url.scheme() == "javascript" {
            return self.early_error_result(
                cx,
                Error::NotSupported(Some("Cannot navigate to a javascript: URL".into())),
            );
        }
        // Step 4. Let document be this's relevant global object's associated Document.
        // Step 5. If options["history"] is "push", and the navigation must be a replace given
        // urlRecord and document, then return an early error result for a "NotSupportedError"
        // DOMException.
        if options.history == IdlNavigationHistoryBehavior::Push &&
            document.is_initial_about_blank()
        {
            return self.early_error_result(
                cx,
                Error::NotSupported(Some("Initial about:blank document must be replaced".into())),
            );
        }
        // Step 6. Let state be options["state"], if it exists; otherwise, undefined.
        // Step 7. Let serializedState be StructuredSerializeForStorage(state). If this throws
        // an exception, then return an early error result for that exception.
        let serialized_state =
            match serialize_navigation_api_state(cx, options.state.as_handle_value()) {
                Ok(state) => state,
                Err(error) => return self.early_error_result(cx, error),
            };
        // Step 8. If document is not fully active, then return an early error result for an
        // "InvalidStateError" DOMException.
        // Step 9. If document's unload counter is greater than 0, then return an early error
        // result for an "InvalidStateError" DOMException.
        if !document.is_fully_active() || document.is_prompting_or_unloading() {
            return self.early_error_result(
                cx,
                Error::InvalidState(Some("Document is not fully active or is unloading".into())),
            );
        }
        // Step 10. Let info be options["info"], if it exists; otherwise, undefined.
        // Step 11. Let apiMethodTracker be the result of setting up a navigate/reload API method
        // tracker for this given info and serializedState.
        let (tracker, committed_promise, finished_promise) = self
            .set_up_navigate_reload_api_method_tracker(
                cx,
                options.parent.info.as_handle_value(),
                serialized_state.clone(),
            );
        // Step 12. Navigate document's node navigable to urlRecord using document, with
        // historyHandling set to options["history"], navigationAPIState set to serializedState,
        // and apiMethodTracker set to apiMethodTracker.
        let history_handling = match options.history {
            IdlNavigationHistoryBehavior::Auto => NavigationHistoryBehavior::Auto,
            IdlNavigationHistoryBehavior::Push => NavigationHistoryBehavior::Push,
            IdlNavigationHistoryBehavior::Replace => NavigationHistoryBehavior::Replace,
        };
        let load_data = self
            .window
            .load_data_for_document(url, self.window.pipeline_id());
        navigate(
            cx,
            &self.window,
            history_handling,
            false,
            load_data,
            NavigateOptions {
                navigation_api_state: Some(serialized_state),
                api_method_tracker: Some(tracker.clone()),
                ..Default::default()
            },
        );
        // Step 13. Return a navigation API method tracker-derived result for apiMethodTracker.
        self.api_method_tracker_derived_result(cx, &tracker, committed_promise, finished_promise)
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-navigation-reload>
    fn Reload(
        &self,
        cx: &mut JSContext,
        options: &NavigationReloadOptions,
    ) -> RootedTraceableBox<NavigationResult> {
        // Step 1. Let document be this's relevant global object's associated Document.
        let document = self.window.Document();
        // Step 2. Let serializedState be StructuredSerializeForStorage(undefined).
        // Step 3. If options["state"] exists, then set serializedState to
        // StructuredSerializeForStorage(options["state"]). If this throws an exception, then
        // return an early error result for that exception.
        // Step 4. Otherwise: Let current be the current entry of this. If current is not null,
        // then set serializedState to current's session history entry's navigation API state.
        let serialized_state = if options.state.as_handle_value().is_undefined() {
            self.current_entry_state()
        } else {
            match serialize_navigation_api_state(cx, options.state.as_handle_value()) {
                Ok(state) => state,
                Err(error) => return self.early_error_result(cx, error),
            }
        };
        // Step 5. If document is not fully active, then return an early error result for an
        // "InvalidStateError" DOMException.
        // Step 6. If document's unload counter is greater than 0, then return an early error
        // result for an "InvalidStateError" DOMException.
        if !document.is_fully_active() || document.is_prompting_or_unloading() {
            return self.early_error_result(
                cx,
                Error::InvalidState(Some("Document is not fully active or is unloading".into())),
            );
        }
        // Step 7. Let info be options["info"], if it exists; otherwise, undefined.
        // Step 8. Let apiMethodTracker be the result of setting up a navigate/reload API method
        // tracker for this given info and serializedState.
        let (tracker, committed_promise, finished_promise) = self
            .set_up_navigate_reload_api_method_tracker(
                cx,
                options.parent.info.as_handle_value(),
                serialized_state.clone(),
            );
        // Step 9. Reload document's node navigable with navigationAPIState set to serializedState
        // and apiMethodTracker set to apiMethodTracker.
        let load_data = self
            .window
            .load_data_for_document(document.url(), self.window.pipeline_id());
        navigate(
            cx,
            &self.window,
            NavigationHistoryBehavior::Replace,
            true,
            load_data,
            NavigateOptions {
                navigation_api_state: Some(serialized_state),
                api_method_tracker: Some(tracker.clone()),
                ..Default::default()
            },
        );
        // Step 10. Return a navigation API method tracker-derived result for apiMethodTracker.
        self.api_method_tracker_derived_result(cx, &tracker, committed_promise, finished_promise)
    }

    // <https://html.spec.whatwg.org/multipage/#handler-navigation-onnavigate>
    event_handler!(navigate, GetOnnavigate, SetOnnavigate);
    // <https://html.spec.whatwg.org/multipage/#handler-navigation-onnavigatesuccess>
    event_handler!(navigatesuccess, GetOnnavigatesuccess, SetOnnavigatesuccess);
    // <https://html.spec.whatwg.org/multipage/#handler-navigation-onnavigateerror>
    event_handler!(navigateerror, GetOnnavigateerror, SetOnnavigateerror);
    // <https://html.spec.whatwg.org/multipage/#handler-navigation-oncurrententrychange>
    event_handler!(
        currententrychange,
        GetOncurrententrychange,
        SetOncurrententrychange
    );
}
