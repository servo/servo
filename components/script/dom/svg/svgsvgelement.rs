/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::cell::Cell;
use std::rc::Rc;

use atomic_refcell::AtomicRefCell;
use base64::Engine as _;
use cssparser::Parser;
use dom_struct::dom_struct;
use html5ever::{LocalName, Prefix, local_name, ns};
use js::context::{JSContext, NoGC};
use js::rust::HandleObject;
use layout_api::SVGElementData;
use servo_url::ServoUrl;
use style::attr::{AttrValue, parse_double};
use style::parser::ParserContext;
use style::str::char_is_whitespace;
use style::stylesheets::Origin;
use style::values::specified::LengthPercentage;
use style_traits::ParsingMode;
use uuid::Uuid;
use xml5ever::serialize::TraversalScope;

use crate::dom::bindings::codegen::Bindings::DocumentBinding::DocumentMethods;
use crate::dom::bindings::codegen::Bindings::NodeBinding::NodeMethods;
use crate::dom::bindings::inheritance::Castable;
use crate::dom::bindings::reflector::DomGlobal;
use crate::dom::bindings::root::{DomRoot, LayoutDom};
use crate::dom::bindings::str::DOMString;
use crate::dom::console::Console;
use crate::dom::document::Document;
use crate::dom::element::attributes::storage::AttrRef;
use crate::dom::element::Element;
use crate::dom::iterators::ShadowIncluding;
use crate::dom::node::virtualmethods::VirtualMethods;
use crate::dom::node::{CloneChildrenFlag, Node, NodeDamage, NodeTraits, UnbindContext};
use crate::dom::svg::svggraphicselement::SVGGraphicsElement;

#[dom_struct]
pub(crate) struct SVGSVGElement {
    svggraphicselement: SVGGraphicsElement,
    #[no_trace]
    uuid: Uuid,
    viewbox_ratio: Cell<Option<f32>>,
    // The XML source of subtree rooted at this SVG element, serialized into
    // a base64 encoded `data:` url. This is cached to avoid recomputation
    // on each layout and must be invalidated when the subtree changes.
    #[no_trace]
    cached_serialized_data_url: AtomicRefCell<Option<Result<ServoUrl, ()>>>,
}

impl SVGSVGElement {
    fn new_inherited(
        local_name: LocalName,
        prefix: Option<Prefix>,
        document: &Document,
    ) -> SVGSVGElement {
        SVGSVGElement {
            svggraphicselement: SVGGraphicsElement::new_inherited(local_name, prefix, document),
            uuid: Uuid::new_v4(),
            viewbox_ratio: Default::default(),
            cached_serialized_data_url: Default::default(),
        }
    }

    #[cfg_attr(crown, allow(crown::unrooted_must_root))]
    pub(crate) fn new(
        cx: &mut js::context::JSContext,
        local_name: LocalName,
        prefix: Option<Prefix>,
        document: &Document,
        proto: Option<HandleObject>,
    ) -> DomRoot<SVGSVGElement> {
        Node::reflect_weak_referenceable_node_with_proto(
            cx,
            Rc::new(SVGSVGElement::new_inherited(local_name, prefix, document)),
            document,
            proto,
        )
    }

    pub(crate) fn serialize_and_cache_subtree(&self, cx: &mut js::context::JSContext) {
        let document_fragment = self.owner_document().CreateDocumentFragment(cx);
        let cloned_node = Node::clone(
            cx,
            self.upcast(),
            None,
            CloneChildrenFlag::CloneChildren,
            None,
        );
        if document_fragment
            .upcast::<Node>()
            .AppendChild(cx, &cloned_node)
            .is_err()
        {
            error!("Unable to clone SVG tree");
            *self.cached_serialized_data_url.borrow_mut() = Some(Err(()));
            return;
        }

        self.inline_computed_svg_styles(cx, &cloned_node);
        self.process_use_elements(cx, &cloned_node);

        let Ok(xml_source) = cloned_node.xml_serialize(TraversalScope::IncludeNode) else {
            *self.cached_serialized_data_url.borrow_mut() = Some(Err(()));
            return;
        };

        let xml_source: String = xml_source.into();
        let base64_encoded_source = base64::engine::general_purpose::STANDARD.encode(xml_source);
        let data_url = format!("data:image/svg+xml;base64,{base64_encoded_source}");
        match ServoUrl::parse(&data_url) {
            Ok(url) => *self.cached_serialized_data_url.borrow_mut() = Some(Ok(url)),
            Err(error) => error!("Unable to parse serialized SVG data url: {error}"),
        };
    }

