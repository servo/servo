/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! WebView API unit tests.
mod common;

use std::cell::Cell;
use std::collections::VecDeque;
use std::fmt::Write as _;
use std::rc::Rc;

use accesskit::{Action, ActionRequest, Affine, NodeId, Rect, Role, TreeId, TreeUpdate};
use accesskit_consumer::TreeChangeHandler;
use dpi::PhysicalSize;
use euclid::Scale;
use servo::{
    DiagnosticsLoggingOption, InputEvent, Key, KeyState, KeyboardEvent, LoadStatus, NamedKey, Opts,
    Preferences, Scroll, WebView, WebViewBuilder, WebViewPoint, WebViewVector,
};
use url::Url;
use webrender_api::units::{DevicePoint, DeviceVector2D};

use crate::common::{ServoTest, WebViewDelegateImpl, evaluate_javascript};

struct NoOpChangeHandler;

impl TreeChangeHandler for NoOpChangeHandler {
    fn node_added(&mut self, _: &accesskit_consumer::NodeRef) {}
    fn node_updated(&mut self, _: &accesskit_consumer::NodeRef, _: &accesskit_consumer::NodeRef) {}
    fn focus_moved(
        &mut self,
        _: Option<&accesskit_consumer::NodeRef>,
        _: Option<&accesskit_consumer::NodeRef>,
    ) {
    }
    fn node_removed(&mut self, _: &accesskit_consumer::NodeRef) {}
}

#[test]
fn test_basic_accessibility_update() {
    let servo_test = build_test();

    let delegate = Rc::new(WebViewDelegateImpl::default());
    let webview = WebViewBuilder::new(servo_test.servo(), servo_test.rendering_context.clone())
        .delegate(delegate.clone())
        .url(Url::parse("data:text/html,<!DOCTYPE html>").unwrap())
        .build();

    webview.set_accessibility_active(true);

    servo_test.spin(|| webview.load_status() != LoadStatus::Complete);

    let updates = wait_for_min_updates(&servo_test, delegate.clone(), 3);
    let tree = build_tree(updates);
    let _ = assert_tree_structure_and_get_root_web_area(&tree);
}

#[test]
fn test_activate_accessibility_after_layout() {
    let servo_test = build_test();

    let delegate = Rc::new(WebViewDelegateImpl::default());
    let webview = WebViewBuilder::new(servo_test.servo(), servo_test.rendering_context.clone())
        .delegate(delegate.clone())
        .url(Url::parse("data:text/html,<!DOCTYPE html>").unwrap())
        .build();

    servo_test.spin(|| webview.load_status() != LoadStatus::Complete);

    webview.set_accessibility_active(true);

    let updates = wait_for_min_updates(&servo_test, delegate.clone(), 3);
    let tree = build_tree(updates);
    let _ = assert_tree_structure_and_get_root_web_area(&tree);
}

#[test]
fn test_navigate_creates_new_accessibility_update() {
    let servo_test = build_test();

    let page_1_url = Url::parse("data:text/html,<!DOCTYPE html> page 1").unwrap();
    let page_2_url = Url::parse("data:text/html,<!DOCTYPE html> page 2").unwrap();

    let delegate = Rc::new(WebViewDelegateImpl::default());
    let webview = WebViewBuilder::new(servo_test.servo(), servo_test.rendering_context.clone())
        .delegate(delegate.clone())
        .url(page_1_url)
        .build();
    webview.set_accessibility_active(true);

    servo_test.spin(|| webview.load_status() != LoadStatus::Complete);

    let updates = wait_for_min_updates(&servo_test, delegate.clone(), 3);
    let mut tree = build_tree(updates);
    let root_web_area = assert_tree_structure_and_get_root_web_area(&tree);

    let result = find_first_matching_node(root_web_area, |node| {
        node.role() == accesskit::Role::TextRun
    });
    let text_node = result.expect("Should be exactly one TextRun in the tree");

    assert_eq!(text_node.value().as_deref(), Some("page 1"));

    webview.load(page_2_url.clone());
    servo_test.spin(|| webview.url() != Some(page_2_url.clone()));

    update_tree_after_min_updates(&servo_test, &delegate, &mut tree, 2);

    let root_node = tree.state().root();
    let result =
        find_first_matching_node(root_node, |node| node.role() == accesskit::Role::TextRun);
    let text_node = result.expect("Should be exactly one TextRun in the tree");

    assert_eq!(text_node.value().as_deref(), Some("page 2"));
}

// FIXME(accessibility): when clicking back and forward, we currently rely on
// layout and the accessibility tree being rebuilt from scratch, so that the full
// a11y tree can be resent.
// But if bfcache navigations stop redoing layout, or we implement incremental
// a11y tree building, this test will break.
#[test]
fn test_accessibility_after_navigate_and_back() {
    let url_1 = "data:text/html,<!DOCTYPE html> page 1";
    let (servo_test, delegate, webview, mut tree) = build_webview_and_tree(url_1);
    let root_web_area = assert_tree_structure_and_get_root_web_area(&tree);

    let result = find_all_matching_nodes_in_tree_order(root_web_area, |node| {
        node.role() == accesskit::Role::TextRun
    });
    assert_eq!(result.len(), 1);
    let text_node = result[0];

    assert_eq!(text_node.value().as_deref(), Some("page 1"));

    let url_2 = Url::parse("data:text/html,<!DOCTYPE html> page 2").unwrap();
    webview.load(url_2.clone());
    servo_test.spin(|| webview.url() != Some(url_2.clone()));

    update_tree_after_min_updates(&servo_test, &delegate, &mut tree, 3);

    let root_node = tree.state().root();
    let result = find_all_matching_nodes_in_tree_order(root_node, |node| {
        node.role() == accesskit::Role::TextRun
    });
    assert_eq!(result.len(), 1);
    let text_node = result[0];

    assert_eq!(text_node.value().as_deref(), Some("page 2"));

    webview.go_back(1);
    servo_test.spin(|| webview.url() != Some(Url::parse(url_1).unwrap()));

    update_tree_after_min_updates(&servo_test, &delegate, &mut tree, 3);

    let root_node = tree.state().root();
    let result = find_all_matching_nodes_in_tree_order(root_node, |node| {
        node.role() == accesskit::Role::TextRun
    });
    assert_eq!(result.len(), 1);
    let text_node = result[0];

    assert_eq!(text_node.value().as_deref(), Some("page 1"));
}

// TODO(accessibility): write test for resend a11y tree when clicking back or forward

#[test]
fn test_accessibility_basic_mapping() {
    let mut element_role_pairs = VecDeque::from([
        ("article", Role::Article),
        ("aside", Role::Complementary),
        ("footer", Role::ContentInfo),
        ("h1", Role::Heading),
        ("h2", Role::Heading),
        ("h3", Role::Heading),
        ("h4", Role::Heading),
        ("h5", Role::Heading),
        ("h6", Role::Heading),
        ("header", Role::Banner),
        ("hr", Role::Splitter),
        ("main", Role::Main),
        ("nav", Role::Navigation),
        ("p", Role::Paragraph),
    ]);

    let mut url: String = "data:text/html,<!DOCTYPE html>".to_owned();
    for (element, _) in element_role_pairs.iter() {
        write!(url, "<{element}></{element}>").unwrap();
    }

    let (_servo_test, _delegate, _webview, tree) = build_webview_and_tree(url.as_str());
    let body = assert_tree_structure_and_get_body_node(&tree);

    assert_eq!(body.children().len(), element_role_pairs.len());
    for child in body.children() {
        let Some((tag, role)) = element_role_pairs.pop_front() else {
            panic!("Number of children of body node should match number of tag/role pairs");
        };
        assert_eq!(child.data().html_tag(), Some(tag));
        assert_eq!(child.role(), role);
    }
    assert!(
        element_role_pairs.is_empty(),
        "Number of children of body node should match number of tag/role pairs"
    );
}

#[test]
fn test_accessibility_basic_role_from_attribute() {
    let url = "data:text/html,<!DOCTYPE html><div role='blockquote'></div>";
    let (_servo_test, _delegate, _webview, tree) = build_webview_and_tree(url);
    let body = assert_tree_structure_and_get_body_node(&tree);
    let first_child = body
        .children()
        .next()
        .expect("Body node should have at least one child.");
    assert_eq!(first_child.role(), Role::Blockquote);
}

#[test]
fn test_accessibility_html_id_from_attribute() {
    let url = "data:text/html,<!DOCTYPE html>\
               <div id='div-id'></div>\
               <h1 id='heading-id'>Servo</h1>\
               <p>No id</p>\
               <div id=''>Empty id</div>";
    let (_servo_test, _delegate, _webview, tree) = build_webview_and_tree(url);
    let body = assert_tree_structure_and_get_body_node(&tree);
    let children: Vec<_> = body.children().collect();
    assert_eq!(children.len(), 4);
    assert_eq!(children[0].data().html_id(), Some("div-id"));
    assert_eq!(children[1].data().html_id(), Some("heading-id"));
    assert_eq!(children[2].data().html_id(), None);
    // An empty id must be treated the same as no ID.
    assert_eq!(children[3].data().html_id(), None);
}

#[test]
fn test_accessibility_html_id_mutations() {
    let url = "data:text/html,<!DOCTYPE html>\
               <div id='div1'></div>\
               <h1 id='h1'>This is an h1</h1>\
               <p id='p1'></p>\
               <span></span>";
    let (servo_test, delegate, webview, mut tree) = build_webview_and_tree(url);

    let body = assert_tree_structure_and_get_body_node(&tree);
    let children: Vec<_> = body.children().collect();
    assert_eq!(children.len(), 4);
    assert_eq!(children[0].data().html_id(), Some("div1"));
    assert_eq!(children[1].data().html_id(), Some("h1"));
    assert_eq!(children[2].data().html_id(), Some("p1"));
    assert_eq!(children[3].data().html_id(), None);

    let _ = evaluate_javascript(
        &servo_test,
        webview.clone(),
        "div1.id = 'div-new-id';\
        h1.removeAttribute('id');\
        p1.id = '';\
        document.querySelector('span').id = 'span-id';",
    );

    let update = expect_single_update(&servo_test, delegate);
    assert_eq!(update.nodes.len(), 4);
    let div = find_node_matching(&update, |_id, node| node.html_tag() == Some("div"));
    assert_eq!(div.html_id(), Some("div-new-id"));
    let heading = find_node_matching(&update, |_id, node| node.html_tag() == Some("h1"));
    assert_eq!(heading.html_id(), None);
    let paragraph = find_node_matching(&update, |_id, node| node.html_tag() == Some("p"));
    assert_eq!(paragraph.html_id(), None);
    let span = find_node_matching(&update, |_id, node| node.html_tag() == Some("span"));
    assert_eq!(span.html_id(), Some("span-id"));
    tree.update_and_process_changes(update, &mut NoOpChangeHandler);

    let body = assert_tree_structure_and_get_body_node(&tree);
    let children: Vec<_> = body.children().collect();
    assert_eq!(children.len(), 4);
    assert_eq!(children[0].data().html_id(), Some("div-new-id"));
    assert_eq!(children[1].data().html_id(), None);
    assert_eq!(children[2].data().html_id(), None);
    assert_eq!(children[3].data().html_id(), Some("span-id"));
}

#[test]
fn test_accessibility_basic_name_from_contents() {
    let url = "data:text/html,<!DOCTYPE html><h1>Servo</h1>";
    let (_servo_test, _delegate, _webview, tree) = build_webview_and_tree(url);
    let body = assert_tree_structure_and_get_body_node(&tree);
    let first_child = body
        .children()
        .next()
        .expect("Body node should have at least one child.");
    assert_eq!(first_child.role(), Role::Heading);
    assert_eq!(first_child.label(), Some("Servo".to_owned()));
}

#[test]
fn test_accessibility_name_from_contents_subtree() {
    let url = "data:text/html,<!DOCTYPE html>\
               <h1>Servo aims to empower <code>developers</code> with a <em>lightweight</em>, \
               <strong>high-performance</strong> alternative for <span>embedding \
               <span>web technologies</span> in <span>applications</span></span>.</h1>";
    let (_servo_test, _delegate, _webview, tree) = build_webview_and_tree(url);

    let body = assert_tree_structure_and_get_body_node(&tree);
    let heading = body
        .children()
        .next()
        .expect("Body node should have at least one child.");
    assert_eq!(heading.role(), Role::Heading);
    let heading_children: Vec<_> = heading.children().collect();
    assert_eq!(heading_children.len(), 9);
    assert_eq!(
        heading.label(),
        Some(
            "Servo aims to empower developers with a lightweight, high-performance alternative for \
             embedding web technologies in applications."
                .to_owned()
        ),
        "Heading label should be composed of the text contents of all of its descendant text nodes"
    );
}

