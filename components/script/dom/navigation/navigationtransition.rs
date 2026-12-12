/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use dom_struct::dom_struct;
use js::context::JSContext;
use script_bindings::reflector::{Reflector, reflect_dom_object};

use crate::dom::bindings::codegen::Bindings::NavigationBinding::NavigationType;
use crate::dom::bindings::codegen::Bindings::NavigationTransitionBinding::NavigationTransitionMethods;
use crate::dom::bindings::root::{Dom, DomRoot};
use crate::dom::navigationdestination::NavigationDestination;
use crate::dom::navigationhistoryentry::NavigationHistoryEntry;
use crate::dom::promise::{Promise, RootedPromise, TracedPromise};
use crate::dom::window::Window;

/// <https://html.spec.whatwg.org/multipage/#navigationtransition>
#[dom_struct]
pub(crate) struct NavigationTransition {
    reflector_: Reflector,
    /// <https://html.spec.whatwg.org/multipage/#concept-navigationtransition-navigationtype>
    navigation_type: NavigationType,
    /// <https://html.spec.whatwg.org/multipage/#concept-navigationtransition-from>
    from: Dom<NavigationHistoryEntry>,
    /// <https://html.spec.whatwg.org/multipage/#concept-navigationtransition-destination>
    destination: Dom<NavigationDestination>,
    /// <https://html.spec.whatwg.org/multipage/#concept-navigationtransition-committed>
    committed_promise: TracedPromise,
    /// <https://html.spec.whatwg.org/multipage/#concept-navigationtransition-finished>
    finished_promise: TracedPromise,
}

impl NavigationTransition {
    pub(crate) fn new(
        cx: &mut JSContext,
        window: &Window,
        navigation_type: NavigationType,
        from: &NavigationHistoryEntry,
        destination: &NavigationDestination,
    ) -> DomRoot<NavigationTransition> {
        let committed_promise = Promise::new(cx, window.as_global_scope());
        let finished_promise = Promise::new(cx, window.as_global_scope());
        finished_promise.set_promise_is_handled(cx);
        committed_promise.set_promise_is_handled(cx);
        reflect_dom_object(
            cx,
            Box::new(NavigationTransition {
                reflector_: Reflector::new(),
                navigation_type,
                from: Dom::from_ref(from),
                destination: Dom::from_ref(destination),
                committed_promise: committed_promise.to_traced(),
                finished_promise: finished_promise.to_traced(),
            }),
            window,
        )
    }

    pub(crate) fn committed_promise(&self, cx: &JSContext) -> RootedPromise {
        self.committed_promise.root(cx)
    }

    pub(crate) fn finished_promise(&self, cx: &JSContext) -> RootedPromise {
        self.finished_promise.root(cx)
    }
}

impl NavigationTransitionMethods<crate::DomTypeHolder> for NavigationTransition {
    /// <https://html.spec.whatwg.org/multipage/#dom-navigationtransition-navigationtype>
    fn NavigationType(&self) -> NavigationType {
        self.navigation_type
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-navigationtransition-from>
    fn From(&self) -> DomRoot<NavigationHistoryEntry> {
        self.from.as_rooted()
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-navigationtransition-to>
    fn To(&self) -> DomRoot<NavigationDestination> {
        self.destination.as_rooted()
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-navigationtransition-committed>
    fn Committed(&self, cx: &JSContext) -> RootedPromise {
        self.committed_promise(cx)
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-navigationtransition-finished>
    fn Finished(&self, cx: &JSContext) -> RootedPromise {
        self.finished_promise(cx)
    }
}
