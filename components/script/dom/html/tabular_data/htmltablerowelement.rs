/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::rc::Rc;

use dom_struct::dom_struct;
use html5ever::{LocalName, Prefix, QualName, local_name, ns};
use js::context::{JSContext, NoGC};
use js::rust::HandleObject;
use style::attr::{AttrValue, LengthOrPercentageOrAuto};
use style::color::AbsoluteColor;

use crate::dom::bindings::codegen::Bindings::HTMLTableElementBinding::HTMLTableElementMethods;
use crate::dom::bindings::codegen::Bindings::HTMLTableRowElementBinding::HTMLTableRowElementMethods;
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
use crate::dom::html::htmltablecellelement::HTMLTableCellElement;
use crate::dom::html::htmltableelement::HTMLTableElement;
use crate::dom::html::htmltablesectionelement::HTMLTableSectionElement;
use crate::dom::node::virtualmethods::VirtualMethods;
use crate::dom::node::{Node, NodeTraits};

#[dom_struct]
pub(crate) struct HTMLTableRowElement {
    htmlelement: HTMLElement,
    cells: MutNullableDom<HTMLCollection>,
}

impl HTMLTableRowElement {
    fn new_inherited(
        local_name: LocalName,
        prefix: Option<Prefix>,
        document: &Document,
    ) -> HTMLTableRowElement {
        HTMLTableRowElement {
            htmlelement: HTMLElement::new_inherited(local_name, prefix, document),
            cells: Default::default(),
        }
    }

    pub(crate) fn new(
        cx: &mut js::context::JSContext,
        local_name: LocalName,
        prefix: Option<Prefix>,
        document: &Document,
        proto: Option<HandleObject>,
    ) -> DomRoot<HTMLTableRowElement> {
        let n = Node::reflect_weak_referenceable_node_with_proto(
            cx,
            Rc::new(HTMLTableRowElement::new_inherited(
                local_name, prefix, document,
            )),
            document,
            proto,
        );

        n.upcast::<Node>().set_weird_parser_insertion_mode();
        n
    }

    /// Determine the index for this `HTMLTableRowElement` within the given
    /// `HTMLCollection`. Returns `-1` if not found within collection.
    fn row_index(&self, no_gc: &NoGC, collection: &HTMLCollection) -> i32 {
        collection
            .elements_iter(no_gc)
            .position(|elem| (&elem as &Element) == self.upcast())
            .map_or(-1, |i| i as i32)
    }
}

impl HTMLTableRowElementMethods<crate::DomTypeHolder> for HTMLTableRowElement {
    // https://html.spec.whatwg.org/multipage/obsolete.html#dom-tr-bgcolor
    make_getter!(BgColor, "bgcolor");

    // https://html.spec.whatwg.org/multipage/obsolete.html#dom-tr-bgcolor
    make_legacy_color_setter!(SetBgColor, "bgcolor");

    // <https://html.spec.whatwg.org/multipage/obsolete.html#dom-tr-align>
    make_getter!(Align, "align");

    // <https://html.spec.whatwg.org/multipage/obsolete.html#dom-tr-align>
    make_setter!(SetAlign, "align");

    // <https://html.spec.whatwg.org/multipage/obsolete.html#dom-tr-ch>
    make_getter!(Ch, "char");

    // <https://html.spec.whatwg.org/multipage/obsolete.html#dom-tr-ch>
    make_setter!(SetCh, "char");

    // <https://html.spec.whatwg.org/multipage/obsolete.html#dom-tr-choff>
    make_getter!(ChOff, "charoff");

    // <https://html.spec.whatwg.org/multipage/obsolete.html#dom-tr-choff>
    make_setter!(SetChOff, "charoff");

    // <https://html.spec.whatwg.org/multipage/obsolete.html#dom-tr-valign>
    make_getter!(VAlign, "valign");

    // <https://html.spec.whatwg.org/multipage/obsolete.html#dom-tr-valign>
    make_setter!(SetVAlign, "valign");

    /// <https://html.spec.whatwg.org/multipage/#dom-tr-cells>
    fn Cells(&self, cx: &mut JSContext) -> DomRoot<HTMLCollection> {
        self.cells.or_init(|| {
            HTMLCollection::new_with_filter_fn(
                cx,
                &self.owner_window(),
                self.upcast(),
                |element, root| {
                    (element.is::<HTMLTableCellElement>()) &&
                        element.upcast::<Node>().GetParentNode().as_deref() == Some(root)
                },
            )
        })
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-tr-insertcell>
    fn InsertCell(&self, cx: &mut JSContext, index: i32) -> Fallible<DomRoot<HTMLElement>> {
        let node = self.upcast::<Node>();
        node.insert_cell_or_row(
            cx,
            index,
            |cx| self.Cells(cx),
            |cx| {
                let cell = Element::create(
                    cx,
                    QualName::new(None, ns!(html), local_name!("td")),
                    None,
                    &node.owner_doc(),
                    ElementCreator::ScriptCreated,
                    CustomElementCreationMode::Asynchronous,
                    None,
                );
                DomRoot::downcast::<HTMLTableCellElement>(cell).unwrap()
            },
        )
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-tr-deletecell>
    fn DeleteCell(&self, cx: &mut JSContext, index: i32) -> ErrorResult {
        let node = self.upcast::<Node>();
        node.delete_cell_or_row(
            cx,
            index,
            |cx| self.Cells(cx),
            |n| n.is::<HTMLTableCellElement>(),
        )
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-tr-rowindex>
    fn RowIndex(&self, cx: &mut JSContext) -> i32 {
        let parent = match self.upcast::<Node>().GetParentNode() {
            Some(parent) => parent,
            None => return -1,
        };
        if let Some(table) = parent.downcast::<HTMLTableElement>() {
            let rows = table.Rows(cx);
            return self.row_index(cx.no_gc(), &rows);
        }
        if !parent.is::<HTMLTableSectionElement>() {
            return -1;
        }
        let grandparent = match parent.upcast::<Node>().GetParentNode() {
            Some(parent) => parent,
            None => return -1,
        };
        grandparent
            .downcast::<HTMLTableElement>()
            .map_or(-1, |table| {
                let rows = table.Rows(cx);
                self.row_index(cx.no_gc(), &rows)
            })
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-tr-sectionrowindex>
    fn SectionRowIndex(&self, cx: &mut JSContext) -> i32 {
        let parent = match self.upcast::<Node>().GetParentNode() {
            Some(parent) => parent,
            None => return -1,
        };
        let collection = if let Some(table) = parent.downcast::<HTMLTableElement>() {
            table.Rows(cx)
        } else if let Some(table_section) = parent.downcast::<HTMLTableSectionElement>() {
            table_section.Rows(cx)
        } else {
            return -1;
        };
        self.row_index(cx.no_gc(), &collection)
    }
}

impl LayoutDom<'_, HTMLTableRowElement> {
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

impl VirtualMethods for HTMLTableRowElement {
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
