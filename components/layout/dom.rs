/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::cell::OnceCell;
use std::marker::PhantomData;
use std::sync::atomic::Ordering;

use atomic_refcell::{AtomicRef, AtomicRefCell, AtomicRefMut};
use layout_api::{
    GenericLayoutDataTrait, LayoutDataTrait, LayoutElement, LayoutElementType, LayoutNode,
    LayoutNodeType as ScriptLayoutNodeType, NodeRenderingType, SVGElementData,
};
use malloc_size_of_derive::MallocSizeOf;
use script::layout_dom::ServoLayoutNode;
use servo_arc::Arc as ServoArc;
use servo_base::text::{AssumeUnder4GB, RangeAny, Utf32CodeUnits};
use smallvec::SmallVec;
use style::context::SharedStyleContext;
use style::properties::ComputedValues;
use style::selector_parser::PseudoElement;
use style::values::specified::box_::DisplayOutside as StyloDisplayOutside;
use web_atoms::{local_name, ns};

use crate::BoxTree;
use crate::cell::{ArcRefCell, WeakRefCell};
use crate::context::LayoutContext;
use crate::dom_traversal::{Contents, NodeAndStyleInfo};
use crate::flexbox::FlexLevelBox;
use crate::flow::inline::text_run::TextRun;
use crate::flow::inline::{
    InlineFormattingContext, InlineItem, SharedInlineStyles, WeakInlineItem,
};
use crate::flow::{BlockLevelBox, BlockLevelCreator};
use crate::formatting_contexts::IndependentFormattingContext;
use crate::fragment_tree::{Fragment, FragmentFlags};
use crate::geom::PhysicalSize;
use crate::layout_box_base::LayoutBoxBase;
use crate::replaced::{CanvasInfo, IFrameInfo, ImageInfo, VideoInfo};
use crate::style_ext::{
    ComputedValuesExt, Display, DisplayGeneratingBox, DisplayLayoutInternal, DisplayOutside,
};
use crate::table::{TableLevelBox, WeakTableLevelBox};
use crate::taffy::{TaffyItemBox, TaffyItemBoxInner};

#[derive(MallocSizeOf)]
pub struct PseudoLayoutData {
    pseudo: PseudoElement,
    data: ArcRefCell<InnerDOMLayoutData>,
}

/// The data that is stored in each DOM node that is used by layout.
#[derive(Default, MallocSizeOf)]
pub struct InnerDOMLayoutData {
    pub(super) self_box: ArcRefCell<Option<LayoutBox>>,
    pub(super) pseudo_boxes: SmallVec<[PseudoLayoutData; 2]>,
}

impl InnerDOMLayoutData {
    fn pseudo_layout_data(
        &self,
        pseudo_element: PseudoElement,
    ) -> Option<ArcRefCell<InnerDOMLayoutData>> {
        for pseudo_layout_data in self.pseudo_boxes.iter() {
            if pseudo_element == pseudo_layout_data.pseudo {
                return Some(pseudo_layout_data.data.clone());
            }
        }
        None
    }

    fn create_pseudo_layout_data(
        &mut self,
        pseudo_element: PseudoElement,
    ) -> ArcRefCell<InnerDOMLayoutData> {
        let data: ArcRefCell<InnerDOMLayoutData> = Default::default();
        self.pseudo_boxes.push(PseudoLayoutData {
            pseudo: pseudo_element,
            data: data.clone(),
        });
        data
    }

    fn fragments(&self) -> Vec<Fragment> {
        self.with_fragments(<[Fragment]>::to_vec)
    }

    /// Run `callback` on the fragments without cloning them. Calls the callback on the empty array if the node has no box.
    fn with_fragments<T>(&self, callback: impl Fn(&[Fragment]) -> T) -> T {
        let self_box = self.self_box.borrow();
        self_box
            .as_ref()
            .and_then(|layout_box| layout_box.with_base(|base| callback(&base.fragments())))
            .unwrap_or_else(|| callback(&[]))
    }

    fn repair_style(&self, node: &ServoLayoutNode, context: &SharedStyleContext) {
        if let Some(layout_object) = &*self.self_box.borrow() {
            let new_style = node.style(context);
            let style = if node.as_element().is_some_and(|element| element.is_root()) {
                BoxTree::style_with_writing_mode_source_style(
                    new_style,
                    &BoxTree::writing_mode_source_style(context, *node),
                )
            } else {
                new_style
            };

            layout_object.repair_style(context, node, &style);
        }

        for pseudo_layout_data in self.pseudo_boxes.iter() {
            let Some(node_with_pseudo) = node.with_pseudo(pseudo_layout_data.pseudo) else {
                continue;
            };
            pseudo_layout_data
                .data
                .borrow()
                .repair_style(&node_with_pseudo, context);
        }
    }

    fn with_layout_box_base<T>(&self, callback: impl FnOnce(&LayoutBoxBase) -> T) -> Option<T> {
        self.self_box
            .borrow()
            .as_ref()
            .and_then(|data| data.with_base(callback))
    }

    fn with_layout_box_base_including_pseudos(&self, mut callback: impl FnMut(&LayoutBoxBase)) {
        self.with_layout_box_base(&mut callback);
        for pseudo_layout_data in self.pseudo_boxes.iter() {
            pseudo_layout_data
                .data
                .borrow()
                .with_layout_box_base(&mut callback);
        }
    }
}

