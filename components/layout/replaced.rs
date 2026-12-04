/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use app_units::{Au, MAX_AU};
use data_url::DataUrl;
use embedder_traits::ViewportDetails;
use euclid::{Scale, Size2D};
use layout_api::{IFrameSize, LayoutElement, LayoutImageDestination, LayoutNode, SVGElementData};
use malloc_size_of_derive::MallocSizeOf;
use net_traits::image_cache::{Image, ImageOrMetadataAvailable, VectorImage};
use net_traits::request::InternalRequest;
use script::layout_dom::ServoLayoutNode;
use servo_arc::Arc as ServoArc;
use servo_base::cross_process_instant::CrossProcessInstant;
use servo_base::id::{BrowsingContextId, PipelineId};
use servo_url::ServoUrl;
use style::Zero;
use style::attr::AttrValue;
use style::computed_values::object_fit::T as ObjectFit;
use style::logical_geometry::{LogicalAxis, WritingMode};
use style::properties::ComputedValues;
use style::url::ComputedUrl;
use style::values::CSSFloat;
use style::values::computed::Content;
use style::values::computed::image::Image as ComputedImage;
use style::values::generics::counters::{GenericContentItem, GenericContentItems};
use style::values::specified::length::LengthPercentage;
use url::Url;
use web_atoms::{local_name, ns};
use webrender_api::ImageKey;

use crate::SharedStyle;
use crate::containing_block::{ConstraintSpace, ContainingBlock};
use crate::context::{LayoutContext, LayoutImageCacheResult};
use crate::dom::NodeExt;
use crate::fragment_tree::{
    BaseFragment, BaseFragmentInfo, CollapsedBlockMargins, Fragment, FragmentAndLogicalRect,
    FragmentChildren, IFrameFragment, ImageFragment,
};
use crate::geom::{LogicalRect, LogicalVec2, PhysicalPoint, PhysicalRect, PhysicalSize};
use crate::layout_box_base::{IndependentFormattingContextLayoutResult, LayoutBoxBase};
use crate::sizing::{
    ComputeInlineContentSizes, InlineContentSizesResult, LazySize, SizeConstraint,
};
use crate::style_ext::{AspectRatio, Clamp, ComputedValuesExt, LayoutStyle};

#[derive(Debug, MallocSizeOf)]
pub(crate) struct ReplacedContents {
    base_fragment_info: BaseFragmentInfo,
    pub kind: ReplacedContentKind,
    /// Whether or not this [`ReplacedContents`] is due to content replacement, i.e.
    /// `content: <image>` in style.
    pub is_content_replacement: bool,
    /// Whether or not this replaced element is selected by the document selection.
    #[conditional_malloc_size_of]
    pub selected: Arc<AtomicBool>,
    /// The style to use for selection overlays on top of this replaced content.
    pub selected_style: SharedStyle,
    /// The natural size of this replaced content.
    natural_size: NaturalSizes,
}

/// The natural dimensions of a replaced element, including a height, width, and
/// aspect ratio.
///
/// * Raster images always have an natural width and height, with 1 image pixel = 1px.
///   The natural ratio should be based on dividing those.
///   See <https://github.com/w3c/csswg-drafts/issues/4572> for the case where either is zero.
///   PNG specifically disallows this but I (SimonSapin) am not sure about other formats.
///
/// * Form controls have both natural width and height **but no natural ratio**.
///   See <https://github.com/w3c/csswg-drafts/issues/1044> and
///   <https://drafts.csswg.org/css-images/#natural-dimensions> “In general, […]”
///
/// * For SVG, see <https://svgwg.org/svg2-draft/coords.html#SizingSVGInCSS>
///   and again <https://github.com/w3c/csswg-drafts/issues/4572>.
///
/// * IFrames do not have natural width and height or natural ratio according
///   to <https://drafts.csswg.org/css-images/#intrinsic-dimensions>.
#[derive(Debug, MallocSizeOf)]
pub(crate) struct NaturalSizes {
    pub width: Option<Au>,
    pub height: Option<Au>,
    pub ratio: Option<CSSFloat>,
}

