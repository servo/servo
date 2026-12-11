/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */
use js::context::{JSContext, NoGC};
use script_bindings::dom::UnrootedDom;
use stylo_dom::ElementState;

use crate::dom::bindings::codegen::Bindings::HTMLElementBinding::HTMLElementMethods;
use crate::dom::bindings::codegen::Bindings::HTMLOrSVGOrMathMLElementBinding::FocusOptions;
use crate::dom::bindings::inheritance::Castable;
use crate::dom::bindings::root::DomRoot;
use crate::dom::bindings::str::DOMString;
use crate::dom::element::Element;
use crate::dom::eventtarget::EventTarget;
use crate::dom::html::htmldatalistelement::HTMLDataListElement;
use crate::dom::html::htmlelement::HTMLElement;
use crate::dom::html::htmlfieldsetelement::HTMLFieldSetElement;
use crate::dom::html::htmlformelement::FormControlElementHelpers;
use crate::dom::node::Node;
use crate::dom::validitystate::{ValidationFlags, ValidityState, ValidityStateData};

/// Trait for elements with constraint validation support
pub(crate) trait Validatable {
    fn as_element(&self) -> &Element;

    fn validity_data(&self) -> &ValidityStateData;

    /// <https://html.spec.whatwg.org/multipage/#dom-cva-validity>
    fn validity_state(&self, cx: &mut JSContext) -> DomRoot<ValidityState> {
        self.validity_data()
            .get_or_init_reflector(cx, self.as_element())
    }

    /// <https://html.spec.whatwg.org/multipage/#candidate-for-constraint-validation>
    fn is_instance_validatable(&self, no_gc: &NoGC) -> bool;

    /// <https://html.spec.whatwg.org/multipage/#have-range-limitations>
    fn has_range_limitations(&self) -> bool {
        false
    }

    // Check if element satisfies its constraints, excluding custom errors
    fn perform_validation(
        &self,
        _cx: &mut JSContext,
        _validate_flags: ValidationFlags,
    ) -> ValidationFlags {
        ValidationFlags::empty()
    }

    /// <https://html.spec.whatwg.org/multipage/#custom-validity-error-message>
    fn set_custom_error_message(&self, cx: &mut JSContext, error: DOMString) {
        self.validity_data().set_custom_error_message(cx, error);
        self.perform_validation_and_update(cx, ValidationFlags::CUSTOM_ERROR);
    }

    /// Given a set of [ValidationFlags], recalculate their value by performing
    /// validation on this element. Additionally, if [ValidationFlags::CUSTOM_ERROR]
    /// is in `update_flags` and a custom error has been set, the state will be updated
    /// to reflect the existence of a custom error.
    fn perform_validation_and_update(&self, cx: &mut JSContext, update_flags: ValidationFlags) {
        let validity_data = self.validity_data();
        let mut invalid_flags = validity_data.invalid_flags();
        invalid_flags.remove(update_flags);

        let new_flags = self.perform_validation(cx, update_flags);
        invalid_flags.insert(new_flags);

        // https://html.spec.whatwg.org/multipage/#suffering-from-a-custom-error
        if update_flags.contains(ValidationFlags::CUSTOM_ERROR) && validity_data.has_custom_error()
        {
            invalid_flags.insert(ValidationFlags::CUSTOM_ERROR);
        }

        validity_data.update_invalid_flags(invalid_flags);
        self.update_pseudo_classes(cx);
    }

