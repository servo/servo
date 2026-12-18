/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::collections::VecDeque;
use std::fmt::Debug;
use std::sync::LazyLock;

use accesskit::{Action, Affine, NodeId, Role, TextSelection};
use app_units::Au;
use bitflags::bitflags;
use euclid::Rect;
use layout_api::{
    ARIA_ROLE_TO_ACCESSKIT_ROLE, AccessibilityDamage, BoxAreaType, LayoutElement, LayoutNode,
    SUPPORTED_ARIA_ROLES,
};
use log::trace;
use num_traits::ToPrimitive;
use rustc_hash::{FxHashMap, FxHashSet};
use script::layout_dom::{ServoLayoutElement, ServoLayoutNode};
use servo_base::print_tree::PrintTree;
use servo_base::text::RangeAny;
use servo_config::pref;
use style::dom::{NodeInfo, OpaqueNode};
use style_traits::CSSPixel;
use web_atoms::{LocalName, local_name, ns};
use webrender_api::units::LayoutVector2D;

use super::accessibility_tree::{AccessibilityTree, AccessibilityUpdate, TreeChange};
use crate::ArcRefCell;
use crate::accessibility::AccessibilityContext;
use crate::cell::WeakRefCell;
use crate::query::{BoxAreaInclusion, process_box_area_request};

/// Convert a rectangle as layout reports it into the one [`accesskit`] wants.
fn au_rect_to_accesskit_rect(rect: Rect<Au, CSSPixel>) -> accesskit::Rect {
    accesskit::Rect::new(
        rect.min_x().to_f64_px(),
        rect.min_y().to_f64_px(),
        rect.max_x().to_f64_px(),
        rect.max_y().to_f64_px(),
    )
}

fn scroll_offset_to_affine(layout_vector: LayoutVector2D) -> Affine {
    Affine::translate((
        -layout_vector.x.to_f64().unwrap_or(0.),
        -layout_vector.y.to_f64().unwrap_or(0.),
    ))
}

pub(super) struct AccessibilityNode {
    /// The unique ID for the node. This is used both as a key in [`AccessibilityTree`]'s cache of
    /// nodes, and as an identifier in [`accesskit`] datastructures: [`accesskit::Node`]s,
    /// [`accesskit::TreeUpdate`]s and [`accesskit::ActionRequest`]s.
    id: NodeId,
    /// The computed [`accesskit::Node`] data. This will be copied and serialized into a
    /// [`accesskit::TreeUpdate`] whenever it is changed during an update.
    accesskit_node: accesskit::Node,
    /// This node's parent, if any.
    parent_node: Option<WeakRefCell<AccessibilityNode>>,
    /// All this node's children.
    child_nodes: Vec<ArcRefCell<AccessibilityNode>>,
    /// The [`OpaqueNode`] for the DOM node which corresponds to this accessibility node, if any.
    /// An accessibility node may not correspond to a DOM node if it corresponds to a
    /// pseudo-element, or in a test.
    opaque_node: Option<OpaqueNode>,
    /// This node's scroll offset, if it is a scroll container which has scrolled. This is used to
    /// translate this node's children.
    scroll_offset: Option<LayoutVector2D>,
    /// Other data which may be used to calculate properties in this or future updates.
    flags: Flags,
    /// Any dirty state for the current update.
    dirty_state: DirtyState,
}

impl AccessibilityNode {
    pub(super) fn new(id: NodeId) -> Self {
        Self::new_with_role(id, Role::Unknown)
    }

    pub(super) fn new_with_role(id: NodeId, role: Role) -> Self {
        Self {
            id,
            accesskit_node: accesskit::Node::new(role),
            parent_node: None,
            child_nodes: vec![],
            opaque_node: None,
            scroll_offset: None,
            flags: Flags::empty(),
            dirty_state: DirtyState::empty(),
        }
    }

