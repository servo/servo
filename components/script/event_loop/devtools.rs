/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::cell::{Ref, RefMut};
use std::collections::{BTreeSet, HashMap};
use std::fmt::Write as _;
use std::str;

use cssparser::{
    AtRuleParser, CowRcStr, DeclarationParser, Delimiter, ParseError, Parser, ParserState,
    QualifiedRuleParser, RuleBodyItemParser, RuleBodyParser, parse_important,
};
use devtools_traits::{
    AncestorData, AttrModification, AutoMargins, ComputedNodeLayout, CssDatabaseProperty,
    EventListenerInfo, GetHTMLType, MatchedRule, NodeInfo, NodeStyle, RuleModification,
    StyleSheetInfo, TimelineMarker, TimelineMarkerType,
};
use html5ever::local_name;
use js::context::{JSContext, NoGC};
use markup5ever::{LocalName, ns};
use rustc_hash::FxHashMap;
use script_bindings::cell::DomRefCell;
use script_bindings::codegen::GenericBindings::CSSRuleBinding::CSSRuleMethods;
use script_bindings::codegen::GenericBindings::NodeBinding::NodeMethods;
use script_bindings::root::Dom;
use servo_base::generic_channel::GenericSender;
use servo_base::id::PipelineId;
use servo_config::pref;
use style::properties::{NonCustomPropertyId, PropertyId};
use style::stylesheets::Origin;
use style_traits::CssType;

use crate::conversions::Convert;
use crate::dom::bindings::codegen::Bindings::CSSGroupingRuleBinding::CSSGroupingRuleMethods;
use crate::dom::bindings::codegen::Bindings::CSSLayerBlockRuleBinding::CSSLayerBlockRuleMethods;
use crate::dom::bindings::codegen::Bindings::CSSRuleListBinding::CSSRuleListMethods;
use crate::dom::bindings::codegen::Bindings::CSSStyleDeclarationBinding::CSSStyleDeclarationMethods;
use crate::dom::bindings::codegen::Bindings::CSSStylePropertiesBinding::CSSStylePropertiesMethods;
use crate::dom::bindings::codegen::Bindings::CSSStyleRuleBinding::CSSStyleRuleMethods;
use crate::dom::bindings::codegen::Bindings::CSSStyleSheetBinding::CSSStyleSheetMethods;
use crate::dom::bindings::codegen::Bindings::DOMRectBinding::DOMRectMethods;
use crate::dom::bindings::codegen::Bindings::DocumentBinding::DocumentMethods;
use crate::dom::bindings::codegen::Bindings::ElementBinding::ElementMethods;
use crate::dom::bindings::codegen::Bindings::HTMLElementBinding::HTMLElementMethods;
use crate::dom::bindings::codegen::Bindings::NodeBinding::NodeConstants;
use crate::dom::bindings::codegen::Bindings::WindowBinding::WindowMethods;
use crate::dom::bindings::inheritance::Castable;
use crate::dom::bindings::root::DomRoot;
use crate::dom::bindings::str::DOMString;
use crate::dom::bindings::trace::NoTrace;
use crate::dom::css::cssstyledeclaration::CSSStyleDeclaration;
use crate::dom::css::cssstylerule::CSSStyleRule;
use crate::dom::document::AnimationFrameCallback;
use crate::dom::element::Element;
use crate::dom::iterators::ShadowIncluding;
use crate::dom::node::{Node, NodeTraits};
use crate::dom::types::{
    CSSGroupingRule, CSSLayerBlockRule, EventTarget, HTMLElement, TrustedHTML,
};
use crate::event_loop::document_collection::DocumentCollection;
use crate::realms::enter_auto_realm;

#[cfg_attr(crown, crown::unrooted_must_root_lint::must_root)]
#[derive(JSTraceable)]
pub(crate) struct PerPipelineState {
    #[no_trace]
    pipeline: PipelineId,

    /// Maps from a node's unique ID to the Node itself
    known_nodes: FxHashMap<String, Dom<Node>>,
}

#[cfg_attr(crown, crown::unrooted_must_root_lint::must_root)]
#[derive(JSTraceable, Default)]
pub(crate) struct DevtoolsState {
    per_pipeline_state: DomRefCell<FxHashMap<NoTrace<PipelineId>, PerPipelineState>>,
}

impl PerPipelineState {
    fn register_node(&mut self, node: &Node) {
        let unique_id = node.unique_id(self.pipeline);
        self.known_nodes
            .entry(unique_id)
            .or_insert_with(|| Dom::from_ref(node));
    }
}

