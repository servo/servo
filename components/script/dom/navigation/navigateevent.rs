/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::cell::Cell;

use dom_struct::dom_struct;
use js::context::JSContext;
use js::jsapi::Heap;
use js::jsval::JSVal;
use js::rust::{HandleObject, HandleValue, MutableHandleValue};
use script_bindings::callback::{RootedCallback, TracedCallback};
use script_bindings::cell::DomRefCell;
use script_bindings::reflector::reflect_dom_object_with_proto;
use servo_url::ServoUrl;
use stylo_atoms::Atom;

use crate::dom::abortcontroller::AbortController;
use crate::dom::abortsignal::AbortSignal;
use crate::dom::bindings::codegen::Bindings::DocumentBinding::DocumentMethods;
use crate::dom::bindings::codegen::Bindings::EventBinding::EventMethods;
use crate::dom::bindings::codegen::Bindings::NavigateEventBinding::{
    NavigateEventInit, NavigateEventMethods, NavigationFocusReset, NavigationInterceptHandler,
    NavigationInterceptOptions, NavigationScrollBehavior,
};
use crate::dom::bindings::codegen::Bindings::NavigationBinding::NavigationType;
use crate::dom::bindings::codegen::Bindings::WindowBinding::WindowMethods;
use crate::dom::bindings::error::{Error, ErrorResult};
use crate::dom::bindings::inheritance::Castable;
use crate::dom::bindings::reflector::DomGlobal;
use crate::dom::bindings::root::{Dom, DomRoot, MutNullableDom};
use crate::dom::bindings::str::DOMString;
use crate::dom::document::focus::FocusableArea;
use crate::dom::element::Element;
use crate::dom::event::Event;
use crate::dom::formdata::FormData;
use crate::dom::navigationdestination::NavigationDestination;
use crate::dom::node::Node;
use crate::dom::node::focus::FocusTrigger;
use crate::dom::window::Window;

/// <https://html.spec.whatwg.org/multipage/#concept-navigateevent-interception-state>
#[derive(Clone, Copy, Debug, JSTraceable, MallocSizeOf, PartialEq)]
pub(crate) enum InterceptionState {
    None,
    Intercepted,
    Committed,
    Scrolled,
    Finished,
}

/// <https://html.spec.whatwg.org/multipage/#inner-navigate-event-firing-algorithm>.
pub(crate) struct NavigateEventInitValues<'a> {
    pub(crate) navigation_type: NavigationType,
    pub(crate) destination: &'a NavigationDestination,
    pub(crate) can_intercept: bool,
    pub(crate) cancelable: bool,
    pub(crate) user_initiated: bool,
    pub(crate) hash_change: bool,
    pub(crate) abort_controller: &'a AbortController,
    pub(crate) form_data: Option<&'a FormData>,
    pub(crate) download_request: Option<DOMString>,
    pub(crate) info: HandleValue<'a>,
    pub(crate) source_element: Option<&'a Element>,
    pub(crate) classic_history_api_state: Option<Vec<u8>>,
}

/// <https://html.spec.whatwg.org/multipage/#the-navigateevent-interface>
#[dom_struct]
pub(crate) struct NavigateEvent {
    event: Event,
    navigation_type: NavigationType,
    destination: Dom<NavigationDestination>,
    can_intercept: bool,
    user_initiated: bool,
    hash_change: bool,
    signal: Dom<AbortSignal>,
    form_data: Option<Dom<FormData>>,
    download_request: Option<DOMString>,
    #[ignore_malloc_size_of = "mozjs"]
    info: Heap<JSVal>,
    has_ua_visual_transition: bool,
    source_element: Option<Dom<Element>>,
    /// <https://html.spec.whatwg.org/multipage/#concept-navigateevent-interception-state>
    interception_state: Cell<InterceptionState>,
    /// <https://html.spec.whatwg.org/multipage/#concept-navigateevent-navigation-handler-list>
    navigation_handler_list: DomRefCell<Vec<TracedCallback<NavigationInterceptHandler>>>,
    /// <https://html.spec.whatwg.org/multipage/#concept-navigateevent-focusreset>
    focus_reset_behavior: Cell<Option<NavigationFocusReset>>,
    /// <https://html.spec.whatwg.org/multipage/#concept-navigateevent-scroll>
    scroll_behavior: Cell<Option<NavigationScrollBehavior>>,
    /// <https://html.spec.whatwg.org/multipage/#concept-navigateevent-abort-controller>
    abort_controller: MutNullableDom<AbortController>,
    /// <https://html.spec.whatwg.org/multipage/#concept-navigateevent-classic-history-api-serialized-data>
    classic_history_api_state: DomRefCell<Option<Vec<u8>>>,
}