/// A box that is stored in one of the `DOMLayoutData` slots.
#[derive(Debug, MallocSizeOf)]
pub(super) enum LayoutBox {
    DisplayContents(SharedInlineStyles),
    BlockLevel(ArcRefCell<BlockLevelBox>),
    InlineLevel(InlineItem),
    FlexLevel(ArcRefCell<FlexLevelBox>),
    TableLevelBox(TableLevelBox),
    TaffyItemBox(ArcRefCell<TaffyItemBox>),
    Text(ArcRefCell<TextRun>),
    Widget(ArcRefCell<IndependentFormattingContext>),
}

impl LayoutBox {
    fn parent(&self) -> Option<LayoutBox> {
        match self {
            LayoutBox::Text(text_run) => text_run
                .borrow()
                .parent_box
                .as_ref()
                .and_then(WeakLayoutBox::upgrade),
            _ => self.with_base(|base| base.parent_box()).flatten(),
        }
    }

    pub(crate) fn with_base<T>(&self, callback: impl FnOnce(&LayoutBoxBase) -> T) -> Option<T> {
        Some(match self {
            LayoutBox::DisplayContents(..) | LayoutBox::Text(..) => return None,
            LayoutBox::BlockLevel(block_level_box) => block_level_box.borrow().with_base(callback),
            LayoutBox::InlineLevel(inline_item) => inline_item.with_base(callback),
            LayoutBox::FlexLevel(flex_level_box) => flex_level_box.borrow().with_base(callback),
            LayoutBox::TaffyItemBox(taffy_item_box) => taffy_item_box.borrow().with_base(callback),
            LayoutBox::TableLevelBox(table_box) => table_box.with_base(callback),
            LayoutBox::Widget(widget_context) => callback(&widget_context.borrow().base),
        })
    }

    pub(crate) fn with_base_mut<T>(
        &mut self,
        callback: impl FnOnce(&mut LayoutBoxBase) -> T,
    ) -> Option<T> {
        Some(match self {
            LayoutBox::DisplayContents(..) | LayoutBox::Text(..) => return None,
            LayoutBox::BlockLevel(block_level_box) => {
                block_level_box.borrow_mut().with_base_mut(callback)
            },
            LayoutBox::InlineLevel(inline_item) => inline_item.with_base_mut(callback),
            LayoutBox::FlexLevel(flex_level_box) => {
                flex_level_box.borrow_mut().with_base_mut(callback)
            },
            LayoutBox::TaffyItemBox(taffy_item_box) => {
                taffy_item_box.borrow_mut().with_base_mut(callback)
            },
            LayoutBox::TableLevelBox(table_box) => table_box.with_base_mut(callback),
            LayoutBox::Widget(widget_context) => callback(&mut widget_context.borrow_mut().base),
        })
    }

    fn repair_style(
        &self,
        context: &SharedStyleContext,
        node: &ServoLayoutNode,
        new_style: &ServoArc<ComputedValues>,
    ) {
        match self {
            LayoutBox::DisplayContents(inline_shared_styles) => {
                *inline_shared_styles.style.borrow_mut() = new_style.clone();
                *inline_shared_styles.selected.borrow_mut() = node.selected_style(context);
            },
            LayoutBox::BlockLevel(block_level_box) => {
                block_level_box
                    .borrow_mut()
                    .repair_style(context, node, new_style);
            },
            LayoutBox::InlineLevel(inline_item) => {
                inline_item.repair_style(context, node, new_style);
            },
            LayoutBox::FlexLevel(flex_level_box) => flex_level_box
                .borrow_mut()
                .repair_style(context, node, new_style),
            LayoutBox::TableLevelBox(table_level_box) => {
                table_level_box.repair_style(context, node, new_style)
            },
            LayoutBox::TaffyItemBox(taffy_item_box) => taffy_item_box
                .borrow_mut()
                .repair_style(context, node, new_style),
            LayoutBox::Text(..) => {
                // There is nothing to update in this case.
            },
            LayoutBox::Widget(widget_context) => widget_context
                .borrow_mut()
                .repair_style(context, node, new_style),
        }
    }

    fn attached_to_tree(&self, layout_box: WeakLayoutBox) {
        match self {
            Self::DisplayContents(_) => {
                // This box can't have children, its contents get reparented to its parent.
                // Therefore, no need to do anything.
            },
            Self::BlockLevel(block_level_box) => {
                block_level_box.borrow().attached_to_tree(layout_box)
            },
            Self::InlineLevel(inline_item) => inline_item.attached_to_tree(layout_box),
            Self::FlexLevel(flex_level_box) => flex_level_box.borrow().attached_to_tree(layout_box),
            Self::TableLevelBox(table_level_box) => table_level_box.attached_to_tree(layout_box),
            Self::TaffyItemBox(taffy_item_box) => {
                taffy_item_box.borrow().attached_to_tree(layout_box)
            },
            Self::Text(..) => {
                // This kind of box cannot have children, so no need to do anything.
            },
            LayoutBox::Widget(widget_context) => {
                widget_context.borrow().attached_to_tree(layout_box)
            },
        }
    }