impl DevtoolsState {
    pub(crate) fn notify_pipeline_created(&self, pipeline: PipelineId) {
        self.per_pipeline_state.borrow_mut().insert(
            NoTrace(pipeline),
            PerPipelineState {
                pipeline,
                known_nodes: Default::default(),
            },
        );
    }
    pub(crate) fn notify_pipeline_exited(&self, pipeline: PipelineId) {
        self.per_pipeline_state
            .borrow_mut()
            .remove(&NoTrace(pipeline));
    }

    fn pipeline_state_for(&self, pipeline: PipelineId) -> Option<Ref<'_, PerPipelineState>> {
        Ref::filter_map(self.per_pipeline_state.borrow(), |state| {
            state.get(&NoTrace(pipeline))
        })
        .ok()
    }

    fn mut_pipeline_state_for<'a>(
        &'a self,
        pipeline: PipelineId,
        no_gc: &'a NoGC,
    ) -> Option<RefMut<'a, PerPipelineState>> {
        RefMut::filter_map(self.per_pipeline_state.safe_borrow_mut(no_gc), |state| {
            state.get_mut(&NoTrace(pipeline))
        })
        .ok()
    }

    pub(crate) fn wants_updates_for_node(&self, pipeline: PipelineId, node: &Node) -> bool {
        let Some(unique_id) = node.unique_id_if_already_present() else {
            // This node does not have a unique id, so clearly the devtools inspector
            // hasn't seen it before.
            return false;
        };
        self.pipeline_state_for(pipeline)
            .is_some_and(|pipeline_state| pipeline_state.known_nodes.contains_key(&unique_id))
    }

    fn find_node_by_unique_id(&self, pipeline: PipelineId, node_id: &str) -> Option<DomRoot<Node>> {
        self.pipeline_state_for(pipeline)?
            .known_nodes
            .get(node_id)
            .map(|node: &Dom<Node>| node.as_rooted())
    }
}

pub(crate) fn handle_set_timeline_markers(
    documents: &DocumentCollection,
    pipeline: PipelineId,
    marker_types: Vec<TimelineMarkerType>,
    reply: GenericSender<Option<TimelineMarker>>,
) {
    match documents.find_window(pipeline) {
        None => reply.send(None).unwrap(),
        Some(window) => window.set_devtools_timeline_markers(marker_types, reply),
    }
}

pub(crate) fn handle_drop_timeline_markers(
    documents: &DocumentCollection,
    pipeline: PipelineId,
    marker_types: Vec<TimelineMarkerType>,
) {
    if let Some(window) = documents.find_window(pipeline) {
        window.drop_devtools_timeline_markers(marker_types);
    }
}

pub(crate) fn handle_request_animation_frame(
    documents: &DocumentCollection,
    id: PipelineId,
    actor_name: String,
) {
    if let Some(doc) = documents.find_document(id) {
        doc.request_animation_frame(AnimationFrameCallback::DevtoolsFramerateTick { actor_name });
    }
}

pub(crate) fn handle_get_favicon(
    documents: &DocumentCollection,
    pipeline: PipelineId,
    reply: GenericSender<Option<Vec<u8>>>,
) {
    let favicon = documents
        .find_document(pipeline)
        .and_then(|doc| doc.favicon())
        .map(|image| image.data().to_vec());
    let _ = reply.send(favicon);
}

pub(crate) fn handle_get_css_database(reply: GenericSender<HashMap<String, CssDatabaseProperty>>) {
    let database: HashMap<_, _> = NonCustomPropertyId::iter()
        .filter(|id| PropertyId::NonCustom(*id).enabled_for_all_content())
        .map(|id| {
            let property = PropertyId::NonCustom(id);

            let supports = [
                ("color", CssType::COLOR),
                ("gradient", CssType::GRADIENT),
                ("timing-function", CssType::TIMING_FUNCTION),
            ]
            .into_iter()
            .filter(|(_, bit)| property.supports_type(*bit))
            .map(|(name, _)| name.into())
            .collect();

            let mut keywords = BTreeSet::<&'static str>::new();
            property.collect_property_completion_keywords(&mut |list| keywords.extend(list));
            let mut values: Vec<String> =
                keywords.iter().map(|keyword| (*keyword).into()).collect();

            // firefox replaces this marker with the full color name list on the client
            // avoiding sending full list of color names for every property
            if keywords.contains("transparent") {
                values.insert(0, "COLOR".into());
            }

            let (is_inherited, subproperties) = match id.longhand_or_shorthand() {
                Ok(longhand) => (longhand.inherited(), vec![longhand.name().into()]),
                Err(shorthand) => (
                    shorthand.longhands().next().is_some_and(|l| l.inherited()),
                    shorthand.longhands().map(|l| l.name().into()).collect(),
                ),
            };
            (
                id.name().into(),
                CssDatabaseProperty {
                    is_inherited,
                    values,
                    supports,
                    subproperties,
                },
            )
        })
        .collect();
    let _ = reply.send(database);
}

