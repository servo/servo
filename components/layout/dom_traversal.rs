/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::borrow::Cow;
use std::ops::Deref;

use atomic_refcell::AtomicRef;
use layout_api::{
    LayoutElement, LayoutElementType, LayoutNode, LayoutNodeType, PseudoElementChain,
};
use script::layout_dom::ServoLayoutNode;
use servo_arc::Arc as ServoArc;
use style::dom::NodeInfo;
use style::properties::ComputedValues;
use style::selector_parser::PseudoElement;
use style::values::generics::counters::{Content, ContentItem};
use style::values::specified::Quotes;
use web_atoms::{local_name, ns};

use crate::context::LayoutContext;
use crate::dom::{BoxSlot, LayoutBox, NodeExt};
use crate::flow::inline::SharedInlineStyles;
use crate::lists::generate_counter_representation;
use crate::quotes::quotes_for_lang;
use crate::replaced::ReplacedContents;
use crate::style_ext::{
    ComputedValuesExt, Display, DisplayGeneratingBox, DisplayInside, DisplayOutside,
};

/// A data structure used to pass and store related layout information together to
/// avoid having to repeat the same arguments in argument lists.
#[derive(Clone)]
pub(crate) struct NodeAndStyleInfo<'dom> {
    pub node: ServoLayoutNode<'dom>,
    pub style: ServoArc<ComputedValues>,
}

impl<'dom> NodeAndStyleInfo<'dom> {
    pub(crate) fn new(node: ServoLayoutNode<'dom>, style: ServoArc<ComputedValues>) -> Self {
        Self { node, style }
    }

    pub(crate) fn pseudo_element_chain(&self) -> PseudoElementChain {
        self.node.pseudo_element_chain()
    }

    pub(crate) fn with_pseudo_element(
        &self,
        context: &LayoutContext,
        pseudo_element_type: PseudoElement,
    ) -> Option<Self> {
        let element = self.node.as_element()?.with_pseudo(pseudo_element_type)?;
        let style = element.style(&context.style_context);
        Some(NodeAndStyleInfo {
            node: element.as_node(),
            style,
        })
    }

    /// If the element for this [`NodeAndStyleInfo`] generates a `::backdrop` box, return a
    /// [`NodeAndStyleInfo`] and [`DisplayGeneratingBox`] for it, otherwise return `None`.
    pub(crate) fn maybe_backdrop_info(
        &self,
        context: &LayoutContext,
    ) -> Option<(Self, DisplayGeneratingBox)> {
        // From <https://drafts.csswg.org/css-position-4/#backdrop>:
        // > Each element rendered in the top layer has a ::backdrop pseudo-element, for which it
        // > is the originating element. When its computed content value is not none, ::backdrop
        // > pseudo-elements generate boxes as if they were siblings of the root element. They’re
        // > automatically rendered as a separate item in the top layer, below their originating
        // > element.
        if !self.style.in_top_layer() {
            return None;
        }
        let backdrop_info = self.with_pseudo_element(context, PseudoElement::Backdrop)?;
        if matches!(backdrop_info.style.get_counters().content, Content::None) {
            return None;
        }
        let Display::GeneratingBox(backdrop_display) =
            Display::from(backdrop_info.style.get_box().display)
        else {
            return None;
        };
        Some((backdrop_info, backdrop_display))
    }
}

#[derive(Debug)]
pub(super) enum Contents {
    /// Any kind of content that is not replaced nor a widget, including the contents of pseudo-elements.
    NonReplaced(NonReplacedContents),
    /// A widget with native appearance. This has several behavior in common with replaced elements,
    /// but isn't fully replaced (see discussion in <https://github.com/w3c/csswg-drafts/issues/12876>).
    /// Examples: `<input>`, `<textarea>`, `<select>`...
    /// <https://drafts.csswg.org/css-ui/#widget>
    Widget(NonReplacedContents),
    /// Example: an `<img src=…>` element.
    /// <https://drafts.csswg.org/css2/conform.html#replaced-element>
    Replaced(ReplacedContents),
}

#[derive(Debug)]
pub(super) enum NonReplacedContents {
    /// Refers to a DOM subtree, plus `::before` and `::after` pseudo-elements.
    OfElement,
    /// Content of a `::before` or `::after` pseudo-element that is being generated.
    /// <https://drafts.csswg.org/css2/generate.html#content>
    OfPseudoElement(Vec<PseudoElementContentItem>),
}