    fn downgrade(&self) -> WeakLayoutBox {
        match self {
            Self::DisplayContents(inline_shared_styles) => {
                WeakLayoutBox::DisplayContents(inline_shared_styles.clone())
            },
            Self::BlockLevel(block_level_box) => {
                WeakLayoutBox::BlockLevel(block_level_box.downgrade())
            },
            Self::InlineLevel(inline_item) => WeakLayoutBox::InlineLevel(inline_item.downgrade()),
            Self::FlexLevel(flex_level_box) => WeakLayoutBox::FlexLevel(flex_level_box.downgrade()),
            Self::TableLevelBox(table_level_box) => {
                WeakLayoutBox::TableLevelBox(table_level_box.downgrade())
            },
            Self::TaffyItemBox(taffy_item_box) => {
                WeakLayoutBox::TaffyItemBox(taffy_item_box.downgrade())
            },
            Self::Text(text_run) => WeakLayoutBox::Text(text_run.downgrade()),
            Self::Widget(widget_context) => WeakLayoutBox::Widget(widget_context.downgrade()),
        }
    }

    fn with_independent_formatting_context<T>(
        &self,
        callback: impl FnOnce(&IndependentFormattingContext) -> Option<T>,
    ) -> Option<T> {
        match self {
            LayoutBox::DisplayContents(..) => None,
            LayoutBox::BlockLevel(block_level_box) => match &*block_level_box.borrow() {
                BlockLevelBox::Independent(independent_formatting_context) => {
                    callback(independent_formatting_context)
                },
                BlockLevelBox::OutOfFlowAbsolutelyPositionedBox(positioned) => {
                    callback(&positioned.borrow().context)
                },
                BlockLevelBox::OutOfFlowFloatBox(float) => callback(&float.contents),
                BlockLevelBox::OutsideMarker(..) |
                BlockLevelBox::SameFormattingContextBlock(..) => None,
            },
            LayoutBox::InlineLevel(inline_item) => match inline_item {
                InlineItem::Atomic(atomic_item, ..) => callback(&atomic_item.borrow()),
                InlineItem::OutOfFlowFloatBox(float) => callback(&float.borrow().contents),
                InlineItem::OutOfFlowAbsolutelyPositionedBox(absolute, ..) => {
                    callback(&absolute.borrow().context)
                },
                InlineItem::StartInlineBox(..) |
                InlineItem::EndInlineBox(..) |
                InlineItem::TextRun(..) |
                InlineItem::BlockLevel(..) => None,
            },
            LayoutBox::FlexLevel(flex_level_box) => match &*flex_level_box.borrow() {
                FlexLevelBox::FlexItem(flex_item) => {
                    callback(&flex_item.independent_formatting_context)
                },
                FlexLevelBox::OutOfFlowAbsolutelyPositionedBox(absolute) => {
                    callback(&absolute.borrow().context)
                },
            },
            LayoutBox::TableLevelBox(table_level_box) => match table_level_box {
                TableLevelBox::Caption(caption) => callback(&caption.borrow().context),
                TableLevelBox::Cell(cell) => callback(&cell.borrow().context),
                TableLevelBox::TrackGroup(..) | TableLevelBox::Track(..) => None,
            },
            LayoutBox::TaffyItemBox(taffy_item_box) => {
                match &taffy_item_box.borrow().taffy_level_box {
                    TaffyItemBoxInner::InFlowBox(independent_formatting_context) => {
                        callback(independent_formatting_context)
                    },
                    TaffyItemBoxInner::OutOfFlowAbsolutelyPositionedBox(absolute) => {
                        callback(&absolute.borrow().context)
                    },
                }
            },
            LayoutBox::Text(..) => None,
            LayoutBox::Widget(widget_context) => callback(&widget_context.borrow()),
        }
    }

    pub(crate) fn with_inline_formatting_context<T>(
        &self,
        callback: impl FnOnce(&InlineFormattingContext) -> Option<T>,
    ) -> Option<T> {
        if let LayoutBox::BlockLevel(block_level_box) = self &&
            let BlockLevelBox::SameFormattingContextBlock(same_formatting_context_block) =
                &*block_level_box.borrow() &&
            let Some(inline_formatting_context) = same_formatting_context_block
                .contents
                .inline_formatting_context()
        {
            return callback(inline_formatting_context);
        }

        self.with_independent_formatting_context(|independent_formatting_context| {
            independent_formatting_context
                .inline_formatting_context()
                .and_then(callback)
        })
    }

    pub(crate) fn layout_box_for_containing_inline_formatting_context(&self) -> Option<LayoutBox> {
        let mut current = self.parent()?;
        while let LayoutBox::InlineLevel(InlineItem::StartInlineBox(..)) = current {
            current = current.parent()?;
        }
        Some(current)
    }
}

#[derive(Clone, Debug, MallocSizeOf)]
pub(super) enum WeakLayoutBox {
    DisplayContents(SharedInlineStyles),
    BlockLevel(WeakRefCell<BlockLevelBox>),
    InlineLevel(WeakInlineItem),
    FlexLevel(WeakRefCell<FlexLevelBox>),
    TableLevelBox(WeakTableLevelBox),
    TaffyItemBox(WeakRefCell<TaffyItemBox>),
    Text(WeakRefCell<TextRun>),
    Widget(WeakRefCell<IndependentFormattingContext>),
}