pub(crate) fn handle_get_event_listener_info(
    state: &DevtoolsState,
    pipeline: PipelineId,
    node_id: &str,
    reply: GenericSender<Vec<EventListenerInfo>>,
) {
    let Some(node) = state.find_node_by_unique_id(pipeline, node_id) else {
        reply.send(vec![]).unwrap();
        return;
    };

    let event_listeners = node
        .upcast::<EventTarget>()
        .summarize_event_listeners_for_devtools();
    reply.send(event_listeners).unwrap();
}

pub(crate) fn handle_get_root_node(
    cx: &mut JSContext,
    state: &DevtoolsState,
    documents: &DocumentCollection,
    pipeline: PipelineId,
    reply: GenericSender<Option<NodeInfo>>,
) {
    let info = documents
        .find_document(pipeline)
        .map(DomRoot::upcast::<Node>)
        .inspect(|node| {
            state
                .mut_pipeline_state_for(pipeline, cx.no_gc())
                .unwrap()
                .register_node(node)
        })
        .map(|document| document.upcast::<Node>().summarize(cx));
    reply.send(info).unwrap();
}

pub(crate) fn handle_get_document_element(
    cx: &mut JSContext,
    state: &DevtoolsState,
    documents: &DocumentCollection,
    pipeline: PipelineId,
    reply: GenericSender<Option<NodeInfo>>,
) {
    let info = documents
        .find_document(pipeline)
        .and_then(|document| document.GetDocumentElement())
        .inspect(|element| {
            state
                .mut_pipeline_state_for(pipeline, cx.no_gc())
                .unwrap()
                .register_node(element.upcast())
        })
        .map(|element| element.upcast::<Node>().summarize(cx));
    reply.send(info).unwrap();
}

pub(crate) fn handle_get_stylesheets(
    cx: &mut JSContext,
    documents: &DocumentCollection,
    pipeline: PipelineId,
    reply: GenericSender<Vec<StyleSheetInfo>>,
) {
    let mut stylesheets = vec![];
    if let Some(document) = documents.find_document(pipeline) {
        let node = document.upcast::<Node>();
        for i in 0..node.stylesheet_list_owner().stylesheet_count() {
            if let Some(s) = node.stylesheet_list_owner().stylesheet_at(cx, i) {
                stylesheets.push(StyleSheetInfo {
                    href: s.href().map(String::from),
                    disabled: s.disabled(),
                    title: String::from(s.title()),
                    style_sheet_index: i as i32,
                    system: s.origin() == Origin::UserAgent,
                    rule_count: s.get_rule_count(),
                });
            }
        }
    }
    reply.send(stylesheets).unwrap();
}

pub(crate) fn handle_get_stylesheet_text(
    cx: &mut JSContext,
    documents: &DocumentCollection,
    pipeline: PipelineId,
    index: i32,
    reply: GenericSender<Option<String>>,
) {
    let text = (|| {
        let document = documents.find_document(pipeline)?;
        let stylesheet = document
            .upcast::<Node>()
            .stylesheet_list_owner()
            .stylesheet_at(cx, index as usize)?;

        // For inline, Prefer the original "authored" source from the owner node (e.g., <style> tag).
        if let Some(node) = stylesheet.owner_node() {
            let text = node.upcast::<Node>().GetTextContent().unwrap_or_default();
            if !text.is_empty() {
                return Some(String::from(text));
            }
        }

        // For styles which are not inline, Reconstruct the CSS from rules.
        let rules = stylesheet.rulelist(cx);
        let mut css_text = String::new();
        for i in 0..rules.Length() {
            if let Some(rule) = rules.Item(cx, i) {
                css_text.push_str(&rule.CssText().str());
                css_text.push('\n');
            }
        }
        Some(css_text)
    })();
    reply.send(text).unwrap();
}