impl NaturalSizes {
    pub(crate) fn from_width_and_height(width: f32, height: f32) -> Self {
        // https://drafts.csswg.org/css-images/#natural-aspect-ratio:
        // "If an object has a degenerate natural aspect ratio (at least one part being
        // zero or infinity), it is treated as having no natural aspect ratio.""
        let ratio = if width.is_normal() && height.is_normal() {
            Some(width / height)
        } else {
            None
        };

        Self {
            width: Some(Au::from_f32_px(width)),
            height: Some(Au::from_f32_px(height)),
            ratio,
        }
    }

    pub(crate) fn from_natural_size_in_dots(natural_size_in_dots: PhysicalSize<f64>) -> Self {
        // FIXME: should 'image-resolution' (when implemented) be used *instead* of
        // `script::dom::htmlimageelement::ImageRequest::current_pixel_density`?
        // https://drafts.csswg.org/css-images-4/#the-image-resolution
        let dppx = 1.0;
        let width = natural_size_in_dots.width as f32 / dppx;
        let height = natural_size_in_dots.height as f32 / dppx;
        Self::from_width_and_height(width, height)
    }

    pub(crate) fn empty() -> Self {
        Self {
            width: None,
            height: None,
            ratio: None,
        }
    }
}

#[derive(Debug, MallocSizeOf)]
pub(crate) struct CanvasInfo {
    pub source: Option<ImageKey>,
}

#[derive(Debug, MallocSizeOf)]
pub(crate) struct IFrameInfo {
    pub pipeline_id: PipelineId,
    pub browsing_context_id: BrowsingContextId,
}

#[derive(Debug, MallocSizeOf)]
pub(crate) struct ImageInfo {
    pub image: Option<Image>,
    pub showing_broken_image_icon: bool,
    pub is_alt_text_icon: bool,
    pub url: Option<ServoUrl>,
    pub load_time: Option<CrossProcessInstant>,
}

#[derive(Debug, MallocSizeOf)]
pub(crate) struct VideoInfo {
    pub image_key: Option<ImageKey>,
    pub poster_or_src_url: Option<ServoUrl>,
    pub frame_load_time: Option<CrossProcessInstant>,
}

#[derive(Debug, MallocSizeOf)]
pub(crate) enum ReplacedContentKind {
    Image(ImageInfo),
    IFrame(IFrameInfo),
    Canvas(CanvasInfo),
    Video(VideoInfo),
    SVGElement {
        vector_image: Option<VectorImage>,
        has_viewbox: bool,
    },
    Audio,
}

impl ReplacedContentKind {
    pub(crate) fn paints_selection_highlight(&self) -> bool {
        !matches!(
            self,
            ReplacedContentKind::Audio |
                ReplacedContentKind::IFrame(..) |
                ReplacedContentKind::Canvas(..)
        )
    }
}

