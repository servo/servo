/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::cell::RefCell;

use embedder_traits::UntrustedNodeAddress;
use layout_api::RelativeSelectorMutation;
use script::layout_dom::ServoDangerousStyleElement;
use selectors::Element;
use selectors::attr::CaseSensitivity;
use selectors::matching::ElementSelectorFlags;
use smallvec::SmallVec;
use style::dom::{TElement, TNode};
use style::invalidation::element::element_wrapper::{ElementSnapshot, ElementWrapper, Snapshots};
use style::invalidation::element::invalidation_map::{Dependency, TSStateForInvalidation};
use style::invalidation::element::invalidator::{InvalidationResult, SiblingTraversalMap};
use style::invalidation::element::relative_selector::{
    DomMutationOperation, RelativeSelectorDependencyCollector, RelativeSelectorInvalidator,
};
use style::invalidation::element::restyle_hints::RestyleHint;
use style::selector_parser::{Snapshot as ServoElementSnapshot, SnapshotMap};
use style::stylist::Stylist;
use stylo_atoms::Atom;
use stylo_dom::ElementState;

type Collector<'a, 'b, 'dom> =
    RelativeSelectorDependencyCollector<'a, 'b, ServoDangerousStyleElement<'dom>>;

/// See [`note_dirty_ancestors`].
///
/// Ported from <https://github.com/mozilla-firefox/firefox/blob/3e9b55ee9bf86e8de3b35bab1770b9474f9cf6dc/servo/ports/geckolib/glue.rs#L8451-L8651>.
pub(crate) fn invalidate_for_snapshot(
    stylist: &Stylist,
    element: ServoDangerousStyleElement,
    snapshot_map: &SnapshotMap,
) {
    let Some(snapshot) = snapshot_map.get(&element) else {
        return;
    };
    let snapshots = Snapshots::new(snapshot_map);
    let mut state_changes = None;
    let mut changed_classes = None;

    let invalidator = RelativeSelectorInvalidator {
        element,
        quirks_mode: stylist.quirks_mode(),
        snapshots: Some(&snapshots),
        invalidated: invalidated_during_reflow,
        sibling_traversal_map: SiblingTraversalMap::default(),
    };
    invalidator.invalidate_relative_selectors_for_this(
        stylist,
        |element, scope, data, quirks_mode, collector| {
            let map = data.relative_selector_invalidation_map();
            if snapshot.id_changed() {
                for id in [element.id(), snapshot.id_attr()].into_iter().flatten() {
                    add_dependencies(
                        map.id_to_selector.get(id, quirks_mode),
                        element,
                        scope,
                        collector,
                    );
                }
            }
            let changed_classes =
                changed_classes.get_or_insert_with(|| classes_changed(*element, snapshot));
            for class in changed_classes.iter() {
                add_dependencies(
                    map.class_to_selector.get(class, quirks_mode),
                    element,
                    scope,
                    collector,
                );
            }
            snapshot.each_attr_changed(|attribute| {
                add_dependencies(
                    map.other_attribute_affecting_selectors.get(attribute),
                    element,
                    scope,
                    collector,
                );
            });
            let state_changes = *state_changes
                .get_or_insert_with(|| ElementWrapper::new(*element, &snapshots).state_changes());
            if state_changes.is_empty() {
                return;
            }
            map.state_affecting_selectors.lookup_with_additional(
                *element,
                quirks_mode,
                None,
                &[],
                state_changes,
                |dependency| {
                    if dependency.state.intersects(state_changes) {
                        collector.add_dependency(&dependency.dep, *element, scope);
                    }
                    true
                },
            );
        },
    );
}

/// Ported from <https://github.com/mozilla-firefox/firefox/blob/3e9b55ee9bf86e8de3b35bab1770b9474f9cf6dc/servo/components/style/gecko/snapshot_helpers.rs#L227-L247>.
fn classes_changed(
    element: ServoDangerousStyleElement,
    snapshot: &ServoElementSnapshot,
) -> SmallVec<[Atom; 8]> {
    let mut changed_classes = SmallVec::new();
    if !snapshot.class_changed() {
        return changed_classes;
    }
    snapshot.each_class(|class| {
        if !element.has_class(class, CaseSensitivity::CaseSensitive) {
            changed_classes.push(class.0.clone());
        }
    });
    element.each_class(|class| {
        if !snapshot.has_class(class, CaseSensitivity::CaseSensitive) {
            changed_classes.push(class.0.clone());
        }
    });
    changed_classes
}

fn add_dependencies<'a, 'b, 'dom>(
    dependencies: Option<&'a SmallVec<[Dependency; 1]>>,
    element: &ServoDangerousStyleElement<'dom>,
    scope: Option<selectors::OpaqueElement>,
    collector: &mut Collector<'a, 'b, 'dom>,
) {
    for dependency in dependencies.into_iter().flatten() {
        collector.add_dependency(dependency, *element, scope);
    }
}