pub(crate) fn handle_get_children(
    cx: &mut JSContext,
    state: &DevtoolsState,
    pipeline: PipelineId,
    node_id: &str,
    reply: GenericSender<Option<Vec<NodeInfo>>>,
) {
    let Some(parent) = state.find_node_by_unique_id(pipeline, node_id) else {
        reply.send(None).unwrap();
        return;
    };
    let is_whitespace = |node: &NodeInfo| {
        node.node_type == NodeConstants::TEXT_NODE &&
            node.node_value.as_ref().is_none_or(|v| v.trim().is_empty())
    };
    let inline: Vec<_> = parent
        .children()
        .map(|child| {
            let window = child.owner_window();
            let Some(elem) = child.downcast::<Element>() else {
                return false;
            };
            let computed_style = window.GetComputedStyle(cx, elem, None);
            let display = computed_style.Display(cx);
            display == "inline"
        })
        .collect();

    let mut children = vec![];
    let mut nodes_to_register: Vec<DomRoot<Node>> = vec![];
    if let Some(shadow_root) = parent.downcast::<Element>().and_then(Element::shadow_root) &&
        (!shadow_root.is_user_agent_widget() ||
            pref!(inspector_show_servo_internal_shadow_roots))
    {
        children.push(shadow_root.upcast::<Node>().summarize(cx));
        nodes_to_register.push(DomRoot::upcast(shadow_root));
    }
    let children_iter = parent.children().enumerate().filter_map(|(i, child)| {
        // Filter whitespace only text nodes that are not inline level
        // https://firefox-source-docs.mozilla.org/devtools-user/page_inspector/how_to/examine_and_edit_html/index.html#whitespace-only-text-nodes
        let prev_inline = i > 0 && inline[i - 1];
        let next_inline = i < inline.len() - 1 && inline[i + 1];
        let is_inline_level = prev_inline && next_inline;

        let info = child.summarize(cx);
        if is_whitespace(&info) && !is_inline_level {
            return None;
        }
        nodes_to_register.push(child);

        Some(info)
    });
    children.extend(children_iter);

    let mut pipeline_state = state.mut_pipeline_state_for(pipeline, cx.no_gc()).unwrap();
    for node in &nodes_to_register {
        pipeline_state.register_node(node);
    }

    reply.send(Some(children)).unwrap();
}

pub(crate) fn handle_query_selector(
    cx: &mut JSContext,
    state: &DevtoolsState,
    pipeline: PipelineId,
    node_id: &str,
    selector: String,
    reply: GenericSender<Option<Vec<NodeInfo>>>,
) {
    let Some(node) = state.find_node_by_unique_id(pipeline, node_id) else {
        let _ = reply.send(None);
        return;
    };

    let Ok(Some(element)) = node.query_selector(cx.no_gc(), selector.as_str().into()) else {
        let _ = reply.send(None);
        return;
    };

    let nodes = element
        .upcast::<Node>()
        .inclusive_ancestors(ShadowIncluding::Yes)
        .take_while(|ancestor| ancestor != &node)
        .map(|ancestor| {
            state
                .mut_pipeline_state_for(pipeline, cx.no_gc())
                .unwrap()
                .register_node(&ancestor);
            ancestor.summarize(cx)
        })
        .collect::<Vec<_>>();

    let _ = reply.send(Some(nodes));
}

/// cssparser declaration parser; turns each declaration into `NodeStyle`; value keeps its original text and !important goes into priority
struct NodeStyleParser;

impl<'i> AtRuleParser<'i> for NodeStyleParser {
    type Prelude = ();
    type AtRule = NodeStyle;
    type Error = ();
}

impl<'i> QualifiedRuleParser<'i> for NodeStyleParser {
    type Prelude = ();
    type QualifiedRule = NodeStyle;
    type Error = ();
}

impl<'i> RuleBodyItemParser<'i, NodeStyle, ()> for NodeStyleParser {
    fn parse_declarations(&self) -> bool {
        true
    }
    fn parse_qualified(&self) -> bool {
        false
    }
}

impl<'i> DeclarationParser<'i> for NodeStyleParser {
    type Declaration = NodeStyle;
    type Error = ();

    fn parse_value(
        &mut self,
        name: CowRcStr<'i>,
        input: &mut Parser<'i>,
        _declaration_start: &ParserState,
    ) -> Result<NodeStyle, ParseError<()>> {
        let start = input.position();
        input.parse_until_before(Delimiter::Bang, |i| {
            while i.next().is_ok() {}
            Ok::<(), ParseError<()>>(())
        })?;
        let value = input.slice_from(start).trim().to_string();

        let priority = if input.try_parse(parse_important).is_ok() {
            "important".to_string()
        } else {
            String::new()
        };
        Ok(NodeStyle {
            name: name.to_string(),
            value,
            priority,
        })
    }
}

/// parses a declaration block text into Rules panel entries.
fn node_styles_from_css_text(text: &str) -> Vec<NodeStyle> {
    let mut parser = Parser::new(text);
    RuleBodyParser::new(&mut parser, &mut NodeStyleParser)
        .filter_map(Result::ok)
        .collect()
}