    /// Update this node and its subtree based on damage from the DOM.
    ///
    /// - First, if this node has damage from the DOM to be resolved, update the node from the DOM
    ///   tree, recursively populating any new children.
    /// - Next, recursively call this method for any children which are dirty, or have dirty
    ///   descendants.
    /// - Finally, update any properties on this node which are may have changed due to other
    ///   changes in the tree.
    ///
    /// At the end of this method, both `has_dirty_descendants` and `is_dirty` should be false for
    /// this node and all its descendants.
    pub(super) fn update_subtree<'update>(
        &mut self,
        ref_self: ArcRefCell<Self>,
        damage_from_parent: AccessibilityDamage,
        hidden: bool,
        context: &AccessibilityContext,
        tree: &mut AccessibilityTree,
        update: &mut AccessibilityUpdate<'update>,
    ) -> LocalAccessibilityDamage {
        let mut local_damage = LocalAccessibilityDamage::empty();

        let dom_node = update.take_dom_node(&self.id);
        let damage = update.take_damage(&self.id) | damage_from_parent;
        let mut children_changed = false;

        if let Some(dom_node) = dom_node {
            local_damage.insert(self.update_properties_and_children_from_dom_node(
                &ref_self, &dom_node, damage, tree, update,
            ));
            local_damage.insert(
                self.update_node_from_layout(&dom_node, damage, hidden, context, tree, update),
            );

            if local_damage.contains(LocalAccessibilityDamage::SubtreeChanged) {
                children_changed = true;
            }

            self.dirty_state -= DirtyState::HasDamage;
        }

        let damage_for_children =
            damage & (AccessibilityDamage::Layout | AccessibilityDamage::DocumentSelection);
        if self.dirty_state.descendant_has_damage() || !damage_for_children.is_empty() {
            for child_node in self.children() {
                let child_node_ref = child_node.clone();
                let mut child_node = child_node.borrow_mut();
                let child_local_damage = child_node.update_subtree(
                    child_node_ref,
                    damage_for_children,
                    hidden || self.is_hidden(),
                    context,
                    tree,
                    update,
                );
                if !child_local_damage.is_empty() {
                    local_damage.insert(LocalAccessibilityDamage::SubtreeChanged);
                    if child_local_damage.contains(LocalAccessibilityDamage::VisibilityChanged) {
                        children_changed = true;
                    }
                }
            }
        }
        self.dirty_state -= DirtyState::DescendantHasDamage;

        if children_changed && let Some(scroll_offset) = self.scroll_offset {
            // If this node may have new, or newly-visible, children, update their scroll offsets.
            self.set_scroll_offset(scroll_offset, update);
        }

        local_damage.insert(self.update_node_local(local_damage, update));

        if self.dirty_state.updated() {
            update.add(self);
        }

        local_damage
    }

    /// Update each of this node's ancestors based on changes which have already been applied in the
    /// tree.
    pub(super) fn update_ancestors(
        &self,
        local_damage: LocalAccessibilityDamage,
        update: &mut AccessibilityUpdate,
    ) {
        if local_damage.is_empty() {
            return;
        }
        for node in self.ancestors() {
            let mut node = node.borrow_mut();
            let _ = node.update_node_local(LocalAccessibilityDamage::SubtreeChanged, update);
            node.dirty_state -= DirtyState::DescendantHasDamage;
            if node.dirty_state.updated() {
                update.add(&mut node);
            }
        }
    }

    pub(super) fn initialize_from_dom_node(&mut self, dom_node: &ServoLayoutNode) {
        self.opaque_node = Some(dom_node.opaque());
        if let Some(dom_element) = dom_node.as_element() {
            let local_name = dom_element.local_name().to_ascii_lowercase();
            self.set_html_tag(&local_name);
        }
    }

    /// Update the given [`AccessibilityNode`] from its corresponding DOM node and
    /// [`AccessibilityDamage`].
    /// If it has new children, those will be created here, but not yet populated.
    // Any changed nodes will be added to the given [`AccessibilityUpdate`].
    fn update_properties_and_children_from_dom_node<'update>(
        &mut self,
        ref_self: &ArcRefCell<Self>,
        dom_node: &ServoLayoutNode<'update>,
        dom_damage: AccessibilityDamage,
        tree: &mut AccessibilityTree,
        update: &mut AccessibilityUpdate<'update>,
    ) -> LocalAccessibilityDamage {
        let mut local_damage = LocalAccessibilityDamage::empty();

        if dom_damage.is_empty() {
            return local_damage;
        }

        // We check for layout damage here because we need to walk the DOM children of nodes with
        // layout damage in order to be able to recompute their bounds. Text nodes don't have
        // child nodes, so if the only damage is layout, we can early return here.
        if dom_damage == AccessibilityDamage::Layout && dom_node.is_text_node() {
            return local_damage;
        }

        update.counters.nodes_updated_from_dom += 1;

        if dom_damage.intersects(AccessibilityDamage::Node) {
            local_damage.insert(self.update_properties_from_dom_node(dom_node));
        }

        if dom_damage.intersects(
            AccessibilityDamage::Children |
                AccessibilityDamage::Layout |
                AccessibilityDamage::DocumentSelection,
        ) {
            // If the document selection changed, or this node has damage from layout, ensure that
            // all of this node's children have their corresponding DOM nodes in `update`.
            local_damage
                .insert(self.update_children_from_dom_node(ref_self, dom_node, tree, update));
        }

        local_damage
    }

    /// Update this node's [`Self::children`] from its corresponding DOM node.
    /// If it has new children, those will be created here, but not yet populated.
    fn update_children_from_dom_node<'update>(
        &mut self,
        ref_self: &ArcRefCell<AccessibilityNode>,
        dom_node: &ServoLayoutNode<'update>,
        tree: &mut AccessibilityTree,
        update: &mut AccessibilityUpdate<'update>,
    ) -> LocalAccessibilityDamage {
        let mut remaining_dom_children = dom_node.flat_tree_children().peekable();
        let mut old_child_ids = self.child_ids().iter().peekable();

        // Iterate over existing children and DOM children while they match. No action is necessary
        // for these nodes.
        let mut unchanged_count = 0usize;
        while let Some(&old_id) = old_child_ids.peek() &&
            let Some(dom_child) = remaining_dom_children.peek()
        {
            if tree.existing_id_for_opaque(dom_child.opaque()) == Some(*old_id) {
                update.insert_dom_node(*old_id, *dom_child);
                unchanged_count += 1;
                old_child_ids.next();
                remaining_dom_children.next();
            } else {
                break;
            }
        }

        // If we iterated over all the DOM children without finding any changes, we're done.
        if old_child_ids.peek().is_none() && remaining_dom_children.peek().is_none() {
            return LocalAccessibilityDamage::empty();
        }

        // Remove all child nodes after the first `unchanged_count`.
        self.child_nodes.truncate(unchanged_count);
        let mut new_child_ids = Vec::from(self.child_ids());
        for removed_child_id in new_child_ids.split_off(unchanged_count) {
            update.set_tree_state_change(removed_child_id, TreeChange::Removed);
        }

        // Then, (re-)add all the remaining DOM children. Note that this means that some children
        // may end up being "Moved" even though they haven't changed parents, and may even be in the
        // same position as previously.
        let weak_self = ref_self.downgrade();
        for dom_child in remaining_dom_children {
            let (child_id, child_ref) = tree.get_or_create_node(&dom_child, update);
            // TODO(#47162): Since we need to update bounds for all nodes, we need to ensure every
            // AccessibilityNode has a corresponding DOM node available to be retrieved from the
            // AccessibilityUpdate. Once we no longer update bounds on all nodes, we won't need to
            // add all nodes like this.
            update.insert_dom_node(child_id, dom_child);

            // Update self.child_nodes in place.
            self.child_nodes.push(child_ref.clone());
            new_child_ids.push(child_id);

            let mut child = child_ref.borrow_mut();
            child.parent_node = Some(weak_self.clone());

            if update.is_new(&child_id) {
                self.dirty_state |= DirtyState::DescendantHasDamage;
            } else {
                update.set_tree_state_change(child_id, TreeChange::PendingMove);
            }

            self.dirty_state
                .propagate_descendant_has_damage(child.dirty_state);
        }

        // We can't update the AccessKit node's `children` in place, so we build up the full list
        // and then set it here.
        self.accesskit_node.set_children(new_child_ids);
        self.dirty_state |= DirtyState::Updated;

        LocalAccessibilityDamage::SubtreeChanged
    }

    /// Update this node's properties from its corresponding DOM node.
    fn update_properties_from_dom_node(
        &mut self,
        dom_node: &ServoLayoutNode,
    ) -> LocalAccessibilityDamage {
        if let Some(dom_element) = dom_node.as_element() {
            self.set_properties_from_dom_element(&dom_element)
        } else if dom_node.is_text_node() {
            self.set_role(None, Role::TextRun)
        } else if dom_node.is_document() {
            self.set_role(None, Role::RootWebArea)
        } else {
            self.set_role(None, Role::GenericContainer)
        }
    }

    fn set_properties_from_dom_element(
        &mut self,
        element: &ServoLayoutElement,
    ) -> LocalAccessibilityDamage {
        let local_name = element.local_name().to_ascii_lowercase();

        let mut local_damage = LocalAccessibilityDamage::empty();

        // An empty ID is equivalent to the element having no ID.
        // See https://dom.spec.whatwg.org/#concept-id
        match element.attribute(&ns!(), &local_name!("id")) {
            Some(id) if !id.is_empty() => self.set_html_id(id),
            _ => self.clear_html_id(),
        }

        let aria_role = role_from_role_attribute(element);
        // HTML_ELEMENT_ROLE_MAPPINGS are for roles which can be straightforwardly mapped from
        // the element's tag name with no other computation.
        let html_element_role = HTML_ELEMENT_ROLE_MAPPINGS.get(&local_name).cloned();

        match local_name {
            local_name!("a") => {
                local_damage.insert(self.set_properties_from_anchor_element(element, aria_role));
            },
            local_name!("h1") |
            local_name!("h2") |
            local_name!("h3") |
            local_name!("h4") |
            local_name!("h5") |
            local_name!("h6") => {
                local_damage
                    .insert(self.set_properties_from_heading_element(local_name, aria_role));
            },
            local_name!("br") => {
                local_damage.insert(self.set_properties_from_br_element(element, aria_role));
            },
            _ => local_damage.insert(self.set_role(
                aria_role,
                html_element_role.unwrap_or(Role::GenericContainer),
            )),
        }

        if NAME_FROM_AUTHOR_ROLES.contains(&self.role()) {
            local_damage.insert(self.set_name_from_author(name_from_author(element).as_deref()));
        }

        local_damage
    }

    fn set_properties_from_anchor_element(
        &mut self,
        element: &ServoLayoutElement,
        aria_role: Option<Role>,
    ) -> LocalAccessibilityDamage {
        let mut local_damage = LocalAccessibilityDamage::empty();
        if let Some(href) = element.attribute(&ns!(), &local_name!("href")) {
            // <a> with href has an implicit role of `link`, but the role may be overridden.
            local_damage.insert(self.set_role(aria_role, Role::Link));

            if self.role() == Role::Link {
                self.set_url(href);
            }

            // Even if the role was overridden, the element is still intrinsically clickable
            // and focusable.
            self.add_action(Action::Click);
            self.add_action(Action::Focus);
            self.add_action(Action::Blur);
        } else {
            // Without href, the <a> has a default role of `generic`. This may be overridden
            // with the `link` role (or any other role), but the element is no longer
            // interactive by default.
            local_damage.insert(self.set_role(aria_role, Role::GenericContainer));

            self.clear_url();

            // TODO(#50373): check for click listeners
            self.remove_action(Action::Click);

            // TODO(#50374): check for tabindex
            self.remove_action(Action::Focus);
            self.remove_action(Action::Blur);
        }

        local_damage
    }

    fn set_properties_from_br_element(
        &mut self,
        element: &ServoLayoutElement,
        aria_role: Option<Role>,
    ) -> LocalAccessibilityDamage {
        let mut local_damage = self.set_role(aria_role, Role::TextRun);

        if aria_role.is_some() {
            return local_damage;
        }
        // https://www.w3.org/TR/html-aam-1.0/#text-level-element-accessible-name-computation
        // > If the element has an aria-label or an aria-labelledby attribute the accessible name is
        // to be calculated using the algorithm defined in Accessible Name and Description:
        // Computation and API Mappings.
        local_damage.insert(self.set_name_from_author(name_from_author(element).as_deref()));

        // https://www.w3.org/TR/html-aam-1.0/#el-br
        // > May be exposed as '\n' character by the platform interface.
        local_damage.insert(self.set_value("\n"));

        local_damage
    }

    fn set_properties_from_heading_element(
        &mut self,
        local_name: LocalName,
        aria_role: Option<Role>,
    ) -> LocalAccessibilityDamage {
        let mut local_damage = LocalAccessibilityDamage::empty();

        local_damage.insert(self.set_role(aria_role, Role::Heading));

        if self.role() == Role::Heading {
            // Note: if we could use the HTMLHeadingElement struct here, we could query the level
            // directly.
            let level = match local_name {
                local_name!("h1") => 1usize,
                local_name!("h2") => 2usize,
                local_name!("h3") => 3usize,
                local_name!("h4") => 4usize,
                local_name!("h5") => 5usize,
                local_name!("h6") => 6usize,
                _ => unreachable!(
                    "set_properties_from_heading_element() should only be called with tagnames for \
                     h1-h6 elements"
                ),
            };
            self.set_level(level);
        } else {
            self.clear_level();
        }

        local_damage
    }

    /// Update this node's bounds from the current layout geometry.
    fn update_node_from_layout(
        &mut self,
        dom_node: &ServoLayoutNode,
        layout_damage: AccessibilityDamage,
        hidden: bool,
        context: &AccessibilityContext,
        tree: &mut AccessibilityTree,
        update: &mut AccessibilityUpdate,
    ) -> LocalAccessibilityDamage {
        // Don't update bounds on nodes in hidden subtrees.
        if hidden ||
            !layout_damage
                .intersects(AccessibilityDamage::Layout | AccessibilityDamage::DocumentSelection)
        {
            return LocalAccessibilityDamage::empty();
        }

        if let Some(dom_element) = dom_node.as_element() {
            self.update_element_from_layout(&dom_element, context, update)
        } else if dom_node.is_text_node() {
            self.update_text_from_layout(dom_node, layout_damage, tree)
        } else if dom_node.is_document() {
            self.update_document_from_layout(context, update)
        } else {
            // No need to update layout bounds for a non-element, non-text, non-document
            // node (e.g. `DocumentType`, comment).
            LocalAccessibilityDamage::empty()
        }
    }

    fn update_element_from_layout(
        &mut self,
        dom_element: &ServoLayoutElement<'_>,
        context: &AccessibilityContext,
        update: &mut AccessibilityUpdate,
    ) -> LocalAccessibilityDamage {
        let mut local_damage = LocalAccessibilityDamage::empty();

        if dom_element.style_data().is_none() {
            return local_damage;
        }

        let data = dom_element.element_data();
        let style = data.styles.primary();
        if style.get_display().is_none() {
            self.clear_bounds();
            local_damage.insert(self.set_hidden());
            return local_damage;
        }

        local_damage.insert(self.clear_hidden());

        let stacking_context_tree = context
            .stacking_context_tree
            .expect("Should have a stacking context tree if we have an element with layout damage");

        // Border box without transforms. Bounds are in CSS pixels, relative to the document origin;
        // scroll containers set translations on their child nodes, and the embedder's graft node
        // carries the transform that composes them into AccessKit's coordinate space (see the
        // "Coordinates" section of
        // <https://docs.rs/accesskit/latest/accesskit/struct.Node.html>).
        // TODO(#47166): This doesn't take any CSS transforms into account.
        //
        // TODO(#47163): A `display: contents` element has no box of its own, so
        // `process_box_area_request` returns `None` and its bounds are cleared. Other engines
        // (Blink, WebKit, Gecko) compute its bounds as the union of the bounding boxes of its
        // rendered descendants.
        let bounds = process_box_area_request(
            context.layout_thread,
            stacking_context_tree,
            dom_element.as_node(),
            BoxAreaType::Border,
            BoxAreaInclusion::Inlines,
        )
        .map(au_rect_to_accesskit_rect);

        self.update_bounds(bounds, update);
        local_damage
    }

    fn update_text_from_layout(
        &mut self,
        dom_node: &ServoLayoutNode<'_>,
        layout_damage: AccessibilityDamage,
        tree: &mut AccessibilityTree,
    ) -> LocalAccessibilityDamage {
        let mut local_damage = LocalAccessibilityDamage::empty();

        // TODO(#47164): A text node never has bounds of its own: `LayoutBox::Text` has no
        // `LayoutBoxBase`, and `Fragment::Text` has no box area. Text nodes should get the
        // union of the rectangles of their own `Fragment::Text` fragments, once
        // `cumulative_box_area_rect()` can handle those.
        if let Some(layout_data) = dom_node.layout_data() &&
            let Some(rendered_text) = layout_data.rendered_text(RangeAny::new(None, None)) &&
            !rendered_text.is_empty()
        {
            let text_value = rendered_text.as_str();
            trace!("node text content = {rendered_text:?}");
            // FIXME(#50868): This should take into account selection units.
            local_damage.insert(self.set_value(text_value));

            local_damage.insert(self.clear_hidden());

            if layout_damage.contains(AccessibilityDamage::DocumentSelection) &&
                let Some(selection) = dom_node.text_node_selection()
            {
                // TODO(#50872): This only accurately represents the document selection when the
                // selection boundary/boundaries happen to perfectly coincide with text nodes, and
                // is not collapsed.
                tree.add_to_document_selection(self.id(), text_value, selection);
            }
        } else {
            local_damage.insert(self.set_hidden());
        }

        local_damage
    }

    fn update_document_from_layout(
        &mut self,
        context: &AccessibilityContext,
        update: &mut AccessibilityUpdate,
    ) -> LocalAccessibilityDamage {
        let bounds = accesskit::Rect::new(
            0.0,
            0.0,
            context.viewport_size.width as f64,
            context.viewport_size.height as f64,
        );
        self.update_bounds(Some(bounds), update);
        LocalAccessibilityDamage::empty()
    }

    fn update_bounds(&mut self, bounds: Option<accesskit::Rect>, update: &mut AccessibilityUpdate) {
        update.counters.nodes_updated_bounds += 1;
        match bounds {
            Some(bounds) => self.set_bounds(bounds),
            None => self.clear_bounds(),
        }
    }

    /// Update this node's properties based on changes already made to the accessibility tree.
    /// For example, if there were nodes added or removed in its subtree, its computed text may have
    /// changed, so that will be recomputed here.
    /// If any changes are made, add this node to the given [`AccessibilityUpdate`].
    fn update_node_local(
        &mut self,
        local_damage: LocalAccessibilityDamage,
        update: &mut AccessibilityUpdate,
    ) -> LocalAccessibilityDamage {
        let mut new_damage = LocalAccessibilityDamage::empty();
        if local_damage.is_empty() {
            return new_damage;
        }

        update.counters.nodes_updated_from_tree += 1;

        if local_damage.contains(LocalAccessibilityDamage::SubtreeChanged) ||
            local_damage.contains(LocalAccessibilityDamage::RoleChanged) ||
            local_damage.contains(LocalAccessibilityDamage::LabelCleared)
        {
            new_damage
                .insert(self.set_name_from_contents(self.label_from_descendants().as_deref()));
        }

        new_damage
    }

    fn label_from_descendants(&self) -> Option<String> {
        if !NAME_FROM_CONTENTS_ROLES.contains(&self.role()) ||
            self.flags.contains(Flags::GotNameFromAuthor)
        {
            return None;
        }

        let mut children = VecDeque::from_iter(self.children().cloned());
        let mut text = String::new();
        while let Some(child) = children.pop_front() {
            let child = child.borrow();
            if child.is_hidden() {
                continue;
            }
            match child.role() {
                Role::TextRun => {
                    if let Some(child_text) = child.value() {
                        text.push_str(child_text);
                    }
                },
                _ => {
                    for node in child.children().rev() {
                        children.push_front(node.clone());
                    }
                },
            }
        }
        Some(text.trim().to_owned())
    }

    pub(super) fn print(&self, print_tree: &mut PrintTree, tree: &AccessibilityTree) {
        let focused = if tree.focused_node_id() == Some(self.id) {
            "[focused] "
        } else {
            ""
        };
        let node_string = format!("{focused}{self:?}");

        if self.child_nodes.is_empty() {
            print_tree.add_item(node_string);
            return;
        }

        print_tree.new_level(node_string);

        for child in self.children() {
            child.borrow().print(print_tree, tree);
        }
        print_tree.end_level();
    }

    pub(super) fn clone_accesskit_node(&self) -> accesskit::Node {
        self.accesskit_node.clone()
    }

    pub(super) fn id(&self) -> NodeId {
        self.id
    }

    pub(super) fn opaque_node(&self) -> Option<OpaqueNode> {
        self.opaque_node
    }

    pub(super) fn dirty_state(&self) -> DirtyState {
        self.dirty_state
    }

    pub(super) fn add_dirty_state(&mut self, state: DirtyState) {
        self.dirty_state |= state;
    }

    pub(super) fn remove_dirty_state(&mut self, state: DirtyState) {
        self.dirty_state -= state;
    }

    pub(super) fn parent(&self) -> Option<ArcRefCell<AccessibilityNode>> {
        self.parent_node.as_ref().and_then(|weak| weak.upgrade())
    }

    pub(super) fn children(
        &self,
    ) -> impl DoubleEndedIterator<Item = &ArcRefCell<AccessibilityNode>> {
        self.child_nodes.iter()
    }

    #[cfg(test)]
    pub(super) fn set_children_for_testing(
        &mut self,
        child_ids: Vec<NodeId>,
        child_nodes: Vec<ArcRefCell<AccessibilityNode>>,
    ) {
        self.accesskit_node.set_children(child_ids);
        self.child_nodes = child_nodes;
    }

    pub(super) fn ancestors(&self) -> impl Iterator<Item = ArcRefCell<AccessibilityNode>> {
        AccessibilityNodeIterator::new(self.parent(), |node| node.parent_node.clone()?.upgrade())
    }

    pub(super) fn child_ids(&self) -> &[NodeId] {
        self.accesskit_node.children()
    }

    pub(super) fn set_scroll_offset(
        &mut self,
        offset: LayoutVector2D,
        update: &mut AccessibilityUpdate,
    ) {
        self.scroll_offset = Some(offset);
        let transform = scroll_offset_to_affine(offset);
        for child in self.children() {
            let mut child = child.borrow_mut();
            if child.is_hidden() {
                continue;
            }
            child.set_transform(transform);
            if child.dirty_state.updated() {
                update.add(&mut child);
            }
        }
    }

    pub(super) fn role(&self) -> Role {
        self.accesskit_node.role()
    }

    pub(super) fn set_role(
        &mut self,
        aria_role: Option<Role>,
        implicit_role: Role,
    ) -> LocalAccessibilityDamage {
        let role = aria_role.unwrap_or(implicit_role);
        if role == self.accesskit_node.role() {
            return LocalAccessibilityDamage::empty();
        }
        self.accesskit_node.set_role(role);
        self.dirty_state |= DirtyState::Updated;
        LocalAccessibilityDamage::RoleChanged
    }

    fn set_name_from_author(&mut self, label: Option<&str>) -> LocalAccessibilityDamage {
        let Some(label) = label else {
            if !self.flags.contains(Flags::GotNameFromAuthor) {
                return LocalAccessibilityDamage::empty();
            }

            self.flags -= Flags::GotNameFromAuthor;
            let mut local_damage = self.clear_label();
            local_damage.insert(LocalAccessibilityDamage::LabelCleared);
            return local_damage;
        };
        self.flags |= Flags::GotNameFromAuthor;
        self.set_label(label)
    }

    fn set_name_from_contents(&mut self, label: Option<&str>) -> LocalAccessibilityDamage {
        if self.flags.contains(Flags::GotNameFromAuthor) {
            return LocalAccessibilityDamage::empty();
        }
        if let Some(label) = label {
            self.set_label(label)
        } else {
            self.clear_label()
        }
    }

    fn label(&self) -> Option<&str> {
        self.accesskit_node.label()
    }

    fn set_label(&mut self, label: &str) -> LocalAccessibilityDamage {
        if Some(label) == self.accesskit_node.label() {
            return LocalAccessibilityDamage::empty();
        }
        self.accesskit_node.set_label(label);
        self.dirty_state |= DirtyState::Updated;
        LocalAccessibilityDamage::TextChanged
    }

    fn clear_label(&mut self) -> LocalAccessibilityDamage {
        if self.accesskit_node.label().is_none() {
            return LocalAccessibilityDamage::empty();
        }
        self.accesskit_node.clear_label();
        self.dirty_state |= DirtyState::Updated;
        LocalAccessibilityDamage::TextChanged
    }

    fn html_tag(&self) -> Option<&str> {
        self.accesskit_node.html_tag()
    }

    fn set_html_tag(&mut self, html_tag: &str) {
        if Some(html_tag) == self.accesskit_node.html_tag() {
            return;
        }
        self.accesskit_node.set_html_tag(html_tag);
        self.dirty_state |= DirtyState::Updated;
    }

    fn set_html_id(&mut self, html_id: &str) {
        if Some(html_id) == self.accesskit_node.html_id() {
            return;
        }
        self.accesskit_node.set_html_id(html_id);
        self.dirty_state |= DirtyState::Updated;
    }

    fn clear_html_id(&mut self) {
        if self.accesskit_node.html_id().is_none() {
            return;
        }
        self.accesskit_node.clear_html_id();
        self.dirty_state |= DirtyState::Updated;
    }

    fn value(&self) -> Option<&str> {
        self.accesskit_node.value()
    }

    fn set_value(&mut self, value: &str) -> LocalAccessibilityDamage {
        if Some(value) == self.accesskit_node.value() {
            return LocalAccessibilityDamage::empty();
        }
        self.accesskit_node.set_value(value);

        // TODO(#50868): Compute correctly (see bug for details).
        self.accesskit_node.set_character_lengths(
            value
                .chars()
                .map(|c| c.len_utf8() as u8)
                .collect::<Vec<_>>(),
        );
        self.dirty_state |= DirtyState::Updated;
        LocalAccessibilityDamage::TextChanged
    }

    fn is_hidden(&self) -> bool {
        self.accesskit_node.is_hidden()
    }

    fn set_hidden(&mut self) -> LocalAccessibilityDamage {
        if self.is_hidden() {
            return LocalAccessibilityDamage::empty();
        }
        self.accesskit_node.set_hidden();
        self.dirty_state |= DirtyState::Updated;
        LocalAccessibilityDamage::VisibilityChanged
    }

    fn clear_hidden(&mut self) -> LocalAccessibilityDamage {
        if !self.is_hidden() {
            return LocalAccessibilityDamage::empty();
        }

        self.accesskit_node.clear_hidden();
        self.dirty_state |= DirtyState::Updated;
        LocalAccessibilityDamage::VisibilityChanged
    }

    fn bounds(&self) -> Option<accesskit::Rect> {
        self.accesskit_node.bounds()
    }

    fn set_bounds(&mut self, bounds: accesskit::Rect) {
        if Some(bounds) == self.accesskit_node.bounds() {
            return;
        }
        self.accesskit_node.set_bounds(bounds);
        self.dirty_state |= DirtyState::Updated;
    }

    fn clear_bounds(&mut self) {
        if self.accesskit_node.bounds().is_none() {
            return;
        }
        self.accesskit_node.clear_bounds();
        self.dirty_state |= DirtyState::Updated;
    }

    fn set_transform(&mut self, transform: Affine) {
        // TODO(#47166): Right now a node will only ever have a single transform from a scroll
        // container, if any. Once we correctly support CSS transforms, a node may have multiple
        // transforms, which we'll need to be able to combine.
        if self.accesskit_node.transform() == Some(&transform) {
            return;
        }
        if transform == Affine::IDENTITY {
            self.clear_transform();
            return;
        }
        self.accesskit_node.set_transform(transform);
        self.dirty_state |= DirtyState::Updated;
    }

    fn clear_transform(&mut self) {
        if self.accesskit_node.transform().is_none() {
            return;
        }
        self.accesskit_node.clear_transform();
        self.dirty_state |= DirtyState::Updated;
    }

    #[expect(unused)]
    fn url(&self) -> Option<&str> {
        self.accesskit_node.url()
    }

    fn set_url(&mut self, url: &str) {
        if let Some(existing_url) = self.accesskit_node.url() &&
            existing_url == url
        {
            return;
        }
        self.accesskit_node.set_url(url);
        self.dirty_state |= DirtyState::Updated;
    }

    fn clear_url(&mut self) {
        if self.accesskit_node.url().is_none() {
            return;
        }
        self.accesskit_node.clear_url();
        self.dirty_state |= DirtyState::Updated;
    }

    fn set_level(&mut self, level: usize) {
        if self.accesskit_node.level() == Some(level) {
            return;
        }
        self.accesskit_node.set_level(level);
        self.dirty_state |= DirtyState::Updated;
    }

    fn clear_level(&mut self) {
        if self.accesskit_node.level().is_none() {
            return;
        }
        self.accesskit_node.clear_level();
        self.dirty_state |= DirtyState::Updated;
    }

    fn add_action(&mut self, action: accesskit::Action) {
        if self.accesskit_node.supports_action(action) {
            return;
        }
        self.accesskit_node.add_action(action);
        self.dirty_state |= DirtyState::Updated;
    }

    fn remove_action(&mut self, action: accesskit::Action) {
        if !self.accesskit_node.supports_action(action) {
            return;
        }
        self.accesskit_node.remove_action(action);
        self.dirty_state |= DirtyState::Updated;
    }

    pub(super) fn set_text_selection(&mut self, text_selection: TextSelection) {
        if let Some(existing_text_selection) = self.accesskit_node.text_selection() &&
            existing_text_selection == &text_selection
        {
            return;
        }
        self.accesskit_node.set_text_selection(text_selection);
        self.dirty_state |= DirtyState::Updated;
    }

    pub(super) fn clear_text_selection(&mut self) {
        if self.accesskit_node.text_selection().is_none() {
            return;
        }
        self.accesskit_node.clear_text_selection();
        self.dirty_state |= DirtyState::Updated;
    }

    pub(super) fn assert_integrity(&self, expected_parent: Option<WeakRefCell<AccessibilityNode>>) {
        debug_assert!(pref!(expensive_accessibility_test_assertions_enabled));

        if let Some(actual_parent) = &self.parent_node {
            let expected = expected_parent.expect("Actual parent but no expected parent");
            let expected = expected.upgrade().expect("Expected parent was dropped");
            let actual = actual_parent.upgrade().expect("Actual parent was dropped");
            assert!(actual.ptr_eq(&expected));
        } else {
            assert!(
                expected_parent.is_none(),
                "Expected parent but no actual parent"
            );
        }

        assert!(
            self.dirty_state.is_empty(),
            "{self:?} has dirty state {:?}",
            self.dirty_state
        );

        let children_ids: Vec<_> = self.children().map(|child| child.borrow().id).collect();
        assert_eq!(
            children_ids,
            self.child_ids(),
            "children() IDs didn't match child_ids() for {self:?}"
        );
    }
}

