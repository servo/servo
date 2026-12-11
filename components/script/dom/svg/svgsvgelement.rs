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
use style::color::{AbsoluteColor, ColorSpace};
use style::parser::ParserContext;
use style::str::char_is_whitespace;
use style::stylesheets::Origin;
use style::values::computed::svg::{SVGPaint, SVGPaintKind, SVGOpacity};
use style::values::specified::LengthPercentage;
use style_traits::{ParsingMode, ToCss};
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
use crate::dom::element::{AttributeMutation, Element};
use crate::dom::iterators::ShadowIncluding;
use crate::dom::node::virtualmethods::VirtualMethods;
use crate::dom::node::{
    ChildrenMutation, CloneChildrenFlag, Node, NodeDamage, NodeTraits, UnbindContext,
};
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
    // True while serializing this element's subtree for rasterization. A clone made by
    // `Node::clone` shares the original's `uuid`, so writing presentation attributes on
    // the clone would reach `attribute_mutated` and invalidate the rasterized image that
    // the original just registered, leaving inline SVG permanently blank. Skip that
    // invalidation path on serialization clones.
    serializing: Cell<bool>,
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
            serializing: Cell::new(false),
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
        // Mark the clone immediately so that the appendChild below (children_changed)
        // and the attribute writes that follow (attribute_mutated) do not invalidate
        // the cached rasterized image of the original element.
        if let Some(cloned_svg) = cloned_node.downcast::<SVGSVGElement>() {
            cloned_svg.serializing.set(true);
        }
        if document_fragment
            .upcast::<Node>()
            .AppendChild(cx, &cloned_node)
            .is_err()
        {
            error!("Unable to clone SVG tree");
            *self.cached_serialized_data_url.borrow_mut() = Some(Err(()));
            return;
        }

        // Inline `<svg>` is serialized to a data URL and re-parsed by the SVG rasterizer.
        // Serialization only carries DOM presentation attributes, so paint properties set
        // via CSS (e.g. `fill`, `stroke`) are invisible to the rasterizer and default to
        // black. Write the computed paint properties back as presentation attributes so
        // the icon colors match style resolution. This must run before `process_use_elements`,
        // which inserts nodes into the clone and breaks the one-to-one correspondence.
        inline_svg_paint_attributes(cx, self.upcast::<Node>(), &cloned_node);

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
        // `<use>` subtrees are cloned from the original document, so the main-tree write
        // above does not reach them. Apply the same rules here (the two trees are still
        // one-to-one at this point).
        inline_svg_paint_attributes(cx, referenced_node, &cloned_node);
        let _ = root_node.AppendChild(cx, &cloned_node);
    }

    fn invalidate_cached_serialized_subtree_and_rasterization_result(&self, no_gc: &NoGC) {
        // Attribute writes on a serialization clone must not invalidate the cached
        // rasterized image of the original element (see the `serializing` field).
        if self.serializing.get() {
            return;
        }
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

/// Write paint-related computed properties back as presentation attributes on the clone.
/// The two trees are traversed in preorder and correspond one-to-one.
fn inline_svg_paint_attributes(cx: &mut JSContext, source_root: &Node, clone_root: &Node) {
    let mut cloned_nodes = clone_root.traverse_preorder(ShadowIncluding::No);
    for source_node in source_root.traverse_preorder(ShadowIncluding::No) {
        let Some(cloned_node) = cloned_nodes.next() else {
            break;
        };
        let Some(source_element) = source_node.downcast::<Element>() else {
            continue;
        };
        let Some(cloned_element) = cloned_node.downcast::<Element>() else {
            continue;
        };
        let Some(style) = source_element.style() else {
            continue;
        };
        // `color` is already an absolute color at computed-value time (`currentColor`
        // resolved), so `fill: currentColor` / `stroke: currentColor` can use it directly.
        let current_color = style.get_inherited_text().color;
        let svg = style.get_inherited_svg();

        if let Some((paint, paint_alpha)) = svg_paint_css(&svg.fill, &current_color) {
            set_svg_attribute(cx, cloned_element, "fill", &paint);
            let opacity = svg_opacity(&svg.fill_opacity) * paint_alpha;
            if opacity < 1.0 {
                set_svg_attribute(cx, cloned_element, "fill-opacity", &format_number(opacity));
            }
        }
        if let Some((paint, paint_alpha)) = svg_paint_css(&svg.stroke, &current_color) {
            set_svg_attribute(cx, cloned_element, "stroke", &paint);
            let opacity = svg_opacity(&svg.stroke_opacity) * paint_alpha;
            if opacity < 1.0 {
                set_svg_attribute(cx, cloned_element, "stroke-opacity", &format_number(opacity));
            }
        }
        set_svg_attribute(
            cx,
            cloned_element,
            "stroke-width",
            &svg.stroke_width.to_css_string(),
        );
        set_svg_attribute(
            cx,
            cloned_element,
            "stroke-linecap",
            &svg.stroke_linecap.to_css_string(),
        );
        set_svg_attribute(
            cx,
            cloned_element,
            "stroke-linejoin",
            &svg.stroke_linejoin.to_css_string(),
        );
        set_svg_attribute(
            cx,
            cloned_element,
            "stroke-dasharray",
            &svg.stroke_dasharray.to_css_string(),
        );
        set_svg_attribute(
            cx,
            cloned_element,
            "stroke-miterlimit",
            &svg.stroke_miterlimit.to_css_string(),
        );
        set_svg_attribute(cx, cloned_element, "fill-rule", &svg.fill_rule.to_css_string());

        // Element-level opacity / visibility: the rasterizer only reads attributes, so
        // these CSS values must be carried over explicitly. Only the element's own opacity
        // is written -- an ancestor's opacity is applied by the compositor to the whole
        // image, and multiplying it in here would decay it twice.
        let opacity = style.get_effects().opacity.to_css_string();
        if opacity != "1" {
            set_svg_attribute(cx, cloned_element, "opacity", &opacity);
        }
        let visibility = style.get_inherited_box().visibility.to_css_string();
        if visibility != "visible" {
            set_svg_attribute(cx, cloned_element, "visibility", &visibility);
        }
        // `display` is deliberately not written back: SVG subtrees do not generate boxes
        // in Servo, so `getComputedStyle(path).display` is always `none` even though the
        // shapes are still rasterized. Copying it would make every shape `display="none"`
        // and blank the image. Truly hidden icons are never rasterized in the first place.
    }
}

/// Compute a color to an sRGB hex string plus alpha. Color spaces the SVG rasterizer does
/// not understand (`oklch()`, `lab()`, ...) are degraded to sRGB, matching what the browser
/// does before painting.
fn absolute_color_hex(color: &AbsoluteColor) -> (String, f32) {
    let srgb = if color.color_space == ColorSpace::Srgb {
        *color
    } else {
        color.into_srgb_legacy()
    };
    let byte = |value: f32| (value.clamp(0.0, 1.0) * 255.0).round() as u32;
    (
        format!(
            "#{:02x}{:02x}{:02x}",
            byte(srgb.components.0),
            byte(srgb.components.1),
            byte(srgb.components.2)
        ),
        srgb.alpha.clamp(0.0, 1.0),
    )
}

/// Resolve a `fill` / `stroke` value. Cases the rasterizer can use but that cannot be
/// reconstructed from the computed value (e.g. `url(#gradient)`, `context-fill`) return
/// `None`, preserving the original DOM attribute.
fn svg_paint_css(paint: &SVGPaint, current_color: &AbsoluteColor) -> Option<(String, f32)> {
    match &paint.kind {
        SVGPaintKind::None => Some(("none".to_owned(), 1.0)),
        SVGPaintKind::Color(color) => {
            Some(absolute_color_hex(&color.resolve_to_absolute(current_color)))
        },
        _ => None,
    }
}

fn svg_opacity(opacity: &SVGOpacity) -> f32 {
    match opacity {
        SVGOpacity::Opacity(value) => value
            .to_css_string()
            .parse::<f32>()
            .map(|value| value.clamp(0.0, 1.0))
            .unwrap_or(1.0),
        _ => 1.0,
    }
}

fn format_number(value: f32) -> String {
    let rounded = (value * 1000.0).round() / 1000.0;
    format!("{rounded}")
}

fn set_svg_attribute(cx: &mut JSContext, element: &Element, name: &str, value: &str) {
    let name = LocalName::from(name);
    element.set_attribute(cx, &name, AttrValue::String(value.to_owned()));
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

    fn attribute_mutated(
        &self,
        cx: &mut js::context::JSContext,
        attr: AttrRef<'_>,
        mutation: AttributeMutation,
    ) {
        self.super_type()
            .unwrap()
            .attribute_mutated(cx, attr, mutation);

        self.invalidate_cached_serialized_subtree_and_rasterization_result(cx.no_gc());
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

    fn children_changed(&self, cx: &mut JSContext, mutation: &ChildrenMutation) {
        if let Some(super_type) = self.super_type() {
            super_type.children_changed(cx, mutation);
        }

        self.invalidate_cached_serialized_subtree_and_rasterization_result(cx.no_gc());
    }

    fn unbind_from_tree(&self, cx: &mut js::context::JSContext, context: &UnbindContext<'_>) {
        if let Some(s) = self.super_type() {
            s.unbind_from_tree(cx, context);
        }

        self.invalidate_cached_serialized_subtree_and_rasterization_result(cx.no_gc());
    }
}