pub(crate) fn handle_get_attribute_style(
    _cx: &mut JSContext,
    state: &DevtoolsState,
    pipeline: PipelineId,
    node_id: &str,
    reply: GenericSender<Option<Vec<NodeStyle>>>,
) {
    let node = match state.find_node_by_unique_id(pipeline, node_id) {
        None => return reply.send(None).unwrap(),
        Some(found_node) => found_node,
    };

    let Some(elem) = node.downcast::<HTMLElement>() else {
        // the style attribute only works on html elements
        reply.send(None).unwrap();
        return;
    };

    let style_text = elem
        .upcast::<Element>()
        .get_string_attribute(&local_name!("style"));
    let msg = node_styles_from_css_text(&style_text.str());

    reply.send(Some(msg)).unwrap();
}

fn build_rule_map(
    cx: &mut JSContext,
    list: &crate::dom::css::cssrulelist::CSSRuleList,
    stylesheet_index: usize,
    ancestors: &[AncestorData],
    map: &mut HashMap<usize, MatchedRule>,
) {
    for i in 0..list.Length() {
        let Some(rule) = list.Item(cx, i) else {
            continue;
        };

        if let Some(style_rule) = rule.downcast::<CSSStyleRule>() {
            let block_id = style_rule.block_id();
            map.entry(block_id).or_insert_with(|| MatchedRule {
                selector: style_rule.SelectorText().into(),
                stylesheet_index,
                block_id,
                ancestor_data: ancestors.to_vec(),
            });
            continue;
        }

        if let Some(layer_rule) = rule.downcast::<CSSLayerBlockRule>() {
            let name = String::from(layer_rule.Name());
            let mut next = ancestors.to_vec();
            next.push(AncestorData::Layer {
                actor_id: None,
                value: (!name.is_empty()).then_some(name),
            });
            let inner = layer_rule.upcast::<CSSGroupingRule>().CssRules(cx);
            build_rule_map(cx, &inner, stylesheet_index, &next, map);
            continue;
        }

        if let Some(group_rule) = rule.downcast::<CSSGroupingRule>() {
            let inner = group_rule.CssRules(cx);
            build_rule_map(cx, &inner, stylesheet_index, ancestors, map);
        }
    }
}

fn find_rule_by_block_id(
    cx: &mut JSContext,
    list: &crate::dom::css::cssrulelist::CSSRuleList,
    target_block_id: usize,
) -> Option<DomRoot<CSSStyleRule>> {
    for i in 0..list.Length() {
        let Some(rule) = list.Item(cx, i) else {
            continue;
        };

        if let Some(style_rule) = rule.downcast::<CSSStyleRule>() {
            if style_rule.block_id() == target_block_id {
                return Some(DomRoot::from_ref(style_rule));
            }
            continue;
        }

        if let Some(group_rule) = rule.downcast::<CSSGroupingRule>() {
            let inner = group_rule.CssRules(cx);
            if let Some(found) = find_rule_by_block_id(cx, &inner, target_block_id) {
                return Some(found);
            }
        }
    }
    None
}

#[cfg_attr(crown, expect(crown::unrooted_must_root))]
pub(crate) fn handle_get_selectors(
    cx: &mut JSContext,
    state: &DevtoolsState,
    documents: &DocumentCollection,
    pipeline: PipelineId,
    node_id: &str,
    reply: GenericSender<Option<Vec<MatchedRule>>>,
) {
    let msg = (|| {
        let node = state.find_node_by_unique_id(pipeline, node_id)?;
        let elem = node.downcast::<Element>()?;
        let document = documents.find_document(pipeline)?;
        let mut realm = enter_auto_realm(cx, document.window());
        let cx = &mut realm.current_realm();
        let owner = node.stylesheet_list_owner();

        let mut decl_map = HashMap::new();
        for i in 0..owner.stylesheet_count() {
            let Some(stylesheet) = owner.stylesheet_at(cx, i) else {
                continue;
            };
            let Ok(list) = stylesheet.GetCssRules(cx) else {
                continue;
            };
            build_rule_map(cx, &list, i, &[], &mut decl_map);
        }

        let mut rules = Vec::new();
        let computed = elem.style(cx)?;

        if let Some(rule_node) = computed.rules.as_ref() {
            for rn in rule_node.self_and_ancestors() {
                if let Some(source) = rn.style_source() {
                    let ptr = source.get().raw_ptr().as_ptr() as usize;

                    if let Some(matched) = decl_map.get(&ptr) {
                        rules.push(matched.clone());
                    }
                }
            }
        }

        Some(rules)
    })();

    reply.send(msg).unwrap();
}