#[expect(unsafe_code)]
fn invalidated_during_reflow(element: ServoDangerousStyleElement, _: &InvalidationResult) {
    unsafe { element.set_dirty_descendants() };
    note_dirty_ancestors(element);
}

#[expect(unsafe_code)]
pub(crate) fn note_dirty_ancestors(element: ServoDangerousStyleElement) {
    let mut current = element.traversal_parent();
    while let Some(ancestor) = current {
        if ancestor.has_dirty_descendants() {
            return;
        }
        unsafe { ancestor.set_dirty_descendants() };
        current = ancestor.traversal_parent();
    }
}

pub(crate) fn invalidate_for_mutation(
    stylist: &Stylist,
    element: ServoDangerousStyleElement,
    mutation: RelativeSelectorMutation,
) -> Vec<UntrustedNodeAddress> {
    match mutation {
        RelativeSelectorMutation::Insertion => invalidate_for_insertion(stylist, element),
        RelativeSelectorMutation::Removal => invalidate_for_removal(stylist, element),
        RelativeSelectorMutation::TreeStructuralChange(state) => {
            invalidate_for_tree_structural_change(stylist, element, state)
        },
    }
}

thread_local! {
    static INVALIDATED_FOR_DOM_MUTATION: RefCell<Vec<UntrustedNodeAddress>> =
        const { RefCell::new(Vec::new()) };
}

/// Ported from <https://github.com/mozilla-firefox/firefox/blob/3e9b55ee9bf86e8de3b35bab1770b9474f9cf6dc/servo/ports/geckolib/glue.rs#L8390-L8409>.
fn invalidated_for_dom_mutation(element: ServoDangerousStyleElement, result: &InvalidationResult) {
    let element = if result.has_invalidated_siblings() {
        element.traversal_parent().unwrap_or(element)
    } else {
        element
    };
    INVALIDATED_FOR_DOM_MUTATION
        .with_borrow_mut(|invalidated| invalidated.push(element.as_node().opaque().into()));
}

fn take_invalidated_for_dom_mutation() -> Vec<UntrustedNodeAddress> {
    INVALIDATED_FOR_DOM_MUTATION.take()
}

/// Ported from <https://github.com/mozilla-firefox/firefox/blob/3e9b55ee9bf86e8de3b35bab1770b9474f9cf6dc/servo/ports/geckolib/glue.rs#L8431-L8448>.
fn inherited_search_direction(
    parent: Option<ServoDangerousStyleElement>,
    prev_sibling: Option<ServoDangerousStyleElement>,
) -> ElementSelectorFlags {
    let mut inherited = ElementSelectorFlags::empty();
    if let Some(parent) = parent {
        inherited |= parent
            .relative_selector_search_direction()
            .intersection(ElementSelectorFlags::RELATIVE_SELECTOR_SEARCH_DIRECTION_ANCESTOR);
    }
    if let Some(prev_sibling) = prev_sibling {
        // Inherit both, for e.g. a sibling with `:has(~ .sibling .descendant)`.
        inherited |= prev_sibling.relative_selector_search_direction();
    }
    inherited
}

/// Ported from <https://github.com/mozilla-firefox/firefox/blob/3e9b55ee9bf86e8de3b35bab1770b9474f9cf6dc/servo/ports/geckolib/glue.rs#L8653-L8693>.
fn invalidate_sibling_side_effect<'dom>(
    stylist: &Stylist,
    element: ServoDangerousStyleElement<'dom>,
    sibling_traversal_map: SiblingTraversalMap<ServoDangerousStyleElement<'dom>>,
    operation: DomMutationOperation,
) {
    let invalidator = RelativeSelectorInvalidator {
        element,
        quirks_mode: stylist.quirks_mode(),
        snapshots: None,
        invalidated: invalidated_for_dom_mutation,
        sibling_traversal_map,
    };
    invalidator.invalidate_relative_selectors_for_dom_mutation(
        false,
        stylist,
        ElementSelectorFlags::empty(),
        operation,
    );
}

/// Ported from <https://github.com/mozilla-firefox/firefox/blob/3e9b55ee9bf86e8de3b35bab1770b9474f9cf6dc/servo/ports/geckolib/glue.rs#L8794-L8877>.
fn invalidate_for_insertion(
    stylist: &Stylist,
    element: ServoDangerousStyleElement,
) -> Vec<UntrustedNodeAddress> {
    let prev_sibling = element.prev_sibling_element();
    let next_sibling = element.next_sibling_element();
    let inherited = inherited_search_direction(element.parent_element(), prev_sibling);
    if inherited.is_empty() {
        return Vec::new();
    }

    if let (Some(prev_sibling), Some(next_sibling)) = (prev_sibling, next_sibling) &&
        !prev_sibling.relative_selector_search_direction().is_empty()
    {
        element
            .apply_selector_flags(ElementSelectorFlags::RELATIVE_SELECTOR_SEARCH_DIRECTION_SIBLING);
        invalidate_sibling_side_effect(
            stylist,
            prev_sibling,
            SiblingTraversalMap::new(
                prev_sibling,
                prev_sibling.prev_sibling_element(),
                Some(next_sibling),
            ),
            DomMutationOperation::SideEffectPrevSibling,
        );
        invalidate_sibling_side_effect(
            stylist,
            next_sibling,
            SiblingTraversalMap::new(
                next_sibling,
                Some(prev_sibling),
                next_sibling.next_sibling_element(),
            ),
            DomMutationOperation::SideEffectNextSibling,
        );
    }

    let invalidator = RelativeSelectorInvalidator {
        element,
        quirks_mode: stylist.quirks_mode(),
        snapshots: None,
        invalidated: invalidated_for_dom_mutation,
        sibling_traversal_map: SiblingTraversalMap::default(),
    };
    invalidator.invalidate_relative_selectors_for_dom_mutation(
        true,
        stylist,
        inherited,
        DomMutationOperation::Insert,
    );
    take_invalidated_for_dom_mutation()
}