impl ReplacedContents {
    pub fn for_element(node: ServoLayoutNode<'_>, context: &LayoutContext) -> Option<Self> {
        if let Some(ref data_attribute_string) = node.as_typeless_object_with_data_attribute() &&
            let Some(url) = try_to_parse_image_data_url(data_attribute_string)
        {
            return Self::from_image_url(node, context, &ComputedUrl::Valid(ServoArc::new(url)));
        }

        let (kind, natural_size) = {
            if let Some((image_info, natural_size_in_dots)) = node.as_image() {
                let has_non_empty_alt = node.as_element().is_some_and(|el| {
                    el.attribute_as_str(&ns!(), &local_name!("alt"))
                        .is_some_and(|alt| !alt.is_empty())
                });

                if image_info.showing_broken_image_icon && has_non_empty_alt {
                    return None;
                }

                if let Some(content_image) = Self::from_content_property(node, context) {
                    return Some(content_image);
                }

                (
                    ReplacedContentKind::Image(image_info),
                    NaturalSizes::from_natural_size_in_dots(natural_size_in_dots),
                )
            } else if let Some((canvas_info, natural_size_in_dots)) = node.as_canvas() {
                (
                    ReplacedContentKind::Canvas(canvas_info),
                    NaturalSizes::from_natural_size_in_dots(natural_size_in_dots),
                )
            } else if let Some(iframe_info) = node.as_iframe() {
                (
                    ReplacedContentKind::IFrame(iframe_info),
                    NaturalSizes::empty(),
                )
            } else if let Some((video_info, natural_size_in_dots)) = node.as_video() {
                (
                    ReplacedContentKind::Video(video_info),
                    natural_size_in_dots
                        .map_or_else(NaturalSizes::empty, NaturalSizes::from_natural_size_in_dots),
                )
            } else if let Some(svg_data) = node.as_svg() {
                Self::svg_kind_size(svg_data, context, node)
            } else if node
                .as_html_element()
                .is_some_and(|element| element.local_name() == &local_name!("audio"))
            {
                let natural_size = NaturalSizes {
                    width: None,
                    // 40px is the height of the controls.
                    // See /components/script/resources/media-controls.css
                    height: Some(Au::from_px(40)),
                    ratio: None,
                };
                (ReplacedContentKind::Audio, natural_size)
            } else {
                return Self::from_content_property(node, context);
            }
        };

        if let ReplacedContentKind::Image(ImageInfo {
            image: Some(Image::Raster(ref image)),
            ..
        }) = kind
        {
            context
                .image_resolver
                .handle_animated_image(node.opaque(), image.clone());
        }

        let paint_selection_highlight =
            kind.paints_selection_highlight() && node.replaced_is_selected();
        Some(Self {
            base_fragment_info: node.into(),
            kind,
            is_content_replacement: false,
            selected: Arc::new(AtomicBool::new(paint_selection_highlight)),
            selected_style: SharedStyle::new(node.selected_style(&context.style_context)),
            natural_size,
        })
    }

    fn svg_kind_size(
        svg_data: SVGElementData,
        context: &LayoutContext,
        node: ServoLayoutNode<'_>,
    ) -> (ReplacedContentKind, NaturalSizes) {
        let attr_to_computed = |attr_val: &AttrValue| {
            // See <https://github.com/w3c/csswg-drafts/issues/14117>:
            // > width and height only affect natural size if they're literal number-tokens,
            // > or dimension-tokens for an absolute length unit
            //
            // Note that numbers have already been converted into a length with px units.
            // The logic below avoids percentages, calc(), and non-absolute units.
            // Also requires a non-negative amount.
            match attr_val {
                AttrValue::LengthPercentage(_, Some(LengthPercentage::Length(length))) => length
                    .to_computed_pixel_length_without_context()
                    .ok()
                    .filter(|size| *size >= 0.),
                _ => None,
            }
        };
        let width = svg_data.width.and_then(attr_to_computed);
        let height = svg_data.height.and_then(attr_to_computed);

        let ratio = match (width, height) {
            (Some(width), Some(height)) if !width.is_zero() && !height.is_zero() => {
                Some(width / height)
            },
            _ => svg_data.view_box_ratio,
        };

        let natural_size = NaturalSizes {
            width: width.map(Au::from_f32_px),
            height: height.map(Au::from_f32_px),
            ratio,
        };

        let svg_source = match svg_data.source {
            None => {
                // The SVGSVGElement is not yet serialized, so we add it to a list
                // and hand it over to script to peform the serialization.
                context
                    .image_resolver
                    .queue_svg_element_for_serialization(node);
                None
            },
            // If `svg_source_result` is `Err()`, it means that the previous attempt
            // had errored, then don't attempt to serialize again.
            Some(svg_source_result) => svg_source_result.ok(),
        };

        let cached_image = svg_source.and_then(|svg_source| {
            context
                .image_resolver
                .get_cached_image_for_url(
                    node.opaque(),
                    svg_source,
                    LayoutImageDestination::BoxTreeConstruction,
                    InternalRequest::Yes,
                )
                .ok()
        });

        let vector_image = cached_image.map(|image| match image {
            Image::Vector(mut vector_image) => {
                vector_image.svg_id = Some(svg_data.svg_id);
                vector_image
            },
            _ => unreachable!("SVG element can't contain a raster image."),
        });

        (
            ReplacedContentKind::SVGElement {
                vector_image,
                has_viewbox: svg_data.view_box_ratio.is_some(),
            },
            natural_size,
        )
    }