#[cfg_attr(crown, expect(crown::unrooted_must_root))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn handle_get_stylesheet_style(
    cx: &mut JSContext,
    state: &DevtoolsState,
    documents: &DocumentCollection,
    pipeline: PipelineId,
    node_id: &str,
    matched_rule: MatchedRule,
    reply: GenericSender<Option<Vec<NodeStyle>>>,
) {
    let msg = (|| {
        let node = state.find_node_by_unique_id(pipeline, node_id)?;
        let document = documents.find_document(pipeline)?;
        let mut realm = enter_auto_realm(cx, document.window());
        let cx = &mut realm.current_realm();
        let owner = node.stylesheet_list_owner();

        let stylesheet = owner.stylesheet_at(cx, matched_rule.stylesheet_index)?;
        let list = stylesheet.GetCssRules(cx).ok()?;

        let style_rule = find_rule_by_block_id(cx, &list, matched_rule.block_id)?;
        let declaration = style_rule.Style(cx);

        Some(node_styles_from_css_text(
            &declaration
                .upcast::<CSSStyleDeclaration>()
                .CssText(cx.no_gc())
                .str(),
        ))
    })();

    reply.send(msg).unwrap();
}

pub(crate) fn handle_get_computed_style(
    cx: &mut JSContext,
    state: &DevtoolsState,
    pipeline: PipelineId,
    node_id: &str,
    reply: GenericSender<Option<Vec<NodeStyle>>>,
) {
    let node = match state.find_node_by_unique_id(pipeline, node_id) {
        None => return reply.send(None).unwrap(),
        Some(found_node) => found_node,
    };

    let window = node.owner_window();
    let elem = node
        .downcast::<Element>()
        .expect("This should be an element");
    let computed_style = window.GetComputedStyle(cx, elem, None);
    let computed_style = computed_style.upcast::<CSSStyleDeclaration>();

    let msg = (0..computed_style.Length(cx.no_gc()))
        .map(|i| {
            let name = computed_style.Item(cx.no_gc(), i);
            NodeStyle {
                value: String::from(computed_style.GetPropertyValue(cx, name.clone())),
                priority: String::from(computed_style.GetPropertyPriority(name.clone())),
                name: String::from(name),
            }
        })
        .collect();

    reply.send(Some(msg)).unwrap();
}

pub(crate) fn handle_get_layout(
    cx: &mut JSContext,
    state: &DevtoolsState,
    pipeline: PipelineId,
    node_id: &str,
    reply: GenericSender<Option<(ComputedNodeLayout, AutoMargins)>>,
) {
    let node = match state.find_node_by_unique_id(pipeline, node_id) {
        None => return reply.send(None).unwrap(),
        Some(found_node) => found_node,
    };

    let element = node
        .downcast::<Element>()
        .expect("should be getting layout of element");

    let rect = element.GetBoundingClientRect(cx);
    let width = rect.Width() as f32;
    let height = rect.Height() as f32;

    let window = node.owner_window();
    let computed_style = window.GetComputedStyle(cx, element, None);
    let computed_layout = ComputedNodeLayout {
        display: computed_style.Display(cx).into(),
        position: computed_style.Position(cx).into(),
        z_index: computed_style.ZIndex(cx).into(),
        box_sizing: computed_style.BoxSizing(cx).into(),
        margin_top: computed_style.MarginTop(cx).into(),
        margin_right: computed_style.MarginRight(cx).into(),
        margin_bottom: computed_style.MarginBottom(cx).into(),
        margin_left: computed_style.MarginLeft(cx).into(),
        border_top_width: computed_style.BorderTopWidth(cx).into(),
        border_right_width: computed_style.BorderRightWidth(cx).into(),
        border_bottom_width: computed_style.BorderBottomWidth(cx).into(),
        border_left_width: computed_style.BorderLeftWidth(cx).into(),
        padding_top: computed_style.PaddingTop(cx).into(),
        padding_right: computed_style.PaddingRight(cx).into(),
        padding_bottom: computed_style.PaddingBottom(cx).into(),
        padding_left: computed_style.PaddingLeft(cx).into(),
        width,
        height,
    };

    let auto_margins = element.determine_auto_margins(cx);
    reply.send(Some((computed_layout, auto_margins))).unwrap();
}

