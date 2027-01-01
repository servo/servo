/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use dom_struct::dom_struct;
use js::context::{JSContext, NoGC};
use script_bindings::codegen::GenericBindings::HTMLCollectionBinding::HTMLCollectionMethods;
use script_bindings::codegen::GenericUnionTypes;
use script_bindings::codegen::InheritTypes::{ElementTypeId, NodeTypeId};
use script_bindings::domstring::TracedDOMString;
use script_bindings::inheritance::Castable;
use script_bindings::reflector::{Reflector, reflect_dom_object};
use script_bindings::utils::get_array_index_from_str;
use stylo_atoms::Atom;

use crate::DomTypeHolder;
use crate::dom::bindings::codegen::Bindings::HTMLAllCollectionBinding::HTMLAllCollectionMethods;
use crate::dom::bindings::inheritance::HTMLElementTypeId;
use crate::dom::bindings::reflector::DomGlobal;
use crate::dom::bindings::root::{Dom, DomRoot};
use crate::dom::bindings::str::DOMString;
use crate::dom::html::htmlcollection::{CollectionFilter, HTMLCollection};
use crate::dom::{Element, GlobalScope, Node};

/// <https://html.spec.whatwg.org/multipage/#all-named-elements>
const ALL_NAMED_ELEMENTS: [HTMLElementTypeId; 14] = [
    HTMLElementTypeId::HTMLAnchorElement,
    HTMLElementTypeId::HTMLButtonElement,
    HTMLElementTypeId::HTMLEmbedElement,
    HTMLElementTypeId::HTMLFormElement,
    HTMLElementTypeId::HTMLFrameElement,
    HTMLElementTypeId::HTMLFrameSetElement,
    HTMLElementTypeId::HTMLIFrameElement,
    HTMLElementTypeId::HTMLImageElement,
    HTMLElementTypeId::HTMLInputElement,
    HTMLElementTypeId::HTMLMapElement,
    HTMLElementTypeId::HTMLMetaElement,
    HTMLElementTypeId::HTMLObjectElement,
    HTMLElementTypeId::HTMLSelectElement,
    HTMLElementTypeId::HTMLTextAreaElement,
];

#[dom_struct]
pub(crate) struct HTMLAllCollection {
    reflector: Reflector,
    inner: Dom<HTMLCollection>,
}

impl HTMLAllCollection {
    fn new_inherited(inner: &HTMLCollection) -> Self {
        Self {
            reflector: Reflector::new(),
            inner: Dom::from_ref(inner),
        }
    }

    pub(crate) fn new(
        cx: &mut JSContext,
        global: &GlobalScope,
        inner: &HTMLCollection,
    ) -> DomRoot<Self> {
        reflect_dom_object(cx, Box::new(Self::new_inherited(inner)), global)
    }
}

impl HTMLAllCollectionMethods<crate::DomTypeHolder> for HTMLAllCollection {
    /// <https://html.spec.whatwg.org/multipage/#dom-htmlallcollection-length>
    fn Length(&self, cx: &JSContext) -> u32 {
        self.inner.Length(cx)
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-htmlallcollection-nameditem>
    fn NamedItem(
        &self,
        cx: &mut JSContext,
        name: DOMString,
    ) -> Option<GenericUnionTypes::HTMLCollectionOrElement<crate::DomTypeHolder>> {
        if name.is_empty() {
            return None;
        }
        let name = Atom::from(name);

        #[derive(JSTraceable, MallocSizeOf)]
        struct NamedGetter {
            #[no_trace]
            name: Atom,
        }

        impl CollectionFilter for NamedGetter {
            fn filter(&self, elem: &Element, _root: &Node) -> bool {
                if elem.get_id().is_some_and(|i| i == self.name) {
                    return true;
                }

                let NodeTypeId::Element(ElementTypeId::HTMLElement(ty)) =
                    elem.upcast::<Node>().type_id()
                else {
                    return false;
                };
                ALL_NAMED_ELEMENTS.contains(&ty) && elem.get_name().is_some_and(|n| n == self.name)
            }
        }

        let getter = NamedGetter { name };
        let root = &*self.inner.root_node();
        let mut filter = self
            .inner
            .elements_iter(cx.no_gc())
            .filter(|element| getter.filter(element, root));
        let element = filter.next()?;
        if filter.next().is_none() {
            return Some(GenericUnionTypes::HTMLCollectionOrElement::Element(
                element.as_rooted(),
            ));
        }
        // since we borrowed cx for cx.no_gc(), to borrow cx again we have to drop the previous borrow
        drop(filter);

        let global = self.global();
        let window = global.as_window();
        Some(GenericUnionTypes::HTMLCollectionOrElement::HTMLCollection(
            HTMLCollection::create(cx, window, root, Box::new(getter)),
        ))
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-htmlallcollection-item>
    fn Item(
        &self,
        cx: &mut JSContext,
        name_or_index: Option<DOMString>,
    ) -> Option<GenericUnionTypes::HTMLCollectionOrElement<crate::DomTypeHolder>> {
        // Step 1. If nameOrIndex was not provided, return null.
        let name_or_index = name_or_index?;
        // Step 2. Return the result of getting the "all"-indexed or named element(s) from this,
        // given nameOrIndex.
        if let Some(index) = get_array_index_from_str(name_or_index.str().as_ref()) {
            return self
                .IndexedGetter(cx, index)
                .map(GenericUnionTypes::HTMLCollectionOrElement::Element);
        }

        let name = name_or_index;
        self.NamedItem(cx, name)
    }

    /// <https://html.spec.whatwg.org/multipage/#concept-get-all-indexed>
    fn IndexedGetter(&self, cx: &JSContext, index: u32) -> Option<DomRoot<Element>> {
        // > To get the "all"-indexed element from collection (an HTMLAllCollection) given
        // > index, return the indexth element in collection,
        // > or null if there is no such indexth element.
        self.inner.Item(cx, index)
    }

    /// <https://html.spec.whatwg.org/multipage/#htmlallcollection>
    fn SupportedPropertyNames(&self, no_gc: &NoGC) -> Vec<DOMString> {
        // just like in HTMLCollection, a plain Vec is used
        let mut result = vec![];
        for element in self.inner.elements_iter(no_gc) {
            if let Some(id_atom) = element.get_id() {
                let id_str = TracedDOMString::from(id_atom).root();
                if !result.contains(&id_str) {
                    result.push(id_str);
                }
            }

            let NodeTypeId::Element(ElementTypeId::HTMLElement(ty)) =
                element.upcast::<Node>().type_id()
            else {
                continue;
            };
            if ALL_NAMED_ELEMENTS.contains(&ty) &&
                let Some(name_atom) = element.get_name()
            {
                let name_str = TracedDOMString::from(name_atom).root();
                if !result.contains(&name_str) {
                    result.push(name_str);
                }
            }
        }
        result
    }

    fn NamedGetter(
        &self,
        cx: &mut JSContext,
        name: DOMString,
    ) -> Option<GenericUnionTypes::HTMLCollectionOrElement<crate::DomTypeHolder>> {
        self.NamedItem(cx, name)
    }

    fn LegacyCall(
        &self,
        cx: &mut JSContext,
        name_or_index: Option<DOMString>,
    ) -> Option<GenericUnionTypes::HTMLCollectionOrElement<DomTypeHolder>> {
        self.Item(cx, name_or_index)
    }
}