    /// Inline the computed values of the SVG presentation properties into the cloned
    /// elements. Inline SVG is rasterized from this serialized subtree alone, where the
    /// document stylesheets are not available, so without this author CSS rules never
    /// reach the rendered SVG.
    fn inline_computed_svg_styles(&self, cx: &mut JSContext, cloned_root: &Node) {
        use style::properties::{LonghandId, PropertyDeclarationId};

        // These longhands are derived from SVG presentation attributes by
        // SVGElement::synthesize_presentational_hints, so their computed values are
        // authoritative for both attributes and author CSS.
        const SYNTHESIZED_PROPERTIES: &[(&str, LonghandId)] = &[
            ("fill", LonghandId::Fill),
            ("fill-opacity", LonghandId::FillOpacity),
            ("fill-rule", LonghandId::FillRule),
            ("stroke", LonghandId::Stroke),
            ("stroke-width", LonghandId::StrokeWidth),
            ("stroke-linecap", LonghandId::StrokeLinecap),
            ("stroke-linejoin", LonghandId::StrokeLinejoin),
            ("stroke-dasharray", LonghandId::StrokeDasharray),
            ("stroke-dashoffset", LonghandId::StrokeDashoffset),
            ("stroke-miterlimit", LonghandId::StrokeMiterlimit),
            ("stroke-opacity", LonghandId::StrokeOpacity),
            // Do not inline `display`: SVG descendants are computed as `display: none`
            // because they are painted as part of the serialized SVG image, not laid out.
            ("visibility", LonghandId::Visibility),
            ("opacity", LonghandId::Opacity),
            ("color", LonghandId::Color),
        ];
        // Typographic attributes are not synthesized from presentation attributes, so
        // only inline them when the element has no corresponding attribute; otherwise
        // the initial computed value would override the attribute in the rasterizer.
        const TYPOGRAPHIC_PROPERTIES: &[(&str, LonghandId)] = &[
            ("font-family", LonghandId::FontFamily),
            ("font-size", LonghandId::FontSize),
            ("font-style", LonghandId::FontStyle),
            ("font-weight", LonghandId::FontWeight),
            ("letter-spacing", LonghandId::LetterSpacing),
            ("word-spacing", LonghandId::WordSpacing),
        ];

        let original_nodes: Vec<DomRoot<Node>> = self
            .upcast::<Node>()
            .traverse_preorder(ShadowIncluding::No)
            .collect();
        let cloned_nodes: Vec<DomRoot<Node>> =
            cloned_root.traverse_preorder(ShadowIncluding::No).collect();
        for (original_node, cloned_node) in original_nodes.iter().zip(cloned_nodes.iter()) {
            let Some(original_element) = original_node.downcast::<Element>() else {
                continue;
            };
            let Some(cloned_element) = cloned_node.downcast::<Element>() else {
                continue;
            };
            if original_element.namespace() != &ns!(svg) {
                continue;
            }
            let Some(style) = original_element.style_without_reflow() else {
                continue;
            };

            let mut declarations = String::new();
            for &(name, longhand) in SYNTHESIZED_PROPERTIES {
                let value =
                    style.computed_value_to_string(PropertyDeclarationId::Longhand(longhand));
                let value = if name == "fill" || name == "stroke" {
                    let Some(value) = Self::localize_svg_paint_url(&value) else {
                        continue;
                    };
                    value
                } else {
                    value
                };
                if value.is_empty() {
                    continue;
                }
                declarations.push_str(name);
                declarations.push(':');
                declarations.push_str(&value);
                declarations.push(';');
            }
            for &(name, longhand) in TYPOGRAPHIC_PROPERTIES {
                if original_element.has_attribute(&LocalName::from(name)) {
                    continue;
                }
                let value =
                    style.computed_value_to_string(PropertyDeclarationId::Longhand(longhand));
                if value.is_empty() {
                    continue;
                }
                declarations.push_str(name);
                declarations.push(':');
                declarations.push_str(&value);
                declarations.push(';');
            }
            if declarations.is_empty() {
                continue;
            }

            let mut style_attr = cloned_element
                .get_string_attribute(&local_name!("style"))
                .str()
                .to_owned();
            if !style_attr.is_empty() && !style_attr.ends_with(';') {
                style_attr.push(';');
            }
            style_attr.push_str(&declarations);
            cloned_element.set_attribute(cx, &local_name!("style"), AttrValue::String(style_attr));
        }
    }

