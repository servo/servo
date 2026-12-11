/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::cell::Cell;
use std::fmt;

use bitflags::bitflags;
use dom_struct::dom_struct;
use itertools::Itertools;
use js::context::JSContext;
use script_bindings::cell::DomRefCell;
use script_bindings::domstring::TracedDOMString;
use script_bindings::reflector::{Reflector, reflect_dom_object};

use crate::dom::bindings::codegen::Bindings::ElementInternalsBinding::ValidityStateFlags;
use crate::dom::bindings::codegen::Bindings::ValidityStateBinding::ValidityStateMethods;
use crate::dom::bindings::root::{Dom, DomRoot, MutNullableDom};
use crate::dom::bindings::str::DOMString;
use crate::dom::element::Element;
use crate::dom::node::NodeTraits;
use crate::dom::validation::Validatable;
use crate::dom::window::Window;

/// <https://html.spec.whatwg.org/multipage/#validity-states>
#[derive(Clone, Copy, Default, JSTraceable, MallocSizeOf)]
pub(crate) struct ValidationFlags(u32);

bitflags! {
    impl ValidationFlags: u32 {
        const VALUE_MISSING    = 0b0000000001;
        const TYPE_MISMATCH    = 0b0000000010;
        const PATTERN_MISMATCH = 0b0000000100;
        const TOO_LONG         = 0b0000001000;
        const TOO_SHORT        = 0b0000010000;
        const RANGE_UNDERFLOW  = 0b0000100000;
        const RANGE_OVERFLOW   = 0b0001000000;
        const STEP_MISMATCH    = 0b0010000000;
        const BAD_INPUT        = 0b0100000000;
        const CUSTOM_ERROR     = 0b1000000000;
    }
}

impl fmt::Display for ValidationFlags {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        let flag_to_message = [
            (ValidationFlags::VALUE_MISSING, "Value missing"),
            (ValidationFlags::TYPE_MISMATCH, "Type mismatch"),
            (ValidationFlags::PATTERN_MISMATCH, "Pattern mismatch"),
            (ValidationFlags::TOO_LONG, "Too long"),
            (ValidationFlags::TOO_SHORT, "Too short"),
            (ValidationFlags::RANGE_UNDERFLOW, "Range underflow"),
            (ValidationFlags::RANGE_OVERFLOW, "Range overflow"),
            (ValidationFlags::STEP_MISMATCH, "Step mismatch"),
            (ValidationFlags::BAD_INPUT, "Bad input"),
            (ValidationFlags::CUSTOM_ERROR, "Custom error"),
        ];

        flag_to_message
            .iter()
            .filter_map(|&(flag, flag_str)| {
                if self.contains(flag) {
                    Some(flag_str)
                } else {
                    None
                }
            })
            .format(", ")
            .fmt(formatter)
    }
}

/// Stores an element's constraint validation state without allocating a JS-wrapped
/// [`ValidityState`] reflector until `.validity` is accessed from script.
#[derive(Default, JSTraceable, MallocSizeOf)]
#[cfg_attr(crown, crown::unrooted_must_root_lint::must_root)]
pub(crate) struct ValidityStateData {
    invalid_flags: Cell<ValidationFlags>,
    has_custom_error: Cell<bool>,
    custom_error_message: DomRefCell<Option<Box<TracedDOMString>>>,
    reflector: MutNullableDom<ValidityState>,
}

impl ValidityStateData {
    pub(crate) fn get_or_init_reflector(
        &self,
        cx: &mut JSContext,
        element: &Element,
    ) -> DomRoot<ValidityState> {
        self.reflector
            .or_init(|| ValidityState::new(cx, &element.owner_window(), element))
    }

    pub(crate) fn has_custom_error(&self) -> bool {
        self.has_custom_error.get()
    }

    /// <https://html.spec.whatwg.org/multipage/#custom-validity-error-message>
    pub(crate) fn custom_error_message(&self) -> DOMString {
        match &*self.custom_error_message.borrow() {
            Some(msg) => (**msg).clone().root(),
            None => DOMString::new(),
        }
    }

    /// <https://html.spec.whatwg.org/multipage/#custom-validity-error-message>
    pub(crate) fn set_custom_error_message(&self, cx: &mut JSContext, error: DOMString) {
        if error.is_empty() {
            self.has_custom_error.set(false);
            *self.custom_error_message.safe_borrow_mut(cx.no_gc()) = None;
        } else {
            self.has_custom_error.set(true);
            *self.custom_error_message.safe_borrow_mut(cx.no_gc()) = Some(Box::new(error.traced()));
        }
    }

