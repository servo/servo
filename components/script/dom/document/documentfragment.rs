/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use dom_struct::dom_struct;
use js::context::{JSContext, NoGC};
use js::rust::HandleObject;
use script_bindings::dom::UnrootedDom;
use stylo_atoms::Atom;

use crate::dom::bindings::codegen::Bindings::DocumentFragmentBinding::DocumentFragmentMethods;
use crate::dom::bindings::codegen::Bindings::WindowBinding::WindowMethods;
use crate::dom::bindings::codegen::UnionTypes::NodeOrString;
use crate::dom::bindings::error::{ErrorResult, Fallible};
use crate::dom::bindings::inheritance::Castable;
use crate::dom::bindings::root::{DomRoot, LayoutDom, MutNullableDom, ToLayoutOptional};
use crate::dom::bindings::str::{BorrowedDOMString, DOMString};
use crate::dom::document::Document;
use crate::dom::document::tree_ordered_index_map::TreeOrderedIndexMap;
use crate::dom::element::Element;
use crate::dom::html::htmlcollection::HTMLCollection;
use crate::dom::node::virtualmethods::VirtualMethods;
use crate::dom::node::{Node, NodeTraits};
use crate::dom::nodelist::NodeList;
use crate::dom::window::Window;

/// <https://dom.spec.whatwg.org/#documentfragment>
#[dom_struct]
pub(crate) struct DocumentFragment {
    /// The [`Node`] that this [`DocumentFragment`] inherits from.
    node: Node,
    /// The [`TreeOrderedIndexMap`] that maps `id` attribute values to [`Element`]s.
    id_map: TreeOrderedIndexMap,
    /// <https://dom.spec.whatwg.org/#concept-documentfragment-host>
    host: MutNullableDom<Element>,
    children: MutNullableDom<HTMLCollection>,
}

impl DocumentFragment {
    /// Creates a new DocumentFragment.
    pub(crate) fn new_inherited(document: &Document, host: Option<&Element>) -> DocumentFragment {
        DocumentFragment {
            node: Node::new_inherited(document),
            id_map: TreeOrderedIndexMap::id(),
            host: MutNullableDom::new(host),
            children: Default::default(),
        }
    }

    pub(crate) fn new(
        cx: &mut js::context::JSContext,
        document: &Document,
    ) -> DomRoot<DocumentFragment> {
        Self::new_with_proto(cx, document, None)
    }

    fn new_with_proto(
        cx: &mut js::context::JSContext,
        document: &Document,
        proto: Option<HandleObject>,
    ) -> DomRoot<DocumentFragment> {
        Node::reflect_node_with_proto(
            cx,
            Box::new(DocumentFragment::new_inherited(document, None)),
            document,
            proto,
        )
    }

    pub(crate) fn id_map(&self) -> &TreeOrderedIndexMap {
        &self.id_map
    }

    pub(crate) fn host(&self) -> Option<DomRoot<Element>> {
        self.host.get()
    }

    pub(crate) fn host_unrooted<'a>(&self, no_gc: &'a NoGC) -> Option<UnrootedDom<'a, Element>> {
        self.host.get_unrooted(no_gc)
    }

    pub(crate) fn set_host(&self, host: &Element) {
        self.host.set(Some(host));
    }
}

impl<'dom> LayoutDom<'dom, DocumentFragment> {
    #[inline]
    pub(crate) fn shadowroot_host_for_layout(self) -> LayoutDom<'dom, Element> {
        #[expect(unsafe_code)]
        unsafe {
            // https://dom.spec.whatwg.org/#shadowroot
            // > Shadow roots’s associated host is never null.
            self.unsafe_get()
                .host
                .to_layout()
                .expect("Shadow roots's associated host is never null")
        }
    }
}

impl DocumentFragmentMethods<crate::DomTypeHolder> for DocumentFragment {
    /// <https://dom.spec.whatwg.org/#dom-documentfragment-documentfragment>
    fn Constructor(
        cx: &mut js::context::JSContext,
        window: &Window,
        proto: Option<HandleObject>,
    ) -> Fallible<DomRoot<DocumentFragment>> {
        let document = window.Document();

        Ok(DocumentFragment::new_with_proto(cx, &document, proto))
    }

    /// <https://dom.spec.whatwg.org/#dom-parentnode-children>
    fn Children(&self, cx: &mut js::context::JSContext) -> DomRoot<HTMLCollection> {
        self.children.or_init(|| {
            let window = self.owner_window();
            HTMLCollection::children(cx, &window, self.upcast())
        })
    }

    /// <https://dom.spec.whatwg.org/#dom-nonelementparentnode-getelementbyid>
    fn GetElementById(&self, cx: &JSContext, id: DOMString) -> Option<DomRoot<Element>> {
        self.id_map.get(cx, self.upcast(), &Atom::from(id))
    }

    /// <https://dom.spec.whatwg.org/#dom-parentnode-firstelementchild>
    fn GetFirstElementChild(&self) -> Option<DomRoot<Element>> {
        self.upcast::<Node>().child_elements().next()
    }

    /// <https://dom.spec.whatwg.org/#dom-parentnode-lastelementchild>
    fn GetLastElementChild(&self) -> Option<DomRoot<Element>> {
        self.upcast::<Node>()
            .rev_children()
            .find_map(DomRoot::downcast::<Element>)
    }

    /// <https://dom.spec.whatwg.org/#dom-parentnode-childelementcount>
    fn ChildElementCount(&self, no_gc: &NoGC) -> u32 {
        self.upcast::<Node>().child_elements_unrooted(no_gc).count() as u32
    }

    /// <https://dom.spec.whatwg.org/#dom-parentnode-prepend>
    fn Prepend(&self, cx: &mut JSContext, nodes: Vec<NodeOrString>) -> ErrorResult {
        self.upcast::<Node>().prepend(cx, nodes)
    }

    /// <https://dom.spec.whatwg.org/#dom-parentnode-append>
    fn Append(&self, cx: &mut JSContext, nodes: Vec<NodeOrString>) -> ErrorResult {
        self.upcast::<Node>().append(cx, nodes)
    }

    /// <https://dom.spec.whatwg.org/#dom-parentnode-replacechildren>
    fn ReplaceChildren(&self, cx: &mut JSContext, nodes: Vec<NodeOrString>) -> ErrorResult {
        self.upcast::<Node>().replace_children(cx, nodes)
    }

    /// <https://dom.spec.whatwg.org/#dom-parentnode-movebefore>
    fn MoveBefore(&self, cx: &mut JSContext, node: &Node, child: Option<&Node>) -> ErrorResult {
        self.upcast::<Node>().move_before(cx, node, child)
    }

    /// <https://dom.spec.whatwg.org/#dom-parentnode-queryselector>
    fn QuerySelector(
        &self,
        cx: &mut JSContext,
        selectors: BorrowedDOMString<'_>,
    ) -> Fallible<Option<DomRoot<Element>>> {
        self.upcast::<Node>().query_selector(cx.no_gc(), selectors)
    }

    /// <https://dom.spec.whatwg.org/#dom-parentnode-queryselectorall>
    fn QuerySelectorAll(
        &self,
        cx: &mut JSContext,
        selectors: BorrowedDOMString<'_>,
    ) -> Fallible<DomRoot<NodeList>> {
        self.upcast::<Node>().query_selector_all(cx, selectors)
    }
}

impl VirtualMethods for DocumentFragment {
    fn super_type(&self) -> Option<&dyn VirtualMethods> {
        Some(self.upcast::<Node>() as &dyn VirtualMethods)
    }
}
