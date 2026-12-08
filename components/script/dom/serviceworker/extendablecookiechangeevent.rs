/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use dom_struct::dom_struct;
use js::context::JSContext;
use js::jsapi::Heap;
use js::jsval::JSVal;
use js::rust::{HandleObject, MutableHandleValue};
use script_bindings::reflector::reflect_dom_object_with_proto;
use stylo_atoms::Atom;

use crate::dom::bindings::codegen::Bindings::CookieStoreBinding::CookieListItem;
use crate::dom::bindings::codegen::Bindings::ExtendableCookieChangeEventBinding::{
    ExtendableCookieChangeEventInit, ExtendableCookieChangeEventMethods,
};
use crate::dom::bindings::codegen::Bindings::ExtendableEventBinding::ExtendableEventMethods;
use crate::dom::bindings::inheritance::Castable;
use crate::dom::bindings::root::DomRoot;
use crate::dom::bindings::str::DOMString;
use crate::dom::bindings::utils::to_frozen_array;
use crate::dom::event::Event;
use crate::dom::extendableevent::ExtendableEvent;
use crate::dom::serviceworkerglobalscope::ServiceWorkerGlobalScope;
use crate::realms::enter_auto_realm;

#[dom_struct]
pub(crate) struct ExtendableCookieChangeEvent {
    event: ExtendableEvent,
    /// <https://cookiestore.spec.whatwg.org/#dom-extendablecookiechangeevent-changed>
    #[ignore_malloc_size_of = "mozjs"]
    changed: Heap<JSVal>,
    /// <https://cookiestore.spec.whatwg.org/#dom-extendablecookiechangeevent-deleted>
    #[ignore_malloc_size_of = "mozjs"]
    deleted: Heap<JSVal>,
}
impl ExtendableCookieChangeEvent {
    #[expect(clippy::too_many_arguments)]
    pub(crate) fn new_with_proto(
        cx: &mut JSContext,
        worker: &ServiceWorkerGlobalScope,
        proto: Option<HandleObject>,
        type_: Atom,
        bubbles: bool,
        cancelable: bool,
        changed: &[CookieListItem],
        deleted: &[CookieListItem],
    ) -> DomRoot<Self> {
        let ev = reflect_dom_object_with_proto(
            cx,
            Box::new(Self {
                event: ExtendableEvent::new_inherited(),
                changed: Heap::default(),
                deleted: Heap::default(),
            }),
            worker,
            proto,
        );
        ev.upcast::<Event>().init_event(type_, bubbles, cancelable);
        let mut realm = enter_auto_realm(cx, worker);
        let cx = &mut realm.current_realm();
        rooted!(&in(cx) let mut frozen_val: JSVal);
        to_frozen_array(cx, changed, frozen_val.handle_mut());
        ev.changed.set(*frozen_val);
        to_frozen_array(cx, deleted, frozen_val.handle_mut());
        ev.deleted.set(*frozen_val);
        ev
    }
}

impl ExtendableCookieChangeEventMethods<crate::DomTypeHolder> for ExtendableCookieChangeEvent {
    /// <https://cookiestore.spec.whatwg.org/#dom-extendablecookiechangeevent-extendablecookiechangeevent>
    fn Constructor(
        cx: &mut JSContext,
        worker: &ServiceWorkerGlobalScope,
        proto: Option<HandleObject>,
        type_: DOMString,
        init: &ExtendableCookieChangeEventInit,
    ) -> DomRoot<Self> {
        Self::new_with_proto(
            cx,
            worker,
            proto,
            Atom::from(type_),
            init.parent.parent.bubbles,
            init.parent.parent.cancelable,
            init.changed.as_deref().unwrap_or_default(),
            init.deleted.as_deref().unwrap_or_default(),
        )
    }

    /// <https://cookiestore.spec.whatwg.org/#dom-extendablecookiechangeevent-changed>
    fn Changed(&self, mut retval: MutableHandleValue) {
        // The changed and deleted attributes must return the value they were initialized to.
        retval.set(self.changed.get());
    }

    /// <https://cookiestore.spec.whatwg.org/#dom-extendablecookiechangeevent-deleted>
    fn Deleted(&self, mut retval: MutableHandleValue) {
        // The changed and deleted attributes must return the value they were initialized to.
        retval.set(self.deleted.get());
    }

    /// <https://dom.spec.whatwg.org/#dom-event-istrusted>
    fn IsTrusted(&self) -> bool {
        self.event.IsTrusted()
    }
}