    /// Stylo serializes computed url() values as absolute URLs, while the SVG rasterizer
    /// resolves paint servers by local fragment identifier. Rewrite fragment URLs back to
    /// url(#id) and skip URLs that cannot refer to an element in this SVG.
    fn localize_svg_paint_url(value: &str) -> Option<String> {
        let Some(rest) = value.strip_prefix("url(") else {
            return Some(value.to_owned());
        };
        let close = rest.find(')')?;
        let raw_url = rest[..close].trim();
        let suffix = &rest[close + 1..];
        let (quote, url) = if raw_url.len() >= 2
            && ((raw_url.starts_with('"') && raw_url.ends_with('"'))
                || (raw_url.starts_with('\'') && raw_url.ends_with('\'')))
        {
            (&raw_url[..1], &raw_url[1..raw_url.len() - 1])
        } else {
            ("", raw_url)
        };
        let fragment = url.rfind('#')?;
        Some(format!("url({quote}{}{quote}){suffix}", &url[fragment..]))
    }

    fn process_use_elements(&self, cx: &mut JSContext, root_node: &Node) {
        for node in root_node.traverse_preorder(ShadowIncluding::No) {
            if let Some(element) = node.downcast::<Element>() &&
                element.local_name() == &local_name!("use")
            {
                self.process_single_use_element(cx, element, root_node)
            }
        }
    }

    fn process_single_use_element(
        &self,
        cx: &mut JSContext,
        use_element: &Element,
        root_node: &Node,
    ) {
        let href = use_element.get_string_attribute(&local_name!("href"));
        let Some(id_string) = href.str().strip_prefix("#").map(DOMString::from) else {
            return;
        };

        let document = self.upcast::<Node>().owner_doc();
        let Some(referenced_element) = document.GetElementById(cx, id_string) else {
            return;
        };
        let referenced_node = referenced_element.upcast::<Node>();

        // Don't use this node if it doesn't have an `<svg>` ancestor.
        if !referenced_node
            .inclusive_ancestors_unrooted(cx.no_gc(), ShadowIncluding::No)
            .any(|ancestor| ancestor.is::<SVGSVGElement>())
        {
            return;
        };

        // Don't use this node if it already exists within the same `<svg>` element.
        if referenced_node
            .inclusive_ancestors_unrooted(cx.no_gc(), ShadowIncluding::No)
            .any(|ancestor| *ancestor == self.upcast())
        {
            return;
        };

        let cloned_node = Node::clone(
            cx,
            referenced_node,
            None,
            CloneChildrenFlag::CloneChildren,
            None,
        );
        let _ = root_node.AppendChild(cx, &cloned_node);
    }

    pub(crate) fn invalidate_cached_serialized_subtree(&self, no_gc: &NoGC) {
        self.invalidate_cached_serialized_subtree_and_rasterization_result(no_gc);
    }

    fn invalidate_cached_serialized_subtree_and_rasterization_result(&self, no_gc: &NoGC) {
        let owner_window = self.owner_window();
        owner_window
            .image_cache()
            .evict_rasterized_image(&self.uuid);
        if let Some(Ok(url)) = &*self.cached_serialized_data_url.borrow() {
            owner_window.layout_mut().remove_cached_image(url);
            owner_window.image_cache().evict_completed_image(
                url,
                owner_window.origin().immutable(),
                &None,
            );
        }

        *self.cached_serialized_data_url.borrow_mut() = None;
        self.upcast::<Node>().dirty(no_gc, NodeDamage::Other);
    }