#[test]
fn test_accessibility_basic_mutation() {
    let url = "data:text/html,<!DOCTYPE html>\
               <h1 id='h1'>This is an h1</h1>\
               <h2 id='h2'>This is an h2</h2>";
    let (servo_test, delegate, webview, mut tree) = build_webview_and_tree(url);

    let body = assert_tree_structure_and_get_body_node(&tree);
    let children: Vec<_> = body.children().collect();
    assert_eq!(children.len(), 2);
    let h1 = children[0];
    assert_eq!(h1.label(), Some("This is an h1".to_owned()));
    let h2 = children[1];
    assert_eq!(h2.label(), Some("This is an h2".to_owned()));

    let _ = evaluate_javascript(
        &servo_test,
        webview.clone(),
        "document.getElementById('h2').remove();",
    );

    let update = expect_single_update(&servo_test, delegate);
    // The `<html>` element is also re-sent, because removing the `<h2>` made the document shorter
    // and therefore changed its bounds.
    assert_eq!(update.nodes.len(), 2);
    let body = find_body_node_in_update(&update);
    assert_eq!(body.children().len(), 1);
    tree.update_and_process_changes(update, &mut NoOpChangeHandler);

    let body = assert_tree_structure_and_get_body_node(&tree);
    let children: Vec<_> = body.children().collect();
    assert_eq!(children.len(), 1);
    let h1 = children[0];
    assert_eq!(h1.label(), Some("This is an h1".to_owned()));
}

#[test]
fn test_accessibility_after_document_element_replaced() {
    let url = "data:text/html,<!DOCTYPE html><h1>before</h1>";
    let (servo_test, delegate, webview, mut tree) = build_webview_and_tree(url);

    let body = assert_tree_structure_and_get_body_node(&tree);
    let children: Vec<_> = body.children().collect();
    assert_eq!(children.len(), 1);
    assert_eq!(children[0].role(), Role::Heading);
    assert_eq!(children[0].label(), Some("before".to_owned()));

    // Replace the `documentElement` with a new one. The nodes from the old subtree
    // must be removed from the accessibility tree, which is checked by assertions
    // in `AccessibilityTree::drop_removed_nodes`, and the tree should reflect the
    // new contents.
    let _ = evaluate_javascript(
        &servo_test,
        webview.clone(),
        "let html = document.createElement('html');\
         html.innerHTML = '<body><h2>after</h2></body>';\
         document.replaceChild(html, document.documentElement);",
    );
    update_tree_after_min_updates(&servo_test, &delegate, &mut tree, 1);

    let body = assert_tree_structure_and_get_body_node(&tree);
    let children: Vec<_> = body.children().collect();
    assert_eq!(children.len(), 1);
    assert_eq!(children[0].role(), Role::Heading);
    assert_eq!(children[0].label(), Some("after".to_owned()));
}

#[test]
fn test_accessibility_after_document_element_removed() {
    let url = "data:text/html,<!DOCTYPE html><h1>before remove</h1>";
    let (servo_test, delegate, webview, mut tree) = build_webview_and_tree(url);

    let body = assert_tree_structure_and_get_body_node(&tree);
    let children: Vec<_> = body.children().collect();
    assert_eq!(children.len(), 1);
    assert_eq!(children[0].label(), Some("before remove".to_owned()));

    // Remove the `documentElement` without replacing it. The nodes from the old subtree
    // must be removed from the accessibility tree, which is checked by assertions
    // in `AccessibilityTree::drop_removed_nodes`, and the tree should contain only
    // an empty RootWebArea node.
    let _ = evaluate_javascript(
        &servo_test,
        webview.clone(),
        "document.documentElement.remove();",
    );
    update_tree_after_min_updates(&servo_test, &delegate, &mut tree, 1);

    let root = assert_tree_structure_and_get_root_web_area(&tree);
    assert_eq!(root.children().count(), 0);
}

#[test]
fn test_accessibility_with_mutation_move_nodes() {
    let url = "data:text/html,<!DOCTYPE html>\
               <div id='div1'></div>\
               <h1 id='h1'>This is an h1</h1>\
               <h2 id='h2'>This is an h2</h2>\
               <div id='div2'></div>";
    let (servo_test, delegate, webview, mut tree) = build_webview_and_tree(url);

    let body = assert_tree_structure_and_get_body_node(&tree);
    let children: Vec<_> = body.children().collect();
    assert_eq!(children.len(), 4);
    let div1 = children[0];
    let h1 = children[1];
    let h2 = children[2];
    let div2 = children[3];
    assert_eq!(div1.role(), Role::GenericContainer);
    assert_eq!(h1.role(), Role::Heading);
    assert_eq!(h1.label(), Some("This is an h1".to_owned()));
    assert_eq!(h2.role(), Role::Heading);
    assert_eq!(h2.label(), Some("This is an h2".to_owned()));
    assert_eq!(div2.role(), Role::GenericContainer);

    // use both moveBefore and appendChild to exercise the different ways nodes move.
    let _ = evaluate_javascript(
        &servo_test,
        webview.clone(),
        "div1.moveBefore(h1,null); div2.appendChild(h2);",
    );

    let update = expect_single_update(&servo_test, delegate);
    assert_eq!(update.nodes.len(), 3);
    let divs: Vec<_> = update
        .nodes
        .iter()
        .filter(|(_, node)| node.html_tag() == Some("div"))
        .collect();
    assert_eq!(divs.len(), 2);
    for (_, div) in divs {
        assert_eq!(div.children().len(), 1);
    }
    let body = find_body_node_in_update(&update);
    assert_eq!(body.children().len(), 2);
    tree.update_and_process_changes(update, &mut NoOpChangeHandler);

    let body = assert_tree_structure_and_get_body_node(&tree);
    assert_eq!(body.children().count(), 2);
    let div1 = body.children().nth(0).unwrap();
    let div2 = body.children().nth(1).unwrap();
    assert_eq!(div1.children().count(), 1);
    assert_eq!(div2.children().count(), 1);
    let h1 = div1.children().nth(0).unwrap();
    let h2 = div2.children().nth(0).unwrap();
    assert_eq!(h1.role(), Role::Heading);
    assert_eq!(h1.label().as_deref(), Some("This is an h1"));
    assert_eq!(h2.role(), Role::Heading);
    assert_eq!(h2.label().as_deref(), Some("This is an h2"));
}

#[test]
fn test_accessibility_text_change() {
    let url = "data:text/html,<!DOCTYPE html>\
               <h1 id='h1'>This is an h1</h1>";
    let (servo_test, delegate, webview, mut tree) = build_webview_and_tree(url);

    let body = assert_tree_structure_and_get_body_node(&tree);
    let children: Vec<_> = body.children().collect();
    assert_eq!(children.len(), 1);
    let h1 = children[0];
    assert_eq!(h1.role(), Role::Heading);
    assert_eq!(h1.label(), Some("This is an h1".to_owned()));

    let _ = evaluate_javascript(
        &servo_test,
        webview.clone(),
        "h1.firstChild.appendData(', now with more text');",
    );
    let update = expect_single_update(&servo_test, delegate);
    // Appending text always re-sends the two nodes whose contents changed
    let _ = find_node_with_role(&update, Role::TextRun);
    let heading = find_node_with_role(&update, Role::Heading);
    assert_eq!(heading.children().len(), 1);
    tree.update_and_process_changes(update, &mut NoOpChangeHandler);

    let body = assert_tree_structure_and_get_body_node(&tree);
    let children: Vec<_> = body.children().collect();
    assert_eq!(children.len(), 1);
    let h1 = children[0];
    assert_eq!(h1.role(), Role::Heading);
    assert_eq!(
        h1.label(),
        Some("This is an h1, now with more text".to_owned())
    );
}

#[test]
fn test_accessibility_role_mutations() {
    let url = "data:text/html,<!DOCTYPE html>\
        <div id='div1' role='emphasis'>Servo</div>\
        <aside id='aside'>Aside</aside>\
        <main id='main' role='status'>Main</main>";
    let (servo_test, delegate, webview, mut tree) = build_webview_and_tree(url);

    let body = assert_tree_structure_and_get_body_node(&tree);
    let children: Vec<_> = body.children().collect();
    assert_eq!(children.len(), 3);
    let div = children[0];
    assert_eq!(
        div.role(),
        Role::Emphasis,
        "<div> should respect author's override"
    );
    let aside = children[1];
    assert_eq!(
        aside.role(),
        Role::Complementary,
        "<aside> should default to implicit ARIA role"
    );
    let main = children[2];
    assert_eq!(
        main.role(),
        Role::Status,
        "<main> should respect author's override"
    );

    let _ = evaluate_javascript(
        &servo_test,
        webview.clone(),
        "\
            div1.role = 'blockquote';\
            aside.role = 'presentation';\
            main.role = null;\
        ",
    );

    let update = expect_single_update(&servo_test, delegate);
    assert_eq!(update.nodes.len(), 3);
    assert_eq!(
        update.nodes[0].1.role(),
        Role::Main,
        "<main> should fallback to implicit role when explicit role is removed"
    );
    assert_eq!(
        update.nodes[1].1.role(),
        Role::Blockquote,
        "<div> should have the new explicit role"
    );
    assert_eq!(
        update.nodes[2].1.role(),
        Role::GenericContainer,
        "<aside> should use the explicit role instead of the implicit role"
    );
    tree.update_and_process_changes(update, &mut NoOpChangeHandler);
    let body = assert_tree_structure_and_get_body_node(&tree);
    let children: Vec<_> = body.children().collect();
    assert_eq!(children.len(), 3);
    assert_eq!(children[0].role(), Role::Blockquote);
    assert_eq!(children[1].role(), Role::GenericContainer);
    assert_eq!(children[2].role(), Role::Main);
}

#[test]
fn test_accessibility_partial_subtree_move_and_delete() {
    let url = "data:text/html,<!DOCTYPE html>\
               <header id='header'>\
                 <div id='div'>\
                   <h1 id='h1'>This is an h1</h1>\
                   <p id='p'>This is a paragraph</p>\
                 </div>\
               </header>\
               <article id='article'><h2 id='h2'>This is an h2</h2></article>";
    let (servo_test, delegate, webview, mut tree) = build_webview_and_tree(url);

    let body = assert_tree_structure_and_get_body_node(&tree);
    let children: Vec<_> = body.children().collect();
    assert_eq!(children.len(), 2);
    let header = children[0];
    assert_eq!(header.role(), Role::Banner);
    let h1 = find_all_matching_nodes_in_tree_order(header, |node| node.role() == Role::Heading)[0];
    assert_eq!(h1.label(), Some("This is an h1".to_owned()));
    let _p = find_all_matching_nodes_in_tree_order(header, |node| node.role() == Role::Paragraph)
        .pop()
        .expect("Should be exactly one Paragraph node");

    let article = children[1];
    assert_eq!(article.role(), Role::Article);
    let h2 = find_all_matching_nodes_in_tree_order(article, |node| node.role() == Role::Heading)[0];
    assert_eq!(h2.label(), Some("This is an h2".to_owned()));

    let _ = evaluate_javascript(
        &servo_test,
        webview.clone(),
        "article.moveBefore(div, h2);\
         article.moveBefore(h1, div);\
         p.remove();\
         header.remove();",
    );

    let body = apply_single_update_and_get_body_node(&servo_test, delegate, &mut tree);
    let children: Vec<_> = body.children().collect();
    assert_eq!(children.len(), 1);
    let article = children[0];
    assert_eq!(article.role(), Role::Article);
    let children: Vec<_> = article.children().collect();
    assert_eq!(children.len(), 3);
    let h1 = children[0];
    assert_eq!(h1.role(), Role::Heading);
    assert_eq!(h1.label(), Some("This is an h1".to_owned()));
    let div = children[1];
    assert_eq!(div.role(), Role::GenericContainer);
    let h2 = children[2];
    assert_eq!(h2.role(), Role::Heading);
    assert_eq!(h2.label(), Some("This is an h2".to_owned()));
}

#[test]
fn test_accessibility_children_of_heading_change() {
    let url = "data:text/html,<!DOCTYPE html>\
               <h2>Activating accessibility for a <code>WebView</code></h2>";
    let (servo_test, delegate, webview, mut tree) = build_webview_and_tree(url);

    let body = assert_tree_structure_and_get_body_node(&tree);
    let children: Vec<_> = body.children().collect();
    assert_eq!(children.len(), 1);
    let heading = children[0];
    assert_eq!(heading.role(), Role::Heading);
    assert_eq!(
        heading.label(),
        Some("Activating accessibility for a WebView".to_owned())
    );
    let heading_children: Vec<_> = heading.children().collect();
    assert_eq!(heading_children.len(), 2);
    assert_eq!(heading_children[0].role(), Role::TextRun);
    assert_eq!(heading_children[1].role(), Role::Code);

    let _ = evaluate_javascript(
        &servo_test,
        webview.clone(),
        "document.querySelector('code').remove();",
    );

    let body = apply_single_update_and_get_body_node(&servo_test, delegate, &mut tree);
    let heading = find_first_matching_node(body, |node| node.role() == Role::Heading)
        .expect("Heading should still be in the tree");
    assert_eq!(
        heading.label(),
        Some("Activating accessibility for a".to_owned())
    );
}