impl Debug for AccessibilityNode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.is_hidden() {
            write!(f, "[hidden] ")?;
        }
        write!(f, "{:?}: {:?}", self.id, self.role())?;
        //Writes value truncated to 30 characters
        let write_truncated = |f: &mut std::fmt::Formatter<'_>, value: &str| {
            let mut truncated = value.to_string();
            let index = match truncated.char_indices().nth(30) {
                None => truncated.len(),
                Some(idx) => idx.0,
            };
            truncated.truncate(index);
            let ellipsis = if truncated.len() < value.len() {
                "…"
            } else {
                ""
            };
            let truncated = truncated.replace("\n", "↵");
            write!(f, "\"{truncated}{ellipsis}\"")
        };

        if let Some(value) = self.value() {
            write!(f, " ")?;
            write_truncated(f, value)?;
        }
        if let Some(html_tag) = self.html_tag() {
            write!(f, " (html_tag: {html_tag:?})")?;
        }
        if let Some(html_id) = self.accesskit_node.html_id() {
            write!(f, " (html_id: {html_id:?})")?;
        }
        if let Some(label) = self.label() {
            write!(f, "\nlabel: ")?;
            write_truncated(f, label)?;
        }
        if let Some(bounds) = self.bounds() {
            write!(f, "\nbounds: {bounds:?}")?;
        }
        if !self.child_ids().is_empty() {
            write!(f, "\nchildren: {:?}", self.child_ids())?;
        }
        Ok(())
    }
}

