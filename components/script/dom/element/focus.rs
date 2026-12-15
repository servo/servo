/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use js::context::{JSContext, NoGC};
use script_bindings::codegen::GenericBindings::ElementBinding::{
    ElementMethods, ScrollLogicalPosition,
};
use script_bindings::codegen::GenericBindings::ShadowRootBinding::ShadowRootMethods;
use script_bindings::codegen::GenericBindings::WindowBinding::ScrollBehavior;
use script_bindings::codegen::InheritTypes::{ElementTypeId, HTMLElementTypeId, NodeTypeId};
use script_bindings::inheritance::Castable;
use style::computed_values::visibility::T as Visibility;
use style::values::computed::Overflow;
use xml5ever::local_name;

use crate::dom::Node;
use crate::dom::bindings::codegen::Bindings::HTMLOrSVGOrMathMLElementBinding::FocusOptions;
use crate::dom::bindings::root::UnrootedDom;
use crate::dom::document::focus::FocusableAreaKind;
use crate::dom::node::focus::FocusTrigger;
use crate::dom::types::{Element, HTMLElement};
use crate::dom::window::scrolling_box::{ScrollAxisState, ScrollRequirement};

impl Element {
    /// <https://html.spec.whatwg.org/multipage/#focusable-area>
    ///
    /// The list of focusable areas at this point in the specification is both incomplete and leaves
    /// a lot up to the user agent. In addition, the specifications for "click focusable" and
    /// "sequentially focusable" are written in a way that they are subsets of all focusable areas.
    /// In order to avoid having to first determine whether an element is a focusable area and then
    /// work backwards to figure out what kind it is, this function attempts to classify the
    /// different types of focusable areas ahead of time so that the logic is useful for answering
    /// both "Is this element a focusable area?" and "Is this element click (or sequentially)
    /// focusable."
    pub(crate) fn focusable_area_kind(&self, cx: &mut JSContext) -> FocusableAreaKind {
        // Do not allow unrendered, disconnected, disabled or inert nodes to be focusable areas ever.
        let node: &Node = self.upcast();
        if !node.is_connected() ||
            !self.has_css_layout_box_deprecated(cx) ||
            self.is_actually_disabled() ||
            node.is_inert(cx)
        {
            return Default::default();
        }

        // <https://www.w3.org/TR/css-display-4/#visibility>
        // Invisible elements are removed from navigation.
        if self
            .style(cx)
            .is_some_and(|style| style.get_inherited_box().visibility != Visibility::Visible)
        {
            return Default::default();
        }

        // An element with a shadow root that delegates focus should never itself be a focusable area.
        if self
            .shadow_root()
            .is_some_and(|shadow_root| shadow_root.DelegatesFocus())
        {
            return Default::default();
        }

        // > Elements that meet all the following criteria:
        // > the element's tabindex value is non-null, or the element is determined by the user agent to be focusable;
        // > the element is either not a shadow host, or has a shadow root whose delegates focus is false;
        // Note: Checked above
        // > the element is not actually disabled;
        // Note: Checked above
        // > the element is not inert;
        // Note: Checked above
        // > the element is either being rendered, delegating its rendering to its children, or
        // > being used as relevant canvas fallback content.
        // Note: Checked above
        // TODO: Handle fallback canvas content.
        match self.explicitly_set_tab_index() {
            // From <https://html.spec.whatwg.org/multipage/#tabindex-ordered-focus-navigation-scope>:
            // > A tabindex-ordered focus navigation scope is a list of focusable areas and focus
            // > navigation scope owners. Every focus navigation scope owner owner has tabindex-ordered
            // > focus navigation scope, whose contents are determined as follows:
            // >  - It contains all elements in owner's focus navigation scope that are themselves focus
            // >    navigation scope owners, except the elements whose tabindex value is a negative integer.
            // >  - It contains all of the focusable areas whose DOM anchor is an element in owner's focus
            // >    navigation scope, except the focusable areas whose tabindex value is a negative integer.
            Some(tab_index) if tab_index < 0 => return FocusableAreaKind::Click,
            Some(_) => return FocusableAreaKind::Click | FocusableAreaKind::Sequential,
            None => {},
        }

        // From <https://html.spec.whatwg.org/multipage/#tabindex-value>
        // > If the value is null
        // > ...
        // > Modulo platform conventions, it is suggested that the following elements should be
        // > considered as focusable areas and be sequentially focusable:
        let type_id = node.type_id();
        let is_focusable_area_due_to_type = match type_id {
            // >  - a elements that have an href attribute
            NodeTypeId::Element(ElementTypeId::HTMLElement(
                HTMLElementTypeId::HTMLAnchorElement,
            )) => self.has_attribute(&local_name!("href")),

            // >  - input elements whose type attribute are not in the Hidden state
            // >  - button elements
            // >  - select elements
            // >  - textarea elements
            // >  - Navigable containers
            //
            // Note: the `hidden` attribute is checked above for all elements.
            NodeTypeId::Element(ElementTypeId::HTMLElement(
                HTMLElementTypeId::HTMLInputElement |
                HTMLElementTypeId::HTMLButtonElement |
                HTMLElementTypeId::HTMLSelectElement |
                HTMLElementTypeId::HTMLTextAreaElement |
                HTMLElementTypeId::HTMLIFrameElement,
            )) => true,
            _ => {
                // >  - summary elements that are the first summary element child of a details element
                // >  - Editing hosts
                // > -  Elements with a draggable attribute set, if that would enable the user agent to allow
                // >    the user to begin drag operations for those elements without the use of a pointing device
                self.downcast::<HTMLElement>().is_some_and(|html_element| {
                    html_element.is_a_summary_for_its_parent_details() ||
                        html_element.is_editing_host()
                }) || self.get_string_attribute(&local_name!("draggable")) == "true"
            },
        };

        if is_focusable_area_due_to_type {
            return FocusableAreaKind::Click | FocusableAreaKind::Sequential;
        }

        // > The scrollable regions of elements that are being rendered and are not inert.
        //
        // Note that these kind of focusable areas are only focusable via the keyboard.
        if self
            .upcast::<Node>()
            .effective_overflow(cx)
            .is_some_and(|axes_overflow| {
                // This is checking whether there is an input event scrollable overflow value in
                // a given axis and also overflow in that same axis.
                (matches!(axes_overflow.x, Overflow::Auto | Overflow::Scroll) &&
                    self.ScrollWidth(cx) > self.ClientWidth(cx)) ||
                    (matches!(axes_overflow.y, Overflow::Auto | Overflow::Scroll) &&
                        self.ScrollHeight(cx) > self.ClientHeight(cx))
            })
        {
            return FocusableAreaKind::Sequential;
        }

        // > Any other element or part of an element determined by the user agent to be a focusable
        // > area, especially to aid with accessibility or to better match platform conventions.
        match type_id {
            NodeTypeId::Element(ElementTypeId::HTMLElement(
                HTMLElementTypeId::HTMLDialogElement,
            )) => FocusableAreaKind::Click,
            _ => Default::default(),
        }
    }

