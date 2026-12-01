/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::rc::Rc;

use dom_struct::dom_struct;
use html5ever::{LocalName, Prefix};
use js::rust::HandleObject;

use crate::dom::bindings::codegen::Bindings::HTMLHeadingElementBinding::HTMLHeadingElementMethods;
use crate::dom::bindings::root::DomRoot;
use crate::dom::bindings::str::DOMString;
use crate::dom::document::Document;
use crate::dom::html::htmlelement::HTMLElement;
use crate::dom::node::Node;

#[derive(JSTraceable, MallocSizeOf)]
pub(crate) enum HeadingLevel {
    Heading1,
    Heading2,
    Heading3,
    Heading4,
    Heading5,
    Heading6,
}

#[dom_struct]
pub(crate) struct HTMLHeadingElement {
    htmlelement: HTMLElement,
    level: HeadingLevel,
}

impl HTMLHeadingElement {
    fn new_inherited(
        local_name: LocalName,
        prefix: Option<Prefix>,
        document: &Document,
        level: HeadingLevel,
    ) -> HTMLHeadingElement {
        HTMLHeadingElement {
            htmlelement: HTMLElement::new_inherited(local_name, prefix, document),
            level,
        }
    }

    pub(crate) fn new(
        cx: &mut js::context::JSContext,
        local_name: LocalName,
        prefix: Option<Prefix>,
        document: &Document,
        proto: Option<HandleObject>,
        level: HeadingLevel,
    ) -> DomRoot<HTMLHeadingElement> {
        Node::reflect_weak_referenceable_node_with_proto(
            cx,
            Rc::new(HTMLHeadingElement::new_inherited(
                local_name, prefix, document, level,
            )),
            document,
            proto,
        )
    }
}

impl HTMLHeadingElementMethods<crate::DomTypeHolder> for HTMLHeadingElement {
    // https://html.spec.whatwg.org/multipage/#dom-hx-align
    make_getter!(Align, "align");

    // https://html.spec.whatwg.org/multipage/#dom-hx-align
    make_setter!(SetAlign, "align");
}