    fn from_content_property(node: ServoLayoutNode<'_>, context: &LayoutContext) -> Option<Self> {
        // If the `content` property is a single image URL, non-replaced boxes
        // and images get replaced with the given image.
        if let Content::Items(GenericContentItems { items, .. }) =
            node.style(&context.style_context).get_content() &&
            let [GenericContentItem::Image(image)] = items.as_slice()
        {
            // Invalid images are treated as zero-sized.
            let mut replaced_contents = Self::from_image(node, context, image)
                .unwrap_or_else(|| Self::zero_sized_invalid_image(node, context));

            replaced_contents.is_content_replacement = true;
            node.clear_fragments_and_dirty_fragment_caches_of_descendants();
            return Some(replaced_contents);
        }
        None
    }

    pub fn from_image_url(
        node: ServoLayoutNode<'_>,
        context: &LayoutContext,
        image_url: &ComputedUrl,
    ) -> Option<Self> {
        let ComputedUrl::Valid(image_url) = image_url else {
            return None;
        };
        let (image, width, height) = match context.image_resolver.get_or_request_image_or_meta(
            node.opaque(),
            image_url.clone().into(),
            LayoutImageDestination::BoxTreeConstruction,
            InternalRequest::No,
        ) {
            LayoutImageCacheResult::DataAvailable(img_or_meta) => match img_or_meta {
                ImageOrMetadataAvailable::ImageAvailable { image, .. } => {
                    if let Image::Raster(image) = &image {
                        context
                            .image_resolver
                            .handle_animated_image(node.opaque(), image.clone());
                    }
                    let metadata = image.metadata();
                    (Some(image), metadata.width as f32, metadata.height as f32)
                },
                ImageOrMetadataAvailable::MetadataAvailable(metadata, _id) => {
                    (None, metadata.width as f32, metadata.height as f32)
                },
            },
            LayoutImageCacheResult::Pending | LayoutImageCacheResult::LoadError => return None,
        };
        Some(Self {
            base_fragment_info: node.into(),
            kind: ReplacedContentKind::Image(ImageInfo {
                load_time: image.as_ref().and_then(|image| image.load_time()),
                image,
                showing_broken_image_icon: false,
                is_alt_text_icon: false,
                url: Some(image_url.clone().into()),
            }),
            is_content_replacement: false,
            selected: Arc::new(AtomicBool::new(node.replaced_is_selected())),
            selected_style: SharedStyle::new(node.selected_style(&context.style_context)),
            natural_size: NaturalSizes::from_width_and_height(width, height),
        })
    }

    pub fn from_image(
        element: ServoLayoutNode<'_>,
        context: &LayoutContext,
        image: &ComputedImage,
    ) -> Option<Self> {
        match image {
            ComputedImage::Url(image_url) => Self::from_image_url(element, context, image_url),
            _ => None, // TODO
        }
    }

    pub(crate) fn zero_sized_invalid_image(
        node: ServoLayoutNode<'_>,
        context: &LayoutContext,
    ) -> Self {
        Self {
            base_fragment_info: node.into(),
            kind: ReplacedContentKind::Image(ImageInfo {
                image: None,
                showing_broken_image_icon: false,
                is_alt_text_icon: false,
                url: None,
                load_time: None,
            }),
            is_content_replacement: false,
            selected: Default::default(),
            selected_style: SharedStyle::new(node.selected_style(&context.style_context)),
            natural_size: NaturalSizes::from_width_and_height(0., 0.),
        }
    }