#[derive(Debug)]
pub(super) enum PseudoElementContentItem {
    Text(String),
    Replaced(ReplacedContents),
}

/// A reference to a string encountered during box tree construction. This
/// can either be a reference to a borrowed DOM string, a `&str` or an owned
/// `String`.
pub(crate) enum BoxTreeString<'a> {
    /// Text borrowed in its entirety from a DOM node.
    Ref(AtomicRef<'a, str>),
    /// Text that exists independent of a particular DOM node.
    Cow(Cow<'a, str>),
}

impl<'a> From<AtomicRef<'a, str>> for BoxTreeString<'a> {
    fn from(text: AtomicRef<'a, str>) -> BoxTreeString<'a> {
        BoxTreeString::Ref(text)
    }
}

impl<'a> From<Cow<'a, str>> for BoxTreeString<'a> {
    fn from(text: Cow<'a, str>) -> BoxTreeString<'a> {
        BoxTreeString::Cow(text)
    }
}

impl From<String> for BoxTreeString<'_> {
    fn from(text: String) -> BoxTreeString<'static> {
        BoxTreeString::Cow(text.into())
    }
}

impl Deref for BoxTreeString<'_> {
    type Target = str;
    fn deref(&self) -> &str {
        match self {
            Self::Ref(ref_) => ref_,
            Self::Cow(cow) => cow,
        }
    }
}

pub(super) trait TraversalHandler<'dom> {
    fn handle_text(&mut self, info: &NodeAndStyleInfo<'dom>, text: BoxTreeString<'dom>);

    /// Or pseudo-element
    fn handle_element(
        &mut self,
        info: &NodeAndStyleInfo<'dom>,
        display: DisplayGeneratingBox,
        contents: Contents,
        box_slot: BoxSlot<'dom>,
    );

    /// Notify the handler that we are about to recurse into a `display: contents` element.
    fn enter_display_contents(&mut self, _: SharedInlineStyles);

    /// Notify the handler that we have finished a `display: contents` element.
    fn leave_display_contents(&mut self);
}

fn traverse_children_of<'dom>(
    parent_element_info: &NodeAndStyleInfo<'dom>,
    context: &LayoutContext,
    handler: &mut impl TraversalHandler<'dom>,
) {
    parent_element_info
        .node
        .set_uses_content_attribute_with_attr(false);

    let is_element = parent_element_info.pseudo_element_chain().is_empty();
    if is_element {
        traverse_eager_pseudo_element(PseudoElement::Before, parent_element_info, context, handler);
    }

    for child in parent_element_info.node.flat_tree_children() {
        if child.is_text_node() {
            let info = NodeAndStyleInfo::new(child, child.style(&context.style_context));
            handler.handle_text(&info, child.text_content().into());
        } else if child.is_element() {
            traverse_element(child, context, handler);
        }
    }

    if is_element {
        traverse_eager_pseudo_element(PseudoElement::After, parent_element_info, context, handler);
    }
}

fn traverse_element<'dom>(
    element: ServoLayoutNode<'dom>,
    context: &LayoutContext,
    handler: &mut impl TraversalHandler<'dom>,
) {
    let style = element.style(&context.style_context);
    let info = NodeAndStyleInfo::new(element, style);

    match Display::from(info.style.get_box().display) {
        Display::None => {},
        Display::Contents => {
            let shared_inline_styles = SharedInlineStyles::from_info_and_context(&info, context);
            element
                .box_slot()
                .set(LayoutBox::DisplayContents(shared_inline_styles.clone()));

            handler.enter_display_contents(shared_inline_styles);
            traverse_children_of(&info, context, handler);
            handler.leave_display_contents();
        },
        Display::GeneratingBox(display) => {
            if let Some((backdrop_info, backdrop_display)) = info.maybe_backdrop_info(context) {
                handler.handle_element(
                    &backdrop_info,
                    backdrop_display,
                    Contents::for_pseudo_element(vec![]),
                    backdrop_info.node.box_slot(),
                );
            }

            let contents = Contents::for_element(element, context);
            let display = display.used_value_for_contents(&contents, &info);
            let box_slot = element.box_slot();
            handler.handle_element(&info, display, contents, box_slot);
        },
    }
}