/// <https://w3c.github.io/aria/#host_general_role>
fn role_from_role_attribute(dom_element: &ServoLayoutElement<'_>) -> Option<Role> {
    let role_attribute = dom_element.attribute(&ns!(), &local_name!("role"))?;
    role_attribute
        .as_tokens()
        .iter()
        .filter_map(|role_name_in_attribute| SUPPORTED_ARIA_ROLES.get(role_name_in_attribute))
        .next()
        .and_then(|aria_role| ARIA_ROLE_TO_ACCESSKIT_ROLE.get(aria_role))
        .cloned()
}

/// <https://www.w3.org/TR/wai-aria/#namecalculation>
/// > author: name comes from values provided by the author in explicit markup features such as the
/// > `aria-label` attribute, the `aria-labelledby` attribute, or the host language labeling
/// > mechanism, such as the `alt` or `title` attributes in HTML, with HTML `title` attribute having
/// > the lowest precedence for specifying a text alternative.
fn name_from_author(element: &ServoLayoutElement) -> Option<String> {
    // TODO(#50418): Handle recursive name computation; handle other name-from-author sources
    if let Some(aria_label) = element.attribute(&ns!(), &local_name!("aria-label")) {
        let aria_label = aria_label.to_string();
        // <https://www.w3.org/TR/accname/#mapping_additional_nd_te>
        // > C. [...] if the current node has an aria-label attribute whose value is not the empty
        // > string, nor, when trimmed of white space, is not the empty string:
        // > - [...] return the value of aria-label.
        if !aria_label.trim().is_empty() {
            return Some(aria_label);
        }
    }
    None
}