    /// <https://html.spec.whatwg.org/multipage/#sequentially-focusable>.
    pub(crate) fn is_sequentially_focusable(&self, cx: &mut JSContext) -> bool {
        self.focusable_area_kind(cx)
            .contains(FocusableAreaKind::Sequential)
    }

    /// <https://html.spec.whatwg.org/multipage/#focusable-area>
    pub(crate) fn is_focusable_area(&self, cx: &mut JSContext) -> bool {
        !self.focusable_area_kind(cx).is_empty()
    }

    pub(crate) fn set_focus_within_state_for_inclusive_ancestors(
        &self,
        no_gc: &NoGC,
        maybe_common_ancestor: Option<&Node>,
        focus_within_state: bool,
    ) {
        for ancestor in self
            .upcast::<Node>()
            .inclusive_ancestors_in_flat_tree_unrooted(no_gc)
            .take_while(|ancestor| {
                maybe_common_ancestor.is_none_or(|common_ancestor| **ancestor != common_ancestor)
            })
        {
            if let Some(ancestor_element) = UnrootedDom::downcast::<Element>(ancestor) {
                ancestor_element.set_focus_within_state(no_gc, focus_within_state);
            }
        }
    }

    pub(crate) fn maybe_reset_focus_within_state(
        &self,
        no_gc: &NoGC,
        parent_element: Option<&Element>,
    ) {
        if !self.focus_within_state() {
            return;
        }
        if let Some(parent_element) = parent_element {
            parent_element.set_focus_within_state_for_inclusive_ancestors(no_gc, None, false);
        }
        self.set_focus_within_state(no_gc, false);
    }

    /// <https://html.spec.whatwg.org/multipage/#dom-focus>
    pub(crate) fn focus(
        &self,
        cx: &mut JSContext,
        options: &FocusOptions,
        focus_trigger: FocusTrigger,
    ) {
        // 1. If the allow focus steps given this's node document return false, then return.
        // TODO: Implement this.

        // 2. Run the focusing steps for this.
        if !self
            .upcast::<Node>()
            .run_the_focusing_steps(cx, None, focus_trigger)
        {
            // The specification seems to imply we should scroll into view even if this element
            // is not a focusable area. No browser does this, so we return early in that case.
            // See https://github.com/whatwg/html/issues/12231.
            return;
        }

        // > 3. If options["focusVisible"] is true, or does not exist but in an
        // >    implementation-defined way the user agent determines it would be best to do so,
        // >    then indicate focus.
        // TODO: Implement this.

        // > 4. If options["preventScroll"] is false, then scroll a target into view given this,
        // >    "auto", "center", and "center".
        if !options.preventScroll {
            let scroll_axis = ScrollAxisState {
                position: ScrollLogicalPosition::Center,
                requirement: ScrollRequirement::IfNotVisible,
            };
            self.scroll_into_view_with_options(
                cx,
                ScrollBehavior::Auto,
                scroll_axis,
                scroll_axis,
                None,
                None,
            );
        }
    }
}