#[test]
fn test_accessibility_descendants_of_heading_change() {
    let url = "data:text/html,<!DOCTYPE html>\
               <h1>We really <em>really <strong>really</strong></em> like owls</h1>";
    let (servo_test, delegate, webview, mut tree) = build_webview_and_tree(url);

    let body = assert_tree_structure_and_get_body_node(&tree);
    let children: Vec<_> = body.children().collect();
    assert_eq!(children.len(), 1);
    let heading = children[0];
    assert_eq!(heading.role(), Role::Heading);
    assert_eq!(
        heading.label(),
        Some("We really really really like owls".to_owned())
    );
    let heading_children: Vec<_> = heading.children().collect();
    assert_eq!(heading_children.len(), 3);
    assert_eq!(heading_children[0].role(), Role::TextRun);
    assert_eq!(heading_children[1].role(), Role::Emphasis);
    assert_eq!(heading_children[2].role(), Role::TextRun);

    let em = heading_children[1];
    assert_eq!(em.children().collect::<Vec<_>>().len(), 2);

    let _ = evaluate_javascript(
        &servo_test,
        webview.clone(),
        "document.querySelector('strong').remove();",
    );

    let body = apply_single_update_and_get_body_node(&servo_test, delegate, &mut tree);
    let heading = find_first_matching_node(body, |node| node.role() == Role::Heading)
        .expect("Heading should still be in the tree");
    assert_eq!(
        heading.label(),
        Some("We really really like owls".to_owned())
    );
}

#[test]
fn test_accessibility_bounds() {
    let url = "data:text/html,<!DOCTYPE html>\
               <div id='box' style='position:absolute;left:10px;top:20px;\
               width:100px;height:50px'></div>";
    let (_servo_test, _delegate, _webview, tree) = build_webview_and_tree(url);

    let scroll_view = find_first_matching_node(tree.state().root(), |node| {
        node.role() == Role::ScrollView
    })
    .expect(
        "Tree should include a scroll view corresponding to the WebView. (covers whole viewport)",
    );
    assert_rect_eq(
        scroll_view
            .raw_bounds()
            .expect("WebView node should have bounds"),
        Rect::new(0.0, 0.0, TEST_VIEWPORT_SIZE, TEST_VIEWPORT_SIZE),
    );

    let root = assert_tree_structure_and_get_root_web_area(&tree);
    assert_rect_eq(
        root.raw_bounds().expect("RootWebArea should have bounds"),
        Rect::new(0.0, 0.0, TEST_VIEWPORT_SIZE, TEST_VIEWPORT_SIZE),
    );

    let body = find_body_node_for_root_web_area(root);
    let div = body
        .children()
        .next()
        .expect("Body node should have at least one child.");
    assert_eq!(div.data().html_tag(), Some("div"));

    // No transforms between div and container; bounds are viewport-relative CSS pixels
    let expected = Rect::new(10.0, 20.0, 110.0, 70.0);
    assert_rect_eq(div.raw_bounds().expect("div should have bounds"), expected);
    assert_rect_eq(
        div.bounding_box().expect("div should have a bounding box"),
        expected,
    );
}

#[test]
fn test_accessibility_webview_bounds_updated_after_hidpi_change() {
    let (servo_test, delegate, webview, mut tree) =
        build_webview_and_tree("data:text/html,<!DOCTYPE html>");

    webview.set_hidpi_scale_factor(Scale::new(2.0));

    // There are two tree updates - one for the change in the WebView's scale & bounds
    // and another for the grafted tree after the layout viewport size changes.
    update_tree_after_min_updates(&servo_test, &delegate, &mut tree, 2);

    let scroll_view =
        find_first_matching_node(tree.state().root(), |node| node.role() == Role::ScrollView)
            .expect("Tree should include a scroll view corresponding to the WebView");
    assert_rect_eq(
        scroll_view
            .raw_bounds()
            .expect("WebView node should have bounds"),
        Rect::new(0.0, 0.0, TEST_VIEWPORT_SIZE / 2.0, TEST_VIEWPORT_SIZE / 2.0),
    );

    let root = assert_tree_structure_and_get_root_web_area(&tree);
    assert_rect_eq(
        root.raw_bounds().expect("RootWebArea should have bounds"),
        Rect::new(0.0, 0.0, TEST_VIEWPORT_SIZE / 2.0, TEST_VIEWPORT_SIZE / 2.0),
    );
    assert_rect_eq(
        root.bounding_box()
            .expect("RootWebArea should have a bounding box"),
        Rect::new(0.0, 0.0, TEST_VIEWPORT_SIZE, TEST_VIEWPORT_SIZE),
    );
}

#[test]
fn test_accessibility_root_web_area_bounds_updated_after_resize() {
    let url = "data:text/html,<!DOCTYPE html><div style='width:100px;height:100px'></div>";
    let (servo_test, delegate, webview, mut tree) = build_webview_and_tree(url);

    let root = assert_tree_structure_and_get_root_web_area(&tree);
    assert_rect_eq(
        root.raw_bounds().expect("RootWebArea should have bounds"),
        Rect::new(0.0, 0.0, TEST_VIEWPORT_SIZE, TEST_VIEWPORT_SIZE),
    );

    webview.resize(PhysicalSize::new(600, 400));

    // There are two tree updates - one for the change in the WebView's bounds
    // and another for the grafted tree after the layout viewport size changes.
    update_tree_after_min_updates(&servo_test, &delegate, &mut tree, 2);

    let root = assert_tree_structure_and_get_root_web_area(&tree);
    assert_rect_eq(
        root.raw_bounds()
            .expect("RootWebArea should have bounds after resize"),
        Rect::new(0.0, 0.0, 600.0, 400.0),
    );
}

#[test]
fn test_accessibility_text_run_bounds() {
    let url = "data:text/html,<!DOCTYPE html>\
               <h1 style='position:absolute;left:0;top:0;margin:0;\
               width:300px;height:40px'>Servo</h1>";
    let (_servo_test, _delegate, _webview, tree) = build_webview_and_tree(url);

    let body = assert_tree_structure_and_get_body_node(&tree);
    let heading = body
        .children()
        .next()
        .expect("Body node should have at least one child.");
    assert_eq!(heading.role(), Role::Heading);
    assert_rect_eq(
        heading.raw_bounds().expect("heading should have bounds"),
        Rect::new(0.0, 0.0, 300.0, 40.0),
    );

    // TODO(accessibility): Text nodes have no layout box of their own, so no bounds are computed
    // for them yet. They should eventually get the union of the rectangles of their own
    // `Fragment::Text` fragments. This assertion demonstrates the current behaviour; flip it once
    // text run bounds are implemented. See #47164.
    let text_run = find_first_matching_node(heading, |node| node.role() == Role::TextRun)
        .expect("Heading should contain a TextRun");
    assert!(
        text_run.raw_bounds().is_none(),
        "TextRun bounds are not implemented yet, but got {:?}",
        text_run.raw_bounds()
    );
}

#[test]
fn test_accessibility_bounds_omitted_for_display_contents() {
    let url = "data:text/html,<!DOCTYPE html>\
               <div style='position:absolute;left:0;top:0;width:200px;height:30px'>\
               <span style='display:contents'>hello</span></div>";
    let (_servo_test, _delegate, _webview, tree) = build_webview_and_tree(url);

    let body = assert_tree_structure_and_get_body_node(&tree);
    let div = body
        .children()
        .next()
        .expect("Body node should have at least one child.");
    assert_rect_eq(
        div.raw_bounds().expect("div should have bounds"),
        Rect::new(0.0, 0.0, 200.0, 30.0),
    );

    // TODO(accessibility): A `display: contents` element generates no box, so no bounds are
    // computed for it yet. Other engines (Blink, WebKit, Gecko) compute its bounds as the union of
    // the bounding boxes of its rendered descendants. This test demonstrates the current
    // behaviour; flip these assertions once that is implemented. See #47163.
    let span = find_first_matching_node(body, |node| node.data().html_tag() == Some("span"))
        .expect("Document should contain the `display: contents` span");
    assert!(
        span.raw_bounds().is_none(),
        "`display: contents` bounds are not implemented yet, but got {:?}",
        span.raw_bounds()
    );
    let text_run = find_first_matching_node(span, |node| node.role() == Role::TextRun)
        .expect("The `display: contents` span should contain a TextRun");
    assert!(
        text_run.raw_bounds().is_none(),
        "TextRun bounds are not implemented yet, but got {:?}",
        text_run.raw_bounds()
    );
}

#[test]
fn test_accessibility_bounds_omitted_for_display_none() {
    // display: none: no geometry, text must not inherit ancestor bounds
    let url = "data:text/html,<!DOCTYPE html>\
               <div style='position:absolute;left:0;top:0;width:200px;height:30px'>\
               <span id='hidden' style='display:none'>hidden</span></div>";
    let (_servo_test, _delegate, _webview, tree) = build_webview_and_tree(url);

    let root = assert_tree_structure_and_get_root_web_area(&tree);
    for node in find_all_matching_nodes_in_tree_order(root, |node| {
        node.data().html_tag() == Some("span") || node.role() == Role::TextRun
    }) {
        assert!(
            node.raw_bounds().is_none(),
            "`display: none` content should have no bounds, but {:?} had {:?}",
            node.role(),
            node.raw_bounds()
        );
    }
}

#[test]
fn test_accessibility_bounds_updated_after_relayout() {
    let url = "data:text/html,<!DOCTYPE html>\
               <div id='box' style='position:absolute;left:10px;top:20px;\
               width:100px;height:50px'></div>";
    let (servo_test, delegate, webview, mut tree) = build_webview_and_tree(url);

    let body = assert_tree_structure_and_get_body_node(&tree);
    let div = body.children().next().expect("Should have a div child");
    let div_id = div.locate().0; // Maps to layout's NodeId
    assert_rect_eq(
        div.raw_bounds().expect("div should have bounds"),
        Rect::new(10.0, 20.0, 110.0, 70.0),
    );

    // Relayout with geometry changes auto-refreshes accessibility tree
    let _ = evaluate_javascript(
        &servo_test,
        webview.clone(),
        "const box = document.getElementById('box');\
         box.style.left = '30px'; box.style.width = '200px';",
    );

    let update = expect_single_update(&servo_test, delegate);
    assert_eq!(update.nodes.len(), 1);
    let (updated_node_id, updated_node) = &update.nodes[0];
    assert_eq!(*updated_node_id, div_id);
    let expected = Rect::new(30.0, 20.0, 230.0, 70.0);
    assert_rect_eq(updated_node.bounds().expect("div have bounds"), expected);

    tree.update_and_process_changes(update, &mut NoOpChangeHandler);
    let body = assert_tree_structure_and_get_body_node(&tree);
    let div = body.children().next().expect("Should have a div child");
    assert_rect_eq(div.raw_bounds().expect("div should have bounds"), expected);
}

#[test]
fn test_accessibility_bounds_updated_after_renderer_scroll() {
    let url = "data:text/html,<!DOCTYPE html>\
               <main style='position:absolute;left:10px;top:100px;\
               width:100px;height:50px'>Target</main>\
               <div style='width:2000px;height:2000px'></div>";
    let (servo_test, delegate, webview, mut tree) = build_webview_and_tree(url);

    let root = assert_tree_structure_and_get_root_web_area(&tree);
    let main = find_first_matching_node(root, |node| node.role() == Role::Main)
        .expect("Document should contain a main element");
    assert_rect_eq(
        main.raw_bounds().expect("main should have bounds"),
        Rect::new(10.0, 100.0, 110.0, 150.0),
    );

    // A positive delta reveals more content at the bottom and right, so this is equivalent to
    // `window.scrollTo(20, 40)`.
    webview.notify_scroll_event(
        Scroll::Delta(WebViewVector::Device(DeviceVector2D::new(20.0, 40.0))),
        WebViewPoint::Device(DevicePoint::new(250.0, 250.0)),
    );
    update_tree_after_min_updates(&servo_test, &delegate, &mut tree, 1);
    let root = assert_tree_structure_and_get_root_web_area(&tree);
    let main = find_first_matching_node(root, |node| node.role() == Role::Main)
        .expect("Document should contain a main element");
    let expected = Rect::new(-10.0, 60.0, 90.0, 110.0);
    assert_rect_eq(
        main.bounding_box().expect("main should have bounds"),
        expected,
    );
}

