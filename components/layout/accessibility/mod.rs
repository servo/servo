/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use euclid::Size2D;
use layout_api::{AccessibilityActionRequest, AccessibilityDamage};
use rustc_hash::{FxHashMap, FxHashSet};
use script::layout_dom::ServoLayoutNode;
use style::dom::OpaqueNode;
use style_traits::CSSPixel;

use crate::accessibility::accessibility_tree::UpdateCounters;
use crate::display_list::StackingContextTree;
use crate::layout_impl::LayoutThread;

mod accessibility_node;
mod accessibility_tree;

pub use accessibility_tree::AccessibilityTree;

/// Everything the accessibility tree needs from layout in order to compute node bounds during an
/// update.
pub(crate) struct AccessibilityContext<'update> {
    pub(crate) layout_thread: &'update LayoutThread,
    pub(crate) stacking_context_tree: Option<&'update StackingContextTree>,
    pub(crate) focused_element: Option<OpaqueNode>,
    /// The size of the layout viewport. This is used to set the bounds of the `RootWebArea` node.
    pub(crate) viewport_size: Size2D<f32, CSSPixel>,
    pub(crate) rooted_nodes_for_integrity_check: Option<FxHashSet<OpaqueNode>>,
}

/// All the [`AccessibilityDamage`] which comes from outside the accessibility tree itself.
pub(crate) type AccessibilityDamageMap<'a> =
    FxHashMap<OpaqueNode, (ServoLayoutNode<'a>, AccessibilityDamage)>;

/// Artifacts produced by the accessibility tree update process.
pub(crate) struct AccessibilityUpdateResult {
    /// The [`accesskit::TreeUpdate`] containing all changes made during the update.
    pub(crate) tree_update: Option<accesskit::TreeUpdate>,
    /// Pending actions which have been processed from [`accesskit::ActionRequest`]s to retrieve the
    /// [`OpaqueNode`] for the corresponding DOM node.
    /// Any [`OpaqueNode`] in this list corresponds to an [`AccessibilityNode`] which is still in
    /// the tree immediately after the tree has been updated, and therefore should correspond to a
    /// live DOM node.
    pub(crate) pending_actions: Vec<AccessibilityActionRequest>,
    /// Counters for use in testing.
    pub(crate) counters: UpdateCounters,
}
