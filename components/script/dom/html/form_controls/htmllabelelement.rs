/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::rc::Rc;

use dom_struct::dom_struct;
use html5ever::{LocalName, Prefix, local_name};
use js::context::NoGC;
use js::rust::HandleObject;
use style::attr::AttrValue;
use web_atoms::ns;

use crate::dom::activation::Activatable;
use crate::dom::bindings::codegen::Bindings::HTMLElementBinding::HTMLElementMethods;
use crate::dom::bindings::codegen::Bindings::HTMLLabelElementBinding::HTMLLabelElementMethods;
use crate::dom::bindings::codegen::Bindings::NodeBinding::{GetRootNodeOptions, NodeMethods};
use crate::dom::bindings::inheritance::Castable;
use crate::dom::bindings::root::DomRoot;
use crate::dom::bindings::str::DOMString;
use crate::dom::document::Document;
use crate::dom::document::documentfragment::DocumentFragment;
use crate::dom::element::attributes::storage::AttrRef;
use crate::dom::element::{AttributeMutation, Element};
use crate::dom::event::Event;
use crate::dom::eventtarget::EventTarget;
use crate::dom::html::htmlelement::HTMLElement;
use crate::dom::html::htmlformelement::{FormControlElementHelpers, HTMLFormElement};
use crate::dom::iterators::ShadowIncluding;
use crate::dom::node::Node;
use crate::dom::node::virtualmethods::VirtualMethods;
use crate::dom::shadowroot::ShadowRoot;

#[dom_struct]
pub(crate) struct HTMLLabelElement {
    htmlelement: HTMLElement,
}

impl HTMLLabelElement {
    fn new_inherited(
        local_name: LocalName,
        prefix: Option<Prefix>,
        document: &Document,
    ) -> HTMLLabelElement {
        HTMLLabelElement {
            htmlelement: HTMLElement::new_inherited(local_name, prefix, document),
        }
    }

    pub(crate) fn new(
        cx: &mut js::context::JSContext,
        local_name: LocalName,
        prefix: Option<Prefix>,
        document: &Document,
        proto: Option<HandleObject>,
    ) -> DomRoot<HTMLLabelElement> {
        Node::reflect_weak_referenceable_node_with_proto(
            cx,
            Rc::new(HTMLLabelElement::new_inherited(
                local_name, prefix, document,
            )),
            document,
            proto,
        )
    }
}

impl Activatable for HTMLLabelElement {
    fn as_element(&self) -> &Element {
        self.upcast::<Element>()
    }

    fn is_instance_activatable(&self) -> bool {
        true
    }

    // https://html.spec.whatwg.org/multipage/#the-label-element:activation_behaviour
    // Basically this is telling us that if activation bubbles up to the label
    // at all, we are free to do an implementation-dependent thing;
    // firing a click event is an example, and the precise details of that
    // click event (e.g. isTrusted) are not specified.
    fn activation_behavior(
        &self,
        cx: &mut js::context::JSContext,
        _event: &Event,
        _target: &EventTarget,
    ) {
        if let Some(e) = self.GetControl(cx.no_gc()) {
            e.Click(cx);
        }
    }
}

impl HTMLLabelElementMethods<crate::DomTypeHolder> for HTMLLabelElement {
    /// <https://html.spec.whatwg.org/multipage/#dom-label-form>
    fn GetForm(&self, no_gc: &NoGC) -> Option<DomRoot<HTMLFormElement>> {
        // > The form IDL attribute must run the following steps:
        // > 1. If the label element has no labeled control, then return null.
        // > 2. If the label element's labeled control is not a form-associated element, then
        // >    return null.
        // > 3. Return the label element's labeled control's form owner (which can still be
        // >    null).
        self.GetControl(no_gc)
            .map(DomRoot::upcast::<Element>)
            .and_then(|element| {
                element
                    .as_maybe_form_control()
                    .and_then(|control| control.form_owner())
            })
    }

    // https://html.spec.whatwg.org/multipage/#dom-label-htmlfor
    make_getter!(HtmlFor, "for");

    // https://html.spec.whatwg.org/multipage/#dom-label-htmlfor
    make_atomic_setter!(SetHtmlFor, "for");

    /// <https://html.spec.whatwg.org/multipage/#dom-label-control>
    fn GetControl(&self, no_gc: &NoGC) -> Option<DomRoot<HTMLElement>> {
        let Some(for_value) = self
            .upcast::<Element>()
            .attribute_str_ref(&ns!(), &local_name!("for"))
        else {
            return self.first_labelable_descendant();
        };

        let for_value = for_value.value();
        let for_value = for_value.as_atom();

        // "If the attribute is specified and there is an element in the tree
        // whose ID is equal to the value of the for attribute, and the first
        // such element in tree order is a labelable element, then that
        // element is the label element's labeled control."

        let root_node = self
            .upcast::<Node>()
            .GetRootNode(&GetRootNodeOptions::empty());
        let for_element = if let Some(shadow_root) = root_node.downcast::<ShadowRoot>() {
            shadow_root.upcast::<DocumentFragment>().id_map().get(
                no_gc,
                shadow_root.upcast::<Node>(),
                for_value,
            )
        } else if let Some(document) = root_node.downcast::<Document>() {
            document
                .id_map()
                .get(no_gc, document.upcast::<Node>(), for_value)
        } else {
            // If the node is detached from the tree, there's no id map to use, so just traverse the
            // tree until we find an ID match.
            root_node
                .traverse_preorder_unrooted(no_gc, ShadowIncluding::No)
                .find_map(|node| {
                    if let Some(element) = node.downcast::<Element>() &&
                        let Some(id) = element.get_id() &&
                        &id == for_value
                    {
                        Some(DomRoot::from_ref(element))
                    } else {
                        None
                    }
                })
        }?;

        // Only return the element matching `for` if it's labelable.
        if let Some(for_html_element) = for_element.downcast::<HTMLElement>() &&
            (*for_html_element).is_labelable_element()
        {
            return Some(DomRoot::from_ref(for_html_element));
        }
        None
    }
}

impl VirtualMethods for HTMLLabelElement {
    fn super_type(&self) -> Option<&dyn VirtualMethods> {
        Some(self.upcast::<HTMLElement>() as &dyn VirtualMethods)
    }

    fn parse_plain_attribute(&self, name: &LocalName, value: DOMString) -> AttrValue {
        match name {
            &local_name!("for") => AttrValue::from_atomic(value.into()),
            _ => self
                .super_type()
                .unwrap()
                .parse_plain_attribute(name, value),
        }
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
    }
}

impl HTMLLabelElement {
    pub(crate) fn first_labelable_descendant(&self) -> Option<DomRoot<HTMLElement>> {
        self.upcast::<Node>()
            .traverse_preorder(ShadowIncluding::No)
            .filter_map(DomRoot::downcast::<HTMLElement>)
            .find(|elem| elem.is_labelable_element())
    }
}