#[test]
fn test_accessibility_bounds_updated_after_script_scroll() {
    let url = "data:text/html,<!DOCTYPE html>\
               <main style='position:absolute;left:10px;top:100px;\
               width:100px;height:50px'>Target</main>\
               <div style='width:2000px;height:2000px'></div>";
    let (servo_test, delegate, webview, mut tree) = build_webview_and_tree(url);

    let root = assert_tree_structure_and_get_root_web_area(&tree);
    let main = find_first_matching_node(root, |node| node.role() == Role::Main)
        .expect("Document should contain a main element");
    assert_rect_eq(
        main.raw_bounds().expect("main should have bounds"),
        Rect::new(10.0, 100.0, 110.0, 150.0),
    );

    // Scrolling the viewport down and to the right shifts every viewport-relative bound up and to
    // the left by the same amount, mirroring `..._after_renderer_scroll` but driven from script.
    let _ = evaluate_javascript(&servo_test, webview.clone(), "window.scrollTo(20, 40);");
    update_tree_after_min_updates(&servo_test, &delegate, &mut tree, 1);
    let root = assert_tree_structure_and_get_root_web_area(&tree);
    let main = find_first_matching_node(root, |node| node.role() == Role::Main)
        .expect("Document should contain a main element");
    let expected = Rect::new(-10.0, 60.0, 90.0, 110.0);
    assert_rect_eq(
        main.bounding_box().expect("main should have bounds"),
        expected,
    );
}

#[test]
fn test_accessibility_build_initial_tree_after_scroll() {
    let servo_test = build_test();
    let url = "data:text/html,<!DOCTYPE html>\
               <main style='position:absolute;left:10px;top:100px;\
               width:100px;height:50px'>Target</main>\
               <div style='width:2000px;height:2000px'></div>";
    let delegate = Rc::new(WebViewDelegateImpl::default());
    let webview = WebViewBuilder::new(servo_test.servo(), servo_test.rendering_context.clone())
        .delegate(delegate.clone())
        .url(Url::parse(url).unwrap())
        .build();
    servo_test.spin(|| webview.load_status() != LoadStatus::Complete);

    // A scroll injected before the scene is built is silently dropped, and the
    // tree asserted below would be the one built without it.
    wait_for_webview_scene_to_be_up_to_date(&servo_test, &webview);
    webview.notify_scroll_event(
        Scroll::Delta(WebViewVector::Device(DeviceVector2D::new(20.0, 40.0))),
        WebViewPoint::Device(DevicePoint::new(250.0, 250.0)),
    );
    wait_for_webview_scene_to_be_up_to_date(&servo_test, &webview);

    webview.set_accessibility_active(true);

    let updates = wait_for_min_updates(&servo_test, delegate.clone(), 2);
    let tree = build_tree(updates);
    let root = assert_tree_structure_and_get_root_web_area(&tree);
    let main = find_first_matching_node(root, |node| node.role() == Role::Main)
        .expect("Document should contain a main element");
    let expected = Rect::new(-10.0, 60.0, 90.0, 110.0);
    assert_rect_eq(
        main.bounding_box().expect("main should have bounds"),
        expected,
    );
}

#[test]
fn test_accessibility_unchanged_bounds_are_not_resent() {
    // Absolutely positioned elements; resizing one doesn't affect the other
    let url = "data:text/html,<!DOCTYPE html>\
               <section id='a' style='position:absolute;left:0;top:0;width:10px;height:10px'>\
                 <article id='c'></article>\
               </section>\
               <footer id='b' style='position:absolute;left:100px;top:100px;\
               width:10px;height:10px'></footer>";
    let (servo_test, delegate, webview, tree) = build_webview_and_tree(url);

    let body = assert_tree_structure_and_get_body_node(&tree);
    let children: Vec<_> = body.children().collect();
    assert_eq!(children.len(), 2);
    let (node_a, node_b) = (children[0], children[1]);
    assert_rect_eq(
        node_a.raw_bounds().expect("a should have bounds"),
        Rect::new(0.0, 0.0, 10.0, 10.0),
    );
    assert_rect_eq(
        node_b.raw_bounds().expect("b should have bounds"),
        Rect::new(100.0, 100.0, 110.0, 110.0),
    );
    let node_b_id = node_b.locate().0;

    let _ = evaluate_javascript(
        &servo_test,
        webview.clone(),
        "document.getElementById('a').style.width = '50px';",
    );

    let update = expect_single_update(&servo_test, delegate.clone());
    let resent_ids: Vec<NodeId> = update.nodes.iter().map(|(id, _)| *id).collect();
    assert!(
        !resent_ids.contains(&node_b_id),
        "A node whose bounds did not change should not be re-serialized, but got {resent_ids:?}"
    );
}

#[test]
fn test_accessibility_bounds_are_computed_for_inline_elements() {
    let url = "data:text/html,<!DOCTYPE html>\
               <h1>We really <em>really <strong>really</strong></em> like owls</h1>";

    let (_servo_test, _delegate, _webview, tree) = build_webview_and_tree(url);
    let root = assert_tree_structure_and_get_root_web_area(&tree);

    let heading = find_first_matching_node(root, |node| node.role() == Role::Heading)
        .expect("Should be exactly one heading");
    assert_eq!(
        heading.label(),
        Some("We really really really like owls".to_owned())
    );
    assert!(heading.has_bounds());

    let em = find_first_matching_node(heading, |node| node.role() == Role::Emphasis)
        .expect("Heading should have one Emphasis child");
    assert!(em.has_bounds());

    let strong = find_first_matching_node(em, |node| node.role() == Role::Strong)
        .expect("<em> should have one Strong child");
    assert!(strong.has_bounds());
}

#[test]
fn test_accessibility_update_failed_layout_from_layout_root() {
    // Absolutely positioned elements create layout roots during incremental update.
    let url = "data:text/html,<!DOCTYPE html>\
               <section id='a' style='position:absolute;left:0;top:0;width:10px;height:10px'>\
                 <article id='b' style='position:absolute;top:20px;left:20px;\
                                        width:20px;height:20px;'></article>\
               </section>\
               <footer id='c' style='position:absolute;left:100px;top:100px;\
                                     width:10px;height:10px'></footer>";
    let (servo_test, delegate, webview, tree) = build_webview_and_tree(url);

    let body = assert_tree_structure_and_get_body_node(&tree);
    let children: Vec<_> = body.children().collect();
    assert_eq!(children.len(), 2);
    let (node_a, node_c) = (children[0], children[1]);
    assert_rect_eq(
        node_a.raw_bounds().expect("a should have bounds"),
        Rect::new(0.0, 0.0, 10.0, 10.0),
    );
    assert_rect_eq(
        node_c.raw_bounds().expect("c should have bounds"),
        Rect::new(100.0, 100.0, 110.0, 110.0),
    );
    let node_a_id = node_a.locate().0;

    let a_children: Vec<_> = node_a.children().collect();
    let node_b = a_children[0];
    assert_rect_eq(
        node_b.raw_bounds().expect("b should have bounds"),
        Rect::new(20.0, 20.0, 40.0, 40.0),
    );
    let node_b_id = node_b.locate().0;

    // Making `b` position: fixed will cause layout from the layout root at `a` to fail, triggering
    // relayout from the root.
    let _ = evaluate_javascript(
        &servo_test,
        webview.clone(),
        "b.style.position = 'fixed'; \
         b.style.width = '30px'; \
         a.style.width = '50px';",
    );

    let update = expect_single_update(&servo_test, delegate.clone());

    // This test really passes if:
    // a) there's no hang because the accessibility tree never updates, and
    // b) the integrity checks in the accessibility tree pass,
    // but let's check the new bounds anyway.

    assert_eq!(update.nodes.len(), 2);

    let node_a = find_node_matching(&update, |&id, _node| id == node_a_id);
    let node_a_bounds = node_a.bounds().expect("a should have bounds after update");
    assert_rect_eq(node_a_bounds, Rect::new(0.0, 0.0, 50.0, 10.0));

    let node_b = find_node_matching(&update, |&id, _node| id == node_b_id);
    let node_b_bounds = node_b.bounds().expect("b should have bounds after update");
    assert_rect_eq(node_b_bounds, Rect::new(20.0, 20.0, 50.0, 40.0));
}

#[test]
fn test_accessibility_bounds_changed_by_sibling() {
    let url = "data:text/html,<!DOCTYPE HTML>\
               <body style='margin:0;'>\
               <main id=main style='width:100px;height:100px;'></main>\
               <footer id=footer style='width:100px;height:100px;'>Hello</footer>\
               </body>";

    let (servo_test, delegate, webview, tree) = build_webview_and_tree(url);
    let root = assert_tree_structure_and_get_root_web_area(&tree);
    // The RootWebArea's bounds must match the viewport.
    assert_rect_eq(
        root.raw_bounds().expect("RootWebArea should have bounds"),
        Rect::new(0.0, 0.0, TEST_VIEWPORT_SIZE, TEST_VIEWPORT_SIZE),
    );

    let body = find_body_node_for_root_web_area(root);
    assert_rect_eq(
        body.raw_bounds().expect("body should have bounds"),
        Rect::new(0.0, 0.0, TEST_VIEWPORT_SIZE, 200.0),
    );
    let children: Vec<_> = body.children().collect();
    assert_eq!(children.len(), 2);
    let (main, footer) = (children[0], children[1]);
    assert_rect_eq(
        main.raw_bounds().expect("main should have bounds"),
        Rect::new(0.0, 0.0, 100.0, 100.0),
    );
    assert_rect_eq(
        footer.raw_bounds().expect("footer should have bounds"),
        Rect::new(0.0, 100.0, 100.0, 200.0),
    );
    let main_id = main.locate().0;
    let footer_id = footer.locate().0;

    let _ = evaluate_javascript(&servo_test, webview.clone(), "main.style.height = '200px';");

    let update = expect_single_update(&servo_test, delegate.clone());

    assert!(
        !update
            .nodes
            .iter()
            .any(|(_, node)| node.role() == Role::RootWebArea),
        "RootWebArea bounds should not change when only page content height changes"
    );

    let body = find_body_node_in_update(&update);
    assert_rect_eq(
        body.bounds().expect("body should have bounds after update"),
        Rect::new(0.0, 0.0, TEST_VIEWPORT_SIZE, 300.0),
    );

    let main = find_node_matching(&update, |&id, _node| id == main_id);
    let main_bounds = main.bounds().expect("main should have bounds after update");
    assert_rect_eq(main_bounds, Rect::new(0.0, 0.0, 100.0, 200.0));

    let footer = find_node_matching(&update, |&id, _node| id == footer_id);
    let footer_bounds = footer
        .bounds()
        .expect("footer should have bounds after update");
    assert_rect_eq(footer_bounds, Rect::new(0.0, 200.0, 100.0, 300.0));
}

#[test]
fn test_accessibility_layout_root_node_also_changed() {
    // Absolutely positioned divs create layout roots; if the DOM content of a layout root also
    // changes, we need to make sure both types of damage are handled.
    let url = "data:text/html,<!DOCTYPE html>\
               <article id='a' style='margin:0;position:absolute;left:0;top:0;width:10px;height:10px'>\
                 <p id='c' style='margin:0;width:10px;height:10px'>c</p>\
               </article>\
               <footer id='b' style='position:absolute;left:100px;top:100px;\
                                     width:10px;height:10px'></footer>";

    let (servo_test, delegate, webview, tree) = build_webview_and_tree(url);
    let body = assert_tree_structure_and_get_body_node(&tree);
    let children: Vec<_> = body.children().collect();
    assert_eq!(children.len(), 2);
    let (node_a, node_b) = (children[0], children[1]);
    assert_rect_eq(
        node_a.raw_bounds().expect("a should have bounds"),
        Rect::new(0.0, 0.0, 10.0, 10.0),
    );
    let node_a_id = node_a.locate().0;

    assert_rect_eq(
        node_b.raw_bounds().expect("b should have bounds"),
        Rect::new(100.0, 100.0, 110.0, 110.0),
    );

    let node_a_children: Vec<_> = node_a.children().collect();
    assert_eq!(node_a_children.len(), 1);
    let node_c = node_a_children[0];
    assert_rect_eq(
        node_c.raw_bounds().expect("c should have bounds"),
        Rect::new(0.0, 0.0, 10.0, 10.0),
    );
    let node_c_id = node_c.locate().0;

    // Change a's role, and also c's width. This should mean a has damage both from the DOM change
    // (adding the role attribute), and from layout (as a layout root when layout is changing, due
    // to the change in c).
    let js = "a.setAttribute('role', 'main'); \
         c.style.width = '20px';";
    let _ = evaluate_javascript(&servo_test, webview.clone(), js);

    let update = expect_single_update(&servo_test, delegate);

    // Should be node a (new role), node c (bounds updated).
    assert_eq!(update.nodes.len(), 2);

    // Check that node a's role was indeed changed.
    let node_a_update = find_node_matching(&update, |&id, _node| id == node_a_id);
    assert_eq!(node_a_update.role(), Role::Main);

    // Check that node c's bounds were indeed updated.
    let node_c_update = find_node_matching(&update, |&id, _node| id == node_c_id);
    let node_c_bounds = node_c_update
        .bounds()
        .expect("Node c should have bounds after update");
    assert_rect_eq(node_c_bounds, Rect::new(0.0, 0.0, 20.0, 10.0));
}

