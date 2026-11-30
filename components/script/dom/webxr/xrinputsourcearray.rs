/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use dom_struct::dom_struct;
use js::context::JSContext;
use script_bindings::cell::DomRefCell;
use script_bindings::reflector::{Reflector, reflect_dom_object};
use script_bindings::root::DomSlice;
use webxr_api::{InputId, InputSource};

use crate::dom::bindings::codegen::Bindings::XRInputSourceArrayBinding::XRInputSourceArrayMethods;
use crate::dom::bindings::inheritance::Castable;
use crate::dom::bindings::reflector::DomGlobal;
use crate::dom::bindings::root::{Dom, DomRoot};
use crate::dom::event::Event;
use crate::dom::window::Window;
use crate::dom::xrinputsource::XRInputSource;
use crate::dom::xrinputsourceschangeevent::XRInputSourcesChangeEvent;
use crate::dom::xrsession::XRSession;

#[dom_struct]
pub(crate) struct XRInputSourceArray {
    reflector_: Reflector,
    input_sources: DomRefCell<Vec<Dom<XRInputSource>>>,
}

impl XRInputSourceArray {
    fn new_inherited() -> XRInputSourceArray {
        XRInputSourceArray {
            reflector_: Reflector::new(),
            input_sources: DomRefCell::new(vec![]),
        }
    }

    pub(crate) fn new(cx: &mut JSContext, window: &Window) -> DomRoot<XRInputSourceArray> {
        reflect_dom_object(cx, Box::new(XRInputSourceArray::new_inherited()), window)
    }

    pub(crate) fn add_input_sources(
        &self,
        cx: &mut JSContext,
        session: &XRSession,
        inputs: &[InputSource],
    ) {
        let global = self.global();
        let window = global.as_window();

        rooted_vec!(let mut added);
        for info in inputs {
            // This is quadratic, but won't be a problem for the only case
            // where we add multiple input sources (the initial input sources case)
            debug_assert!(
                !self
                    .input_sources
                    .borrow()
                    .iter()
                    .any(|i| i.id() == info.id),
                "Should never add a duplicate input id!"
            );
            let input = XRInputSource::new(cx, window, session, info.clone());
            self.input_sources
                .safe_borrow_mut(cx.no_gc())
                .push(Dom::from_ref(&input));
            added.push(input.as_traced());
        }

        let event = XRInputSourcesChangeEvent::new(
            cx,
            window,
            atom!("inputsourceschange"),
            false,
            true,
            session,
            added.as_ref_slice(),
            &[],
        );
        event.upcast::<Event>().fire(cx, session.upcast());
    }

    pub(crate) fn remove_input_source(&self, cx: &mut JSContext, session: &XRSession, id: InputId) {
        let global = self.global();
        let window = global.as_window();

        rooted_vec!(let mut removed);
        if let Some(i) = self.input_sources.borrow().iter().find(|i| i.id() == id) {
            #[cfg(feature = "gamepad")]
            i.gamepad().update_connected(false);
            removed.push(Dom::from_ref(&**i));
        } else {
            return;
        }

        let event = XRInputSourcesChangeEvent::new(
            cx,
            window,
            atom!("inputsourceschange"),
            false,
            true,
            session,
            &[],
            removed.as_ref_slice(),
        );
        self.input_sources
            .safe_borrow_mut(cx.no_gc())
            .retain(|i| i.id() != id);
        event.upcast::<Event>().fire(cx, session.upcast());
    }

    pub(crate) fn add_remove_input_source(
        &self,
        cx: &mut JSContext,
        session: &XRSession,
        id: InputId,
        info: InputSource,
    ) {
        let global = self.global();
        let window = global.as_window();

        rooted_vec!(let mut removed);
        if let Some(i) = self.input_sources.borrow().iter().find(|i| i.id() == id) {
            #[cfg(feature = "gamepad")]
            i.gamepad().update_connected(false);
            removed.push(Dom::from_ref(&**i));
        } else {
            warn!("Could not find removed input source with id {:?}", id);
        }

        self.input_sources
            .safe_borrow_mut(cx.no_gc())
            .retain(|i| i.id() != id);
        let input = XRInputSource::new(cx, window, session, info);
        self.input_sources
            .safe_borrow_mut(cx.no_gc())
            .push(Dom::from_ref(&input));

        let event = XRInputSourcesChangeEvent::new(
            cx,
            window,
            atom!("inputsourceschange"),
            false,
            true,
            session,
            &[&*input],
            removed.as_ref_slice(),
        );
        event.upcast::<Event>().fire(cx, session.upcast());
    }

    pub(crate) fn find(&self, id: InputId) -> Option<DomRoot<XRInputSource>> {
        self.input_sources
            .borrow()
            .iter()
            .find(|x| x.id() == id)
            .map(|x| DomRoot::from_ref(&**x))
    }
}

impl XRInputSourceArrayMethods<crate::DomTypeHolder> for XRInputSourceArray {
    /// <https://immersive-web.github.io/webxr/#dom-xrinputsourcearray-length>
    fn Length(&self) -> u32 {
        self.input_sources.borrow().len() as u32
    }

    /// <https://immersive-web.github.io/webxr/#xrinputsourcearray>
    fn IndexedGetter(&self, n: u32) -> Option<DomRoot<XRInputSource>> {
        self.input_sources
            .borrow()
            .get(n as usize)
            .map(|x| DomRoot::from_ref(&**x))
    }
}