fn traverse_eager_pseudo_element<'dom>(
    pseudo_element_type: PseudoElement,
    node_info: &NodeAndStyleInfo<'dom>,
    context: &LayoutContext,
    handler: &mut impl TraversalHandler<'dom>,
) {
    assert!(pseudo_element_type.is_eager());

    // If this node doesn't have this eager pseudo-element, exit early. This depends on
    // the style applied to the element.
    let Some(pseudo_element_info) = node_info.with_pseudo_element(context, pseudo_element_type)
    else {
        return;
    };
    if pseudo_element_info.style.ineffective_content_property() {
        return;
    }

    match Display::from(pseudo_element_info.style.get_box().display) {
        Display::None => {},
        Display::Contents => {
            let items = generate_pseudo_element_content(&pseudo_element_info, context);
            let box_slot = pseudo_element_info.node.box_slot();
            let shared_inline_styles =
                SharedInlineStyles::from_info_and_context(&pseudo_element_info, context);
            box_slot.set(LayoutBox::DisplayContents(shared_inline_styles.clone()));

            handler.enter_display_contents(shared_inline_styles);
            traverse_pseudo_element_contents(&pseudo_element_info, context, handler, items);
            handler.leave_display_contents();
        },
        Display::GeneratingBox(display) => {
            let items = generate_pseudo_element_content(&pseudo_element_info, context);
            let box_slot = pseudo_element_info.node.box_slot();
            let contents = Contents::for_pseudo_element(items);
            handler.handle_element(&pseudo_element_info, display, contents, box_slot);
        },
    }
}

fn traverse_pseudo_element_contents<'dom>(
    info: &NodeAndStyleInfo<'dom>,
    context: &LayoutContext,
    handler: &mut impl TraversalHandler<'dom>,
    items: Vec<PseudoElementContentItem>,
) {
    let mut anonymous_info = None;
    for item in items {
        match item {
            PseudoElementContentItem::Text(text) => handler.handle_text(info, text.into()),
            PseudoElementContentItem::Replaced(contents) => {
                let anonymous_info = anonymous_info.get_or_insert_with(|| {
                    info.with_pseudo_element(context, PseudoElement::ServoAnonymousBox)
                        .unwrap_or_else(|| info.clone())
                });
                let display_inline = DisplayGeneratingBox::OutsideInside {
                    outside: DisplayOutside::Inline,
                    inside: DisplayInside::Flow {
                        is_list_item: false,
                    },
                };
                // `display` is not inherited, so we get the initial value
                debug_assert!(
                    Display::from(anonymous_info.style.get_box().display) ==
                        Display::GeneratingBox(display_inline)
                );
                handler.handle_element(
                    anonymous_info,
                    display_inline,
                    Contents::Replaced(contents),
                    anonymous_info.node.box_slot(),
                )
            },
        }
    }
}

fn check_img_alt_text(node: ServoLayoutNode<>) -> Option<String> {
    node.as_image()?;
    node.as_element()?
        .attribute_as_str(&ns!(), &local_name!("alt"))
        .map(str::to_owned)
}

impl Contents {
    pub(crate) fn for_element(node: ServoLayoutNode<'_>, context: &LayoutContext) -> Self {
        let is_widget = matches!(
            node.type_id(),
            Some(LayoutNodeType::Element(
                LayoutElementType::HTMLButtonElement |
                    LayoutElementType::HTMLInputElement |
                    LayoutElementType::HTMLMeterElement |
                    LayoutElementType::HTMLProgressElement |
                    LayoutElementType::HTMLSelectElement |
                    LayoutElementType::HTMLTextAreaElement
            ))
        );
        if is_widget {
            Self::Widget(NonReplacedContents::OfElement)
        } else if let Some(replaced) = ReplacedContents::for_element(node, context) {
            Self::Replaced(replaced)
        } else if let Some(alt_text) = check_img_alt_text(node) {
            let mut content = vec![];
            if !alt_text.is_empty() {
                if let Some(icon) = ReplacedContents::broken_image_icon(node, context) {
                    content.push(PseudoElementContentItem::Replaced(icon))
                }
                content.push(PseudoElementContentItem::Text(alt_text));
            }
            Self::for_pseudo_element(content)
        } else {
            Self::NonReplaced(NonReplacedContents::OfElement)
        }
    }