#[test]
fn test_accessibility_display_none_change() {
    let url = "data:text/html,<!DOCTYPE html>\
               <style>section.subdued em { display: none }</style>
               <section class='subdued'><h1>We <em>really</em> love the web</h1></section>";
    let (servo_test, delegate, webview, mut tree) = build_webview_and_tree(url);

    let root = assert_tree_structure_and_get_root_web_area(&tree);
    let heading = find_first_matching_node(root, |node| node.role() == Role::Heading)
        .expect("Should have a heading");
    let heading_children: Vec<_> = heading.children().collect();
    assert_eq!(heading_children.len(), 3);
    let em = heading_children[1];
    assert_eq!(em.is_hidden(), true);
    assert_eq!(heading.label(), Some("We love the web".to_owned()));

    // Test that making previously-hidden content visible works correctly.
    let _ = evaluate_javascript(
        &servo_test,
        webview.clone(),
        "document.querySelector('section').removeAttribute('class');",
    );

    let update = expect_single_update(&servo_test, delegate.clone());
    tree.update_and_process_changes(update, &mut NoOpChangeHandler);

    let root = assert_tree_structure_and_get_root_web_area(&tree);
    let heading = find_first_matching_node(root, |node| node.role() == Role::Heading)
        .expect("Heading should still be in the tree");
    // Un-hiding the <em> should change the computed text of the heading
    assert_eq!(heading.label(), Some("We really love the web".to_owned()));
    let heading_children: Vec<_> = heading.children().collect();
    assert_eq!(heading_children.len(), 3);
    let em = heading_children[1];
    assert_eq!(em.is_hidden(), false);

    // Test that changing a node in a hidden subtree is picked up, even though the node is hidden.
    let _ = evaluate_javascript(
        &servo_test,
        webview.clone(),
        "document.querySelector('section').className = 'subdued';\
         document.querySelector('em').firstChild.appendData(', really');",
    );

    let update = expect_single_update(&servo_test, delegate.clone());
    tree.update_and_process_changes(update, &mut NoOpChangeHandler);

    let root = assert_tree_structure_and_get_root_web_area(&tree);
    let heading = find_first_matching_node(root, |node| node.role() == Role::Heading)
        .expect("Heading should still be in the tree");
    // Hiding the <em> should change the computed text of the heading
    assert_eq!(heading.label(), Some("We love the web".to_owned()));
    let heading_children: Vec<_> = heading.children().collect();
    assert_eq!(heading_children.len(), 3);
    let em = heading_children[1];
    assert_eq!(em.is_hidden(), true);

    // Make the previously added text content visible to ensure it was added correctly.
    let _ = evaluate_javascript(
        &servo_test,
        webview.clone(),
        "document.querySelector('section').removeAttribute('class');",
    );

    let mut updates = wait_for_min_updates(&servo_test, delegate, 1);
    assert_eq!(updates.len(), 1);
    let update = updates.pop().expect("Guaranteed by assert above");
    tree.update_and_process_changes(update, &mut NoOpChangeHandler);

    let root = assert_tree_structure_and_get_root_web_area(&tree);
    let heading = find_first_matching_node(root, |node| node.role() == Role::Heading)
        .expect("Heading should still be in the tree");
    // Un-hiding the <em> should change the computed text of the heading, and the new text should be
    // present
    assert_eq!(
        heading.label(),
        Some("We really, really love the web".to_owned())
    );
    let heading_children: Vec<_> = heading.children().collect();
    assert_eq!(heading_children.len(), 3);
    let em = heading_children[1];
    assert_eq!(em.is_hidden(), false);
}

#[test]
fn test_accessibility_display_none_change_scroll() {
    let url = "data:text/html,<!DOCTYPE html>\
               <body style='margin:0;'>\
                  <main id='main' style='width:1000px;height:100px;\
                                         overflow:scroll'>\
                    <article style='width:1000px;height:50px;'></article>\
                    <div style='width:1000px;height:2000px'></div>\
                    <aside id='aside' style='width:1000px;height:50px;'></aside>\
                  </main>\
               </body>";

    let (servo_test, delegate, webview, mut tree) = build_webview_and_tree(url);
    let root = assert_tree_structure_and_get_root_web_area(&tree);

    let main = find_first_matching_node(root, |node| node.role() == Role::Main)
        .expect("Document should contain a main element");
    assert_rect_eq(
        main.bounding_box().expect("main should have bounds"),
        Rect::new(0.0, 0.0, 1000.0, 100.0),
    );

    let article = find_first_matching_node(root, |node| node.role() == Role::Article)
        .expect("Document should contain an article");
    let article_id = article.locate().0;
    assert_rect_eq(
        article.bounding_box().expect("article should have bounds"),
        Rect::new(0.0, 0.0, 1000.0, 50.0),
    );

    let div = find_first_matching_node(root, |node| node.data().html_tag() == Some("div"))
        .expect("Document should contain a div");
    let div_id = div.locate().0;

    let aside = find_first_matching_node(root, |node| node.role() == Role::Complementary)
        .expect("Document should contain an aside");
    assert_rect_eq(
        aside.bounding_box().expect("aside should have bounds"),
        Rect::new(0.0, 2050.0, 1000.0, 2100.0),
    );
    let aside_id = aside.locate().0;

    let _ = evaluate_javascript(
        &servo_test,
        webview.clone(),
        "aside.style.display = 'none';",
    );

    let update = expect_single_update(&servo_test, delegate.clone());
    assert_eq!(update.nodes.len(), 1, "only <aside> should be updated");
    let _ = find_node_matching(&update, |id, _node| id == &aside_id);

    tree.update_and_process_changes(update, &mut NoOpChangeHandler);
    let root = assert_tree_structure_and_get_root_web_area(&tree);
    let aside = find_first_matching_node(root, |node| node.role() == Role::Complementary)
        .expect("Aside should stil be present");
    assert_eq!(aside.is_hidden(), true);
    assert_eq!(aside.bounding_box(), None);

    let _ = evaluate_javascript(&servo_test, webview.clone(), "main.scrollTo(0, 500);");

    let update = expect_single_update(&servo_test, delegate.clone());
    assert_eq!(
        update.nodes.len(),
        2,
        "only <article> and <div> should be updated"
    );
    let transform = Affine::translate((0.0, -500.0));
    let article_data = find_node_matching(&update, |id, _node| id == &article_id);
    assert_eq!(article_data.transform(), Some(&transform));
    let div_data = find_node_matching(&update, |id, _node| id == &div_id);
    assert_eq!(div_data.transform(), Some(&transform));

    tree.update_and_process_changes(update, &mut NoOpChangeHandler);
    let root = assert_tree_structure_and_get_root_web_area(&tree);
    let article = find_first_matching_node(root, |node| node.role() == Role::Article)
        .expect("Document should contain an article");
    assert_rect_eq(
        article.bounding_box().expect("article should have bounds"),
        Rect::new(0.0, -500.0, 1000.0, -450.0),
    );
    let _ = evaluate_javascript(
        &servo_test,
        webview.clone(),
        "aside.style.removeProperty('display');",
    );

    let update = expect_single_update(&servo_test, delegate);
    assert_eq!(update.nodes.len(), 1, "only <aside> should be updated");
    let aside_data = find_node_matching(&update, |id, _node| id == &aside_id);
    assert_eq!(aside_data.transform(), Some(&transform));

    tree.update_and_process_changes(update, &mut NoOpChangeHandler);
    let root = assert_tree_structure_and_get_root_web_area(&tree);
    let aside = find_first_matching_node(root, |node| node.role() == Role::Complementary)
        .expect("Document should contain an aside");
    assert_eq!(aside.is_hidden(), false);
    assert_rect_eq(
        aside.bounding_box().expect("aside should have bounds"),
        Rect::new(0.0, 1550.0, 1000.0, 1600.0),
    );
}

#[test]
fn test_accessibility_a_element_with_href_mapping_static() {
    let url = "data:text/html,<!DOCTYPE html>\
               <a href='about:blank'>this is a link</a>";
    let (_servo_test, _delegate, _webview, tree) = build_webview_and_tree(url);

    let root = assert_tree_structure_and_get_root_web_area(&tree);
    let anchor = find_first_matching_node(root, |node| node.data().html_tag() == Some("a"))
        .expect("Should be one <a> element");

    assert_eq!(anchor.role(), Role::Link);
    assert_eq!(anchor.url(), Some("about:blank"));
    assert_eq!(anchor.data().supports_action(Action::Click), true);
    assert_eq!(anchor.data().supports_action(Action::Focus), true);
    assert_eq!(anchor.data().supports_action(Action::Blur), true);
}

#[test]
fn test_accessibility_a_element_with_no_href_mapping_static() {
    let url = "data:text/html,<!DOCTYPE html>\
               <a>ceci n'est pas un lien</a>";
    let (_servo_test, _delegate, _webview, tree) = build_webview_and_tree(url);

    let root = assert_tree_structure_and_get_root_web_area(&tree);
    let anchor = find_first_matching_node(root, |node| node.data().html_tag() == Some("a"))
        .expect("Should be one <a> element");

    assert_eq!(anchor.role(), Role::GenericContainer);
    assert_eq!(anchor.url(), None);
    assert_eq!(anchor.data().supports_action(Action::Click), false);
    assert_eq!(anchor.data().supports_action(Action::Focus), false);
    assert_eq!(anchor.data().supports_action(Action::Blur), false);
}

#[test]
fn test_accessibility_a_element_with_href_and_link_role() {
    let url = "data:text/html,<!DOCTYPE html>\
               <a href='about:blank' role='link'>this is a link</a>";
    let (_servo_test, _delegate, _webview, tree) = build_webview_and_tree(url);

    let root = assert_tree_structure_and_get_root_web_area(&tree);
    let anchor = find_first_matching_node(root, |node| node.data().html_tag() == Some("a"))
        .expect("Should be one <a> element");

    assert_eq!(anchor.role(), Role::Link);
    assert_eq!(anchor.url(), Some("about:blank"));
    assert_eq!(anchor.data().supports_action(Action::Click), true);
    assert_eq!(anchor.data().supports_action(Action::Focus), true);
    assert_eq!(anchor.data().supports_action(Action::Blur), true);
}

#[test]
fn test_accessibility_a_element_with_href_and_none_role() {
    let url = "data:text/html,<!DOCTYPE html>\
               <a href='about:blank' role='none'>this is a link</a>";
    let (_servo_test, _delegate, _webview, tree) = build_webview_and_tree(url);

    let root = assert_tree_structure_and_get_root_web_area(&tree);
    let anchor = find_first_matching_node(root, |node| node.data().html_tag() == Some("a"))
        .expect("Should be one <a> element");

    assert_eq!(anchor.role(), Role::GenericContainer);
    assert_eq!(anchor.url(), None);
    assert_eq!(anchor.data().supports_action(Action::Click), true);
    assert_eq!(anchor.data().supports_action(Action::Focus), true);
    assert_eq!(anchor.data().supports_action(Action::Blur), true);
}

#[test]
fn test_accessibility_a_element_with_no_href_and_link_role() {
    let url = "data:text/html,<!DOCTYPE html>\
               <a role='link'>this is a link</a>";
    let (_servo_test, _delegate, _webview, tree) = build_webview_and_tree(url);

    let root = assert_tree_structure_and_get_root_web_area(&tree);
    let anchor = find_first_matching_node(root, |node| node.data().html_tag() == Some("a"))
        .expect("Should be one <a> element");

    assert_eq!(anchor.role(), Role::Link);
    assert_eq!(anchor.url(), None);
    assert_eq!(anchor.data().supports_action(Action::Click), false);
    assert_eq!(anchor.data().supports_action(Action::Focus), false);
    assert_eq!(anchor.data().supports_action(Action::Blur), false);
}

