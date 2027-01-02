/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::cell::Cell;
use std::rc::Rc;

use js::context::JSContext;
use js::jsapi::JSTracer;
use malloc_size_of::{MallocSizeOf, MallocSizeOfOps};
use script_bindings::cell::DomRefCell;
use script_bindings::weakref::{WeakRef, WeakReferenceable};

use crate::dom::bindings::trace::JSTraceable;

/// Implemented by DOM objects that need to release external resources or
/// callbacks when their owning [`GlobalScope`] is unloaded or torn down.
pub(crate) trait ContextLifecycleObserver: WeakReferenceable {
    fn context_destroyed(&self);

    /// Called during unloading document cleanup steps; returns `true` if the
    /// document must be marked unsalvageable.
    fn unloading_document(&self, _cx: &mut JSContext) -> bool {
        false
    }
}

trait ErasedLifecycleObserver {
    fn is_alive(&self) -> bool;
    fn notify_context_destroyed(&self);
    fn notify_unloading_document(&self, cx: &mut JSContext) -> bool;
}

impl<T: ContextLifecycleObserver> ErasedLifecycleObserver for WeakRef<T> {
    fn is_alive(&self) -> bool {
        WeakRef::is_alive(self)
    }

    fn notify_context_destroyed(&self) {
        if let Some(observer) = self.root() {
            observer.context_destroyed();
        }
    }

    fn notify_unloading_document(&self, cx: &mut JSContext) -> bool {
        self.root()
            .is_some_and(|observer| observer.unloading_document(cx))
    }
}

/// Tracks weak references to [`ContextLifecycleObserver`]s owned by a
/// [`GlobalScope`] and notifies them on document unload and context teardown.
#[derive(Default)]
#[cfg_attr(crown, crown::unrooted_must_root_lint::allow_unrooted_interior)]
pub(super) struct LifecycleNotifier {
    observers: DomRefCell<Vec<Rc<dyn ErasedLifecycleObserver>>>,
    context_destroyed: Cell<bool>,
}

impl LifecycleNotifier {
    pub(super) fn add_observer<T: ContextLifecycleObserver>(&self, observer: &T) {
        if self.context_destroyed.get() {
            observer.context_destroyed();
            return;
        }
        self.observers
            .borrow_mut()
            .push(Rc::new(WeakRef::new(observer)));
    }

    pub(super) fn notify_unloading_document(&self, cx: &mut JSContext) -> bool {
        let observers = self.observers.borrow().clone();
        let mut make_unsalvageable = false;
        for observer in observers {
            if observer.notify_unloading_document(cx) {
                make_unsalvageable = true;
            }
        }
        make_unsalvageable
    }

    pub(super) fn notify_context_destroyed(&self) {
        self.context_destroyed.set(true);
        let observers = std::mem::take(&mut *self.observers.borrow_mut());
        for observer in observers {
            observer.notify_context_destroyed();
        }
    }
}

impl MallocSizeOf for LifecycleNotifier {
    fn size_of(&self, ops: &mut MallocSizeOfOps) -> usize {
        self.observers.borrow().capacity() * std::mem::size_of::<Rc<dyn ErasedLifecycleObserver>>()
            + self.context_destroyed.size_of(ops)
    }
}

#[expect(unsafe_code)]
unsafe impl JSTraceable for LifecycleNotifier {
    unsafe fn trace(&self, _: *mut JSTracer) {
        self.observers
            .borrow_mut()
            .retain(|observer| observer.is_alive());
    }
}