    pub(crate) fn for_pseudo_element(contents: Vec<PseudoElementContentItem>) -> Self {
        Self::NonReplaced(NonReplacedContents::OfPseudoElement(contents))
    }

    pub(crate) fn non_replaced_contents(self) -> Option<NonReplacedContents> {
        match self {
            Self::NonReplaced(contents) | Self::Widget(contents) => Some(contents),
            Self::Replaced(_) => None,
        }
    }
}

impl NonReplacedContents {
    pub(crate) fn traverse<'dom>(
        self,
        context: &LayoutContext,
        info: &NodeAndStyleInfo<'dom>,
        handler: &mut impl TraversalHandler<'dom>,
    ) {
        match self {
            NonReplacedContents::OfElement => traverse_children_of(info, context, handler),
            NonReplacedContents::OfPseudoElement(items) => {
                traverse_pseudo_element_contents(info, context, handler, items)
            },
        }
    }
}

fn get_quote_from_pair<I, S>(item: &ContentItem<I>, opening: &S, closing: &S) -> String
where
    S: ToString + ?Sized,
{
    match item {
        ContentItem::OpenQuote => opening.to_string(),
        ContentItem::CloseQuote => closing.to_string(),
        _ => unreachable!("Got an unexpected ContentItem type when processing quotes."),
    }
}

/// <https://www.w3.org/TR/CSS2/generate.html#propdef-content>
pub(crate) fn generate_pseudo_element_content(
    pseudo_element_info: &NodeAndStyleInfo,
    context: &LayoutContext,
) -> Vec<PseudoElementContentItem> {
    match &pseudo_element_info.style.get_counters().content {
        Content::Items(items) => {
            items
                .items
                .iter()
                .filter_map(|item| {
                    match item {
                        ContentItem::String(s) => {
                            Some(PseudoElementContentItem::Text(s.to_string()))
                        },
                        ContentItem::Image(image) => {
                            ReplacedContents::from_image(pseudo_element_info.node, context, image)
                                .map(PseudoElementContentItem::Replaced)
                        },
                        ContentItem::OpenQuote | ContentItem::CloseQuote => {
                            // TODO(xiaochengh): calculate quote depth
                            let maybe_quote = match &pseudo_element_info.style.get_list().quotes {
                                Quotes::QuoteList(quote_list) => {
                                    quote_list.0.first().map(|quote_pair| {
                                        get_quote_from_pair(
                                            item,
                                            &*quote_pair.opening,
                                            &*quote_pair.closing,
                                        )
                                    })
                                },
                                // <https://drafts.csswg.org/css-content/#valdef-quotes-auto>
                                // > A typographically appropriate quotation mark system is automatically chosen
                                // > by the UA based on the content language of the parent (or, if there is no
                                // > parent, of the element itself).
                                //
                                // Note that "parent" is a bit ambiguous, here we use the parent of the ultimate
                                // originating element. See <https://github.com/w3c/csswg-drafts/issues/14944>.
                                Quotes::Auto => {
                                    let parent_style = pseudo_element_info
                                        .node
                                        .parent_element_style(&context.style_context);
                                    let lang = parent_style
                                        .as_ref()
                                        .unwrap_or(&pseudo_element_info.style)
                                        .get__x_lang();
                                    let quotes = quotes_for_lang(lang.0.as_ref(), 0);
                                    Some(get_quote_from_pair(
                                        item,
                                        &quotes.opening,
                                        &quotes.closing,
                                    ))
                                },
                                Quotes::MatchParent => {
                                    todo!("Disabled behind layout.css.quotes.match-parent.enabled")
                                },
                            };
                            maybe_quote.map(PseudoElementContentItem::Text)
                        },
                        ContentItem::Counter(_, style) | ContentItem::Counters(_, _, style) => {
                            // TODO: Add support for counters, this assumes a value of 0.
                            Some(PseudoElementContentItem::Text(
                                generate_counter_representation(style).to_string(),
                            ))
                        },
                        ContentItem::NoOpenQuote | ContentItem::NoCloseQuote => None,
                    }
                })
                .collect()
        },
        Content::Normal | Content::None => unreachable!(),
    }
}