    fn update_pseudo_classes(&self, cx: &mut JSContext) {
        let element = self.as_element();
        if self.is_instance_validatable(cx.no_gc()) {
            let invalid_flags = self.validity_data().invalid_flags();
            let is_valid = invalid_flags.is_empty();
            element.set_state(cx.no_gc(), ElementState::VALID, is_valid);
            element.set_state(cx.no_gc(), ElementState::INVALID, !is_valid);

            // https://html.spec.whatwg.org/multipage/#selector-in-range
            // > The :in-range pseudo-class must match all elements that are candidates for constraint
            // > validation, have range limitations, and that are neither suffering from an underflow
            // > nor suffering from an overflow.
            //
            // We check if element is a candidate for constraint validation above.
            let has_range = self.has_range_limitations();
            let out_of_range = invalid_flags
                .intersects(ValidationFlags::RANGE_UNDERFLOW | ValidationFlags::RANGE_OVERFLOW);
            element.set_state(
                cx.no_gc(),
                ElementState::INRANGE,
                has_range && !out_of_range,
            );

            // https://html.spec.whatwg.org/multipage/#selector-out-of-range
            // > The :out-of-range pseudo-class must match all elements that are candidates for constraint
            // > validation, have range limitations, and that are either suffering from an underflow
            // > or suffering from an overflow.
            //
            // We check if element is a candidate for constraint validation above.
            element.set_state(
                cx.no_gc(),
                ElementState::OUTOFRANGE,
                has_range && out_of_range,
            );
        } else {
            element.set_state(cx.no_gc(), ElementState::VALID, false);
            element.set_state(cx.no_gc(), ElementState::INVALID, false);
            element.set_state(cx.no_gc(), ElementState::INRANGE, false);
            element.set_state(cx.no_gc(), ElementState::OUTOFRANGE, false);
        }

        if let Some(form_control) = element.as_maybe_form_control() &&
            let Some(form_owner) = form_control.form_owner()
        {
            form_owner.update_validity(cx);
        }

        if let Some(fieldset) = element
            .upcast::<Node>()
            .ancestors_unrooted(cx.no_gc())
            .find_map(UnrootedDom::downcast::<HTMLFieldSetElement>)
            .map(|node| node.as_rooted())
        {
            fieldset.update_validity(cx);
        }
    }

    /// <https://html.spec.whatwg.org/multipage/#concept-fv-valid>
    fn satisfies_constraints(&self) -> bool {
        self.validity_data().invalid_flags().is_empty()
    }

    /// <https://html.spec.whatwg.org/multipage/#check-validity-steps>
    fn check_validity(&self, cx: &mut JSContext) -> bool {
        if self.is_instance_validatable(cx.no_gc()) && !self.satisfies_constraints() {
            self.as_element()
                .upcast::<EventTarget>()
                .fire_cancelable_event(cx, atom!("invalid"));
            false
        } else {
            true
        }
    }

    /// <https://html.spec.whatwg.org/multipage/#report-validity-steps>
    fn report_validity(&self, cx: &mut JSContext) -> bool {
        // Step 1.
        if !self.is_instance_validatable(cx.no_gc()) {
            return true;
        }

        if self.satisfies_constraints() {
            return true;
        }

        // Step 1.1: Let `report` be the result of firing an event named invalid at element,
        // with the cancelable attribute initialized to true.
        let report = self
            .as_element()
            .upcast::<EventTarget>()
            .fire_cancelable_event(cx, atom!("invalid"));

        // Step 1.2. If `report` is true, for the element,
        // report the problem, run focusing steps, scroll into view.
        if report {
            let validity_data = self.validity_data();
            let flags = validity_data.invalid_flags();
            println!(
                "Validation error: {}",
                validation_message_for_flags(validity_data, flags)
            );
            if let Some(html_elem) = self.as_element().downcast::<HTMLElement>() {
                // Run focusing steps and scroll into view.
                html_elem.Focus(cx, &FocusOptions::default());
            }
        }

        // Step 1.3.
        false
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-cva-validationmessage>
    fn validation_message(&self, cx: &mut JSContext) -> DOMString {
        if self.is_instance_validatable(cx.no_gc()) {
            let validity_data = self.validity_data();
            let flags = validity_data.invalid_flags();
            validation_message_for_flags(validity_data, flags)
        } else {
            DOMString::new()
        }
    }
}

/// <https://html.spec.whatwg.org/multipage/#the-datalist-element%3Abarred-from-constraint-validation>
pub(crate) fn is_barred_by_datalist_ancestor(no_gc: &NoGC, elem: &Node) -> bool {
    elem.upcast::<Node>()
        .ancestors_unrooted(no_gc)
        .any(|node| node.is::<HTMLDataListElement>())
}

// Get message for given validation flags or custom error message
fn validation_message_for_flags(
    state: &ValidityStateData,
    failed_flags: ValidationFlags,
) -> DOMString {
    if failed_flags.contains(ValidationFlags::CUSTOM_ERROR) {
        state.custom_error_message()
    } else {
        DOMString::from(failed_flags.to_string())
    }
}
