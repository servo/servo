/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::cell::Cell;
use std::default::Default;
use std::rc::Rc;

use dom_struct::dom_struct;
use html5ever::{LocalName, Prefix, local_name};
use js::context::{JSContext, NoGC};
use js::rust::HandleObject;
use script_bindings::codegen::GenericBindings::NodeBinding::NodeMethods;
use script_bindings::dom::UnrootedDom;
use style::selector_parser::PseudoElement;
use stylo_dom::ElementState;

use crate::dom::activation::Activatable;
use crate::dom::bindings::codegen::Bindings::HTMLButtonElementBinding::HTMLButtonElementMethods;
use crate::dom::bindings::inheritance::Castable;
use crate::dom::bindings::root::{DomRoot, MutNullableDom};
use crate::dom::bindings::str::DOMString;
use crate::dom::commandevent::CommandEvent;
use crate::dom::document::Document;
use crate::dom::element::attributes::storage::AttrRef;
use crate::dom::element::{AttributeMutation, Element};
use crate::dom::event::{Event, EventBubbles, EventCancelable};
use crate::dom::eventtarget::EventTarget;
use crate::dom::html::form_controls::htmlselectelement::HTMLSelectElement;
use crate::dom::html::htmlelement::HTMLElement;
use crate::dom::html::htmlformelement::{
    FormControl, FormDatum, FormDatumValue, FormSubmitterElement, HTMLFormElement, ResetFrom,
    SubmittedFrom,
};
use crate::dom::node::virtualmethods::{VirtualMethods, vtable_for};
use crate::dom::node::{Node, NodeTraits};
use crate::dom::nodelist::NodeList;
use crate::dom::validation::{Validatable, is_barred_by_datalist_ancestor};
use crate::dom::validitystate::{ValidationFlags, ValidityState};

#[derive(Clone, Copy, JSTraceable, MallocSizeOf, PartialEq)]
pub(crate) enum ButtonType {
    Submit,
    Reset,
    Button,
    Auto,
}

#[dom_struct]
pub(crate) struct HTMLButtonElement {
    htmlelement: HTMLElement,
    button_type: Cell<ButtonType>,
    form_owner: MutNullableDom<HTMLFormElement>,
    labels_node_list: MutNullableDom<NodeList>,
    validity_state: MutNullableDom<ValidityState>,
}

impl HTMLButtonElement {
    fn new_inherited(
        local_name: LocalName,
        prefix: Option<Prefix>,
        document: &Document,
    ) -> HTMLButtonElement {
        HTMLButtonElement {
            htmlelement: HTMLElement::new_inherited_with_state(
                ElementState::ENABLED,
                local_name,
                prefix,
                document,
            ),
            button_type: Cell::new(ButtonType::Auto),
            form_owner: Default::default(),
            labels_node_list: Default::default(),
            validity_state: Default::default(),
        }
    }

    pub(crate) fn new(
        cx: &mut js::context::JSContext,
        local_name: LocalName,
        prefix: Option<Prefix>,
        document: &Document,
        proto: Option<HandleObject>,
    ) -> DomRoot<HTMLButtonElement> {
        Node::reflect_weak_referenceable_node_with_proto(
            cx,
            Rc::new(HTMLButtonElement::new_inherited(
                local_name, prefix, document,
            )),
            document,
            proto,
        )
    }

    pub(crate) fn button_type(&self) -> ButtonType {
        self.button_type.get()
    }

    pub(crate) fn is_submit_button(&self) -> bool {
        match self.button_type.get() {
            ButtonType::Auto => {
                let element = self.upcast::<Element>();

                !element.has_attribute(&local_name!("command")) &&
                    !element.has_attribute(&local_name!("commandfor")) &&
                    self.upcast::<Node>()
                        .GetParentNode()
                        .is_none_or(|node| !node.is::<HTMLSelectElement>())
            },
            ButtonType::Submit => true,
            ButtonType::Reset | ButtonType::Button => false,
        }
    }

    /// <https://html.spec.whatwg.org/multipage/#selector-default>
    pub(crate) fn update_default_state(&self, is_default_button: bool, no_gc: &NoGC) {
        // > The :default pseudo-class must match any element falling into one of the following categories:
        // > - Submit buttons that are default buttons of their form owner.
        self.upcast::<Element>().set_state(
            no_gc,
            ElementState::DEFAULT,
            self.is_submit_button() && is_default_button,
        );
    }
}