    pub(crate) fn broken_image_icon(
        node: ServoLayoutNode<'_>,
        context: &LayoutContext,
    ) -> Option<Self> {
        let (mut image_info, natural_size_in_dots) = node.as_image()?;
        if !image_info.showing_broken_image_icon || image_info.image.is_none() {
            return None;
        }

        image_info.is_alt_text_icon = true;

        Some(Self {
            base_fragment_info: node.into(),
            kind: ReplacedContentKind::Image(image_info),
            is_content_replacement: false,
            selected: Arc::new(AtomicBool::new(false)),
            selected_style: SharedStyle::new(node.selected_style(&context.style_context)),
            natural_size: NaturalSizes::from_natural_size_in_dots(natural_size_in_dots),
        })
    }

    #[inline]
    fn is_broken_image(&self) -> bool {
        matches!(&self.kind, ReplacedContentKind::Image(image_info) if image_info.showing_broken_image_icon)
    }

    #[inline]
    fn content_size(
        &self,
        axis: LogicalAxis,
        preferred_aspect_ratio: Option<AspectRatio>,
        get_size_in_opposite_axis: &dyn Fn() -> SizeConstraint,
        get_fallback_size: &dyn Fn() -> Au,
    ) -> Au {
        let Some(ratio) = preferred_aspect_ratio else {
            return get_fallback_size();
        };
        let transfer = |size| ratio.compute_dependent_size(axis, size);
        match get_size_in_opposite_axis() {
            SizeConstraint::Definite(size) => transfer(size),
            SizeConstraint::MinMax(min_size, max_size) => get_fallback_size()
                .clamp_between_extremums(transfer(min_size), max_size.map(transfer)),
        }
    }

    fn calculate_fragment_rect(
        &self,
        style: &ServoArc<ComputedValues>,
        size: PhysicalSize<Au>,
    ) -> (PhysicalSize<Au>, PhysicalRect<Au>) {
        if let ReplacedContentKind::Image(ImageInfo {
            image: Some(Image::Raster(image)),
            showing_broken_image_icon: true,
            ..
        }) = &self.kind
        {
            let size = Size2D::new(
                Au::from_f32_px(image.metadata.width as f32),
                Au::from_f32_px(image.metadata.height as f32),
            )
            .min(size);
            return (PhysicalSize::zero(), size.into());
        }

        let natural_size = PhysicalSize::new(
            self.natural_size.width.unwrap_or(size.width),
            self.natural_size.height.unwrap_or(size.height),
        );

        let object_fit_size = self.natural_size.ratio.map_or(size, |width_over_height| {
            let preserve_aspect_ratio_with_comparison =
                |size: PhysicalSize<Au>, comparison: fn(&Au, &Au) -> bool| {
                    let candidate_width = size.height.scale_by(width_over_height);
                    if comparison(&candidate_width, &size.width) {
                        return PhysicalSize::new(candidate_width, size.height);
                    }

                    let candidate_height = size.width.scale_by(1. / width_over_height);
                    debug_assert!(comparison(&candidate_height, &size.height));
                    PhysicalSize::new(size.width, candidate_height)
                };

            match style.get_object_fit() {
                ObjectFit::Fill => size,
                ObjectFit::Contain => preserve_aspect_ratio_with_comparison(size, PartialOrd::le),
                ObjectFit::Cover => preserve_aspect_ratio_with_comparison(size, PartialOrd::ge),
                ObjectFit::None => natural_size,
                ObjectFit::ScaleDown => {
                    preserve_aspect_ratio_with_comparison(size.min(natural_size), PartialOrd::le)
                },
            }
        });

        let object_position = style.get_object_position();
        let horizontal_position = object_position
            .horizontal
            .to_used_value(size.width - object_fit_size.width);
        let vertical_position = object_position
            .vertical
            .to_used_value(size.height - object_fit_size.height);

        let object_position = PhysicalPoint::new(horizontal_position, vertical_position);
        (
            object_fit_size,
            PhysicalRect::new(object_position, object_fit_size),
        )
    }

