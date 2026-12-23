/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */
use html5ever::local_name;
use js::context::{JSContext, NoGC};
use script_bindings::cell::DomRefCell;
use script_bindings::codegen::GenericBindings::HTMLInputElementBinding::HTMLInputElementMethods;
use script_bindings::codegen::GenericBindings::NodeBinding::NodeMethods;
use script_bindings::dom::UnrootedDom;
use script_bindings::domstring::DOMString;
use script_bindings::root::{Dom, DomRoot};
use script_bindings::traits::DomEventTrait;
use stylo_atoms::Atom;
use stylo_dom::ElementState;

use crate::dom::Element;
use crate::dom::bindings::codegen::Bindings::NodeBinding::GetRootNodeOptions;
use crate::dom::bindings::inheritance::Castable;
use crate::dom::element::AttributeMutation;
use crate::dom::element::attributes::storage::AttrRef;
use crate::dom::event::Event;
use crate::dom::eventtarget::EventTarget;
use crate::dom::html::form_controls::htmlinputelement::{HTMLInputElement, InputActivationState};
use crate::dom::html::form_controls::input_type::text_value_widget::TextValueWidget;
use crate::dom::html::form_controls::input_type::{
    BindOrMoveOperation, InputType, SpecificInputActivationType, SpecificInputType,
    ValueChangeEvents,
};
use crate::dom::htmlformelement::{FormControl, HTMLFormElement};
use crate::dom::input_type::text_input_widget::TextInputWidget;
use crate::dom::iterators::ShadowIncluding;
use crate::dom::node::{Node, UnbindContext};
use crate::dom::validation::Validatable;
use crate::dom::validitystate::ValidationFlags;

#[derive(Default, JSTraceable, MallocSizeOf, PartialEq)]
#[cfg_attr(crown, crown::unrooted_must_root_lint::must_root)]
pub(crate) struct RadioInputType {
    text_value_widget: DomRefCell<TextValueWidget>,
}

#[derive(Clone, Copy)]
pub(crate) struct RadioInputActivation;

impl SpecificInputType for RadioInputType {
    fn text_input_widget(&self) -> Option<&DomRefCell<TextInputWidget>> {
        None
    }

    /// <https://html.spec.whatwg.org/multipage/#radio-button-state-(type=radio):suffering-from-being-missing>
    fn suffers_from_being_missing(
        &self,
        no_gc: &NoGC,
        input: &HTMLInputElement,
        _value: &DOMString,
    ) -> bool {
        if input.radio_group_name().is_none() {
            return false;
        }
        let mut is_required = input.Required();
        let mut is_checked = input.Checked();
        let root = input.upcast::<Node>().root_node_unrooted(no_gc);
        let form = input.form_owner();
        for other in radio_group_iter_unrooted(
            no_gc,
            Some(input),
            input.radio_group_name().as_ref(),
            form.as_deref(),
            &root,
        ) {
            is_required = is_required || other.Required();
            is_checked = is_checked || other.Checked();
        }
        is_required && !is_checked
    }

    /// <https://html.spec.whatwg.org/multipage/#radio-button-state-(type=radio):signal-a-type-change>
    fn signal_type_change(&self, cx: &mut JSContext, input: &HTMLInputElement) {
        radio_group_updated(cx, input, input.radio_group_name().as_ref());
    }

    /// <https://html.spec.whatwg.org/multipage/#the-input-element:legacy-pre-activation-behavior>
    fn legacy_pre_activation_behavior(
        &self,
        cx: &mut JSContext,
        input: &HTMLInputElement,
    ) -> Option<InputActivationState> {
        let root = input.upcast::<Node>().root_node_unrooted(cx.no_gc());
        let form_owner = input.form_owner();
        let checked_member = radio_group_iter(
            Some(input),
            input.radio_group_name().as_ref(),
            form_owner.as_deref(),
            &root,
        )
        .find(|r| r.Checked());
        let was_checked = input.Checked();
        input.SetChecked(cx, true);
        Some(InputActivationState {
            checked: was_checked,
            indeterminate: false,
            checked_radio: checked_member.as_deref().map(DomRoot::from_ref),
            was_radio: true,
            was_checkbox: false,
        })
    }

    /// <https://html.spec.whatwg.org/multipage/#the-input-element:legacy-canceled-activation-behavior>
    fn legacy_canceled_activation_behavior(
        &self,
        cx: &mut JSContext,
        input: &HTMLInputElement,
        cache: InputActivationState,
    ) {
        if let Some(ref o) = cache.checked_radio {
            let tree_root = input.upcast::<Node>().root_node_unrooted(cx.no_gc());
            // Avoiding iterating through the whole tree here, instead
            // we can check if the conditions for radio group siblings apply
            if in_same_group(
                o,
                input.form_owner().as_deref(),
                input.radio_group_name().as_ref(),
                Some(&*tree_root),
            ) {
                o.SetChecked(cx, true);
            } else {
                input.SetChecked(cx, false);
            }
        } else {
            input.SetChecked(cx, false);
        }
    }