/// Ported from <https://github.com/mozilla-firefox/firefox/blob/3e9b55ee9bf86e8de3b35bab1770b9474f9cf6dc/servo/ports/geckolib/glue.rs#L8923-L8994> and
/// <https://github.com/mozilla-firefox/firefox/blob/3e9b55ee9bf86e8de3b35bab1770b9474f9cf6dc/layout/style/RestyleManager.cpp#L558-L567>.
fn invalidate_for_removal(
    stylist: &Stylist,
    element: ServoDangerousStyleElement,
) -> Vec<UntrustedNodeAddress> {
    let search_direction = element.relative_selector_search_direction();
    if search_direction.is_empty() {
        return Vec::new();
    }

    let prev_sibling = element.prev_sibling_element();
    let next_sibling = element.next_sibling_element();
    let inherited = inherited_search_direction(element.parent_element(), prev_sibling);
    if inherited.is_empty() {
        return Vec::new();
    }

    if let Some(next_sibling) = next_sibling {
        next_sibling.apply_selector_flags(search_direction);
    }

    if let (Some(prev_sibling), Some(next_sibling)) = (prev_sibling, next_sibling) {
        invalidate_sibling_side_effect(
            stylist,
            prev_sibling,
            SiblingTraversalMap::new(
                prev_sibling,
                prev_sibling.prev_sibling_element(),
                Some(next_sibling),
            ),
            DomMutationOperation::SideEffectPrevSibling,
        );
        invalidate_sibling_side_effect(
            stylist,
            next_sibling,
            SiblingTraversalMap::new(
                next_sibling,
                Some(prev_sibling),
                next_sibling.next_sibling_element(),
            ),
            DomMutationOperation::SideEffectNextSibling,
        );
    }

    let invalidator = RelativeSelectorInvalidator {
        element,
        quirks_mode: stylist.quirks_mode(),
        snapshots: None,
        invalidated: invalidated_for_dom_mutation,
        sibling_traversal_map: SiblingTraversalMap::default(),
    };
    invalidator.invalidate_relative_selectors_for_dom_mutation(
        true,
        stylist,
        inherited,
        DomMutationOperation::Remove,
    );

    if let Some(parent) = element.parent_element() &&
        (parent.has_selector_flags(ElementSelectorFlags::HAS_SLOW_SELECTOR) ||
            (parent
                .has_selector_flags(ElementSelectorFlags::HAS_SLOW_SELECTOR_LATER_SIBLINGS) &&
                prev_sibling.is_none())) &&
        let Some(mut data) = parent.mutate_data()
    {
        data.hint.insert(RestyleHint::restyle_subtree());
        INVALIDATED_FOR_DOM_MUTATION
            .with_borrow_mut(|invalidated| invalidated.push(parent.as_node().opaque().into()));
    }
    take_invalidated_for_dom_mutation()
}

/// Ported from <https://github.com/mozilla-firefox/firefox/blob/3e9b55ee9bf86e8de3b35bab1770b9474f9cf6dc/servo/ports/geckolib/glue.rs#L8695-L8732>.
fn invalidate_for_tree_structural_change(
    stylist: &Stylist,
    element: ServoDangerousStyleElement,
    state: TSStateForInvalidation,
) -> Vec<UntrustedNodeAddress> {
    let invalidator = RelativeSelectorInvalidator {
        element,
        quirks_mode: stylist.quirks_mode(),
        snapshots: None,
        invalidated: invalidated_for_dom_mutation,
        sibling_traversal_map: SiblingTraversalMap::default(),
    };
    invalidator.invalidate_relative_selectors_for_this(
        stylist,
        |element, scope, data, quirks_mode, collector| {
            data.relative_invalidation_map_attributes()
                .ts_state_to_selector
                .lookup_with_additional(
                    *element,
                    quirks_mode,
                    None,
                    &[],
                    ElementState::empty(),
                    |dependency| {
                        if dependency.state.intersects(state) {
                            collector.add_dependency(&dependency.dep, *element, scope);
                        }
                        true
                    },
                );
        },
    );
    take_invalidated_for_dom_mutation()
}