impl HTMLButtonElementMethods<crate::DomTypeHolder> for HTMLButtonElement {
    /// <https://html.spec.whatwg.org/multipage/#dom-button-command>
    fn Command(&self) -> DOMString {
        // Step 1. Let command be this's command attribute.
        match self.command_state() {
            // Step 2. If command is in the Custom state, then return command's value.
            CommandState::Custom => self
                .upcast::<Element>()
                .get_string_attribute(&local_name!("command")),
            // Step 3. If command is in the Unknown state, then return the empty string.
            CommandState::Unknown => DOMString::default(),
            // Step 4. Return the keyword corresponding to the value of command.
            CommandState::Close => DOMString::from_static("close"),
            CommandState::ShowModal => DOMString::from_static("show-modal"),
            CommandState::RequestClose => DOMString::from_static("request-close"),
            CommandState::TogglePopover => DOMString::from_static("toggle-popover"),
            CommandState::HidePopover => DOMString::from_static("hide-popover"),
            CommandState::ShowPopover => DOMString::from_static("show-popover"),
        }
    }

    // https://html.spec.whatwg.org/multipage/#dom-button-command
    make_setter!(SetCommand, "command");

    // https://html.spec.whatwg.org/multipage/#dom-popovertargetaction
    make_enumerated_getter!(
        PopoverTargetAction,
        "popovertargetaction",
        "toggle" | "show" | "hide",
        missing => "toggle",
        invalid => "toggle"
    );

    // https://html.spec.whatwg.org/multipage/#dom-popovertargetaction
    make_setter!(SetPopoverTargetAction, "popovertargetaction");