impl WeakLayoutBox {
    pub(crate) fn upgrade(&self) -> Option<LayoutBox> {
        Some(match self {
            Self::DisplayContents(inline_shared_styles) => {
                LayoutBox::DisplayContents(inline_shared_styles.clone())
            },
            Self::BlockLevel(block_level_box) => LayoutBox::BlockLevel(block_level_box.upgrade()?),
            Self::InlineLevel(inline_item) => LayoutBox::InlineLevel(inline_item.upgrade()?),
            Self::FlexLevel(flex_level_box) => LayoutBox::FlexLevel(flex_level_box.upgrade()?),
            Self::TableLevelBox(table_level_box) => {
                LayoutBox::TableLevelBox(table_level_box.upgrade()?)
            },
            Self::TaffyItemBox(taffy_item_box) => {
                LayoutBox::TaffyItemBox(taffy_item_box.upgrade()?)
            },
            Self::Text(text_run) => LayoutBox::Text(text_run.upgrade()?),
            Self::Widget(widget_context) => LayoutBox::Widget(widget_context.upgrade()?),
        })
    }
}

/// A wrapper for [`InnerDOMLayoutData`]. This is necessary to give the entire data
/// structure interior mutability, as we will need to mutate the layout data of
/// non-mutable DOM nodes.
#[derive(Default, MallocSizeOf)]
pub struct DOMLayoutData(AtomicRefCell<InnerDOMLayoutData>);

// The implementation of this trait allows the data to be stored in the DOM.
impl LayoutDataTrait for DOMLayoutData {}
impl GenericLayoutDataTrait for DOMLayoutData {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn set_text_run_selection(
        &self,
        new_range: Option<RangeAny<Utf32CodeUnits>>,
        new_paints_caret: bool,
    ) -> bool {
        let inner = self.0.borrow();
        // When `::first-letter` is used, one DOM text node can generate multiple text runs
        // so there isn’t a single place to set the new range
        if inner
            .pseudo_boxes
            .iter()
            .any(|pseudo_box| matches!(pseudo_box.pseudo, PseudoElement::FirstLetter))
        {
            return false;
        }
        if let Some(LayoutBox::Text(text_run)) = &*inner.self_box.borrow() {
            *text_run.borrow().run_data.selection.borrow_mut() = new_range;
            text_run
                .borrow()
                .run_data
                .paints_caret
                .store(new_paints_caret, Ordering::Relaxed);
            true
        } else {
            false
        }
    }

    fn set_element_selection(&self, selected: bool) -> bool {
        let inner = self.0.borrow();
        let inner_box = inner.self_box.borrow();
        let Some(inner_box) = &*inner_box else {
            return false;
        };
        inner_box
            .with_independent_formatting_context(|independent_formatting_context| {
                Some(independent_formatting_context.set_selection(selected))
            })
            .unwrap_or(false)
    }

    fn rendered_text(&self, range: RangeAny<Utf32CodeUnits>) -> Option<String> {
        let inner = self.0.borrow();
        let self_box = inner.self_box.borrow();

        let Some(LayoutBox::Text(text_run)) = self_box.as_ref() else {
            return None;
        };

        let text_run = text_run.borrow();
        let range_in_text_run = text_run.run_data.map_dom_range_to_transformed_range(range);
        let start_in_ifc = text_run.run_data.character_range_in_ifc_text.start;

        let string = text_run.run_data.text_content.get()?;
        let start =
            (range_in_text_run.start + start_in_ifc).to_utf8_code_units_in(AssumeUnder4GB, string);
        let end =
            (range_in_text_run.end + start_in_ifc).to_utf8_code_units_in(AssumeUnder4GB, string);
        Some(string[start.0 as usize..end.0 as usize].to_owned())
    }
}

pub struct BoxSlot<'dom> {
    pub(crate) slot: ArcRefCell<Option<LayoutBox>>,
    pub(crate) marker: PhantomData<&'dom ()>,
}

impl From<ArcRefCell<Option<LayoutBox>>> for BoxSlot<'_> {
    fn from(slot: ArcRefCell<Option<LayoutBox>>) -> Self {
        Self {
            slot,
            marker: PhantomData,
        }
    }
}

/// A mutable reference to a `LayoutBox` stored in a DOM element.
impl BoxSlot<'_> {
    pub(crate) fn set(self, layout_box: LayoutBox) {
        layout_box.attached_to_tree(layout_box.downgrade());
        *self.slot.borrow_mut() = Some(layout_box);
    }

    pub(crate) fn take_layout_box(&self) -> Option<LayoutBox> {
        self.slot.borrow_mut().take()
    }

    /// Call [`Self::take_layout_box`] and try to unwrap it into a [`TextRun`], returning `None` if
    /// the slot is empty or it does not contain a [`TextRun`]. Note that this will *always* clear
    /// the [`BoxSlot`].
    pub(crate) fn take_layout_box_as_text_run(&self) -> Option<ArcRefCell<TextRun>> {
        match self.take_layout_box()? {
            LayoutBox::Text(old_text_run) => Some(old_text_run),
            _ => None,
        }
    }
}

impl Drop for BoxSlot<'_> {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            assert!(self.slot.borrow().is_some(), "failed to set a layout box");
        }
    }
}