#[test]
fn test_accessibility_a_element_dynamic() {
    let url = "data:text/html,<!DOCTYPE html>\
               <a id='a'>banana</a>";
    let (servo_test, delegate, webview, mut tree) = build_webview_and_tree(url);

    {
        let root = assert_tree_structure_and_get_root_web_area(&tree);
        let anchor = find_first_matching_node(root, |node| node.data().html_tag() == Some("a"))
            .expect("Should be one <a> element");

        assert_eq!(anchor.role(), Role::GenericContainer);
        assert_eq!(anchor.url(), None);
        assert_eq!(anchor.data().supports_action(Action::Click), false);
        assert_eq!(anchor.data().supports_action(Action::Focus), false);
        assert_eq!(anchor.data().supports_action(Action::Blur), false);
    }

    let _ = evaluate_javascript(&servo_test, webview.clone(), "a.href = 'about:blank';");

    update_tree_after_min_updates(&servo_test, &delegate, &mut tree, 1);

    {
        let root = assert_tree_structure_and_get_root_web_area(&tree);
        let anchor = find_first_matching_node(root, |node| node.data().html_tag() == Some("a"))
            .expect("Should be one <a> element");

        assert_eq!(anchor.role(), Role::Link);
        assert_eq!(anchor.url(), Some("about:blank"));
        assert_eq!(anchor.data().supports_action(Action::Click), true);
        assert_eq!(anchor.data().supports_action(Action::Focus), true);
        assert_eq!(anchor.data().supports_action(Action::Blur), true);
    }

    let _ = evaluate_javascript(
        &servo_test,
        webview.clone(),
        "a.href = 'https://servo.org';",
    );

    update_tree_after_min_updates(&servo_test, &delegate, &mut tree, 1);

    {
        let root = assert_tree_structure_and_get_root_web_area(&tree);
        let anchor = find_first_matching_node(root, |node| node.data().html_tag() == Some("a"))
            .expect("Should be one <a> element");

        assert_eq!(anchor.role(), Role::Link);
        assert_eq!(anchor.url(), Some("https://servo.org"));
        assert_eq!(anchor.data().supports_action(Action::Click), true);
        assert_eq!(anchor.data().supports_action(Action::Focus), true);
        assert_eq!(anchor.data().supports_action(Action::Blur), true);
    }

    let _ = evaluate_javascript(&servo_test, webview.clone(), "a.removeAttribute('href');");

    update_tree_after_min_updates(&servo_test, &delegate, &mut tree, 1);

    {
        let root = assert_tree_structure_and_get_root_web_area(&tree);
        let anchor = find_first_matching_node(root, |node| node.data().html_tag() == Some("a"))
            .expect("Should be one <a> element");

        assert_eq!(anchor.role(), Role::GenericContainer);
        assert_eq!(anchor.url(), None);
        assert_eq!(anchor.data().supports_action(Action::Click), false);
        assert_eq!(anchor.data().supports_action(Action::Focus), false);
        assert_eq!(anchor.data().supports_action(Action::Blur), false);
    }
}

#[test]
fn test_accessibility_click_link() {
    let url = "data:text/html,<!DOCTYPE html>\
               <a id='link' href='data:text/html,just%20a%20text%20node'>this is a link</a>";
    let (servo_test, delegate, _webview, mut tree) = build_webview_and_tree(url);

    let body = assert_tree_structure_and_get_body_node(&tree);
    let children: Vec<_> = body.children().collect();
    assert_eq!(children.len(), 1);
    let link = children[0];
    assert_eq!(link.role(), Role::Link);
    assert_eq!(link.label(), Some("this is a link".to_owned()));

    let (target_node, target_tree) = link.locate();
    let action_request = ActionRequest {
        action: Action::Click,
        target_tree,
        target_node,
        data: None,
    };

    servo_test
        .servo
        .forward_accessibility_action(action_request);

    // Graft node, new pipeline, focus graft node.
    update_tree_after_min_updates(&servo_test, &delegate, &mut tree, 3);
    let body = assert_tree_structure_and_get_body_node(&tree);
    let children: Vec<_> = body.children().collect();
    let text = children[0];
    assert_eq!(text.role(), Role::TextRun);
    assert_eq!(text.value(), Some("just a text node".to_owned()));
}

#[test]
fn test_accessibility_focus_moves() {
    let url = "data:text/html,<!DOCTYPE html>\
               <a id='link' href='%23main'>Skip to main content</a>\
               <nav>\
                   <a id='news' href='/news'>News</a>\
                   <a id='contact' href='/contact'>Contact</a>\
               </nav>\
               <main id='main'>\
                   <p>\
                       <a href='https://servo.org'>Servo</a> aims to empower developers\
                   </p>\
               </main>";
    let (servo_test, delegate, webview, mut tree) = build_webview_and_tree(url);

    let focused_node = tree.state().focus().expect("Should be a focused node");
    assert_eq!(
        focused_node.role(),
        Role::RootWebArea,
        "Focus is on the document node on initial page load"
    );

    press_tab_key(&webview);

    let updates = wait_for_min_updates(&servo_test, delegate.clone(), 1);
    for update in updates {
        tree.update_and_process_changes(update, &mut NoOpChangeHandler);
    }

    let focused_node = tree.state().focus().expect("Should be a focused node");
    assert_eq!(
        focused_node.label(),
        Some("Skip to main content".to_owned()),
        "Focus is on skip link after pressing tab"
    );

    // Click the skip link
    let (target_node, target_tree) = focused_node.locate();
    let action_request = ActionRequest {
        action: Action::Click,
        target_tree,
        target_node,
        data: None,
    };

    servo_test
        .servo
        .forward_accessibility_action(action_request);

    let updates = wait_for_min_updates(&servo_test, delegate.clone(), 2);
    for update in updates {
        tree.update_and_process_changes(update, &mut NoOpChangeHandler);
    }

    let focused_node = tree.state().focus().expect("Should be a focused node");
    assert_eq!(
        focused_node.role(),
        Role::RootWebArea,
        "Focus is back on the document node after clicking skip link"
    );

    press_tab_key(&webview);

    let updates = wait_for_min_updates(&servo_test, delegate.clone(), 1);
    for update in updates {
        tree.update_and_process_changes(update, &mut NoOpChangeHandler);
    }

    let focused_node = tree.state().focus().expect("Should be a focused node");
    assert_eq!(
        focused_node.label(),
        Some("Servo".to_owned()),
        "Focus is on Servo link after pressing tab"
    );

    // Move focus using JavaScript
    let _ = evaluate_javascript(&servo_test, webview.clone(), "contact.focus();");

    let updates = wait_for_min_updates(&servo_test, delegate.clone(), 1);
    for update in updates {
        tree.update_and_process_changes(update, &mut NoOpChangeHandler);
    }

    let focused_node = tree.state().focus().expect("Should be a focused node");
    assert_eq!(
        focused_node.label(),
        Some("Contact".to_owned()),
        "Focus is on Contact link after focusing it programatically"
    );
}

#[test]
fn test_accessibility_only_irrelevant_whitespace_hidden_static() {
    let url = "data:text/html,<!DOCTYPE html>
               <div><a id='link' href='%23main'>Skip to main content</a></div>
               <nav>
                   <a id='news' href='/news'><span>News</span> <span> and updates</span></a>
                   <a id='services' href='/services'>Services </a>
                   <a id='contact' href='/contact'>Contact</a>
                   <a id='about' href='/about'>About</a>
                   <span></span>
               </nav>
               <footer>
                   <a id='disclaimer' href='/disclaimer'>Disclaimer</a>
               </footer>
               ";
    let (_servo_test, _delegate, _webview, tree) = build_webview_and_tree(url);

    let body = assert_tree_structure_and_get_body_node(&tree);
    let root_children: Vec<_> = body.children().collect();
    // <a>, space, <nav>, space, <footer>
    assert_eq!(root_children.len(), 5);
    let whitespace = root_children[1];
    assert_eq!(whitespace.role(), Role::TextRun);
    assert_eq!(
        whitespace.is_hidden(),
        true,
        "Whitespace before <nav> is irrelevant because <nav> is a container"
    );
    let whitespace = root_children[3];
    assert_eq!(whitespace.role(), Role::TextRun);
    assert_eq!(
        whitespace.is_hidden(),
        true,
        "Whitespace after <nav> is irrelevant because <nav> is a container"
    );

    let nav = root_children[2];
    let all_whitespace = find_all_matching_nodes_in_tree_order(nav, |node| {
        node.role() == Role::TextRun && node.value().is_none_or(|value| value.trim().is_empty())
    });
    assert_eq!(all_whitespace.len(), 7);

    // This may change if we end up being able to check bounds for text nodes and use that as a more
    // authoritative signal for whether the node should be hidden.
    // Asserting it here so we can tell when/if it changes based on future work.
    assert_eq!(
        all_whitespace[0].is_hidden(),
        false,
        "First whitespace should probably be hidden because it precedes any actual text in the\
         container, but it does have 'rendered' text, so it's not hidden."
    );

    // This illustrates the difference that using the rendered text for all nodes makes.
    assert_eq!(
        all_whitespace[2].is_hidden(),
        false,
        "Second whitespace is *relevant*, because \" and updates\" gets normalised to \
         \"and updates\"."
    );

    assert_eq!(
        all_whitespace[2].is_hidden(),
        false,
        "Third whitespace is *relevant* because it comes between \" and updates\" and \"Services \"."
    );
    assert_eq!(
        all_whitespace[3].is_hidden(),
        true,
        "Fourth whitespace is irrelevant because it comes after \"Services \"."
    );
    assert_eq!(
        all_whitespace[4].is_hidden(),
        false,
        "Fifth whitespace is *relevant* because it comes between \"Contact\" and \"About\"."
    );

    // This also may change if we end up being able to check bounds.
    assert_eq!(
        all_whitespace[5].is_hidden(),
        false,
        "Sixth whitespace also has rendered text, so it isn't hidden, but it probably doesn't have \
         bounds."
    );

    assert_eq!(
        all_whitespace[6].is_hidden(),
        true,
        "Seventh whitespace is irrelevant because it's between a whitespace-only node and the end \
         of the container."
    );
}