impl NavigateEvent {
    #[allow(clippy::too_many_arguments)]
    fn new_inherited(
        navigation_type: NavigationType,
        destination: &NavigationDestination,
        can_intercept: bool,
        user_initiated: bool,
        hash_change: bool,
        signal: &AbortSignal,
        form_data: Option<&FormData>,
        download_request: Option<DOMString>,
        has_ua_visual_transition: bool,
        source_element: Option<&Element>,
    ) -> NavigateEvent {
        NavigateEvent {
            event: Event::new_inherited(),
            navigation_type,
            destination: Dom::from_ref(destination),
            can_intercept,
            user_initiated,
            hash_change,
            signal: Dom::from_ref(signal),
            form_data: form_data.map(Dom::from_ref),
            download_request,
            info: Heap::default(),
            has_ua_visual_transition,
            source_element: source_element.map(Dom::from_ref),
            interception_state: Cell::new(InterceptionState::None),
            navigation_handler_list: Default::default(),
            focus_reset_behavior: Cell::new(None),
            scroll_behavior: Cell::new(None),
            abort_controller: Default::default(),
            classic_history_api_state: Default::default(),
        }
    }

    /// <https://html.spec.whatwg.org/multipage/#inner-navigate-event-firing-algorithm>.
    pub(crate) fn new_for_firing(
        cx: &mut JSContext,
        window: &Window,
        init: NavigateEventInitValues,
    ) -> DomRoot<NavigateEvent> {
        let event = reflect_dom_object_with_proto(
            cx,
            Box::new(NavigateEvent::new_inherited(
                init.navigation_type,
                init.destination,
                init.can_intercept,
                init.user_initiated,
                init.hash_change,
                &init.abort_controller.signal(),
                init.form_data,
                init.download_request,
                false,
                init.source_element,
            )),
            window,
            None,
        );
        event.info.set(init.info.get());
        event.abort_controller.set(Some(init.abort_controller));
        *event.classic_history_api_state.borrow_mut() = init.classic_history_api_state;
        event
            .upcast::<Event>()
            .init_event(Atom::from("navigate"), false, init.cancelable);
        event
    }

    pub(crate) fn navigation_type(&self) -> NavigationType {
        self.navigation_type
    }

    pub(crate) fn destination(&self) -> DomRoot<NavigationDestination> {
        self.destination.as_rooted()
    }

    pub(crate) fn interception_state(&self) -> InterceptionState {
        self.interception_state.get()
    }

    pub(crate) fn set_interception_state(&self, state: InterceptionState) {
        self.interception_state.set(state);
    }

    pub(crate) fn navigation_handlers(
        &self,
        cx: &JSContext,
    ) -> Vec<RootedCallback<NavigationInterceptHandler>> {
        self.navigation_handler_list
            .borrow()
            .iter()
            .map(|handler| handler.root(cx))
            .collect()
    }

    pub(crate) fn abort_controller(&self) -> Option<DomRoot<AbortController>> {
        self.abort_controller.get()
    }

    pub(crate) fn is_aborted(&self) -> bool {
        self.signal.aborted()
    }

    pub(crate) fn take_classic_history_api_state(&self) -> Option<Vec<u8>> {
        self.classic_history_api_state.borrow_mut().take()
    }

    fn window(&self) -> DomRoot<Window> {
        DomRoot::downcast(self.global()).expect("NavigateEvent is only exposed in Window")
    }

    /// <https://html.spec.whatwg.org/multipage/#navigateevent-perform-shared-checks>
    fn perform_shared_checks(&self) -> ErrorResult {
        // Step 1. If event's relevant global object's associated Document is not fully active,
        // then throw an "InvalidStateError" DOMException.
        if !self.window().Document().is_fully_active() {
            return Err(Error::InvalidState(Some(
                "Document is not fully active".into(),
            )));
        }
        // Step 2. If event's isTrusted attribute was initialized to false, then throw a
        // "SecurityError" DOMException.
        if !self.event.IsTrusted() {
            return Err(Error::Security(Some("NavigateEvent is not trusted".into())));
        }
        // Step 3. If event's canceled flag is set, then throw an "InvalidStateError" DOMException.
        if self.event.DefaultPrevented() {
            return Err(Error::InvalidState(Some(
                "NavigateEvent has been canceled".into(),
            )));
        }
        Ok(())
    }