pub(crate) fn handle_get_xpath(
    state: &DevtoolsState,
    pipeline: PipelineId,
    node_id: &str,
    reply: GenericSender<String>,
) {
    let Some(node) = state.find_node_by_unique_id(pipeline, node_id) else {
        return reply.send(Default::default()).unwrap();
    };

    let mut parts = node
        .inclusive_ancestors(ShadowIncluding::Yes)
        .map_while(|ancestor| {
            let Some(element) = ancestor.downcast::<Element>() else {
                // the walk stops at the document or the containing shadow root as Firefox does
                // <https://searchfox.org/firefox-main/rev/d5a9ac171453565d163a22c112adadaaf794d8ec/devtools/shared/inspector/css-logic.js#564>
                return None;
            };

            let mut result = "/".to_owned();
            if *element.namespace() != ns!(html) {
                result.push_str(element.namespace());
                result.push(':');
            }

            result.push_str(element.local_name());

            let would_node_also_match_selector = |sibling: &Node| {
                let Some(sibling) = sibling.downcast::<Element>() else {
                    return false;
                };
                sibling.namespace() == element.namespace() &&
                    sibling.local_name() == element.local_name()
            };

            let matching_elements_before = ancestor
                .preceding_siblings()
                .filter(|node| would_node_also_match_selector(node))
                .count();
            let matching_elements_after = ancestor
                .following_siblings()
                .filter(|node| would_node_also_match_selector(node))
                .count();

            if matching_elements_before + matching_elements_after != 0 {
                // Need to add an index (note that XPath uses 1-based indexing)
                write!(result, "[{}]", matching_elements_before + 1).unwrap();
            }

            Some(result)
        })
        .collect::<Vec<_>>();
    parts.reverse();

    let selector = parts.join("");

    reply.send(selector).unwrap();
}

pub(crate) fn handle_get_unique_selector(
    cx: &mut JSContext,
    state: &DevtoolsState,
    pipeline: PipelineId,
    node_id: &str,
    reply: GenericSender<String>,
) {
    let Some(node) = state.find_node_by_unique_id(pipeline, node_id) else {
        return;
    };

    if let Some(element) = node.downcast::<Element>() {
        let id = element.Id();
        if !id.is_empty() &&
            node.owner_doc().GetElementById(cx, id.clone()) == Some(DomRoot::from_ref(element))
        {
            let mut result = "#".to_owned();
            cssparser::serialize_identifier(&id.str(), &mut result).unwrap();
            let _ = reply.send(result);
            return;
        }
    }
    let mut parts = node
        .inclusive_ancestors(ShadowIncluding::Yes)
        .map_while(|ancestor| {
            let Some(element) = ancestor.downcast::<Element>() else {
                // the walk stops at the document or the containing shadow root as Firefox does
                // <https://searchfox.org/firefox-main/rev/d5a9ac171453565d163a22c112adadaaf794d8ec/devtools/shared/inspector/css-logic.js#564>
                return None;
            };

            let mut result = element.local_name().to_string();

            let would_node_also_match_selector = |sibling: &Node| {
                let Some(sibling) = sibling.downcast::<Element>() else {
                    return false;
                };
                sibling.namespace() == element.namespace() &&
                    sibling.local_name() == element.local_name()
            };

            let matching_elements_before = ancestor
                .preceding_siblings()
                .filter(|node| would_node_also_match_selector(node))
                .count();
            let matching_elements_after = ancestor
                .following_siblings()
                .filter(|node| would_node_also_match_selector(node))
                .count();

            if matching_elements_before + matching_elements_after != 0 {
                write!(result, ":nth-of-type({})", matching_elements_before + 1).unwrap();
            }

            Some(result)
        })
        .collect::<Vec<_>>();
    parts.reverse();

    let selector = parts.join(" > ");

    let _ = reply.send(selector);
}

pub(crate) fn handle_get_background_color(
    cx: &mut JSContext,
    state: &DevtoolsState,
    pipeline: PipelineId,
    node_id: &str,
    reply: GenericSender<Vec<f32>>,
) {
    let Some(node) = state.find_node_by_unique_id(pipeline, node_id) else {
        return reply.send(vec![255.0, 255.0, 255.0, 1.0]).unwrap();
    };

    let background_color = node
        .inclusive_ancestors(ShadowIncluding::Yes)
        .find_map(|ancestor| {
            let element = ancestor.downcast::<Element>()?;

            let computed_values = element.style(cx)?;

            let color =
                computed_values.resolve_color(&computed_values.get_background().background_color);

            if color.is_transparent() {
                return None;
            }

            Some(color)
        });

    let value = background_color
        .map(|color| {
            let color = color.into_srgb_legacy();

            vec![
                (color.components.0 * 255.0).round(),
                (color.components.1 * 255.0).round(),
                (color.components.2 * 255.0).round(),
                color.alpha,
            ]
        })
        .unwrap_or_else(|| vec![255.0, 255.0, 255.0, 1.0]);

    let _ = reply.send(value);
}

