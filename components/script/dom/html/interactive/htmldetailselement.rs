/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::cell::Ref;
use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::rc::Rc;

use dom_struct::dom_struct;
use html5ever::{LocalName, Prefix, local_name};
use js::context::JSContext;
use js::rust::HandleObject;
use script_bindings::cell::DomRefCell;
use script_bindings::domstring::{DOMString, TracedDOMString};
use style::selector_parser::PseudoElement;

use crate::dom::bindings::codegen::Bindings::HTMLDetailsElementBinding::HTMLDetailsElementMethods;
use crate::dom::bindings::codegen::Bindings::HTMLSlotElementBinding::HTMLSlotElement_Binding::HTMLSlotElementMethods;
use crate::dom::bindings::codegen::Bindings::NodeBinding::Node_Binding::NodeMethods;
use crate::dom::bindings::codegen::UnionTypes::ElementOrText;
use crate::dom::bindings::inheritance::Castable;
use crate::dom::bindings::refcounted::Trusted;
use crate::dom::bindings::reflector::DomGlobal;
use crate::dom::bindings::root::{Dom, DomRoot, UnrootedDom};
use crate::dom::document::Document;
use crate::dom::element::attributes::storage::AttrRef;
use crate::dom::element::{AttributeMutation, Element};
use crate::dom::event::{Event, EventBubbles, EventCancelable};
use crate::dom::eventtarget::EventTarget;
use crate::dom::html::htmlelement::HTMLElement;
use crate::dom::html::htmlslotelement::HTMLSlotElement;
use crate::dom::iterators::ShadowIncluding;
use crate::dom::node::virtualmethods::VirtualMethods;
use crate::dom::node::{
    BindContext, ChildrenMutation, IsShadowTree, Node, NodeDamage, NodeTraits, UnbindContext,
};
use crate::dom::shadowroot::ShadowRoot;
use crate::dom::shadowroot::ua_shadowroot::{CreateUAShadowRootForSelf, UAShadowRoot};
use crate::dom::text::Text;
use crate::dom::toggleevent::{ToggleEvent, ToggleTaskId, ToggleTaskTracker};

/// The summary that should be presented if no `<summary>` element is present
static DEFAULT_SUMMARY: &str = "Details";

/// Holds handles to all slots in the UA shadow tree
///
/// The composition of the tree is described in
/// <https://html.spec.whatwg.org/multipage/#the-details-and-summary-elements>
#[derive(Clone, JSTraceable, MallocSizeOf)]
#[cfg_attr(crown, crown::unrooted_must_root_lint::must_root)]
struct ShadowTree {
    summary: Dom<HTMLSlotElement>,
    details_content: Dom<HTMLSlotElement>,
    /// The summary that is displayed if no other summary exists
    implicit_summary: Dom<HTMLElement>,
}

impl UAShadowRoot<ShadowTree> for HTMLDetailsElement {
    fn store_for_shadow_tree(&self, cx: &mut JSContext, shadow_root: DomRoot<ShadowRoot>) {
        let root = shadow_root.upcast::<Node>();

        let summary = self.create_element_in_ua_shadowroot(cx, local_name!("slot"));
        let summary = DomRoot::downcast::<HTMLSlotElement>(summary).unwrap();
        root.AppendChild(cx, summary.upcast::<Node>()).unwrap();

        let fallback_summary = self.create_element_in_ua_shadowroot(cx, local_name!("summary"));
        let fallback_summary = DomRoot::downcast::<HTMLElement>(fallback_summary).unwrap();
        fallback_summary
            .upcast::<Node>()
            .set_text_content_for_element(cx, Some(DOMString::from_static(DEFAULT_SUMMARY)));
        summary
            .upcast::<Node>()
            .AppendChild(cx, fallback_summary.upcast::<Node>())
            .unwrap();

        let details_content = self.create_element_in_ua_shadowroot(cx, local_name!("slot"));
        let details_content = DomRoot::downcast::<HTMLSlotElement>(details_content).unwrap();
        root.AppendChild(cx, details_content.upcast::<Node>())
            .unwrap();
        details_content
            .upcast::<Node>()
            .set_implemented_pseudo_element(PseudoElement::DetailsContent);

        let _ = self
            .shadow_tree
            .safe_borrow_mut(cx.no_gc())
            .insert(ShadowTree {
                summary: summary.as_traced(),
                details_content: details_content.as_traced(),
                implicit_summary: fallback_summary.as_traced(),
            });
    }