    pub(crate) fn update_invalid_flags(&self, update_flags: ValidationFlags) {
        self.invalid_flags.set(update_flags);
    }

    pub(crate) fn invalid_flags(&self) -> ValidationFlags {
        self.invalid_flags.get()
    }
}

#[dom_struct]
pub(crate) struct ValidityState {
    reflector_: Reflector,
    element: Dom<Element>,
}

impl ValidityState {
    fn new_inherited(element: &Element) -> ValidityState {
        ValidityState {
            reflector_: Reflector::new(),
            element: Dom::from_ref(element),
        }
    }

    pub(crate) fn new(
        cx: &mut JSContext,
        window: &Window,
        element: &Element,
    ) -> DomRoot<ValidityState> {
        reflect_dom_object(cx, Box::new(ValidityState::new_inherited(element)), window)
    }

    pub(crate) fn invalid_flags(&self) -> ValidationFlags {
        if let Some(validatable) = self.element.as_maybe_validatable() {
            validatable.validity_data().invalid_flags()
        } else if let Some(internals) = self.element.get_element_internals() {
            internals.validity_data().invalid_flags()
        } else {
            ValidationFlags::empty()
        }
    }
}

impl ValidityStateMethods<crate::DomTypeHolder> for ValidityState {
    /// <https://html.spec.whatwg.org/multipage/#dom-validitystate-valuemissing>
    fn ValueMissing(&self) -> bool {
        self.invalid_flags()
            .contains(ValidationFlags::VALUE_MISSING)
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-validitystate-typemismatch>
    fn TypeMismatch(&self) -> bool {
        self.invalid_flags()
            .contains(ValidationFlags::TYPE_MISMATCH)
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-validitystate-patternmismatch>
    fn PatternMismatch(&self) -> bool {
        self.invalid_flags()
            .contains(ValidationFlags::PATTERN_MISMATCH)
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-validitystate-toolong>
    fn TooLong(&self) -> bool {
        self.invalid_flags().contains(ValidationFlags::TOO_LONG)
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-validitystate-tooshort>
    fn TooShort(&self) -> bool {
        self.invalid_flags().contains(ValidationFlags::TOO_SHORT)
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-validitystate-rangeunderflow>
    fn RangeUnderflow(&self) -> bool {
        self.invalid_flags()
            .contains(ValidationFlags::RANGE_UNDERFLOW)
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-validitystate-rangeoverflow>
    fn RangeOverflow(&self) -> bool {
        self.invalid_flags()
            .contains(ValidationFlags::RANGE_OVERFLOW)
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-validitystate-stepmismatch>
    fn StepMismatch(&self) -> bool {
        self.invalid_flags()
            .contains(ValidationFlags::STEP_MISMATCH)
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-validitystate-badinput>
    fn BadInput(&self) -> bool {
        self.invalid_flags().contains(ValidationFlags::BAD_INPUT)
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-validitystate-customerror>
    fn CustomError(&self) -> bool {
        self.invalid_flags().contains(ValidationFlags::CUSTOM_ERROR)
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-validitystate-valid>
    fn Valid(&self) -> bool {
        self.invalid_flags().is_empty()
    }
}

impl From<&ValidityStateFlags> for ValidationFlags {
    fn from(flags: &ValidityStateFlags) -> Self {
        let mut bits = ValidationFlags::empty();
        if flags.valueMissing {
            bits |= ValidationFlags::VALUE_MISSING;
        }
        if flags.typeMismatch {
            bits |= ValidationFlags::TYPE_MISMATCH;
        }
        if flags.patternMismatch {
            bits |= ValidationFlags::PATTERN_MISMATCH;
        }
        if flags.tooLong {
            bits |= ValidationFlags::TOO_LONG;
        }
        if flags.tooShort {
            bits |= ValidationFlags::TOO_SHORT;
        }
        if flags.rangeUnderflow {
            bits |= ValidationFlags::RANGE_UNDERFLOW;
        }
        if flags.rangeOverflow {
            bits |= ValidationFlags::RANGE_OVERFLOW;
        }
        if flags.stepMismatch {
            bits |= ValidationFlags::STEP_MISMATCH;
        }
        if flags.badInput {
            bits |= ValidationFlags::BAD_INPUT;
        }
        if flags.customError {
            bits |= ValidationFlags::CUSTOM_ERROR;
        }
        bits
    }
}