pub(crate) fn handle_get_inner_or_outer_html(
    cx: &mut JSContext,
    state: &DevtoolsState,
    pipeline_id: PipelineId,
    node_id: &str,
    reply: GenericSender<Option<String>>,
    html_type: GetHTMLType,
) {
    let node = state.find_node_by_unique_id(pipeline_id, node_id);

    let selector = node.and_then(|node| {
        let element = node.downcast::<Element>();

        if let Some(element) = element {
            let inner_or_outer_html = match html_type {
                GetHTMLType::InnerHTML => element.GetInnerHTML(cx),
                GetHTMLType::OuterHTML => element.GetOuterHTML(cx),
            };

            if let Ok(trusted_html) = inner_or_outer_html {
                let trusted_html_or_string = trusted_html.convert();

                let Ok(html_dom_string) = TrustedHTML::get_trusted_type_compliant_string(
                    cx,
                    &element.owner_global(),
                    trusted_html_or_string,
                    "Devtools GetInnerOrOuterHTML",
                ) else {
                    return None;
                };

                return Some(html_dom_string.to_string());
            };
        }
        Some(String::new())
    });

    reply.send(selector).unwrap();
}

pub(crate) fn handle_modify_attribute(
    cx: &mut JSContext,
    state: &DevtoolsState,
    documents: &DocumentCollection,
    pipeline: PipelineId,
    node_id: &str,
    modifications: Vec<AttrModification>,
) {
    let Some(document) = documents.find_document(pipeline) else {
        return warn!("document for pipeline id {} is not found", pipeline);
    };
    let mut realm = enter_auto_realm(cx, document.window());
    let cx = &mut realm.current_realm();

    let node = match state.find_node_by_unique_id(pipeline, node_id) {
        None => {
            return warn!(
                "node id {} for pipeline id {} is not found",
                node_id, pipeline
            );
        },
        Some(found_node) => found_node,
    };

    let elem = node
        .downcast::<Element>()
        .expect("should be getting layout of element");

    for modification in modifications {
        match modification.new_value {
            Some(string) => {
                let name = LocalName::from(modification.attribute_name);
                let value = elem.parse_attribute(&ns!(), &name, DOMString::from(string));
                elem.set_attribute(cx, &name, value);
            },
            None => elem.RemoveAttribute(cx, DOMString::from(modification.attribute_name)),
        }
    }
}

pub(crate) fn handle_modify_rule(
    cx: &mut JSContext,
    state: &DevtoolsState,
    documents: &DocumentCollection,
    pipeline: PipelineId,
    node_id: &str,
    modifications: Vec<RuleModification>,
) {
    let Some(document) = documents.find_document(pipeline) else {
        return warn!("Document for pipeline id {} is not found", pipeline);
    };
    let mut realm = enter_auto_realm(cx, document.window());
    let cx = &mut realm.current_realm();

    let Some(node) = state.find_node_by_unique_id(pipeline, node_id) else {
        return warn!(
            "Node id {} for pipeline id {} is not found",
            node_id, pipeline
        );
    };

    let elem = node
        .downcast::<HTMLElement>()
        .expect("This should be an HTMLElement");
    let style = elem.Style(cx);
    let style = style.upcast::<CSSStyleDeclaration>();

    for modification in modifications {
        let _ = style.SetProperty(
            cx,
            modification.name.into(),
            modification.value.into(),
            modification.priority.into(),
        );
    }
}

pub(crate) fn handle_highlight_dom_node(
    state: &DevtoolsState,
    documents: &DocumentCollection,
    id: PipelineId,
    node_id: Option<&str>,
) {
    let node = node_id.and_then(|node_id| {
        let node = state.find_node_by_unique_id(id, node_id);
        if node.is_none() {
            log::warn!("Node id {node_id} for pipeline id {id} is not found",);
        }
        node
    });

    if let Some(window) = documents.find_window(id) {
        window.Document().highlight_dom_node(node.as_deref());
    }
}

impl Element {
    fn determine_auto_margins(&self, cx: &mut JSContext) -> AutoMargins {
        let Some(style) = self.style(cx) else {
            return AutoMargins::default();
        };
        let margin = style.get_margin();
        AutoMargins {
            top: margin.margin_top.is_auto(),
            right: margin.margin_right.is_auto(),
            bottom: margin.margin_bottom.is_auto(),
            left: margin.margin_left.is_auto(),
        }
    }
}
