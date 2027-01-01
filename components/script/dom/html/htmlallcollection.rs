/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use dom_struct::dom_struct;
use js::context::{JSContext, NoGC};
use script_bindings::codegen::GenericBindings::HTMLCollectionBinding::HTMLCollectionMethods;
use script_bindings::codegen::GenericUnionTypes::HTMLCollectionOrElement;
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

impl HTMLAllCollectionMethods<DomTypeHolder> for HTMLAllCollection {
    /// <https://html.spec.whatwg.org/multipage/#dom-htmlallcollection-length>
    fn Length(&self, cx: &JSContext) -> u32 {
        self.inner.Length(cx)
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-htmlallcollection-nameditem>
    fn NamedItem(
        &self,
        cx: &mut JSContext,
        name: DOMString,
    ) -> Option<HTMLCollectionOrElement<DomTypeHolder>> {
        // > The namedItem(name) method steps are to return the result of getting the "all"-named element(s) from this given name.
        self.NamedGetter(cx, name)
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-htmlallcollection-item>
    fn Item(
        &self,
        cx: &mut JSContext,
        name_or_index: Option<DOMString>,
    ) -> Option<HTMLCollectionOrElement<DomTypeHolder>> {
        // Step 1. If nameOrIndex was not provided, return null.
        let name_or_index = name_or_index?;
        // Step 2. Return the result of getting the "all"-indexed or named element(s) from this,
        // given nameOrIndex.
        if let Some(index) = get_array_index_from_str(name_or_index.str().as_ref()) {
            return self
                .IndexedGetter(cx, index)
                .map(HTMLCollectionOrElement::Element);
        }

        let name = name_or_index;
        self.NamedGetter(cx, name)
    }

    /// <https://html.spec.whatwg.org/multipage/#concept-get-all-indexed>
    fn IndexedGetter(&self, cx: &JSContext, index: u32) -> Option<DomRoot<Element>> {
        // > To get the "all"-indexed element from collection (an HTMLAllCollection) given
        // > index, return the indexth element in collection,
        // > or null if there is no such indexth element.
        self.inner.IndexedGetter(cx, index)
    }

    /// <https://html.spec.whatwg.org/multipage/#htmlallcollection>
    fn SupportedPropertyNames(&self, no_gc: &NoGC) -> Vec<DOMString> {
        // > The supported property names consist of the non-empty values of all the id attributes
        // > of all the elements represented by the collection, and the non-empty values of all the
        // > name attributes of all the "all"-named elements represented by the collection,
        // > in tree order, ignoring later duplicates, with the id of an element preceding its name
        // > if it contributes both, they differ from each other, and neither is the duplicate of
        // > an earlier entry.

        // Just like in HTMLCollection's SupportedPropertyNames, a plain Vec is used.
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

    /// <https://html.spec.whatwg.org/multipage/#concept-get-all-named>
    fn NamedGetter(
        &self,
        cx: &mut JSContext,
        name: DOMString,
    ) -> Option<HTMLCollectionOrElement<DomTypeHolder>> {
        // Step 1. If name is the empty string, return null.
        if name.is_empty() {
            return None;
        }
        let name = Atom::from(name);

        // Step 2. Let subCollection be an HTMLCollection object rooted at the same Document
        // as collection, whose filter matches only elements that are either:
        // "all"-named elements with a name attribute equal to name, or
        // elements with an ID equal to name.
        #[derive(JSTraceable, MallocSizeOf)]
        struct HTMLAllCollectionNamedGetter {
            #[no_trace]
            name: Atom,
        }

        impl CollectionFilter for HTMLAllCollectionNamedGetter {
            fn filter(&self, element: &Element, _root: &Node) -> bool {
                if element.get_id().is_some_and(|i| i == self.name) {
                    return true;
                }

                let NodeTypeId::Element(ElementTypeId::HTMLElement(ty)) =
                    element.upcast::<Node>().type_id()
                else {
                    return false;
                };
                ALL_NAMED_ELEMENTS.contains(&ty) &&
                    element.get_name().is_some_and(|n| n == self.name)
            }
        }

        let getter = HTMLAllCollectionNamedGetter { name };
        let root: &Node = &self.inner.root_node();
        {
            let mut filter = self
                .inner
                .elements_iter(cx.no_gc())
                .filter(|element| getter.filter(element, root));
            // Note: the step order for 3 and 4 is inverted here, though semantically it's the same as
            // in the standard.
            // Step 4. Otherwise, if subCollection is empty, return null.
            let element = filter.next()?;
            // Step 3. If there is exactly one element in subCollection, then return that element.
            if filter.next().is_none() {
                return Some(HTMLCollectionOrElement::Element(element.as_rooted()));
            }
        }

        // Step 5. Otherwise, return subCollection.
        let global = self.global();
        let window = global.as_window();
        Some(HTMLCollectionOrElement::HTMLCollection(
            HTMLCollection::create(cx, window, root, Box::new(getter)),
        ))
    }

    /// <https://html.spec.whatwg.org/multipage/#HTMLAllCollection-call>
    // Just like in Gecko, the native method is named LegacyCall.
    fn LegacyCall(
        &self,
        cx: &mut JSContext,
        name_or_index: Option<DOMString>,
    ) -> Option<HTMLCollectionOrElement<DomTypeHolder>> {
        // > 1. If argumentsList's size is zero, or if argumentsList[0] is undefined, return null.
        // > 2. Let nameOrIndex be the result of converting argumentsList[0] to a DOMString.
        // Step 3. Let result be the result of getting the "all"-indexed or named element(s)
        // from this HTMLAllCollection given nameOrIndex.
        self.Item(cx, name_or_index)
        // > 4. Return the result of converting result to an ECMAScript value.
        // Codegen handles steps 1, 2, and 4.
    }
}