    fn borrow_for_shadow_tree(&self) -> Ref<'_, Option<ShadowTree>> {
        self.shadow_tree.borrow()
    }
}

#[dom_struct]
pub(crate) struct HTMLDetailsElement {
    htmlelement: HTMLElement,
    /// <https://html.spec.whatwg.org/multipage/#details-toggle-task-tracker>
    toggle_task_tracker: DomRefCell<Option<ToggleTaskTracker>>,

    /// Represents the UA widget for the details element
    shadow_tree: DomRefCell<Option<ShadowTree>>,
}

/// Tracks all [details name groups](https://html.spec.whatwg.org/multipage/#details-name-group)
/// within a tree.
#[derive(Clone, Default, JSTraceable, MallocSizeOf)]
#[cfg_attr(crown, crown::unrooted_must_root_lint::must_root)]
pub(crate) struct DetailsNameGroups {
    /// Map from `name` attribute to a list of details elements.
    pub(crate) groups: HashMap<TracedDOMString, Vec<Dom<HTMLDetailsElement>>>,
}

/// Describes how to proceed in case two details elements in the same
/// [details name groups](https://html.spec.whatwg.org/multipage/#details-name-group) are
/// open at the same time
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ExclusivityConflictResolution {
    CloseThisElement,
    CloseExistingOpenElement,
}

impl DetailsNameGroups {
    fn register_details_element(&mut self, details_element: &HTMLDetailsElement) {
        let name = details_element.Name();
        if name.is_empty() {
            return;
        }

        debug!("Registering details element with name={name:?}");
        let details_elements_with_the_same_name = self.groups.entry(name.traced()).or_default();

        // The spec tells us to keep the list in tree order, but that's not actually necessary.
        details_elements_with_the_same_name.push(Dom::from_ref(details_element));
    }

    fn unregister_details_element(
        &mut self,
        name: DOMString,
        details_element: &HTMLDetailsElement,
    ) {
        if name.is_empty() {
            return;
        }

        debug!("Unregistering details element with name={name:?}");
        let Entry::Occupied(mut entry) = self.groups.entry(name.traced()) else {
            panic!("details element is not registered");
        };
        entry
            .get_mut()
            .retain(|group_member| details_element != &**group_member);
    }

    /// Returns an iterator over all members with the given name, except for `details`.
    fn group_members_for(
        &self,
        name: &DOMString,
        details: &HTMLDetailsElement,
    ) -> impl Iterator<Item = DomRoot<HTMLDetailsElement>> {
        self.groups
            .get(name)
            .map(|members| members.iter())
            .expect("No details element with the given name was registered for the tree")
            .filter(move |member| **member != details)
            .map(|member| member.as_rooted())
    }
}

impl HTMLDetailsElement {
    fn new_inherited(
        local_name: LocalName,
        prefix: Option<Prefix>,
        document: &Document,
    ) -> HTMLDetailsElement {
        HTMLDetailsElement {
            htmlelement: HTMLElement::new_inherited(local_name, prefix, document),
            toggle_task_tracker: Default::default(),
            shadow_tree: Default::default(),
        }
    }

    pub(crate) fn new(
        cx: &mut js::context::JSContext,
        local_name: LocalName,
        prefix: Option<Prefix>,
        document: &Document,
        proto: Option<HandleObject>,
    ) -> DomRoot<HTMLDetailsElement> {
        Node::reflect_weak_referenceable_node_with_proto(
            cx,
            Rc::new(HTMLDetailsElement::new_inherited(
                local_name, prefix, document,
            )),
            document,
            proto,
        )
    }

    pub(crate) fn toggle(&self, cx: &mut JSContext) {
        self.SetOpen(cx, !self.Open());
    }

    pub(crate) fn find_corresponding_summary_element(&self) -> Option<DomRoot<HTMLElement>> {
        self.upcast::<Node>()
            .children()
            .filter_map(DomRoot::downcast::<HTMLElement>)
            .find(|html_element| {
                html_element.upcast::<Element>().local_name() == &local_name!("summary")
            })
    }