#[test]
fn test_accessibility_only_irrelevant_whitespace_hidden_mutation() {
    let url = "data:text/html,<!DOCTYPE html>
               <nav>
                 <a id='news' href='/news'><span>News </span> <span>and updates</span></a>
                 <a id='services' href='/services'>Services</a>
               </nav>
               <main>
                 <p id='beginning'>In the beginning,</p>
               </main>";
    let (servo_test, delegate, webview, mut tree) = build_webview_and_tree(url);

    let body = assert_tree_structure_and_get_body_node(&tree);
    let root_children: Vec<_> = body.children().collect();
    // <nav>, space, <main>
    assert_eq!(root_children.len(), 3);
    let root_whitespace = root_children[1];
    assert_eq!(root_whitespace.role(), Role::TextRun);
    assert_eq!(
        root_whitespace.is_hidden(),
        true,
        "Space between <nav> and <main> should be hidden."
    );

    let nav = root_children[0];
    assert_eq!(nav.role(), Role::Navigation);
    let nav_children: Vec<_> = nav.children().collect();
    // space, <a>, space, <a>, space
    assert_eq!(nav_children.len(), 5);

    let nav_whitespace_1 = nav_children[0];
    assert_eq!(nav_whitespace_1.role(), Role::TextRun);
    // This assert is mostly just here to notice if anything changes in future.
    assert_eq!(
        nav_whitespace_1.is_hidden(),
        false,
        "First whitespace should probably be hidden because it precedes any actual text in the\
         container, but it does have 'rendered' text, so it's not hidden."
    );

    let nav_whitespace_2 = nav_children[2];
    assert_eq!(nav_whitespace_2.role(), Role::TextRun);
    assert_eq!(
        nav_whitespace_2.is_hidden(),
        false,
        "Space between the two links should not be hidden."
    );

    let nav_whitespace_3 = nav_children[4];
    assert_eq!(nav_whitespace_3.role(), Role::TextRun);
    // This assert is also mostly just here to notice if anything changes in future.
    assert_eq!(
        nav_whitespace_3.is_hidden(),
        false,
        "Similarly to first whitespace, last whitespace seems like it should be hidden, but it \
         isn't."
    );

    let news = nav_children[1];
    assert_eq!(news.label(), Some("News and updates".to_owned()));
    let news_children: Vec<_> = news.children().collect();
    // <span>, space, <span>
    assert_eq!(news_children.len(), 3);
    let news_span = news_children[0];
    let news_text = news_span
        .children()
        .next()
        .expect("<span>News </span> should have one text child");
    // For some reason, "News " isn't normalised to "News"
    assert_eq!(news_text.value(), Some("News ".to_owned()));
    let news_whitespace = news_children[1];
    assert_eq!(news_whitespace.role(), Role::TextRun);
    assert_eq!(
        news_whitespace.is_hidden(),
        true,
        "Whitespace betwen \"News \" and \"and updates\" is hidden, because \"News \" ends with a
         space."
    );

    // Remove space at the end of "News "
    let _ = evaluate_javascript(
        &servo_test,
        webview.clone(),
        "news.firstElementChild.firstChild.deleteData(4, 1);",
    );

    let update = expect_single_update(&servo_test, delegate.clone());
    tree.update_and_process_changes(update, &mut NoOpChangeHandler);
    let body = assert_tree_structure_and_get_body_node(&tree);

    let root_children: Vec<_> = body.children().collect();
    let nav = root_children[0];
    let nav_children: Vec<_> = nav.children().collect();
    let news = nav_children[1];
    assert_eq!(news.label(), Some("News and updates".to_owned()));

    let news_children: Vec<_> = news.children().collect();
    assert_eq!(news_children.len(), 3);
    let news_span = news_children[0];
    let news_text = news_span
        .children()
        .next()
        .expect("<span>News</span> should have one text child");
    // For some reason, "News " isn't normalised to "News"
    assert_eq!(news_text.value(), Some("News".to_owned()));

    let news_whitespace = news_children[1];
    assert_eq!(news_whitespace.role(), Role::TextRun);
    assert_eq!(
        news_whitespace.is_hidden(),
        false,
        "Whitespace betwen \"News\" and \"and updates\" is not hidden."
    );

    // Add a space at the end of "News"
    let _ = evaluate_javascript(
        &servo_test,
        webview.clone(),
        "news.firstElementChild.firstChild.appendData(' ');",
    );
    let update = expect_single_update(&servo_test, delegate);
    tree.update_and_process_changes(update, &mut NoOpChangeHandler);
    let body = assert_tree_structure_and_get_body_node(&tree);

    let root_children: Vec<_> = body.children().collect();
    let nav = root_children[0];
    let nav_children: Vec<_> = nav.children().collect();
    let news = nav_children[1];
    assert_eq!(news.label(), Some("News  and updates".to_owned()));

    let news_children: Vec<_> = news.children().collect();
    assert_eq!(news_children.len(), 3);
    let news_span = news_children[0];
    let news_text = news_span
        .children()
        .next()
        .expect("<span>News </span> should have one text child");
    assert_eq!(news_text.value(), Some("News ".to_owned()));

    let news_whitespace = news_children[1];
    assert_eq!(news_whitespace.role(), Role::TextRun);

    // This might be a bug in whitespace collapsing?
    assert_eq!(
        news_whitespace.is_hidden(),
        false,
        "Whitespace betwen \"News \" and \"and updates\" is not hidden."
    );
}

#[test]
fn test_accessibility_heading_levels() {
    // TODO: This would be better as a WPT test, but that's blocked on either the "Accessibility
    // Properties" WebDriver API (being experimentally prototyped in Chrome/Firefox at time of
    // writing), or being able to run AAMTests (#43993).
    let url = "data:text/html,<!DOCTYPE html>\
               <h1>Heading 1</h1>\
               <h2>Heading 2</h2>\
               <h3>Heading 3</h3>\
               <h4>Heading 4</h4>\
               <h5>Heading 5</h5>\
               <h6>Heading 6</h6>";

    let (_servo_test, _delegate, _webview, tree) = build_webview_and_tree(url);
    let body = assert_tree_structure_and_get_body_node(&tree);

    let headings: Vec<_> = body.children().collect();
    for (heading, level) in headings.iter().zip(1usize..6usize) {
        assert_eq!(heading.role(), Role::Heading);
        assert_eq!(heading.level(), Some(level));
    }
}
#[test]
fn test_accessibility_focus_action() {
    let url = "data:text/html,<!DOCTYPE html>\
               <section>\
                 <h2>Today's featured picture</h2>\
                 <p>\
                   The <a href='/Pacific_flying_fox'>Pacific flying fox</a> \
                   (<i>Pteropus tonganus</i>) is a species of bat in the family Pteropodidae.\
                 </p>\
               </section>";

    let (servo_test, delegate, _webview, mut tree) = build_webview_and_tree(url);
    let root = assert_tree_structure_and_get_root_web_area(&tree);

    let link = find_first_matching_node(root, |node| node.role() == Role::Link)
        .expect("Should be exactly one Link");
    assert_eq!(link.is_focused(), false);
    assert_eq!(link.is_focusable(&accesskit_consumer::common_filter), true);

    let (target_node, target_tree) = link.locate();
    let request = ActionRequest {
        action: Action::Focus,
        target_tree,
        target_node,
        data: None,
    };
    servo_test.servo.forward_accessibility_action(request);

    // The first update is a no-op; the second sets the new focused node.
    update_tree_after_min_updates(&servo_test, &delegate, &mut tree, 2);
    let root = assert_tree_structure_and_get_root_web_area(&tree);
    let link = find_first_matching_node(root, |node| node.role() == Role::Link)
        .expect("Should be at least one Link");
    assert_eq!(link.is_focused(), true);

    let heading = find_first_matching_node(root, |node| node.role() == Role::Heading)
        .expect("Should be one Heading");
    assert_eq!(heading.is_focused(), false);
    assert_eq!(
        heading.is_focusable(&accesskit_consumer::common_filter),
        false
    );

    let (target_node, target_tree) = heading.locate();
    let action = Action::Focus;
    let request = ActionRequest {
        action,
        target_tree,
        target_node,
        data: None,
    };
    servo_test.servo.forward_accessibility_action(request);

    // Just a no-op update ensuring the tree is up to date before attempting a focus action.
    update_tree_after_min_updates(&servo_test, &delegate, &mut tree, 1);
    let root = assert_tree_structure_and_get_root_web_area(&tree);
    let heading = find_first_matching_node(root, |node| node.role() == Role::Heading)
        .expect("Should be one Heading");

    assert_eq!(heading.is_focused(), false);
    assert_eq!(
        heading.is_focusable(&accesskit_consumer::common_filter),
        false
    );

    // Link should still be focused after attempting to focus the heading.
    let link = find_first_matching_node(root, |node| node.role() == Role::Link)
        .expect("Should be exactly one Link");
    assert_eq!(link.is_focused(), true);
}

#[test]
fn test_accessibility_scroll_into_view_action() {
    let url = "data:text/html,<!DOCTYPE html>\
               <body style='margin: 0'>\
                 <main style='height: 2000px;'>\
                   <h1 style='margin: 0;'>Servo</h1>\
                 </main>\
                 <div style='height: 2000px; width: 5000px;'>\
                   <span style='display: inline-block; width: 2000px;'></span>\
                   <a href='/coc'>Code of Conduct</a>\
                   <span style='display: inline-block; width: 2000px;'></span>\
                 </div>\
               </body>";

    let (servo_test, delegate, _webview, mut tree) = build_webview_and_tree(url);
    let root = assert_tree_structure_and_get_root_web_area(&tree);

    let link = find_first_matching_node(root, |node| node.role() == Role::Link)
        .expect("Should be exactly one Link");

    // Before scrolling, <main> is at the top of the viewport. The link is immediately below, pushed
    // 2000px to the right by the preceding <span>.
    let link_bounds = link.bounding_box().expect("Link should have bounds");
    assert_approx_eq(link_bounds.min_y(), 2000.0, 0.5);
    assert_approx_eq(link_bounds.min_x(), 2000.0, 0.5);

    let (target_node, target_tree) = link.locate();
    let action = Action::ScrollIntoView;
    let request = ActionRequest {
        action,
        target_tree,
        target_node,
        data: None,
    };
    servo_test.servo.forward_accessibility_action(request);

    // The first update is a no-op; the second updates the scroll offsets.
    update_tree_after_min_updates(&servo_test, &delegate, &mut tree, 2);
    let root = assert_tree_structure_and_get_root_web_area(&tree);

    let link = find_first_matching_node(root, |node| node.role() == Role::Link)
        .expect("Should be exactly one Link");

    // After the link is scrolled into view, it's at the top right of the viewport.
    let link_bounds = link.bounding_box().expect("Link should have bounds");
    assert_approx_eq(link_bounds.min_y(), 0.0, 0.5);
    assert_approx_eq(
        link_bounds.max_x(),
        servo_test.rendering_context.size().width as f64,
        0.5,
    );
}

#[test]
fn test_aria_label_dynamic() {
    let url = "data:text/html,<!DOCTYPE html>\
               <h1>Heading 1</h1>\
               <h2>Heading 2</h2>";
    let (servo_test, delegate, webview, mut tree) = build_webview_and_tree(url);

    let body = assert_tree_structure_and_get_body_node(&tree);
    let headings: Vec<_> = body.children().collect();
    let heading_1 = headings[0];
    assert_eq!(heading_1.label(), Some("Heading 1".to_owned()));

    let heading_2 = headings[1];
    assert_eq!(heading_2.label(), Some("Heading 2".to_owned()));

    // Override the name of Heading 2 using aria-label. (Leave Heading 1 alone to test tree
    // integrity when label is unchanged during a tree update).
    let _ = evaluate_javascript(
        &servo_test,
        webview.clone(),
        "document.querySelector('h2').ariaLabel = 'Chapter 1'",
    );
    let update = expect_single_update(&servo_test, delegate.clone());
    tree.update_and_process_changes(update, &mut NoOpChangeHandler);
    let body = assert_tree_structure_and_get_body_node(&tree);

    let headings: Vec<_> = body.children().collect();
    let heading_1 = headings[0];
    assert_eq!(heading_1.label(), Some("Heading 1".to_owned()));

    let heading_2 = headings[1];
    assert_eq!(heading_2.label(), Some("Chapter 1".to_owned()));

    // Now set aria-label on Heading 1 to empty string.
    let _ = evaluate_javascript(
        &servo_test,
        webview.clone(),
        "document.querySelector('h1').ariaLabel = ''",
    );
    let update = expect_single_update(&servo_test, delegate.clone());
    tree.update_and_process_changes(update, &mut NoOpChangeHandler);
    let body = assert_tree_structure_and_get_body_node(&tree);

    let headings: Vec<_> = body.children().collect();
    let heading_1 = headings[0];
    assert_eq!(heading_1.label(), Some("Heading 1".to_owned()));

    let heading_2 = headings[1];
    assert_eq!(heading_2.label(), Some("Chapter 1".to_owned()));

    // Finally, remove `aria-label` on Heading 2
    let _ = evaluate_javascript(
        &servo_test,
        webview.clone(),
        "document.querySelector('h2').removeAttribute('aria-label')",
    );
    let update = expect_single_update(&servo_test, delegate.clone());
    tree.update_and_process_changes(update, &mut NoOpChangeHandler);
    let body = assert_tree_structure_and_get_body_node(&tree);

    let headings: Vec<_> = body.children().collect();
    let heading_1 = headings[0];
    assert_eq!(heading_1.label(), Some("Heading 1".to_owned()));

    let heading_2 = headings[1];
    assert_eq!(heading_2.label(), Some("Heading 2".to_owned()));
}