pub(crate) trait NodeExt<'dom> {
    /// Return true if the element is an HTML `<br>` element.
    fn is_html_br_element(&self) -> bool;
    /// Return true if the element is an HTML `<wbr>` element.
    fn is_html_wbr_element(&self) -> bool;
    /// Returns the relevant data wrapping into respective struct and its size in pixels.
    fn as_image(&self) -> Option<(ImageInfo, PhysicalSize<f64>)>;
    fn as_canvas(&self) -> Option<(CanvasInfo, PhysicalSize<f64>)>;
    fn as_iframe(&self) -> Option<IFrameInfo>;
    fn as_video(&self) -> Option<(VideoInfo, Option<PhysicalSize<f64>>)>;
    fn as_svg(&self) -> Option<SVGElementData<'dom>>;
    fn as_typeless_object_with_data_attribute(&self) -> Option<String>;

    fn ensure_inner_layout_data(&self) -> AtomicRefMut<'dom, InnerDOMLayoutData>;
    fn inner_layout_data(&self) -> Option<AtomicRef<'dom, InnerDOMLayoutData>>;
    fn inner_layout_data_mut(&self) -> Option<AtomicRefMut<'dom, InnerDOMLayoutData>>;
    fn box_slot(&self) -> BoxSlot<'dom>;

    /// Remove boxes for the element itself, and all of its pseudo-element boxes.
    fn unset_all_boxes(&self);

    /// Clear laid out `Fragment`s and dirty `Fragment` caches for all of this node's boxes,
    /// ensuring that the next `FragmentTree` layout that happens at this node is complete.
    fn clear_fragments_and_dirty_fragment_caches(&self);

    /// Clear laid out `Fragment`s and dirty `Fragment` caches for all this node's boxes and
    /// descendant's boxes, ensuring that the next `FragmentTree` layout that happens at and
    /// below this node is complete.
    fn clear_fragments_and_dirty_fragment_caches_recursively(&self);

    /// Clear laid out `Fragment`s and dirty `Fragment` caches for all this node's descendant's
    /// boxes.
    fn clear_fragments_and_dirty_fragment_caches_of_descendants(&self);

    /// Returns the [`NodeRenderingType`] for this [`LayoutNode`] which describes whether
    /// the node is being rendered, delegating rendering, or not being rendered at all
    /// based on whether it has a [`LayoutBox`] and what kind.
    fn rendering_type(&self) -> NodeRenderingType;

    fn fragments_for_pseudo(&self, pseudo_element: Option<PseudoElement>) -> Vec<Fragment>;

    /// Run `callback` on the fragments without cloning them. Calls the callback on the empty array if the node has no box.
    fn with_fragments<T>(&self, callback: impl Fn(&[Fragment]) -> T) -> T;
    /// Run `callback` on the `LayoutBoxBase` of this node's box or the box of its pseudo-element.
    /// Returns `None` if there is no such box.
    fn with_layout_box_base<T>(&self, callback: impl FnOnce(&LayoutBoxBase) -> T) -> Option<T>;
    fn with_layout_box_base_including_pseudos(&self, callback: impl FnMut(&LayoutBoxBase));

    fn repair_style(&self, context: &SharedStyleContext);

    /// Whether or not this node isolates downward flowing box tree rebuild damage and
    /// fragment tree layout cache damage. Roughly, this corresponds to independent
    /// formatting context boundaries.
    ///
    /// - The node's boxes themselves will be rebuilt, but not the descendant node's
    ///   boxes.
    /// - The node's fragment tree layout will be rebuilt, not the descendent node's
    ///   fragment tree layout cache.
    ///
    /// When this node has no box yet, `false` is returned.
    fn isolates_damage_for_damage_propagation(&self) -> bool;

    /// Try to re-run box tree reconstruction from this point. This can succeed if the
    /// node itself is still valid and isolates box tree damage from ancestors (for
    /// instance, if it starts an independent formatting context). **Note:** This assumes
    /// that no ancestors have box damage.
    ///
    /// Returns `true` if box tree reconstruction was sucessful and `false` otherwise.
    fn rebuild_box_tree_from_independent_formatting_context(
        &self,
        layout_context: &LayoutContext,
    ) -> bool;

    /// Whether or not the style of this node indicates that it should be absolutely
    /// positioned.
    fn is_absolutely_positioned(&self) -> bool;
}