    fn update_shadow_tree_contents(&self, cx: &mut JSContext) {
        let shadow_tree = self.shadow_tree(cx);

        let summary = self.find_corresponding_summary_element();
        if let Some(summary) = summary.as_ref() {
            shadow_tree.summary.Assign(
                cx,
                vec![ElementOrText::Element(DomRoot::upcast(summary.clone()))],
            );
        }

        let mut slottable_children = vec![];
        for child in self.upcast::<Node>().children() {
            if let Some(element) = child.downcast::<Element>() {
                if summary
                    .as_ref()
                    .is_some_and(|summary| summary.upcast::<Element>() == element)
                {
                    continue;
                }

                slottable_children.push(ElementOrText::Element(DomRoot::from_ref(element)));
            }

            if let Some(text) = child.downcast::<Text>() {
                slottable_children.push(ElementOrText::Text(DomRoot::from_ref(text)));
            }
        }
        shadow_tree.details_content.Assign(cx, slottable_children);
    }

    fn update_shadow_tree_styles(&self, cx: &mut JSContext) {
        let shadow_tree = self.shadow_tree(cx);

        // Manually update the list item style of the implicit summary element.
        // Unlike the other summaries, this summary is in the shadow tree and
        // can't be styled with UA sheets
        let implicit_summary_list_item_style = if self.Open() {
            "disclosure-open"
        } else {
            "disclosure-closed"
        };
        let implicit_summary_style = format!(
            "display: list-item;
            counter-increment: list-item 0;
            list-style: {implicit_summary_list_item_style} inside;"
        );
        shadow_tree
            .implicit_summary
            .upcast::<Element>()
            .set_string_attribute(cx, &local_name!("style"), implicit_summary_style.into());
    }

    /// <https://html.spec.whatwg.org/multipage/#ensure-details-exclusivity-by-closing-the-given-element-if-needed>
    /// <https://html.spec.whatwg.org/multipage/#ensure-details-exclusivity-by-closing-other-elements-if-needed>
    fn ensure_details_exclusivity(
        &self,
        cx: &mut js::context::JSContext,
        conflict_resolution_behaviour: ExclusivityConflictResolution,
    ) {
        // NOTE: This method implements two spec algorithms that are very similar to each other, distinguished by the
        // `conflict_resolution_behaviour` argument. Steps that are different between the two are annotated with two
        // spec comments.

        // Step 1. Assert: element has an open attribute.
        // Step 1. If element does not have an open attribute, then return.
        if !self.Open() {
            if conflict_resolution_behaviour ==
                ExclusivityConflictResolution::CloseExistingOpenElement
            {
                unreachable!()
            } else {
                return;
            }
        }

        // Step 2. If element does not have a name attribute, or its name attribute
        // is the empty string, then return.
        let name = self.Name();
        if name.is_empty() {
            return;
        }

        // Step 3. Let groupMembers be a list of elements, containing all elements in element's
        // details name group except for element, in tree order.
        // Step 4. For each element otherElement of groupMembers:
        //     Step 4.1 If the open attribute is set on otherElement, then:

        // NOTE: We implement an optimization that allows us to easily find details group members when the
        // root of the tree is a document or shadow root, which is why this looks a bit more complicated.
        let other_open_member = if let Some(shadow_root) = self.containing_shadow_root() {
            shadow_root
                .details_name_groups(cx.no_gc())
                .group_members_for(&name, self)
                .find(|group_member| group_member.Open())
        } else if self.upcast::<Node>().is_in_a_document_tree() {
            self.owner_document()
                .details_name_groups(cx.no_gc())
                .group_members_for(&name, self)
                .find(|group_member| group_member.Open())
        } else {
            // This is the slow case, which is hopefully not too common.
            self.upcast::<Node>()
                .root_node_unrooted(cx.no_gc())
                .traverse_preorder_unrooted(cx.no_gc(), ShadowIncluding::No)
                .flat_map(UnrootedDom::downcast::<HTMLDetailsElement>)
                .filter(|details_element| {
                    details_element
                        .upcast::<Element>()
                        .get_attribute_string_ref(&local_name!("name"))
                        .is_some_and(|attr_name| name == attr_name.value().as_ref())
                })
                .filter(|group_member| **group_member != self)
                .find(|group_member| group_member.Open())
                .map(|group_member| group_member.as_rooted())
        };

        if let Some(other_open_member) = other_open_member {
            // Step 4.1.1 Assert: otherElement is the only element in groupMembers that has the open attribute set.
            // Step 4.1.2 Remove the open attribute on otherElement.
            // Step 4.1.3 Break.
            //
            // Step 4.1.1 Remove the open attribute on element.
            // Step 4.1.2 Break.
            // NOTE: We don't bother to assert here and don't need to "break" since we're not in a loop.
            match conflict_resolution_behaviour {
                ExclusivityConflictResolution::CloseThisElement => self.SetOpen(cx, false),
                ExclusivityConflictResolution::CloseExistingOpenElement => {
                    other_open_member.SetOpen(cx, false)
                },
            }
        }
    }