    fn update_shadow_tree(&self, cx: &mut JSContext, input: &HTMLInputElement) {
        self.text_value_widget
            .borrow()
            .update_shadow_tree(cx, input)
    }

    fn attribute_mutated(
        &self,
        cx: &mut JSContext,
        input: &HTMLInputElement,
        attr: AttrRef<'_>,
        mutation: AttributeMutation,
    ) {
        match *attr.local_name() {
            local_name!("name") => {
                let old_group = mutation.old_value_as_atom(attr);
                let group = input.radio_group_name();
                if old_group != group {
                    let root = input
                        .upcast::<Node>()
                        .GetRootNode(&GetRootNodeOptions::empty());
                    handle_button_leaving_group(
                        cx,
                        input,
                        old_group.as_ref(),
                        input.form_owner().as_deref(),
                        &root,
                    );
                }
                radio_group_updated(cx, input, group.as_ref());
            },
            _ => {},
        }
    }

    fn run_shared_bind_to_tree_or_moving_steps(
        &self,
        cx: &mut JSContext,
        input: &HTMLInputElement,
        operation: BindOrMoveOperation<'_>,
    ) {
        let group = input.radio_group_name();
        radio_group_updated(cx, input, group.as_ref());

        if let BindOrMoveOperation::MovingSteps(old_form_owner, context) = operation {
            let old_root = context
                .old_ancestor
                .GetRootNode(&GetRootNodeOptions::empty());
            let new_root = input
                .upcast::<Node>()
                .GetRootNode(&GetRootNodeOptions::empty());
            if old_root != new_root {
                handle_button_leaving_group(cx, input, group.as_ref(), old_form_owner, &old_root);
                perform_radio_group_validation(cx, input, group.as_ref());
            }
        };
    }

    fn unbind_from_tree(
        &self,
        cx: &mut JSContext,
        input: &HTMLInputElement,
        form_owner: Option<DomRoot<HTMLFormElement>>,
        context: &UnbindContext,
    ) {
        let root = context.parent.GetRootNode(&GetRootNodeOptions::empty());
        handle_button_leaving_group(
            cx,
            input,
            input.radio_group_name().as_ref(),
            form_owner.as_deref(),
            &root,
        );

        // `GetRootNode` still returns the old shadow root at this point, so we have to walk through
        // the ancestors manually.
        let new_root = input
            .upcast::<Node>()
            .inclusive_ancestors(ShadowIncluding::No)
            .last()
            .expect("A node is its own inclusive ancestor");
        update_group_indeterminate_state(
            cx.no_gc(),
            input.radio_group_name().as_ref(),
            input.form_owner().as_deref(),
            &new_root,
        );
    }

    fn form_owner_changed(
        &self,
        cx: &mut JSContext,
        input: &HTMLInputElement,
        old_owner: Option<&HTMLFormElement>,
    ) {
        let group = input.radio_group_name();
        let root = input
            .upcast::<Node>()
            .GetRootNode(&GetRootNodeOptions::empty());
        handle_button_leaving_group(cx, input, group.as_ref(), old_owner, &root);
        radio_group_updated(cx, input, group.as_ref());
    }

    fn update_checkedness(
        &self,
        cx: &mut JSContext,
        input: &HTMLInputElement,
        checked: bool,
        previously_checked: bool,
    ) {
        let group = input.radio_group_name();
        if checked {
            broadcast_radio_checked(cx, input, group.as_ref());
        } else if previously_checked {
            let form = input.form_owner();
            let root = input.upcast::<Node>().root_node_unrooted(cx.no_gc());
            update_group_indeterminate_state(
                cx.no_gc(),
                group.as_ref(),
                form.as_deref(),
                &root,
            );
        }
    }
}

impl SpecificInputActivationType for RadioInputActivation {
    /// <https://html.spec.whatwg.org/multipage/#radio-button-state-(type=radio):input-activation-behavior>
    fn activation_behavior(
        &self,
        cx: &mut js::context::JSContext,
        input: &HTMLInputElement,
        event: &Event,
        _target: &EventTarget,
    ) {
        // Step 1: If the element is not connected, then return.
        if !input.upcast::<Node>().is_connected() {
            return;
        }

        // According to the spec, because this input type has its own activation behavior,
        // it shouldn't go through the flow which changes the user validity to true,
        // but other browsers and tests disagree.
        if event.IsTrusted() {
            input.set_user_validity(cx.no_gc(), true);
        }

        // Step 2: Fire an event named input at the element with the bubbles and composed
        // attributes initialized to true.
        // Step 3: Fire an event named change at the element with the bubbles attribute
        // initialized to true.
        input.fire_value_change_events(cx, ValueChangeEvents::Input | ValueChangeEvents::Change);
    }
}

pub(crate) fn radio_group_updated(
    cx: &mut JSContext,
    input: &HTMLInputElement,
    group: Option<&Atom>,
) {
    if input.Checked() {
        broadcast_radio_checked(cx, input, group);
    } else {
        input.update_indeterminate_state(cx.no_gc());
    }
}