    /// <https://html.spec.whatwg.org/multipage/#dom-popovertargetelement>
    fn GetPopoverTargetElement(&self, cx: &mut JSContext) -> Option<DomRoot<Element>> {
        self.upcast::<Element>()
            .get_attr_associated_element(cx, &local_name!("popovertarget"))
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-popovertargetelement>
    fn SetPopoverTargetElement(&self, cx: &mut JSContext, value: Option<&Element>) {
        self.upcast::<Element>().set_attr_associated_element(
            cx,
            &local_name!("popovertarget"),
            value,
        )
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-button-commandforelement>
    fn GetCommandForElement(&self, cx: &mut JSContext) -> Option<DomRoot<Element>> {
        self.upcast::<Element>()
            .get_attr_associated_element(cx, &local_name!("commandfor"))
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-button-commandforelement>
    fn SetCommandForElement(&self, cx: &mut JSContext, value: Option<&Element>) {
        self.upcast::<Element>()
            .set_attr_associated_element(cx, &local_name!("commandfor"), value)
    }

    // https://html.spec.whatwg.org/multipage/#dom-fe-disabled
    make_bool_getter!(Disabled, "disabled");

    // https://html.spec.whatwg.org/multipage/#dom-fe-disabled
    make_bool_setter!(SetDisabled, "disabled");

    /// <https://html.spec.whatwg.org/multipage/#dom-fae-form>
    fn GetForm(&self) -> Option<DomRoot<HTMLFormElement>> {
        self.form_owner()
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-button-type>
    fn Type(&self) -> DOMString {
        // Step 1. If this is a submit button, then return "submit".
        if self.is_submit_button() {
            return DOMString::from_static("submit");
        };
        // Steps 2-5.
        match self.button_type.get() {
            ButtonType::Submit => panic!("Should have returned submit already"),
            ButtonType::Button | ButtonType::Auto => DOMString::from_static("button"),
            ButtonType::Reset => DOMString::from_static("reset"),
        }
    }

    // https://html.spec.whatwg.org/multipage/#dom-button-type
    make_setter!(SetType, "type");

    // https://html.spec.whatwg.org/multipage/#dom-fs-formaction
    make_form_action_getter!(FormAction, "formaction");

    // https://html.spec.whatwg.org/multipage/#dom-fs-formaction
    make_setter!(SetFormAction, "formaction");

    // https://html.spec.whatwg.org/multipage/#dom-fs-formenctype
    make_enumerated_getter!(
        FormEnctype,
        "formenctype",
        "application/x-www-form-urlencoded" | "multipart/form-data" | "text/plain",
        invalid => "application/x-www-form-urlencoded"
    );

    // https://html.spec.whatwg.org/multipage/#dom-fs-formenctype
    make_setter!(SetFormEnctype, "formenctype");

    // https://html.spec.whatwg.org/multipage/#dom-fs-formmethod
    make_enumerated_getter!(
        FormMethod,
        "formmethod",
        "get" | "post" | "dialog",
        invalid => "get"
    );

    // https://html.spec.whatwg.org/multipage/#dom-fs-formmethod
    make_setter!(SetFormMethod, "formmethod");

    // https://html.spec.whatwg.org/multipage/#dom-fs-formtarget
    make_getter!(FormTarget, "formtarget");

    // https://html.spec.whatwg.org/multipage/#dom-fs-formtarget
    make_setter!(SetFormTarget, "formtarget");

    // https://html.spec.whatwg.org/multipage/#attr-fs-formnovalidate
    make_bool_getter!(FormNoValidate, "formnovalidate");

    // https://html.spec.whatwg.org/multipage/#attr-fs-formnovalidate
    make_bool_setter!(SetFormNoValidate, "formnovalidate");

    // https://html.spec.whatwg.org/multipage/#dom-fe-name
    make_getter!(Name, "name");

    // https://html.spec.whatwg.org/multipage/#dom-fe-name
    make_atomic_setter!(SetName, "name");

    // https://html.spec.whatwg.org/multipage/#dom-button-value
    make_getter!(Value, "value");

    // https://html.spec.whatwg.org/multipage/#dom-button-value
    make_setter!(SetValue, "value");

    // https://html.spec.whatwg.org/multipage/#dom-lfe-labels
    make_labels_getter!(Labels, labels_node_list);

    /// <https://html.spec.whatwg.org/multipage/#dom-cva-willvalidate>
    fn WillValidate(&self, no_gc: &NoGC) -> bool {
        self.is_instance_validatable(no_gc)
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-cva-validity>
    fn Validity(&self, cx: &mut JSContext) -> DomRoot<ValidityState> {
        self.validity_state(cx)
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-cva-checkvalidity>
    fn CheckValidity(&self, cx: &mut JSContext) -> bool {
        self.check_validity(cx)
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-cva-reportvalidity>
    fn ReportValidity(&self, cx: &mut JSContext) -> bool {
        self.report_validity(cx)
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-cva-validationmessage>
    fn ValidationMessage(&self, cx: &mut JSContext) -> DOMString {
        self.validation_message(cx)
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-cva-setcustomvalidity>
    fn SetCustomValidity(&self, cx: &mut JSContext, error: DOMString) {
        self.validity_state(cx).set_custom_error_message(cx, error);
    }
}

impl HTMLButtonElement {
    /// <https://html.spec.whatwg.org/multipage/#constructing-the-form-data-set>
    /// Steps range from 3.1 to 3.7 (specific to HTMLButtonElement)
    pub(crate) fn form_datum(&self, submitter: Option<FormSubmitterElement>) -> Option<FormDatum> {
        // Step 3.1: disabled state check is in get_unclean_dataset

        // Step 3.1: only run steps if this is the submitter
        if let Some(FormSubmitterElement::Button(submitter)) = submitter {
            if submitter != self {
                return None;
            }
        } else {
            return None;
        }
        // Step 3.2
        let ty = self.Type();
        // Step 3.4
        let name = self.Name();

        if name.is_empty() {
            // Step 3.1: Must have a name
            return None;
        }

        // Step 3.9
        Some(FormDatum {
            ty,
            name,
            value: FormDatumValue::String(self.Value()),
        })
    }

    fn set_type(&self, cx: &mut JSContext, value: Option<DOMString>) {
        let value = if let Some(value) = value {
            if value.eq_ignore_ascii_case("reset") {
                ButtonType::Reset
            } else if value.eq_ignore_ascii_case("button") {
                ButtonType::Button
            } else if value.eq_ignore_ascii_case("submit") {
                ButtonType::Submit
            } else {
                ButtonType::Auto
            }
        } else {
            ButtonType::Auto
        };
        self.button_type.set(value);
        self.validity_state(cx)
            .perform_validation_and_update(cx, ValidationFlags::all());

        if let Some(form) = self.form_owner_unrooted(cx.no_gc()) {
            form.invalidate_default_button(cx.no_gc());
        }
    }

    pub(crate) fn command_state(&self) -> CommandState {
        let command = self
            .upcast::<Element>()
            .get_string_attribute(&local_name!("command"));
        if command.starts_with_str("--") {
            return CommandState::Custom;
        }
        if command.eq_ignore_ascii_case("close") {
            return CommandState::Close;
        }
        if command.eq_ignore_ascii_case("request-close") {
            return CommandState::RequestClose;
        }
        if command.eq_ignore_ascii_case("show-modal") {
            return CommandState::ShowModal;
        }
        if command.eq_ignore_ascii_case("toggle-popover") {
            return CommandState::TogglePopover;
        }
        if command.eq_ignore_ascii_case("show-popover") {
            return CommandState::ShowPopover;
        }
        if command.eq_ignore_ascii_case("hide-popover") {
            return CommandState::HidePopover;
        }

        CommandState::Unknown
    }

    /// <https://html.spec.whatwg.org/multipage/#determine-if-command-is-valid>
    fn determine_if_command_is_valid_for_target(command: CommandState, target: &Element) -> bool {
        // Step 1. If command is in the Unknown state, then return false.
        if command == CommandState::Unknown {
            return false;
        }

        // Step 2. If command is in the Custom state, then return true.
        if command == CommandState::Custom {
            return true;
        }

        // Step 3. If target is not an HTML element, then return false.
        if !target.is_html_element() {
            return false;
        }

        // Step 4. If command is in any of the following states:
        // - Toggle Popover
        // - Show Popover
        // - Hide Popover
        // then return true.
        if matches!(
            command,
            CommandState::TogglePopover | CommandState::ShowPopover | CommandState::HidePopover
        ) {
            return true;
        }

        // Step 5. If this standard does not define is valid command steps for target's local name, then return false.
        // Step 6. Otherwise, return the result of running target's corresponding is valid command steps given command.
        vtable_for(target.upcast::<Node>()).is_valid_command_steps(command)
    }

    /// <https://html.spec.whatwg.org/multipage/#the-button-element:concept-fe-optional-value>
    pub(crate) fn optional_value(&self) -> Option<DOMString> {
        // The element's optional value is the value of the element's value attribute,
        // if there is one; otherwise null.
        self.upcast::<Element>()
            .get_attribute_string_value(&local_name!("value"))
            .map(|value| value.into())
    }

    /// <https://html.spec.whatwg.org/multipage/#concept-fe-disabled>
    /// <https://html.spec.whatwg.org/multipage/#concept-element-disabled>
    pub(crate) fn is_form_element_disabled(&self) -> bool {
        // For button elements, the form element disabled concept is aligned with the disabled state.
        self.upcast::<Element>()
            .state()
            .contains(ElementState::DISABLED)
    }
}

impl VirtualMethods for HTMLButtonElement {
    fn super_type(&self) -> Option<&dyn VirtualMethods> {
        Some(self.upcast::<HTMLElement>() as &dyn VirtualMethods)
    }

    fn attribute_mutated(
        &self,
        cx: &mut js::context::JSContext,
        attr: AttrRef<'_>,
        mutation: AttributeMutation,
    ) {
        self.super_type()
            .unwrap()
            .attribute_mutated(cx, attr, mutation);
        match *attr.local_name() {
            local_name!("type") => {
                match mutation {
                    AttributeMutation::Set(_) => self.set_type(cx, Some(attr.to_dom_string())),
                    AttributeMutation::Removed => self.set_type(cx, None),
                };
            },
            local_name!("command") => self.set_type(
                cx,
                Some(
                    self.upcast::<Element>()
                        .get_string_attribute(&local_name!("type")),
                ),
            ),
            local_name!("commandfor") => self.set_type(
                cx,
                Some(
                    self.upcast::<Element>()
                        .get_string_attribute(&local_name!("type")),
                ),
            ),
            local_name!("form") => {
                self.form_attribute_mutated(cx, mutation);
                self.validity_state(cx)
                    .perform_validation_and_update(cx, ValidationFlags::empty());
            },
            _ => {},
        }
    }
}

impl FormControl for HTMLButtonElement {
    fn form_owner(&self) -> Option<DomRoot<HTMLFormElement>> {
        self.form_owner.get()
    }

    fn form_owner_unrooted<'a>(&self, no_gc: &'a NoGC) -> Option<UnrootedDom<'a, HTMLFormElement>> {
        self.form_owner.get_unrooted(no_gc)
    }

    fn set_form_owner(&self, _cx: &mut JSContext, form: Option<&HTMLFormElement>) {
        self.form_owner.set(form);
    }

    fn to_html_element(&self) -> &HTMLElement {
        self.upcast::<HTMLElement>()
    }
}

impl Validatable for HTMLButtonElement {
    fn as_element(&self) -> &Element {
        self.upcast()
    }

    fn validity_state(&self, cx: &mut JSContext) -> DomRoot<ValidityState> {
        self.validity_state
            .or_init(|| ValidityState::new(cx, &self.owner_window(), self.upcast()))
    }

    fn satisfies_constraints(&self) -> bool {
        let Some(validity_state) = self.validity_state.get() else {
            return true;
        };
        validity_state.invalid_flags().is_empty()
    }

    fn is_instance_validatable(&self, no_gc: &NoGC) -> bool {
        // https://html.spec.whatwg.org/multipage/#the-button-element%3Abarred-from-constraint-validation
        // https://html.spec.whatwg.org/multipage/#enabling-and-disabling-form-controls%3A-the-disabled-attribute%3Abarred-from-constraint-validation
        // https://html.spec.whatwg.org/multipage/#the-datalist-element%3Abarred-from-constraint-validation
        self.is_submit_button() &&
            !self.is_form_element_disabled() &&
            !is_barred_by_datalist_ancestor(no_gc, self.upcast())
    }
}

impl Activatable for HTMLButtonElement {
    fn as_element(&self) -> &Element {
        self.upcast()
    }

    fn is_instance_activatable(&self) -> bool {
        // https://html.spec.whatwg.org/multipage/#the-button-element
        !self.is_form_element_disabled() &&
        // In addition, if this button is the file selector button, let the containing
        // `<input>` handle activation.
            self.upcast::<Node>().implemented_pseudo_element() !=
                Some(PseudoElement::FileSelectorButton)
    }

    /// <https://html.spec.whatwg.org/multipage/#the-button-element:activation-behaviour>
    fn activation_behavior(
        &self,
        cx: &mut js::context::JSContext,
        _: &Event,
        event_target: &EventTarget,
    ) {
        // Step 1. If element is disabled, then return.
        if self.is_form_element_disabled() {
            return;
        }

        // Step 2. If element's node document is not fully active, then return.
        if !self
            .upcast::<Node>()
            .owner_document_unrooted(cx.no_gc())
            .is_fully_active()
        {
            return;
        }

        let button_type = self.button_type.get();
        // Step 3. If element has a form owner:
        if let Some(owner) = self.form_owner() {
            // Step 3.1 If element is a submit button, then submit element's form owner from element
            // ..., and return.
            if self.is_submit_button() {
                owner.submit(
                    cx,
                    SubmittedFrom::NotFromForm,
                    FormSubmitterElement::Button(self),
                );
                return;
            }
            // Step 3.2 If element's type attribute is in the Reset Button state, then reset
            // element's form owner and return.
            if button_type == ButtonType::Reset {
                owner.reset(cx, ResetFrom::NotFromForm);
                return;
            }
            // Step 3.3 If element's type attribute is in the Auto state, then return.
            if button_type == ButtonType::Auto {
                return;
            }
        }

        // Step 4. Let target be the result of running element's get the commandfor-associated
        // element.
        // Step 5. If target is not null:
        if let Some(target) = self.GetCommandForElement(cx) {
            // Steps 5.1 Let command be element's command attribute.
            let command = self.command_state();

            // Step 5.2 If the result of determining if a command is valid for a target given command and target is false, then return.
            if !Self::determine_if_command_is_valid_for_target(command, &target) {
                return;
            }

            // Step 5.3 Let continue be the result of firing an event named command at target, using
            // CommandEvent, with its command attribute initialized to command, its source attribute
            // initialized to element, and its cancelable attribute initialized to true.
            // source attribute
            let event = CommandEvent::new(
                cx,
                &self.owner_window(),
                atom!("command"),
                EventBubbles::DoesNotBubble,
                EventCancelable::Cancelable,
                Some(self.upcast()),
                self.upcast::<Element>()
                    .get_string_attribute(&local_name!("command")),
            );
            let event = event.upcast::<Event>();
            let continue_ = event.fire(cx, target.upcast::<EventTarget>());

            // Step 5.4 If continue is false, then return.
            if !continue_ {
                return;
            }

            // Step 5.5 If target is not connected, then return.
            let target_node = target.upcast::<Node>();
            if !target_node.is_connected() {
                return;
            }

            // Step 5.6 If command is in the Custom state, then return.
            if command == CommandState::Custom {
                return;
            }

            // Step 5.7. If command is in the Hide Popover state:
            let element_target = target
                .downcast::<HTMLElement>()
                .expect("The command is only valid for HTML elements.");
            if command == CommandState::HidePopover {
                // Step 5.7.1. Let validity be the result of running check popover validity given target, true, and null. If this throws an exception, catch it, and let validity be false.
                let validity = element_target
                    .check_popover_validity(true, None)
                    .unwrap_or(false);

                // Step 5.7.2. If validity is true, then run the hide popover algorithm given target, true, true, false, and element.
                if validity {
                    element_target
                        .hide_popover(cx, true, true, false, Some(self.upcast::<HTMLElement>()))
                        .expect("This should never fail in this codepath");
                }
            }
            // Step 5.8. Otherwise, if command is in the Toggle Popover state:
            else if command == CommandState::TogglePopover {
                // Step 5.8.1. Let validity be the result of running check popover validity given
                // target, false, and null. If this throws an exception, catch it, and let validity
                // be false.
                let validity = element_target
                    .check_popover_validity(false, None)
                    .unwrap_or(false);

                // Step 5.8.2. If validity is true, then run the show popover algorithm given target,
                // false, and element.
                if validity {
                    element_target
                        .show_popover(cx, false, Some(self.upcast::<HTMLElement>()))
                        .expect("This should never fail in this codepath");
                }
                // Step 5.8.3. Otherwise:
                else {
                    // Step 5.8.3.1. Let validity be the result of running check popover validity
                    // given target, true, and null. If this throws an exception, catch it, and let
                    // validity be false.
                    let validity = element_target
                        .check_popover_validity(true, None)
                        .unwrap_or(false);

                    // Step 5.8.3.2. If validity is true, then run the hide popover algorithm given
                    // target, true, true, false, and element.
                    if validity {
                        element_target
                            .hide_popover(cx, true, true, false, Some(self.upcast::<HTMLElement>()))
                            .expect("This should never fail in this codepath");
                    }
                }
            }
            // Step 5.9. Otherwise, if command is in the Show Popover state:
            else if command == CommandState::ShowPopover {
                // Step 5.9.1. Let validity be the result of running check popover validity given
                // target, false, and null. If this throws an exception, catch it, and let validity
                // be false.
                let validity = element_target
                    .check_popover_validity(false, None)
                    .unwrap_or(false);

                // Step 5.9.2. If validity is true, then run the show popover algorithm given target,
                // false, and element.
                if validity {
                    element_target
                        .show_popover(cx, false, Some(self.upcast::<HTMLElement>()))
                        .expect("This should never fail in this codepath");
                }
            }
            // Step 5.10 Otherwise, if this standard defines command steps for target's local name,
            // then run the corresponding command steps given target, element, and command.
            else {
                let _ = vtable_for(target_node).command_steps(cx, DomRoot::from_ref(self), command);
            }
        }
        // Step 6. Otherwise, run the popover target attribute activation behavior given element
        // and event's target.
        else if let Some(event_target) = event_target.downcast::<Node>() {
            self.upcast::<HTMLElement>()
                .popover_target_attribute_activation_behavior(cx, event_target);
        }
    }
}

/// <https://html.spec.whatwg.org/multipage/#attr-button-command>
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub(crate) enum CommandState {
    Unknown,
    Custom,
    TogglePopover,
    ShowPopover,
    HidePopover,
    ShowModal,
    RequestClose,
    Close,
}