impl<'dom> NodeExt<'dom> for ServoLayoutNode<'dom> {
    fn is_html_br_element(&self) -> bool {
        self.as_html_element()
            .is_some_and(|element| element.local_name() == &local_name!("br"))
    }

    fn is_html_wbr_element(&self) -> bool {
        self.as_html_element()
            .is_some_and(|element| element.local_name() == &local_name!("wbr"))
    }

    fn as_image(&self) -> Option<(ImageInfo, PhysicalSize<f64>)> {
        let (resource, metadata) = self.image_data()?;
        let width = metadata.map(|metadata| metadata.width).unwrap_or_default();
        let height = metadata.map(|metadata| metadata.height).unwrap_or_default();
        let (mut width, mut height) = (width as f64, height as f64);
        // Take `image_density` into account for calculating the size in pixels for images.
        if let Some(density) = self.image_density().filter(|density| *density != 1.) {
            width /= density;
            height /= density;
        }
        Some((
            ImageInfo {
                load_time: self.load_time(),
                image: resource,
                showing_broken_image_icon: self.showing_broken_image_icon(),
                url: self.image_url(),
            },
            PhysicalSize::new(width, height),
        ))
    }

    fn as_svg(&self) -> Option<SVGElementData<'dom>> {
        self.svg_data()
    }

    fn as_video(&self) -> Option<(VideoInfo, Option<PhysicalSize<f64>>)> {
        let data = self.media_data()?;
        let natural_size = if let Some(source) = &data.encoded_poster {
            Some(PhysicalSize::new(
                source.metadata.width.into(),
                source.metadata.height.into(),
            ))
        } else if let Some(frame) = data.current_frame {
            Some(PhysicalSize::new(frame.width.into(), frame.height.into()))
        } else {
            data.metadata
                .map(|meta| PhysicalSize::new(meta.width.into(), meta.height.into()))
        };
        Some((
            VideoInfo {
                encoded_poster: data.encoded_poster,
                image_key: data.current_frame.map(|frame| frame.image_key),
                poster_or_src_url: data.poster_or_src_url,
                frame_load_time: data.current_frame.and_then(|frame| frame.load_time),
            },
            natural_size,
        ))
    }

    fn as_canvas(&self) -> Option<(CanvasInfo, PhysicalSize<f64>)> {
        let canvas_data = self.canvas_data()?;
        let source = canvas_data.image_key;
        Some((
            CanvasInfo { source },
            PhysicalSize::new(canvas_data.width.into(), canvas_data.height.into()),
        ))
    }

    fn as_iframe(&self) -> Option<IFrameInfo> {
        match (self.iframe_pipeline_id(), self.iframe_browsing_context_id()) {
            (Some(pipeline_id), Some(browsing_context_id)) => Some(IFrameInfo {
                pipeline_id,
                browsing_context_id,
            }),
            _ => None,
        }
    }

    fn as_typeless_object_with_data_attribute(&self) -> Option<String> {
        if self.type_id() !=
            Some(ScriptLayoutNodeType::Element(
                LayoutElementType::HTMLObjectElement,
            ))
        {
            return None;
        }

        // TODO: This is the what the legacy layout system did, but really if Servo
        // supports any `<object>` that's an image, it should support those with URLs
        // and `type` attributes with image mime types.
        let element = self.as_element()?;
        if element.attribute(&ns!(), &local_name!("type")).is_some() {
            return None;
        }
        element
            .attribute_as_str(&ns!(), &local_name!("data"))
            .map(|string| string.to_owned())
    }

    fn ensure_inner_layout_data(&self) -> AtomicRefMut<'dom, InnerDOMLayoutData> {
        if self.layout_data().is_none() {
            self.initialize_layout_data::<DOMLayoutData>();
        }
        self.layout_data()
            .unwrap()
            .as_any()
            .downcast_ref::<DOMLayoutData>()
            .unwrap()
            .0
            .borrow_mut()
    }

    fn inner_layout_data(&self) -> Option<AtomicRef<'dom, InnerDOMLayoutData>> {
        self.layout_data().map(|data| {
            data.as_any()
                .downcast_ref::<DOMLayoutData>()
                .unwrap()
                .0
                .borrow()
        })
    }

    fn inner_layout_data_mut(&self) -> Option<AtomicRefMut<'dom, InnerDOMLayoutData>> {
        self.layout_data().map(|data| {
            data.as_any()
                .downcast_ref::<DOMLayoutData>()
                .unwrap()
                .0
                .borrow_mut()
        })
    }

    fn box_slot(&self) -> BoxSlot<'dom> {
        let pseudo_element_chain = self.pseudo_element_chain();
        let Some(primary) = pseudo_element_chain.primary else {
            return self.ensure_inner_layout_data().self_box.clone().into();
        };

        let Some(secondary) = pseudo_element_chain.secondary else {
            let primary_layout_data = self
                .ensure_inner_layout_data()
                .create_pseudo_layout_data(primary);
            return primary_layout_data.borrow().self_box.clone().into();
        };

        // It's *very* important that this not borrow the element's main
        // `InnerLayoutData`. Primary pseudo-elements are processed at the same recursion
        // level as the main data, so the `BoxSlot` is created sequentially with other
        // primary pseudo-elements and the element itself. The secondary pseudo-element is
        // one level deep, so could be happening in parallel with the primary
        // pseudo-elements or main element layout.
        let primary_layout_data = self
            .inner_layout_data()
            .expect("Should already have element InnerLayoutData here.")
            .pseudo_layout_data(primary)
            .expect("Should already have primary pseudo-element InnerLayoutData here");
        let secondary_layout_data = primary_layout_data
            .borrow_mut()
            .create_pseudo_layout_data(secondary);
        secondary_layout_data.borrow().self_box.clone().into()
    }

    fn unset_all_boxes(&self) {
        let mut layout_data = self.ensure_inner_layout_data();
        *layout_data.self_box.borrow_mut() = None;
        layout_data.pseudo_boxes.clear();

        // Stylo already takes care of removing all layout data
        // for DOM descendants of elements with `display: none`.
    }

    fn clear_fragments_and_dirty_fragment_caches_recursively(&self) {
        self.clear_fragments_and_dirty_fragment_caches();
        self.clear_fragments_and_dirty_fragment_caches_of_descendants();
    }

    fn clear_fragments_and_dirty_fragment_caches(&self) {
        self.with_layout_box_base_including_pseudos(|base| {
            base.clear_fragments_and_dirty_fragment_cache()
        });
    }

    fn clear_fragments_and_dirty_fragment_caches_of_descendants(&self) {
        for child in self.flat_tree_children() {
            child.clear_fragments_and_dirty_fragment_caches_recursively();
        }
    }

    fn rendering_type(&self) -> NodeRenderingType {
        let Some(layout_data) = self.inner_layout_data() else {
            return NodeRenderingType::NotRendered;
        };
        match &*layout_data.self_box.borrow() {
            Some(LayoutBox::DisplayContents(..)) => NodeRenderingType::DelegatesRendering,
            Some(..) => NodeRenderingType::Rendered,
            None => NodeRenderingType::NotRendered,
        }
    }

    fn with_layout_box_base<T>(&self, callback: impl FnOnce(&LayoutBoxBase) -> T) -> Option<T> {
        let pseudo_element_chain = self.pseudo_element_chain();
        let inner_layout_data = self.inner_layout_data()?;
        let Some(primary) = pseudo_element_chain.primary else {
            return inner_layout_data.with_layout_box_base(callback);
        };

        let primary_data = inner_layout_data.pseudo_layout_data(primary)?;
        drop(inner_layout_data);
        let Some(secondary) = pseudo_element_chain.secondary else {
            return primary_data.borrow().with_layout_box_base(callback);
        };

        primary_data
            .borrow()
            .pseudo_layout_data(secondary)?
            .borrow()
            .with_layout_box_base(callback)
    }

    fn with_layout_box_base_including_pseudos(&self, callback: impl FnMut(&LayoutBoxBase)) {
        if let Some(inner_layout_data) = self.inner_layout_data() {
            inner_layout_data.with_layout_box_base_including_pseudos(callback);
        }
    }

    fn fragments_for_pseudo(&self, pseudo_element: Option<PseudoElement>) -> Vec<Fragment> {
        let Some(layout_data) = self.inner_layout_data() else {
            return vec![];
        };
        match pseudo_element {
            Some(pseudo_element) => layout_data
                .pseudo_layout_data(pseudo_element)
                .map(|pseudo_layout_data| pseudo_layout_data.borrow().fragments())
                .unwrap_or_default(),
            None => layout_data.fragments(),
        }
    }

    fn with_fragments<T>(&self, callback: impl Fn(&[Fragment]) -> T) -> T {
        self.inner_layout_data().map_or_else(
            || callback(&[]),
            |layout_data| layout_data.with_fragments(&callback),
        )
    }

    fn repair_style(&self, context: &SharedStyleContext) {
        if let Some(layout_data) = self.inner_layout_data() {
            layout_data.repair_style(self, context);
        }
    }

    fn isolates_damage_for_damage_propagation(&self) -> bool {
        // Do not run incremental box and fragment tree layout at the `<body>` or root element as
        // there is some special processing that must happen for these elements and it currently
        // only happens when doing a full box tree construction traversal.
        if self.as_element().is_some_and(|element| {
            element.is_body_element_of_html_element_root() || element.is_root()
        }) {
            return false;
        }

        let Some(inner_layout_data) = self.inner_layout_data() else {
            return false;
        };
        let self_box = inner_layout_data.self_box.borrow();
        let Some(self_box) = &*self_box else {
            return false;
        };

        match self_box {
            LayoutBox::DisplayContents(..) => false,
            LayoutBox::BlockLevel(block_level) => matches!(
                &*block_level.borrow(),
                BlockLevelBox::Independent(..) |
                    BlockLevelBox::OutOfFlowFloatBox(..) |
                    BlockLevelBox::OutOfFlowAbsolutelyPositionedBox(..)
            ),
            LayoutBox::InlineLevel(inline_level) => matches!(
                inline_level,
                InlineItem::OutOfFlowAbsolutelyPositionedBox(..) | InlineItem::Atomic(..)
            ),
            LayoutBox::FlexLevel(..) => true,
            LayoutBox::TableLevelBox(table_level_box) => matches!(
                table_level_box,
                TableLevelBox::Cell(..) | TableLevelBox::Caption(..),
            ),
            LayoutBox::TaffyItemBox(..) => true,
            LayoutBox::Text(..) => unreachable!("An element should never be a text node"),
            LayoutBox::Widget(..) => unreachable!("Widgets are always pseudo-elements."),
        }
    }

    fn rebuild_box_tree_from_independent_formatting_context(
        &self,
        layout_context: &LayoutContext,
    ) -> bool {
        // Do not run incremental box tree layout at the `<body>` or root element as there
        // is some special processing that must happen for these elements and it currently
        // only happens when doing a full box tree construction traversal.
        if self.as_element().is_some_and(|element| {
            element.is_body_element_of_html_element_root() || element.is_root()
        }) {
            return false;
        }

        let layout_box = {
            let Some(mut inner_layout_data) = self.inner_layout_data_mut() else {
                return false;
            };
            inner_layout_data.pseudo_boxes.clear();
            inner_layout_data.self_box.clone()
        };

        let layout_box = layout_box.borrow();
        let Some(layout_box) = &*layout_box else {
            return false;
        };

        let info = NodeAndStyleInfo::new(*self, self.style(&layout_context.style_context));
        let box_style = info.style.get_box();
        let Display::GeneratingBox(display) = box_style.display.into() else {
            return false;
        };
        assert!(
            self.pseudo_element_chain().is_empty(),
            "Shouldn't try to rebuild box tree from a pseudo-element"
        );

        // Do not attempt this kind of incremental layout when elements are in the top layer.
        //
        // TODO: This can cause a full box tree rebuild to escape to the entire page, so this should
        // be handled incrementally as well. It requires special handling for the backdrop pseudo,
        // which we do not implement yet.
        let was_in_top_layer = self.with_layout_box_base(|base| base.style.in_top_layer());
        if info.style.in_top_layer() || was_in_top_layer != Some(false) {
            return false;
        }

        // TODO: Use a `LazyCell` once `LazyCell::into_inner()` stabilizes.
        let contents = OnceCell::new();
        let compute_contents = || Contents::for_element(info.node, layout_context);
        let display =
            || display.used_value_for_contents(contents.get_or_init(compute_contents), &info);
        match layout_box {
            LayoutBox::DisplayContents(..) => false,
            LayoutBox::BlockLevel(block_level) => {
                let mut block_level = block_level.borrow_mut();
                match &mut *block_level {
                    BlockLevelBox::Independent(independent_formatting_context) => {
                        if box_style.position.is_absolutely_positioned() ||
                            box_style.float.is_floating()
                        {
                            return false;
                        }
                        let DisplayGeneratingBox::OutsideInside {
                            outside: DisplayOutside::Block,
                            inside: display_inside,
                        } = display()
                        else {
                            return false;
                        };
                        let Some(parent_box) = independent_formatting_context.base.parent_box()
                        else {
                            // Above we already returned false for the root element.
                            return false;
                        };
                        let block_level_creator = parent_box.with_base(|parent_box_base| {
                            BlockLevelCreator::new_for_inflow_block_level_element(
                                &info,
                                display_inside,
                                contents.into_inner().unwrap_or_else(compute_contents),
                                independent_formatting_context.propagated_data,
                                &parent_box_base.style,
                            )
                        });
                        if !matches!(
                            block_level_creator,
                            Some(BlockLevelCreator::Independent { .. })
                        ) {
                            return false;
                        }
                        independent_formatting_context.rebuild(layout_context, &info);
                        true
                    },
                    BlockLevelBox::OutOfFlowFloatBox(float_box) => {
                        if !info.style.get_float().is_floating() {
                            return false;
                        }
                        float_box.contents.rebuild(layout_context, &info);
                        true
                    },
                    BlockLevelBox::OutOfFlowAbsolutelyPositionedBox(positioned_box) => {
                        // Even if absolute positioning blockifies the outer display type, if the
                        // original display was inline-level, then the box needs to be handled as
                        // an inline-level in order to compute the static position correctly.
                        // See `BlockContainerBuilder::handle_absolutely_positioned_element()`.
                        if !info.style.get_box().position.is_absolutely_positioned() ||
                            box_style.original_display.outside() != StyloDisplayOutside::Block
                        {
                            return false;
                        }
                        positioned_box
                            .borrow_mut()
                            .context
                            .rebuild(layout_context, &info);
                        true
                    },
                    _ => false,
                }
            },
            LayoutBox::InlineLevel(inline_level) => match inline_level {
                InlineItem::OutOfFlowAbsolutelyPositionedBox(positioned_box, ..) => {
                    if !info.style.get_box().position.is_absolutely_positioned() {
                        return false;
                    }
                    positioned_box
                        .borrow_mut()
                        .context
                        .rebuild(layout_context, &info);
                    true
                },
                InlineItem::Atomic(atomic_box, _, _) => {
                    let flags = match contents.get_or_init(compute_contents) {
                        Contents::NonReplaced(_) => FragmentFlags::empty(),
                        Contents::Replaced(_) => FragmentFlags::IS_REPLACED,
                        Contents::Widget(_) => FragmentFlags::IS_WIDGET,
                    };
                    if !info.style.is_atomic_inline_level(flags) {
                        return false;
                    }
                    atomic_box.borrow_mut().rebuild(layout_context, &info);
                    true
                },
                _ => false,
            },
            LayoutBox::FlexLevel(flex_level_box) => {
                let mut flex_level_box = flex_level_box.borrow_mut();
                match &mut *flex_level_box {
                    FlexLevelBox::FlexItem(flex_item_box) => {
                        if info.style.get_box().position.is_absolutely_positioned() ||
                            !flex_item_box.style().order_equals(&info.style)
                        {
                            return false;
                        }
                        flex_item_box
                            .independent_formatting_context
                            .rebuild(layout_context, &info)
                    },
                    FlexLevelBox::OutOfFlowAbsolutelyPositionedBox(positioned_box) => {
                        if !info.style.get_box().position.is_absolutely_positioned() {
                            return false;
                        }
                        positioned_box
                            .borrow_mut()
                            .context
                            .rebuild(layout_context, &info);
                    },
                }
                true
            },
            LayoutBox::TableLevelBox(table_level_box) => match table_level_box {
                TableLevelBox::Caption(caption) => {
                    if display() !=
                        DisplayGeneratingBox::LayoutInternal(DisplayLayoutInternal::TableCaption)
                    {
                        return false;
                    }
                    caption.borrow_mut().context.rebuild(layout_context, &info);
                    true
                },
                TableLevelBox::Cell(table_cell) => {
                    if display() !=
                        DisplayGeneratingBox::LayoutInternal(DisplayLayoutInternal::TableCell)
                    {
                        return false;
                    }
                    table_cell
                        .borrow_mut()
                        .context
                        .rebuild(layout_context, &info);
                    true
                },
                _ => false,
            },
            LayoutBox::TaffyItemBox(..) => false,
            LayoutBox::Text(..) => unreachable!("An element should never be a text node"),
            LayoutBox::Widget(..) => unreachable!("Widgets are always pseudo-elements."),
        }
    }

    fn is_absolutely_positioned(&self) -> bool {
        self.as_element().is_some_and(|element| {
            element
                .element_data()
                .styles
                .primary()
                .get_box()
                .position
                .is_absolutely_positioned()
        })
    }
}