    pub fn make_fragments(
        &self,
        layout_context: &LayoutContext,
        style: &ServoArc<ComputedValues>,
        size: PhysicalSize<Au>,
    ) -> Vec<FragmentAndLogicalRect> {
        let (object_fit_size, mut rect) = self.calculate_fragment_rect(style, size);
        let clip = PhysicalRect::new(PhysicalPoint::origin(), size);

        let base = BaseFragment::new(self.base_fragment_info, PhysicalSize::default());
        let logical_rect = |rect| {
            LogicalRect::from_physical(
                rect,
                style.writing_mode,
                LogicalVec2::from_physical_size(&size, style.writing_mode),
            )
        };
        match &self.kind {
            ReplacedContentKind::Image(image_info) => image_info
                .image
                .as_ref()
                .and_then(|image| {
                    let scale = layout_context.style_context.device_pixel_ratio();
                    let size = Size2D::new(
                        object_fit_size.width.scale_by(scale.0).to_px(),
                        object_fit_size.height.scale_by(scale.0).to_px(),
                    );
                    layout_context.image_resolver.image_key_from_cached_image(
                        image,
                        size,
                        self.base_fragment_info.tag.map(|tag| tag.node),
                    )
                })
                .map(|image_key| {
                    FragmentAndLogicalRect::new(
                        Fragment::Image(Arc::new(ImageFragment {
                            base,
                            style: style.clone().into(),
                            selected_style: self.selected_style.clone(),
                            clip,
                            image_key: Some(image_key),
                            showing_broken_image_icon: image_info.showing_broken_image_icon,
                            drawing_broken_image_border: image_info.showing_broken_image_icon &&
                                !image_info.is_alt_text_icon,
                            url: image_info.url.clone(),
                            load_time: image_info.load_time,
                            natural_width: self.natural_size.width,
                            natural_height: self.natural_size.height,
                            selected: self.selected.clone(),
                        })),
                        logical_rect(rect),
                    )
                })
                .into_iter()
                .collect(),
            ReplacedContentKind::Video(video_info) => {
                vec![FragmentAndLogicalRect::new(
                    Fragment::Image(Arc::new(ImageFragment {
                        base,
                        style: style.clone().into(),
                        selected_style: self.selected_style.clone(),
                        clip,
                        image_key: video_info.image_key,
                        showing_broken_image_icon: false,
                        drawing_broken_image_border: false,
                        url: video_info.poster_or_src_url.clone(),
                        load_time: video_info.frame_load_time,
                        natural_width: self.natural_size.width,
                        natural_height: self.natural_size.height,
                        selected: self.selected.clone(),
                    })),
                    logical_rect(rect),
                )]
            },
            ReplacedContentKind::IFrame(iframe) => {
                let size = Size2D::new(rect.size.width.to_f32_px(), rect.size.height.to_f32_px());
                let hidpi_scale_factor = layout_context.style_context.device_pixel_ratio();

                layout_context.iframe_sizes.lock().insert(
                    iframe.browsing_context_id,
                    IFrameSize {
                        browsing_context_id: iframe.browsing_context_id,
                        pipeline_id: iframe.pipeline_id,
                        viewport_details: ViewportDetails {
                            size,
                            hidpi_scale_factor: Scale::new(hidpi_scale_factor.0),
                            device_size: layout_context.device_size.cast_unit(),
                        },
                    },
                );
                vec![FragmentAndLogicalRect::new(
                    Fragment::IFrame(Arc::new(IFrameFragment {
                        base,
                        style: style.clone().into(),
                        pipeline_id: iframe.pipeline_id,
                    })),
                    logical_rect(rect),
                )]
            },
            ReplacedContentKind::Canvas(canvas_info) => {
                if self.natural_size.width == Some(Au::zero()) ||
                    self.natural_size.height == Some(Au::zero())
                {
                    return vec![];
                }

                let Some(image_key) = canvas_info.source else {
                    return vec![];
                };

                vec![FragmentAndLogicalRect::new(
                    Fragment::Image(Arc::new(ImageFragment {
                        base,
                        style: style.clone().into(),
                        selected_style: self.selected_style.clone(),
                        clip,
                        image_key: Some(image_key),
                        showing_broken_image_icon: false,
                        drawing_broken_image_border: false,
                        url: None,
                        load_time: None,
                        natural_width: self.natural_size.width,
                        natural_height: self.natural_size.height,
                        selected: self.selected.clone(),
                    })),
                    logical_rect(rect),
                )]
            },
            ReplacedContentKind::SVGElement {
                vector_image,
                has_viewbox,
            } => {
                let Some(vector_image) = vector_image else {
                    return vec![];
                };

                if !has_viewbox {
                    rect = PhysicalSize::new(
                        vector_image
                            .metadata
                            .width
                            .try_into()
                            .map_or(MAX_AU, Au::from_px),
                        vector_image
                            .metadata
                            .height
                            .try_into()
                            .map_or(MAX_AU, Au::from_px),
                    )
                    .into();
                };

                let scale = layout_context.style_context.device_pixel_ratio();
                let raster_size = Size2D::new(
                    rect.width().scale_by(scale.0).to_px(),
                    rect.height().scale_by(scale.0).to_px(),
                );

                let tag = self.base_fragment_info.tag.unwrap();
                layout_context
                    .image_resolver
                    .rasterize_vector_image(
                        vector_image.id,
                        raster_size,
                        tag.node,
                        vector_image.svg_id,
                    )
                    .and_then(|image| image.id)
                    .map(|image_key| {
                        FragmentAndLogicalRect::new(
                            Fragment::Image(Arc::new(ImageFragment {
                                base,
                                style: style.clone().into(),
                                selected_style: self.selected_style.clone(),
                                clip,
                                image_key: Some(image_key),
                                showing_broken_image_icon: false,
                                drawing_broken_image_border: false,
                                url: None,
                                load_time: None,
                                natural_width: self.natural_size.width,
                                natural_height: self.natural_size.height,
                                selected: self.selected.clone(),
                            })),
                            logical_rect(rect),
                        )
                    })
                    .into_iter()
                    .collect()
            },
            ReplacedContentKind::Audio => vec![],
        }
    }