#[test]
fn test_selection_from_dom() {
    let url = "data:text/html,<!DOCTYPE html>\
               <h1 id=h1>\
                 When the Times Darken (Bertolt Brecht)\
               </h1>\
               <p id=p>\
                 When the times darken<br>\
                 will there be singing even then?<br>\
                 There will be singing even then.<br>\
                 Of how the times darken.\
               </p>";
    let (servo_test, delegate, webview, mut tree) = build_webview_and_tree(url);

    let _ = evaluate_javascript(
        &servo_test,
        webview.clone(),
        "document.getSelection().setBaseAndExtent(h1, 0, p, 0);",
    );

    let update = expect_single_update(&servo_test, delegate.clone());
    tree.update_and_process_changes(update, &mut NoOpChangeHandler);
    let root_web_area = assert_tree_structure_and_get_root_web_area(&tree);

    let selection = root_web_area
        .text_selection()
        .expect("Should have a text selection on the document root");
    assert_eq!(selection.text(), "When the Times Darken (Bertolt Brecht)");

    let _ = evaluate_javascript(
        &servo_test,
        webview.clone(),
        "document.getSelection().collapseToEnd()",
    );

    let update = expect_single_update(&servo_test, delegate.clone());
    tree.update_and_process_changes(update, &mut NoOpChangeHandler);
    let root_web_area = assert_tree_structure_and_get_root_web_area(&tree);

    let selection = root_web_area
        .text_selection()
        .expect("Should have a text selection on the document root");
    assert_eq!(selection.text(), "");
    let p = find_first_matching_node(root_web_area, |node| node.html_id() == Some("p"))
        .expect("Should be a node with ID p");
    let p_text = p.deepest_first_child().expect("p has text children");
    assert_eq!(selection.start().inner_node().id(), p_text.id());
    assert_eq!(selection.start(), selection.end());

    let _ = evaluate_javascript(
        &servo_test,
        webview.clone(),
        "document.getSelection().setBaseAndExtent(p.childNodes[2], 22, p.childNodes[4], 10);",
    );

    let update = expect_single_update(&servo_test, delegate.clone());
    tree.update_and_process_changes(update, &mut NoOpChangeHandler);
    let root_web_area = assert_tree_structure_and_get_root_web_area(&tree);

    let selection = root_web_area
        .text_selection()
        .expect("Should have a text selection on the document root");
    assert_eq!(selection.text(), "even then?\nThere will");

    let _ = evaluate_javascript(
        &servo_test,
        webview.clone(),
        "document.getSelection().empty();",
    );

    let update = expect_single_update(&servo_test, delegate.clone());
    tree.update_and_process_changes(update, &mut NoOpChangeHandler);
    let root_web_area = assert_tree_structure_and_get_root_web_area(&tree);

    let selection = root_web_area.text_selection();
    assert!(selection.is_none());

    let _ = evaluate_javascript(
        &servo_test,
        webview.clone(),
        "document.getSelection().setBaseAndExtent(document, 0, document, 0);",
    );

    let update = expect_single_update(&servo_test, delegate.clone());
    tree.update_and_process_changes(update, &mut NoOpChangeHandler);
    let root_web_area = assert_tree_structure_and_get_root_web_area(&tree);

    let selection = root_web_area
        .text_selection()
        .expect("Should have a text selection on the document root");
    assert_eq!(selection.text(), "");
    let h1 = find_first_matching_node(root_web_area, |node| node.html_id() == Some("h1"))
        .expect("Should be a node with ID h1");
    let h1_text = h1.deepest_first_child().expect("h1 has text children");
    assert_eq!(selection.start().inner_node().id(), h1_text.id());
    assert_eq!(selection.start(), selection.end());
}

// ************************************************************************************************
// If you're adding a new test here, consider adding a matching test in
// tests/wpt/mozilla/tests/accessibility-tree/
// ************************************************************************************************

/// Rendering context size in device pixels (HiDPI scale = 1.0 in tests, so also CSS pixels).
const TEST_VIEWPORT_SIZE: f64 = 500.0;

/// Find the single node with the given role in a [`TreeUpdate`]. The order of the nodes in an
/// update is unspecified, so tests must not depend on it.
#[track_caller]
fn find_node_with_role(update: &TreeUpdate, role: Role) -> &accesskit::Node {
    find_node_matching(update, |_, node| node.role() == role)
}

/// Find the single node matching the given predicate in a [`TreeUpdate`].
#[track_caller]
fn find_node_matching(
    update: &TreeUpdate,
    mut predicate: impl FnMut(&NodeId, &accesskit::Node) -> bool,
) -> &accesskit::Node {
    let mut matches = update.nodes.iter().filter(|(id, node)| predicate(id, node));
    let node = matches
        .next()
        .expect("Exactly one node should match predicate");
    assert!(
        matches.next().is_none(),
        "Exactly one node should match predicate"
    );
    &node.1
}

#[track_caller]
fn assert_rect_eq(actual: Rect, expected: Rect) {
    // Bounds are converted from `Au`, which has a resolution of 1/60th of a CSS pixel.
    const EPSILON: f64 = 0.05;
    assert!(
        (actual.x0 - expected.x0).abs() < EPSILON &&
            (actual.y0 - expected.y0).abs() < EPSILON &&
            (actual.x1 - expected.x1).abs() < EPSILON &&
            (actual.y1 - expected.y1).abs() < EPSILON,
        "expected bounds {expected:?} but got {actual:?}"
    );
}

#[track_caller]
fn assert_approx_eq(actual: f64, expected: f64, epsilon: f64) {
    let delta = (actual - expected).abs();
    assert!(
        delta <= epsilon,
        "Δ {actual} vs {expected} ({delta}) > {epsilon}",
    );
}

fn build_test() -> ServoTest {
    ServoTest::new_with_builder(|builder| {
        let preferences = Preferences {
            accessibility_enabled: true,
            dom_servo_helpers_enabled: true,
            expensive_accessibility_test_assertions_enabled: true,
            ..Preferences::default()
        };
        let mut opts = Opts::default();
        opts.debug
            .toggle_option(DiagnosticsLoggingOption::AccessibilityTree, true);
        builder.preferences(preferences).opts(opts)
    })
}

fn build_webview_and_tree(
    url: &str,
) -> (
    ServoTest,
    Rc<WebViewDelegateImpl>,
    servo::WebView,
    accesskit_consumer::Tree,
) {
    let servo_test = build_test();
    let delegate = Rc::new(WebViewDelegateImpl::default());
    let webview = WebViewBuilder::new(servo_test.servo(), servo_test.rendering_context.clone())
        .delegate(delegate.clone())
        .url(Url::parse(url).unwrap())
        .build();
    webview.set_accessibility_active(true);
    let load_webview = webview.clone();
    servo_test.spin(|| load_webview.load_status() != LoadStatus::Complete);

    let updates = wait_for_min_updates(&servo_test, delegate.clone(), 3);
    let tree = build_tree(updates);

    // Neither load status nor accessibility updates imply a built WebRender
    // scene, and callers inject input as soon as this returns.
    wait_for_webview_scene_to_be_up_to_date(&servo_test, &webview);

    (servo_test, delegate, webview, tree)
}

fn wait_for_min_updates(
    servo_test: &ServoTest,
    delegate: Rc<WebViewDelegateImpl>,
    min_num_updates: usize,
) -> Vec<TreeUpdate> {
    servo_test.spin(|| delegate.last_accesskit_tree_updates.borrow().len() < min_num_updates);

    delegate
        .last_accesskit_tree_updates
        .borrow_mut()
        .drain(..)
        .collect()
}

fn expect_single_update(servo_test: &ServoTest, delegate: Rc<WebViewDelegateImpl>) -> TreeUpdate {
    let mut updates = wait_for_min_updates(&servo_test, delegate.clone(), 1);
    assert_eq!(updates.len(), 1);
    updates.pop().expect("Guaranteed by assert above")
}

fn apply_single_update_and_get_body_node<'tree>(
    servo_test: &ServoTest,
    delegate: Rc<WebViewDelegateImpl>,
    tree: &'tree mut accesskit_consumer::Tree,
) -> accesskit_consumer::NodeRef<'tree> {
    let update = expect_single_update(servo_test, delegate);
    tree.update_and_process_changes(update, &mut NoOpChangeHandler);
    assert_tree_structure_and_get_body_node(tree)
}

fn build_tree(tree_updates: Vec<TreeUpdate>) -> accesskit_consumer::Tree {
    let first_update = tree_updates[0].clone();
    let tree_id = first_update.tree_id;

    // We need to make a TreeUpdate with a TreeId of ROOT, which can have the subtrees grafted in
    let root_node_id = NodeId(0x0);
    let mut root_node = accesskit::Node::new(Role::GenericContainer);

    // We need to make a graft node so that we have a non-graft node to set as the initial focused
    // node for the tree.
    //
    // This stands in for the node an embedder builds to graft in a WebView's tree (see
    // `ports/servoshell/desktop/gui.rs`). It deliberately has no transform: the WebView is at the
    // origin of the window and the HiDPI scale factor is 1.0 in tests, so composed bounds are
    // equal to the viewport-relative CSS pixel bounds that layout produces. It also sets no
    // bounds, matching the embedder, as AccessKit consumers exclude graft nodes from the
    // presented tree and never read them.
    let graft_node_id = NodeId(0x1);
    let mut graft_node = accesskit::Node::new(Role::GenericContainer);
    graft_node.set_tree_id(tree_id);

    root_node.set_children(vec![graft_node_id]);

    let root_tree = accesskit::TreeInfo {
        root: root_node_id,
        toolkit_name: None,
        toolkit_version: None,
    };

    let root_update = TreeUpdate {
        nodes: vec![(root_node_id, root_node), (graft_node_id, graft_node)],
        tree: Some(root_tree.clone()),
        tree_id: TreeId::ROOT,
        focus: root_node_id,
    };

    let mut tree = accesskit_consumer::Tree::new(root_update, true /* is_host_focused */);

    for tree_update in tree_updates {
        tree.update_and_process_changes(tree_update, &mut NoOpChangeHandler);
    }

    // After building the rest of the tree, focus the graft node.
    let focus_update = TreeUpdate {
        nodes: vec![],
        tree: Some(root_tree),
        tree_id: TreeId::ROOT,
        focus: graft_node_id,
    };
    tree.update_and_process_changes(focus_update, &mut NoOpChangeHandler);

    tree
}

fn assert_tree_structure_and_get_root_web_area<'tree>(
    tree: &'tree accesskit_consumer::Tree,
) -> accesskit_consumer::NodeRef<'tree> {
    let root_node = tree.state().root();
    let scroll_view = find_first_matching_node(root_node, |node| node.role() == Role::ScrollView)
        .expect("Tree should include a scroll view corresponding to the WebView.");
    let scroll_view_children: Vec<_> = scroll_view.children().collect();
    assert_eq!(scroll_view_children.len(), 1);
    let graft_node = scroll_view_children[0];
    assert!(graft_node.is_graft());

    find_first_matching_node(graft_node, |node| node.role() == Role::RootWebArea)
        .expect("Should have a RootWebArea")
}

fn assert_tree_structure_and_get_body_node(
    tree: &accesskit_consumer::Tree,
) -> accesskit_consumer::NodeRef<'_> {
    let root_web_area = assert_tree_structure_and_get_root_web_area(tree);
    find_body_node_for_root_web_area(root_web_area)
}

fn find_body_node_for_root_web_area(
    root_web_area: accesskit_consumer::NodeRef,
) -> accesskit_consumer::NodeRef {
    find_first_matching_node(root_web_area, |node| node.data().html_tag() == Some("body"))
        .expect("RootWebArea should have a node for the <body> element")
}

fn find_body_node_in_update(update: &TreeUpdate) -> &accesskit::Node {
    update
        .nodes
        .iter()
        .find(|(_, node)| node.html_tag() == Some("body"))
        .map(|(_, node)| node)
        .expect("Update should have a node for the <body> element")
}

fn update_tree_after_min_updates(
    servo_test: &ServoTest,
    delegate: &Rc<WebViewDelegateImpl>,
    tree: &mut accesskit_consumer::Tree,
    min_updates: usize,
) {
    let new_updates = wait_for_min_updates(servo_test, delegate.clone(), min_updates);
    for tree_update in new_updates {
        tree.update_and_process_changes(tree_update, &mut NoOpChangeHandler);
    }
}

fn find_first_matching_node(
    root_node: accesskit_consumer::NodeRef,
    mut predicate: impl FnMut(&accesskit_consumer::NodeRef) -> bool,
) -> Option<accesskit_consumer::NodeRef> {
    let mut children = root_node.children().collect::<VecDeque<_>>();
    while let Some(candidate) = children.pop_front() {
        if predicate(&candidate) {
            return Some(candidate);
        }
        for child in candidate.children() {
            children.push_back(child);
        }
    }
    None
}

fn find_all_matching_nodes_in_tree_order(
    root_node: accesskit_consumer::NodeRef,
    mut predicate: impl FnMut(&accesskit_consumer::NodeRef) -> bool,
) -> Vec<accesskit_consumer::NodeRef> {
    let mut children = root_node.children().collect::<VecDeque<_>>();
    let mut result = vec![];
    while let Some(candidate) = children.pop_front() {
        if predicate(&candidate) {
            result.push(candidate);
        }
        for child in candidate.children() {
            children.push_front(child);
        }
    }
    result
}

/// Wait for the WebRender scene to reflect the current state of the WebView
/// by triggering a screenshot, waiting for it to be ready, and then throwing
/// away the results.
fn wait_for_webview_scene_to_be_up_to_date(servo_test: &ServoTest, webview: &WebView) {
    let waiting = Rc::new(Cell::new(true));
    let callback_waiting = waiting.clone();
    webview.take_screenshot(None, move |result| {
        assert!(result.is_ok());
        callback_waiting.set(false);
    });
    servo_test.spin(|| waiting.get());
}

fn press_tab_key(webview: &servo::WebView) {
    webview.notify_input_event(InputEvent::Keyboard(KeyboardEvent::from_state_and_key(
        KeyState::Down,
        Key::Named(NamedKey::Tab),
    )));
    webview.notify_input_event(InputEvent::Keyboard(KeyboardEvent::from_state_and_key(
        KeyState::Up,
        Key::Named(NamedKey::Tab),
    )));
}