    /// <https://www.w3.org/TR/SVG11/coords.html#ViewBoxAttribute>
    pub fn ratio_from_view_box(&self, view_box: Option<&DOMString>) -> Option<f32> {
        let view_box = view_box?;

        let view_box_str = view_box.str();
        let mut iter = view_box_str
            .split(|c| char_is_whitespace(c) || c == ',')
            .filter(|part| !part.is_empty());
        let _min_x = iter.next().and_then(|string| parse_double(string).ok())?;
        let _min_y = iter.next().and_then(|string| parse_double(string).ok())?;

        let width = iter.next().and_then(|string| parse_double(string).ok())?;
        if width == 0f64 {
            return None;
        }
        let height = iter.next().and_then(|string| parse_double(string).ok())?;
        if height == 0f64 {
            return None;
        }
        if width < 0f64 || height < 0f64 {
            Console::error_to_console(
                &self.global(),
                "ViewBox does not have valid dimension".into(),
            );
            return None;
        }

        if iter.next().is_none() {
            Some(width as f32 / height as f32)
        } else {
            None
        }
    }
}

impl<'dom> LayoutDom<'dom, SVGSVGElement> {
    pub(crate) fn data(self) -> SVGElementData<'dom> {
        let svg_id = self.unsafe_get().uuid;
        let element = self.upcast::<Element>();
        let width = element.get_attr_for_layout(&ns!(), &local_name!("width"));
        let height = element.get_attr_for_layout(&ns!(), &local_name!("height"));
        let view_box_ratio = self.unsafe_get().viewbox_ratio.get();
        SVGElementData {
            source: self
                .unsafe_get()
                .cached_serialized_data_url
                .borrow()
                .clone(),
            width,
            height,
            view_box_ratio,
            svg_id,
        }
    }
}

impl VirtualMethods for SVGSVGElement {
    fn super_type(&self) -> Option<&dyn VirtualMethods> {
        Some(self.upcast::<SVGGraphicsElement>() as &dyn VirtualMethods)
    }

    fn attribute_affects_presentational_hints(&self, attr: AttrRef<'_>) -> bool {
        match attr.local_name() {
            &local_name!("width") | &local_name!("height") => true,
            _ => self
                .super_type()
                .unwrap()
                .attribute_affects_presentational_hints(attr),
        }
    }

    fn parse_plain_attribute(&self, name: &LocalName, value: DOMString) -> AttrValue {
        match *name {
            local_name!("width") | local_name!("height") => {
                let value = &value.str();
                let parser = &mut Parser::new(value);
                let doc = self.owner_document();
                let url = doc.url().into_url().into();
                let context = ParserContext::new(
                    Origin::Author,
                    &url,
                    None,
                    ParsingMode::ALLOW_UNITLESS_LENGTH,
                    doc.quirks_mode(),
                    /* namespaces = */ Default::default(),
                    None,
                    None,
                    /* attr_taint = */ Default::default(),
                );
                let val = LengthPercentage::parse_quirky(
                    &context,
                    parser,
                    style::values::specified::AllowQuirks::Always,
                );
                AttrValue::LengthPercentage(value.to_string(), val.ok())
            },

            local_name!("viewBox") => {
                let viewbox_ratio = self.ratio_from_view_box(Some(&value));
                self.viewbox_ratio.set(viewbox_ratio);
                self.super_type()
                    .unwrap()
                    .parse_plain_attribute(name, value)
            },
            _ => self
                .super_type()
                .unwrap()
                .parse_plain_attribute(name, value),
        }
    }

    fn unbind_from_tree(&self, cx: &mut js::context::JSContext, context: &UnbindContext<'_>) {
        if let Some(s) = self.super_type() {
            s.unbind_from_tree(cx, context);
        }

        self.invalidate_cached_serialized_subtree_and_rasterization_result(cx.no_gc());
    }
}