struct AccessibilityNodeIterator<I>
where
    I: Fn(&AccessibilityNode) -> Option<ArcRefCell<AccessibilityNode>>,
{
    next_value: Option<ArcRefCell<AccessibilityNode>>,
    next_fn: I,
}

impl<I> AccessibilityNodeIterator<I>
where
    I: Fn(&AccessibilityNode) -> Option<ArcRefCell<AccessibilityNode>>,
{
    fn new(next_value: Option<ArcRefCell<AccessibilityNode>>, next_fn: I) -> Self {
        AccessibilityNodeIterator {
            next_value,
            next_fn,
        }
    }
}

impl<I> Iterator for AccessibilityNodeIterator<I>
where
    I: Fn(&AccessibilityNode) -> Option<ArcRefCell<AccessibilityNode>>,
{
    type Item = ArcRefCell<AccessibilityNode>;

    fn next(&mut self) -> Option<Self::Item> {
        let next_value = self.next_value.take();
        self.next_value = next_value
            .as_ref()
            .and_then(|node| (self.next_fn)(&node.borrow()));
        next_value
    }
}

bitflags! {
    /// Damage which was caused by changes to the accessibility tree. These changes can cause other
    /// properties to need to be re-computed based on the updated values, either on the same node or
    /// on other nodes.
    #[must_use]
    #[derive(Clone, Copy, Default, Debug, Eq, PartialEq)]
    pub(super) struct LocalAccessibilityDamage: u16 {
        /// This node's children changed, and/or any node in its subtree changed.
        const SubtreeChanged = 1 << 0;
        /// This node's computed role changed.
        const RoleChanged = 1 << 1;
        /// This node's computed label or text value (for a text node) changed.
        const TextChanged = 1 << 2;
        /// This node's visibility changed.
        const VisibilityChanged = 1 << 3;
        /// This node's label was cleared by name from author, name from contents should be reset.
        const LabelCleared = 1 << 4;
    }
}

