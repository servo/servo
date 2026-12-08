/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::rc::Rc;

use dom_struct::dom_struct;
use html5ever::{LocalName, Prefix, QualName, local_name, ns};
use js::context::JSContext;
use js::rust::HandleObject;
use style::attr::{AttrValue, LengthOrPercentageOrAuto};
use style::color::AbsoluteColor;

use crate::dom::bindings::codegen::Bindings::HTMLTableSectionElementBinding::HTMLTableSectionElementMethods;
use crate::dom::bindings::codegen::Bindings::NodeBinding::NodeMethods;
use crate::dom::bindings::error::{ErrorResult, Fallible};
use crate::dom::bindings::inheritance::Castable;
use crate::dom::bindings::root::{DomRoot, LayoutDom, MutNullableDom};
use crate::dom::bindings::str::DOMString;
use crate::dom::document::Document;
use crate::dom::element::attributes::storage::AttrRef;
use crate::dom::element::{CustomElementCreationMode, Element, ElementCreator};
use crate::dom::html::htmlcollection::HTMLCollection;
use crate::dom::html::htmlelement::HTMLElement;
use crate::dom::html::htmltablerowelement::HTMLTableRowElement;
use crate::dom::node::virtualmethods::VirtualMethods;
use crate::dom::node::{Node, NodeTraits};

#[dom_struct]
pub(crate) struct HTMLTableSectionElement {
    htmlelement: HTMLElement,
    rows: MutNullableDom<HTMLCollection>,
}

impl HTMLTableSectionElement {
    fn new_inherited(
        local_name: LocalName,
        prefix: Option<Prefix>,
        document: &Document,
    ) -> HTMLTableSectionElement {
        HTMLTableSectionElement {
            htmlelement: HTMLElement::new_inherited(local_name, prefix, document),
            rows: Default::default(),
        }
    }

    pub(crate) fn new(
        cx: &mut js::context::JSContext,
        local_name: LocalName,
        prefix: Option<Prefix>,
        document: &Document,
        proto: Option<HandleObject>,
    ) -> DomRoot<HTMLTableSectionElement> {
        let n = Node::reflect_weak_referenceable_node_with_proto(
            cx,
            Rc::new(HTMLTableSectionElement::new_inherited(
                local_name, prefix, document,
            )),
            document,
            proto,
        );

        n.upcast::<Node>().set_weird_parser_insertion_mode();
        n
    }
}

impl HTMLTableSectionElementMethods<crate::DomTypeHolder> for HTMLTableSectionElement {
    /// <https://html.spec.whatwg.org/multipage/#dom-tbody-rows>
    fn Rows(&self, cx: &mut JSContext) -> DomRoot<HTMLCollection> {
        self.rows.or_init(|| {
            HTMLCollection::new_with_filter_fn(
                cx,
                &self.owner_window(),
                self.upcast(),
                |element, root| {
                    element.is::<HTMLTableRowElement>() &&
                        element.upcast::<Node>().GetParentNode().as_deref() == Some(root)
                },
            )
        })
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-tbody-insertrow>
    fn InsertRow(&self, cx: &mut JSContext, index: i32) -> Fallible<DomRoot<HTMLElement>> {
        let node = self.upcast::<Node>();
        node.insert_cell_or_row(
            cx,
            index,
            |cx| self.Rows(cx),
            |cx| {
                let row = Element::create(
                    cx,
                    QualName::new(None, ns!(html), local_name!("tr")),
                    None,
                    &node.owner_doc(),
                    ElementCreator::ScriptCreated,
                    CustomElementCreationMode::Asynchronous,
                    None,
                );
                DomRoot::downcast::<HTMLTableRowElement>(row).unwrap()
            },
        )
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-tbody-deleterow>
    fn DeleteRow(&self, cx: &mut JSContext, index: i32) -> ErrorResult {
        let node = self.upcast::<Node>();
        node.delete_cell_or_row(
            cx,
            index,
            |cx| self.Rows(cx),
            |n| n.is::<HTMLTableRowElement>(),
        )
    }

    // <https://html.spec.whatwg.org/multipage/#dom-tbody-align>
    make_getter!(Align, "align");

    // <https://html.spec.whatwg.org/multipage/#dom-tbody-align>
    make_setter!(SetAlign, "align");

    // <https://html.spec.whatwg.org/multipage/#dom-tbody-ch>
    make_getter!(Ch, "char");

    // <https://html.spec.whatwg.org/multipage/#dom-tbody-ch>
    make_setter!(SetCh, "char");

    // <https://html.spec.whatwg.org/multipage/#dom-tbody-choff>
    make_getter!(ChOff, "charoff");

    // <https://html.spec.whatwg.org/multipage/#dom-tbody-choff>
    make_setter!(SetChOff, "charoff");

    // <https://html.spec.whatwg.org/multipage/#dom-tbody-valign>
    make_getter!(VAlign, "valign");

    // <https://html.spec.whatwg.org/multipage/#dom-tbody-valign>
    make_setter!(SetVAlign, "valign");
}

impl LayoutDom<'_, HTMLTableSectionElement> {
    pub(crate) fn get_background_color(self) -> Option<AbsoluteColor> {
        self.upcast::<Element>()
            .get_attr_for_layout(&ns!(), &local_name!("bgcolor"))
            .and_then(AttrValue::as_color)
            .cloned()
    }

    pub(crate) fn height(self) -> LengthOrPercentageOrAuto {
        self.upcast::<Element>()
            .get_attr_for_layout(&ns!(), &local_name!("height"))
            .map(AttrValue::as_dimension)
            .cloned()
            .unwrap_or(LengthOrPercentageOrAuto::Auto)
    }
}

impl VirtualMethods for HTMLTableSectionElement {
    fn super_type(&self) -> Option<&dyn VirtualMethods> {
        Some(self.upcast::<HTMLElement>() as &dyn VirtualMethods)
    }

    fn attribute_affects_presentational_hints(&self, attr: AttrRef<'_>) -> bool {
        match attr.local_name() {
            &local_name!("height") => true,
            _ => self
                .super_type()
                .unwrap()
                .attribute_affects_presentational_hints(attr),
        }
    }

    fn parse_plain_attribute(&self, local_name: &LocalName, value: DOMString) -> AttrValue {
        match *local_name {
            local_name!("bgcolor") => AttrValue::from_legacy_color(value.into()),
            local_name!("height") => AttrValue::from_dimension(value.into()),
            _ => self
                .super_type()
                .unwrap()
                .parse_plain_attribute(local_name, value),
        }
    }
}