/// This updates the old group of the input, which is identified by a group name, form and tree root.
pub(crate) fn handle_button_leaving_group(
    cx: &mut JSContext,
    input: &HTMLInputElement,
    group: Option<&Atom>,
    form: Option<&HTMLFormElement>,
    root: &Node,
) {
    if group.is_none() {
        return;
    }

    // The group can only become indeterminate or invalid by losing its checked member.
    if input.Checked() {
        update_group_indeterminate_state(cx.no_gc(), group, form, root);
    }

    // The groups validity can only change when losing its checked or a required member.
    if input.Checked() || input.Required() {
        for radio in radio_group_iter(None, group, form.as_deref(), &root) {
            radio.perform_validation_and_update(cx, ValidationFlags::all());
        }
    }
}

fn update_group_indeterminate_state(
    no_gc: &NoGC,
    group: Option<&Atom>,
    form: Option<&HTMLFormElement>,
    root: &Node,
) {
    let indeterminate =
        radio_group_iter_unrooted(no_gc, None, group, form, root).all(|radio| !radio.Checked());
    for radio in radio_group_iter_unrooted(no_gc, None, group, form, root) {
        radio
            .upcast::<Element>()
            .set_state(no_gc, ElementState::INDETERMINATE, indeterminate);
    }
}

pub(crate) fn perform_radio_group_validation(
    cx: &mut JSContext,
    elem: &HTMLInputElement,
    group: Option<&Atom>,
) {
    elem.perform_validation_and_update(cx, ValidationFlags::all());
    let group_missing = elem
        .validity_data()
        .invalid_flags()
        .contains(ValidationFlags::VALUE_MISSING);

    let root = elem
        .upcast::<Node>()
        .GetRootNode(&GetRootNodeOptions::empty());
    let form = elem.form_owner();
    for radio in radio_group_iter(Some(elem), group, form.as_deref(), &root) {
        // Another member's validity can only change through the group-wide missing state.
        let radio_missing = radio
            .validity_data()
            .invalid_flags()
            .contains(ValidationFlags::VALUE_MISSING);
        if &*radio == elem || radio_missing == group_missing {
            continue;
        }
        radio.perform_validation_and_update(cx, ValidationFlags::all());
    }
}

pub(crate) fn radio_group_iter<'a>(
    element: Option<&'a HTMLInputElement>,
    group: Option<&'a Atom>,
    form: Option<&'a HTMLFormElement>,
    root: &'a Node,
) -> impl Iterator<Item = DomRoot<HTMLInputElement>> + 'a {
    root.traverse_preorder(ShadowIncluding::No)
        .filter_map(DomRoot::downcast::<HTMLInputElement>)
        .filter(move |r| element.is_some_and(|element| &**r == element) || in_same_group(r, form, group, None))
}

pub(crate) fn radio_group_iter_unrooted<'a, 'no_gc>(
    no_gc: &'no_gc NoGC,
    element: Option<&'a HTMLInputElement>,
    group: Option<&'a Atom>,
    form: Option<&'a HTMLFormElement>,
    root: &'a Node,
) -> impl Iterator<Item = UnrootedDom<'no_gc, HTMLInputElement>> + 'a
where
    'no_gc: 'a,
{
    root.traverse_preorder_unrooted(no_gc, ShadowIncluding::No)
        .filter_map(UnrootedDom::downcast::<HTMLInputElement>)
        .filter(move |current_element| {
            element.is_some_and(|element| **current_element == Dom::from_ref(element)) ||
                in_same_group(current_element, form, group, None)
        })
}

pub(crate) fn broadcast_radio_checked(
    cx: &mut JSContext,
    broadcaster: &HTMLInputElement,
    group: Option<&Atom>,
) {
    let root = broadcaster
        .upcast::<Node>()
        .GetRootNode(&GetRootNodeOptions::empty());
    let form = broadcaster.form_owner();
    for radio in radio_group_iter(Some(broadcaster), group, form.as_deref(), &root) {
        if broadcaster != &*radio && radio.Checked() {
            radio.SetChecked(cx, false);
        }

        // The radio button triggering the broadcast is checked, so the group is not indeterminate
        radio
            .upcast::<Element>()
            .set_state(cx.no_gc(), ElementState::INDETERMINATE, false);
    }
}

/// <https://html.spec.whatwg.org/multipage/#radio-button-group>
///
/// In cases where only nodes under the same root are considered, the check of the tree root
/// condition can be checked by passing in `None` as the tree root.
pub(crate) fn in_same_group(
    other: &HTMLInputElement,
    owner: Option<&HTMLFormElement>,
    group: Option<&Atom>,
    tree_root: Option<&Node>,
) -> bool {
    if group.is_none() {
        // Radio input elements with a missing or empty name are alone in their own group.
        return false;
    }

    if !matches!(*other.input_type(), InputType::Radio(_)) ||
        other.form_owner().as_deref() != owner ||
        other.radio_group_name().as_ref() != group
    {
        return false;
    }

    match tree_root {
        Some(tree_root) => {
            let other_root = other
                .upcast::<Node>()
                .GetRootNode(&GetRootNodeOptions::empty());
            tree_root == &*other_root
        },
        None => {
            // Skip check if the tree root isn't provided.
            true
        },
    }
}