    /// <https://html.spec.whatwg.org/multipage/#queue-a-details-toggle-event-task>
    fn queue_details_toggle_event_task(
        &self,
        cx: &mut JSContext,
        old_state: &'static str,
        new_state: &'static str,
    ) {
        let old_state = {
            let mut old_state = old_state;

            // Step 1. If element's details toggle task tracker is not null, then:
            let mut tracker = self.toggle_task_tracker.safe_borrow_mut(cx.no_gc());
            if let Some(existing_tracker) = tracker.as_ref() {
                // Step 1.1. Set oldState to element's details toggle task tracker's old state.
                old_state = existing_tracker.old_state;

                // Step 1.2. Remove element's details toggle task tracker's task from its task queue.
                // Step 1.3. Set element's details toggle task tracker to null.
                //
                // We only run a toggle task when the task tracker holds the id. That means we
                // effectively remove the task from the queue by clearing the task tracker.
                *tracker = None;
            }

            old_state
        };

        // Step 2. Queue an element task given the DOM manipulation task source and element to run
        // the following steps:
        let task = ToggleTaskId::next();
        let this = Trusted::new(self);
        self.owner_global()
            .task_manager()
            .dom_manipulation_task_source()
            .queue(task!(details_notification_task_steps: move |cx| {
                let this = this.root();

                {
                    // Check if task has been removed from the queue.
                    let mut tracker = this.toggle_task_tracker.safe_borrow_mut(cx.no_gc());
                    if !tracker.as_ref().is_some_and(|tracker| tracker.can_task_run(task)) {
                        return;
                    }

                    // Step 2.2. Set element's details toggle task tracker to null.
                    //
                    // We need to clear the toggle task tracker before step 2.1, as the event handler
                    // might queue a new toggle event task, that would then be removed right away
                    // after the event got handled.
                    *tracker = None;
                }

                // Step 2.1. Fire an event named toggle at element, using ToggleEvent, with the
                // oldState attribute initialized to oldState and the newState attribute
                // initialized to newState.
                let event = ToggleEvent::new(
                    cx,
                    this.global().as_window(),
                    atom!("toggle"),
                    EventBubbles::DoesNotBubble,
                    EventCancelable::NotCancelable,
                    DOMString::from_static(old_state),
                    DOMString::from_static(new_state),
                    None,
                );
                event.upcast::<Event>().fire(cx, this.upcast::<EventTarget>());
            }));

        // Step 3. Set element's details toggle task tracker to a struct with task set to the
        // just-queued task and old state set to oldState.
        *self.toggle_task_tracker.borrow_mut() = Some(ToggleTaskTracker { task, old_state });
    }
}

impl HTMLDetailsElementMethods<crate::DomTypeHolder> for HTMLDetailsElement {
    // https://html.spec.whatwg.org/multipage/#dom-details-name
    make_getter!(Name, "name");

    // https://html.spec.whatwg.org/multipage/#dom-details-name
    make_atomic_setter!(SetName, "name");

    // https://html.spec.whatwg.org/multipage/#dom-details-open
    make_bool_getter!(Open, "open");

    // https://html.spec.whatwg.org/multipage/#dom-details-open
    make_bool_setter!(SetOpen, "open");
}

impl VirtualMethods for HTMLDetailsElement {
    fn super_type(&self) -> Option<&dyn VirtualMethods> {
        Some(self.upcast::<HTMLElement>() as &dyn VirtualMethods)
    }