    pub(crate) fn preferred_aspect_ratio(
        &self,
        style: &ComputedValues,
        padding_border_sums: &LogicalVec2<Au>,
        target_writing_mode: WritingMode,
    ) -> Option<AspectRatio> {
        if matches!(self.kind, ReplacedContentKind::Audio) {
            // This isn't specified, but other browsers don't support `aspect-ratio` on `<audio>`.
            // See <https://phabricator.services.mozilla.com/D118245>
            return None;
        }
        if self.is_broken_image() {
            // This isn't specified, but when an image is broken, we should prefer to the aspect
            // ratio from the style, rather than the aspect ratio from the broken image icon.
            // Note that the broken image icon *does* affect the content size of the image
            // though as we want the image to be as big as the icon if the size was not specified
            // in the style.
            style.preferred_aspect_ratio(None, padding_border_sums, target_writing_mode)
        } else {
            style.preferred_aspect_ratio(
                self.natural_size.ratio,
                padding_border_sums,
                target_writing_mode,
            )
        }
    }

    /// The inline size that would result from combining the natural size
    /// and the default object size, but disregarding the specified size.
    /// <https://drafts.csswg.org/css-images-3/#natural-dimensions>
    /// <https://drafts.csswg.org/css-images-3/#default-object-size>
    /// <https://drafts.csswg.org/css-images-3/#specified-size>
    pub(crate) fn fallback_inline_size(&self, writing_mode: WritingMode) -> Au {
        if writing_mode.is_horizontal() {
            self.natural_size.width.unwrap_or_else(|| Au::from_px(300))
        } else {
            self.natural_size.height.unwrap_or_else(|| Au::from_px(150))
        }
    }

    /// The block size that would result from combining the natural size
    /// and the default object size, but disregarding the specified size.
    /// <https://drafts.csswg.org/css-images-3/#natural-dimensions>
    /// <https://drafts.csswg.org/css-images-3/#default-object-size>
    /// <https://drafts.csswg.org/css-images-3/#specified-size>
    pub(crate) fn fallback_block_size(&self, writing_mode: WritingMode) -> Au {
        if writing_mode.is_horizontal() {
            self.natural_size.height.unwrap_or_else(|| Au::from_px(150))
        } else {
            self.natural_size.width.unwrap_or_else(|| Au::from_px(300))
        }
    }