bitflags! {
    /// Flags tracking an [`AccessibilityNode`]'s dirty state during an update. All flags which are
    /// set during the update should be unset by the end of the update.
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub(super) struct DirtyState : u16 {
        /// At least one descendant of this node has unresolved damage from the DOM tree.
        const DescendantHasDamage = 1 << 0;
        /// This node has unresolved damage from the DOM tree.
        const HasDamage = 1 << 1;
        /// This node's data changed, but it hasn't yet been added to the [`AccessibilityUpdate`].
        const Updated = 1 << 2;
    }
}
impl DirtyState {
    pub(super) fn updated(&self) -> bool {
        self.contains(DirtyState::Updated)
    }

    pub(super) fn descendant_has_damage(&self) -> bool {
        self.contains(DirtyState::DescendantHasDamage)
    }

    pub(super) fn propagate_descendant_has_damage(&mut self, child_dirty_state: DirtyState) {
        if child_dirty_state.self_or_descendant_has_damage() {
            self.insert(DirtyState::DescendantHasDamage)
        }
    }

    pub(super) fn self_or_descendant_has_damage(&self) -> bool {
        self.intersects(DirtyState::HasDamage | DirtyState::DescendantHasDamage)
    }
}

bitflags! {
    /// Flags which may be used in this or future updates to compute serialized properties for a
    /// given [`AccessibilityNode`].
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    struct Flags: u16 {
        /// Whether the label for this node was computed from an author-provided name (e.g.
        /// aria-label), indicating that the name should not be computed from descendant content.
        const GotNameFromAuthor = 1 << 0;
    }
}
static HTML_ELEMENT_ROLE_MAPPINGS: LazyLock<FxHashMap<LocalName, Role>> = LazyLock::new(|| {
    [
        (local_name!("abbr"), Role::Abbr),
        (local_name!("address"), Role::Group),
        (local_name!("article"), Role::Article),
        // TODO(#50403): role for <aside> depends on context.
        (local_name!("aside"), Role::Complementary),
        (local_name!("blockquote"), Role::Blockquote),
        (local_name!("code"), Role::Code),
        (local_name!("dd"), Role::Definition),
        (local_name!("del"), Role::ContentDeletion),
        (local_name!("dfn"), Role::Term),
        (local_name!("dl"), Role::DescriptionList),
        (local_name!("dt"), Role::Term),
        (local_name!("em"), Role::Emphasis),
        // TODO(#50403): role for <footer> depends on context.
        (local_name!("footer"), Role::ContentInfo),
        // TODO(#50403): role for <header> depends on context.
        (local_name!("header"), Role::Banner),
        // NOTE(#50406): <hgroup> may affect role of descendant elements.
        (local_name!("hgroup"), Role::Group),
        (local_name!("hr"), Role::Splitter),
        (local_name!("ins"), Role::ContentInsertion),
        (local_name!("main"), Role::Main),
        (local_name!("nav"), Role::Navigation),
        (local_name!("p"), Role::Paragraph),
        (local_name!("s"), Role::ContentDeletion),
        // TODO(#50408): role for <section> depends on accessible name.
        (local_name!("section"), Role::Region),
        (local_name!("strong"), Role::Strong),
        (local_name!("time"), Role::Time),
    ]
    .into_iter()
    .collect()
});

/// <https://w3c.github.io/aria/#namefromcontent>
static NAME_FROM_CONTENTS_ROLES: LazyLock<FxHashSet<Role>> =
    LazyLock::new(|| [(Role::Heading), (Role::Link)].into_iter().collect());

/// <https://www.w3.org/TR/wai-aria/#namefromauthor>
static NAME_FROM_AUTHOR_ROLES: LazyLock<FxHashSet<Role>> = LazyLock::new(|| {
    [
        (Role::Article),
        (Role::Banner),
        (Role::Blockquote),
        (Role::Complementary),
        (Role::ContentInfo),
        (Role::Definition),
        (Role::Group),
        (Role::Heading),
        (Role::Link),
        (Role::Main),
        (Role::Navigation),
        (Role::Region),
        (Role::Term),
        (Role::Time),
    ]
    .into_iter()
    .collect()
});