    /// <https://html.spec.whatwg.org/multipage/#the-details-element:html-element-attribute-change-steps>
    fn attribute_mutated(
        &self,
        cx: &mut js::context::JSContext,
        attr: AttrRef<'_>,
        mutation: AttributeMutation,
    ) {
        self.super_type()
            .unwrap()
            .attribute_mutated(cx, attr, mutation);

        // Step 1. If localName is name, then ensure details exclusivity by closing the given element
        // if needed given element.
        if attr.local_name() == &local_name!("name") {
            let old_name = mutation.old_value(attr).map(|value| value.into());

            if let Some(shadow_root) = self.containing_shadow_root() {
                if let Some(old_name) = old_name {
                    shadow_root
                        .details_name_groups(cx.no_gc())
                        .unregister_details_element(old_name, self);
                }
                if matches!(mutation, AttributeMutation::Set(_)) {
                    shadow_root
                        .details_name_groups(cx.no_gc())
                        .register_details_element(self);
                }
            } else if self.upcast::<Node>().is_in_a_document_tree() {
                let document = self.owner_document();
                if let Some(old_name) = old_name {
                    document
                        .details_name_groups(cx.no_gc())
                        .unregister_details_element(old_name, self);
                }
                if matches!(mutation, AttributeMutation::Set(_)) {
                    document
                        .details_name_groups(cx.no_gc())
                        .register_details_element(self);
                }
            }

            self.ensure_details_exclusivity(cx, ExclusivityConflictResolution::CloseThisElement);
        }

        // Step 2. If localName is not open, then return.
        if attr.local_name() != &local_name!("open") {
            return;
        }

        self.update_shadow_tree_styles(cx);
        self.upcast::<Node>().dirty(cx.no_gc(), NodeDamage::Other);

        // Step 3. If one of oldValue or value is null and the other is not null, then run the
        // following details notification task steps:
        if matches!(
            mutation,
            AttributeMutation::Set(None) | AttributeMutation::Removed
        ) {
            // Step 3.1. If oldValue is null, then queue a details toggle event task given element,
            // "closed", and "open".
            if matches!(mutation, AttributeMutation::Set(_)) {
                self.queue_details_toggle_event_task(cx, "closed", "open");
            }
            // Step 3.2. Otherwise, queue a details toggle event task given element, "open", and "closed".
            else {
                self.queue_details_toggle_event_task(cx, "open", "closed");
            }
        }

        // Step 4. If oldValue is null and value is not null, then ensure details exclusivity by
        // closing other elements if needed given element.
        if matches!(mutation, AttributeMutation::Set(None)) {
            self.ensure_details_exclusivity(
                cx,
                ExclusivityConflictResolution::CloseExistingOpenElement,
            );
        }

        self.upcast::<Element>()
            .set_open_state(cx.no_gc(), self.Open());
    }

    fn children_changed(&self, cx: &mut JSContext, mutation: &ChildrenMutation) {
        self.super_type().unwrap().children_changed(cx, mutation);

        // A text change does not change which children go into which slot.
        if !matches!(mutation, ChildrenMutation::ChangeText) {
            self.update_shadow_tree_contents(cx);
        }
    }

    /// <https://html.spec.whatwg.org/multipage/#the-details-element:html-element-insertion-steps>
    fn bind_to_tree(&self, cx: &mut JSContext, context: &BindContext) {
        self.super_type().unwrap().bind_to_tree(cx, context);

        self.update_shadow_tree_contents(cx);
        self.update_shadow_tree_styles(cx);

        if context.tree_is_in_a_document_tree {
            // If this is true then we can't have been in a document tree previously, so
            // we register ourselves.
            self.owner_document()
                .details_name_groups(cx.no_gc())
                .register_details_element(self);
        }

        let was_already_in_shadow_tree = context.is_shadow_tree == IsShadowTree::Yes;
        if !was_already_in_shadow_tree && let Some(shadow_root) = self.containing_shadow_root() {
            shadow_root
                .details_name_groups(cx.no_gc())
                .register_details_element(self);
        }

        // Step 1. Ensure details exclusivity by closing the given element if needed given insertedNode.
        self.ensure_details_exclusivity(cx, ExclusivityConflictResolution::CloseThisElement);
    }

    fn unbind_from_tree(&self, cx: &mut js::context::JSContext, context: &UnbindContext) {
        self.super_type().unwrap().unbind_from_tree(cx, context);

        if context.tree_is_in_a_document_tree && !self.upcast::<Node>().is_in_a_document_tree() {
            self.owner_document()
                .details_name_groups(cx.no_gc())
                .unregister_details_element(self.Name(), self);
        }

        if !self.upcast::<Node>().is_in_a_shadow_tree() &&
            let Some(old_shadow_root) = self.containing_shadow_root()
        {
            // If we used to be in a shadow root, but aren't anymore, then unregister this details
            // element.
            old_shadow_root
                .details_name_groups(cx.no_gc())
                .unregister_details_element(self.Name(), self);
        }
    }
}