    pub(crate) fn logical_natural_sizes(
        &self,
        writing_mode: WritingMode,
    ) -> LogicalVec2<Option<Au>> {
        if writing_mode.is_horizontal() {
            LogicalVec2 {
                inline: self.natural_size.width,
                block: self.natural_size.height,
            }
        } else {
            LogicalVec2 {
                inline: self.natural_size.height,
                block: self.natural_size.width,
            }
        }
    }

    #[inline]
    pub(crate) fn layout_style<'a>(&self, base: &'a LayoutBoxBase) -> LayoutStyle<'a> {
        LayoutStyle::Default(&base.style)
    }

    pub(crate) fn layout(
        &self,
        layout_context: &LayoutContext,
        containing_block_for_children: &ContainingBlock,
        preferred_aspect_ratio: Option<AspectRatio>,
        target_writing_mode: WritingMode,
        base: &LayoutBoxBase,
        lazy_block_size: &LazySize,
    ) -> IndependentFormattingContextLayoutResult {
        let inline_size = containing_block_for_children.inline_size();
        let content_block_size = self.content_size(
            LogicalAxis::Block,
            preferred_aspect_ratio,
            &|| SizeConstraint::Definite(inline_size),
            &|| self.fallback_block_size(target_writing_mode),
        );
        let size = LogicalVec2 {
            inline: inline_size,
            block: lazy_block_size.resolve(|| content_block_size),
        }
        .to_physical_size(target_writing_mode);
        IndependentFormattingContextLayoutResult {
            baselines: Default::default(),
            collapsible_margins_in_children: CollapsedBlockMargins::zero(),
            content_block_size,
            content_inline_size_for_table: None,
            // The result doesn't depend on `containing_block_for_children.size.block`,
            // but it depends on `lazy_block_size`, which is probably tied to that.
            depends_on_block_constraints: true,
            fragments: FragmentChildren(self.make_fragments(layout_context, &base.style, size)),
            specific_layout_info: None,
        }
    }

    /// Set whether or not this [`ReplacedContents`] is selected. Returns `true` if anything
    /// changed.
    pub(crate) fn set_selection(&self, selected: bool) -> bool {
        // Only build a display list if the value changed and its content actually paints a
        // selection highlight.
        self.kind.paints_selection_highlight() &&
            self.selected.swap(selected, Ordering::Relaxed) != selected
    }
}

impl ComputeInlineContentSizes for ReplacedContents {
    fn compute_inline_content_sizes(
        &self,
        _: &LayoutContext,
        constraint_space: &ConstraintSpace,
    ) -> InlineContentSizesResult {
        debug_assert!(!constraint_space.has_quirky_block_size.0);
        let inline_content_size = self.content_size(
            LogicalAxis::Inline,
            constraint_space.preferred_aspect_ratio,
            &|| constraint_space.maybe_quirky_block_size,
            &|| self.fallback_inline_size(constraint_space.containing_block_writing_mode),
        );
        InlineContentSizesResult {
            sizes: inline_content_size.into(),
            depends_on_block_constraints: constraint_space.preferred_aspect_ratio.is_some(),
        }
    }
}

fn try_to_parse_image_data_url(string: &str) -> Option<Url> {
    if !string.starts_with("data:") {
        return None;
    }
    let data_url = DataUrl::process(string).ok()?;
    let mime_type = data_url.mime_type();
    if mime_type.type_ != "image" {
        return None;
    }

    // TODO: Find a better way to test for supported image formats. Currently this type of check is
    // repeated several places in Servo, but should be centralized somehow.
    if !matches!(
        mime_type.subtype.as_str(),
        "png" | "jpeg" | "gif" | "webp" | "bmp" | "ico"
    ) {
        return None;
    }

    Url::parse(string).ok()
}