    /// <https://html.spec.whatwg.org/multipage/#navigateevent-finish>
    pub(crate) fn finish(&self, cx: &mut JSContext, did_fulfill: bool) {
        // Step 1. Assert: event's interception state is not "finished".
        assert_ne!(self.interception_state.get(), InterceptionState::Finished);
        match self.interception_state.get() {
            // Step 2. If event's interception state is "intercepted", then:
            InterceptionState::Intercepted => {
                // Step 2.1. Assert: didFulfill is false.
                // Step 2.2. Assert: event's navigation precommit handler list is not empty.
                // Step 2.3. Set event's interception state to "finished".
                // Step 2.4. Return.
                self.interception_state.set(InterceptionState::Finished);
                return;
            },
            // Step 3. If event's interception state is "none", then return.
            InterceptionState::None => return,
            _ => {},
        }
        // Step 4. Potentially reset the focus given event.
        self.potentially_reset_the_focus(cx);
        // Step 5. If didFulfill is true, then potentially process scroll behavior given event.
        if did_fulfill {
            self.potentially_process_scroll_behavior(cx);
        }
        // Step 6. Set event's interception state to "finished".
        self.interception_state.set(InterceptionState::Finished);
    }

    /// <https://html.spec.whatwg.org/multipage/#potentially-reset-the-focus>
    fn potentially_reset_the_focus(&self, cx: &mut JSContext) {
        // Step 1. Assert: event's interception state is "committed" or "scrolled".
        debug_assert!(matches!(
            self.interception_state.get(),
            InterceptionState::Committed | InterceptionState::Scrolled
        ));
        // Step 2. Let navigation be event's relevant global object's navigation API.
        let window = self.window();
        let navigation = window.Navigation(cx);
        // Step 3. Let focusChanged be navigation's focus changed during ongoing navigation.
        // Step 4. Set navigation's focus changed during ongoing navigation to false.
        let focus_changed = navigation.take_focus_changed_during_ongoing_navigation();
        // Step 5. If focusChanged is true, then return.
        if focus_changed {
            return;
        }
        // Step 6. If event's focus reset behavior is "manual", then return.
        if self.focus_reset_behavior.get() == Some(NavigationFocusReset::Manual) {
            return;
        }
        // Step 7. Let document be event's relevant global object's associated Document.
        let document = window.Document();
        // Step 8. Let focusTarget be the autofocus delegate for document.
        // Step 9. If focusTarget is null, then set focusTarget to document's body element.
        // Step 10. If focusTarget is null, then set focusTarget to document's document element.
        rooted!(&in(cx) let focus_target = document
            .upcast::<Node>()
            .autofocus_delegate(cx, FocusTrigger::Script));
        let focus_target_node = match &*focus_target {
            Some(area) => area.dom_anchor(&document),
            None => match document
                .GetBody()
                .map(DomRoot::upcast::<Node>)
                .or_else(|| document.GetDocumentElement().map(DomRoot::upcast))
            {
                Some(node) => node,
                None => return,
            },
        };
        // Step 11. Run the focusing steps for focusTarget, with document's viewport as the
        // fallback target.
        focus_target_node.run_the_focusing_steps(
            cx,
            Some(FocusableArea::Viewport),
            FocusTrigger::Script,
        );
        // Step 12. Move the sequential focus navigation starting point to focusTarget.
        document
            .focus_handler()
            .set_sequential_focus_navigation_starting_point(&focus_target_node);
    }

    /// <https://html.spec.whatwg.org/multipage/#potentially-process-scroll-behavior>
    fn potentially_process_scroll_behavior(&self, cx: &mut JSContext) {
        // Step 1. Assert: event's interception state is "committed" or "scrolled".
        // Step 2. If event's interception state is "scrolled", then return.
        if self.interception_state.get() == InterceptionState::Scrolled {
            return;
        }
        // Step 3. If event's scroll behavior is "manual", then return.
        if self.scroll_behavior.get() == Some(NavigationScrollBehavior::Manual) {
            return;
        }
        // Step 4. Process scroll behavior given event.
        self.process_scroll_behavior(cx);
    }

    /// <https://html.spec.whatwg.org/multipage/#process-scroll-behavior>
    fn process_scroll_behavior(&self, cx: &mut JSContext) {
        // Step 1. Assert: event's interception state is "committed".
        debug_assert_eq!(self.interception_state.get(), InterceptionState::Committed);
        // Step 2. Set event's interception state to "scrolled".
        self.interception_state.set(InterceptionState::Scrolled);
        // Step 3. If event's navigationType was initialized to "traverse", then restore scroll
        // position data given event's relevant global object's navigable's active session
        // history entry.
        // TODO: Traversals do not fire navigate events yet.
        // Step 4. Otherwise:
        // Step 4.1. Let document be event's relevant global object's associated Document.
        // Step 4.2. If document's indicated part is null, then scroll to the beginning of the
        // document given document.
        // Step 4.3. Otherwise, scroll to the fragment given document.
        let document = self.window().Document();
        let url: ServoUrl = document.url();
        document.scroll_to_the_fragment(cx, url.fragment().unwrap_or_default());
    }
}

impl NavigateEventMethods<crate::DomTypeHolder> for NavigateEvent {
    /// <https://html.spec.whatwg.org/multipage/#dom-navigateevent-navigateevent>
    fn Constructor(
        cx: &mut JSContext,
        window: &Window,
        proto: Option<HandleObject>,
        type_: DOMString,
        init: &NavigateEventInit,
    ) -> DomRoot<NavigateEvent> {
        let event = reflect_dom_object_with_proto(
            cx,
            Box::new(NavigateEvent::new_inherited(
                init.navigationType,
                &init.destination,
                init.canIntercept,
                init.userInitiated,
                init.hashChange,
                &init.signal,
                init.formData.as_deref(),
                init.downloadRequest.clone(),
                init.hasUAVisualTransition,
                init.sourceElement.as_deref(),
            )),
            window,
            proto,
        );
        event.info.set(init.info.get());
        event.upcast::<Event>().init_event(
            Atom::from(type_),
            init.parent.bubbles,
            init.parent.cancelable,
        );
        event
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-navigateevent-navigationtype>
    fn NavigationType(&self) -> NavigationType {
        self.navigation_type
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-navigateevent-destination>
    fn Destination(&self) -> DomRoot<NavigationDestination> {
        self.destination.as_rooted()
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-navigateevent-canintercept>
    fn CanIntercept(&self) -> bool {
        self.can_intercept
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-navigateevent-userinitiated>
    fn UserInitiated(&self) -> bool {
        self.user_initiated
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-navigateevent-hashchange>
    fn HashChange(&self) -> bool {
        self.hash_change
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-navigateevent-signal>
    fn Signal(&self) -> DomRoot<AbortSignal> {
        self.signal.as_rooted()
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-navigateevent-formdata>
    fn GetFormData(&self) -> Option<DomRoot<FormData>> {
        self.form_data
            .as_ref()
            .map(|form_data| form_data.as_rooted())
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-navigateevent-downloadrequest>
    fn GetDownloadRequest(&self) -> Option<DOMString> {
        self.download_request.clone()
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-navigateevent-info>
    fn Info(&self, mut retval: MutableHandleValue) {
        retval.set(self.info.get());
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-navigateevent-hasuavisualtransition>
    fn HasUAVisualTransition(&self) -> bool {
        self.has_ua_visual_transition
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-navigateevent-sourceelement>
    fn GetSourceElement(&self) -> Option<DomRoot<Element>> {
        self.source_element
            .as_ref()
            .map(|element| element.as_rooted())
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-navigateevent-intercept>
    fn Intercept(&self, options: &NavigationInterceptOptions) -> ErrorResult {
        // Step 1. Perform shared checks given this.
        self.perform_shared_checks()?;
        // Step 2. If this's canIntercept attribute was initialized to false, then throw a
        // "SecurityError" DOMException.
        if !self.can_intercept {
            return Err(Error::Security(Some(
                "Navigation cannot be intercepted".into(),
            )));
        }
        // Step 3. If this's dispatch flag is unset, then throw an "InvalidStateError"
        // DOMException.
        if !self.event.dispatching() {
            return Err(Error::InvalidState(Some(
                "intercept() must be called during event dispatch".into(),
            )));
        }
        // Step 4. If options["precommitHandler"] exists, then:
        // TODO: Implement precommit handlers.
        // Step 5. Assert: this's interception state is either "none" or "intercepted".
        debug_assert!(matches!(
            self.interception_state.get(),
            InterceptionState::None | InterceptionState::Intercepted
        ));
        // Step 6. Set this's interception state to "intercepted".
        self.interception_state.set(InterceptionState::Intercepted);
        // Step 7. If options["handler"] exists, then append it to this's navigation handler list.
        if let Some(handler) = &options.handler {
            self.navigation_handler_list
                .borrow_mut()
                .push(handler.clone());
        }
        // Step 8. If options["focusReset"] exists, then set this's focus reset behavior to
        // options["focusReset"].
        if let Some(focus_reset) = options.focusReset {
            self.focus_reset_behavior.set(Some(focus_reset));
        }
        // Step 9. If options["scroll"] exists, then set this's scroll behavior to
        // options["scroll"].
        if let Some(scroll) = options.scroll {
            self.scroll_behavior.set(Some(scroll));
        }
        Ok(())
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-navigateevent-scroll>
    fn Scroll(&self, cx: &mut JSContext) -> ErrorResult {
        // Step 1. Perform shared checks given this.
        self.perform_shared_checks()?;
        // Step 2. If this's interception state is not "committed", then throw an
        // "InvalidStateError" DOMException.
        if self.interception_state.get() != InterceptionState::Committed {
            return Err(Error::InvalidState(Some(
                "Navigation has not been committed".into(),
            )));
        }
        // Step 3. Process scroll behavior given this.
        self.process_scroll_behavior(cx);
        Ok(())
    }

    /// <https://dom.spec.whatwg.org/#dom-event-istrusted>
    fn IsTrusted(&self) -> bool {
        self.event.IsTrusted()
    }
}
