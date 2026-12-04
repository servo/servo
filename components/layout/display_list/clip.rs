/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::cell::LazyCell;

use app_units::Au;
use malloc_size_of_derive::MallocSizeOf;
use servo_base::id::ScrollTreeNodeId;
use style::values::computed::basic_shape::{BasicShape, ClipPath};
use style::values::computed::position::Position;
use style::values::computed::{FillRule as ComputedFillRule, Length, LengthPercentage};
use style::values::generics::basic_shape::{
    GenericPolygon, GenericShapeRadius, ShapeBox, ShapeGeometryBox,
};
use style::values::generics::position::GenericPositionOrAuto;
use webrender_api::units::{LayoutPoint, LayoutRect, LayoutSideOffsets, LayoutSize};
use webrender_api::{BorderRadius, FillRule, Path, PathBuilder};

use super::{BuilderForBoxFragment, compute_margin_box_radius};
use crate::fragment_tree::BoxFragmentWithStyle;
use crate::geom::PhysicalPoint;

/// An identifier for a clip used during StackingContextTree construction. This is a simple index in
/// a [`ClipStore`]s vector of clips.
#[derive(Clone, Copy, Debug, Eq, Hash, MallocSizeOf, PartialEq)]
pub(crate) struct ClipId(pub usize);

impl ClipId {
    /// Equivalent to [`ClipChainId::INVALID`]. This means "no clip."
    pub(crate) const INVALID: ClipId = ClipId(usize::MAX);
}

impl Default for ClipId {
    fn default() -> Self {
        Self::INVALID
    }
}

#[derive(Clone, MallocSizeOf)]
pub(crate) enum ClipKind {
    /// Rounded-rectangular clips, also used to represent rectangle, circular and ellipse clips.
    Rect {
        rect: LayoutRect,
        radii: BorderRadius,
    },
    /// Clip path representation required by WebRender. Supporting CSS clip-path.
    Path {
        fill_rule: FillRule,
        /// The rect that contains the path, in spatial node's coordinate space. Clips the content
        /// outside of the rect.
        path_containing_rect: LayoutRect,
        /// The clip path, in the coordinate space of the path_containing_rect.
        path: Path,
    },
}

impl ClipKind {
    fn from_css_polygon(
        polygon: &GenericPolygon<LengthPercentage>,
        layout_box: LayoutRect,
    ) -> Self {
        let box_height = Length::new(layout_box.height());
        let box_width = Length::new(layout_box.width());

        // Pre-emptively snap to device-pixel when calculating the origin of the layout box.
        // This allow us to place the path clip properly after the snap within WebRender.
        // TODO: should round to nearest device-pixel considering the DPR.
        let offset_to_containing_block = layout_box.min.to_vector().round();
        let vertices = polygon
            .coordinates
            .iter()
            .map(|coordinate| {
                LayoutPoint::new(
                    coordinate.0.resolve(box_width).px(),
                    coordinate.1.resolve(box_height).px(),
                ) + offset_to_containing_block
            })
            .collect::<Vec<_>>();

        // Follows Firefox by inflating the rectangle so that it doesn't clip the path's
        // anti-aliasing.
        // TODO: should inflate by one device-pixel considering the DPR.
        let path_containing_rect = LayoutRect::from_points(vertices.clone()).inflate(1.0, 1.0);

        // Returning zero clip for safety, note that stylo should prevent this from happening.
        let Some(first_vertex) = vertices.first().cloned() else {
            return ClipKind::Rect {
                rect: LayoutRect::zero(),
                radii: BorderRadius::zero(),
            };
        };

        let origin = path_containing_rect.min;
        let mut path_builder = PathBuilder::new();

        path_builder.begin(first_vertex - origin.to_vector());
        for vertex in &vertices[1..] {
            path_builder.line_to(*vertex - origin.to_vector());
        }
        path_builder.end(true);

        let fill_rule = match polygon.fill {
            ComputedFillRule::Nonzero => FillRule::Nonzero,
            ComputedFillRule::Evenodd => FillRule::Evenodd,
        };

        ClipKind::Path {
            fill_rule,
            path_containing_rect,
            path: path_builder.build(),
        }
    }

    // TODO: this depend on the fate of clip-path polygon PR.
    pub(crate) fn from_polygon_vertices(vertices: Vec<LayoutPoint>, fill_rule: FillRule) -> Self {
        // Follows Firefox by inflating the rectangle so that it doesn't clip the path's
        // anti-aliasing.
        // TODO: should inflate by one device-pixel considering the DPR.
        let path_containing_rect = LayoutRect::from_points(vertices.clone()).inflate(1.0, 1.0);

        // Returning zero clip for safety, note that stylo should prevent this from happening.
        let Some(first_vertex) = vertices.first().cloned() else {
            return ClipKind::Rect {
                rect: LayoutRect::zero(),
                radii: BorderRadius::zero(),
            };
        };

        let origin = path_containing_rect.min;
        let mut path_builder = PathBuilder::new();

        path_builder.begin(first_vertex - origin.to_vector());
        for vertex in &vertices[1..] {
            path_builder.line_to(*vertex - origin.to_vector());
        }
        path_builder.end(true);

        ClipKind::Path {
            fill_rule,
            path_containing_rect,
            path: path_builder.build(),
        }
    }
}

/// All the information needed to create a clip on a WebRender display list. These are created at
/// two times: during `StackingContextTree` creation and during WebRender display list construction.
/// Only the former are stored in a [`ClipStore`].
#[derive(Clone, MallocSizeOf)]
pub(crate) struct Clip {
    pub id: ClipId,
    pub clip_kind: ClipKind,
    pub parent_scroll_node_id: ScrollTreeNodeId,
    pub parent_clip_id: ClipId,
}

/// A simple vector of [`Clip`] that is built during `StackingContextTree` construction.
/// These are later turned into WebRender clips and clip chains during WebRender display
/// list construction.
#[derive(Clone, Default, MallocSizeOf)]
pub(crate) struct StackingContextTreeClipStore(pub Vec<Clip>);

impl StackingContextTreeClipStore {
    pub(super) fn get(&self, clip_id: ClipId) -> &Clip {
        &self.0[clip_id.0]
    }

    pub(crate) fn add_rectangular_clip(
        &mut self,
        radii: webrender_api::BorderRadius,
        rect: LayoutRect,
        parent_scroll_node_id: ScrollTreeNodeId,
        parent_clip_id: ClipId,
    ) -> ClipId {
        let id = ClipId(self.0.len());
        self.0.push(Clip {
            id,
            clip_kind: ClipKind::Rect { rect, radii },
            parent_scroll_node_id,
            parent_clip_id,
        });
        id
    }

    pub(crate) fn add_clip(
        &mut self,
        clip_kind: ClipKind,
        parent_scroll_node_id: ScrollTreeNodeId,
        parent_clip_id: ClipId,
    ) -> ClipId {
        let id = ClipId(self.0.len());
        self.0.push(Clip {
            id,
            clip_kind,
            parent_scroll_node_id,
            parent_clip_id,
        });
        id
    }

    pub(super) fn add_for_clip_path(
        &mut self,
        clip_path: &ClipPath,
        parent_scroll_node_id: ScrollTreeNodeId,
        parent_clip_chain_id: ClipId,
        box_fragment: &BoxFragmentWithStyle<'_>,
        containing_block_origin: PhysicalPoint<Au>,
    ) -> Option<ClipId> {
        let geometry_box = match clip_path {
            ClipPath::Shape(_, shape_geometry_box) => {
                resolve_geometry_box_for_css_layout_box(shape_geometry_box)
            },
            ClipPath::Box(shape_geometry_box) => {
                resolve_geometry_box_for_css_layout_box(shape_geometry_box)
            },
            // TODO: url clip source would need SVG <clipPath> supports in layout.
            ClipPath::Url(_) | ClipPath::None => return None,
        };
        let fragment_builder = BuilderForBoxFragment::new(box_fragment, containing_block_origin);
        let layout_rect = match geometry_box {
            ShapeBox::BorderBox => fragment_builder.border_rect,
            ShapeBox::ContentBox => *fragment_builder.content_rect(),
            ShapeBox::PaddingBox => *fragment_builder.padding_rect(),
            ShapeBox::MarginBox => *fragment_builder.margin_rect(),
        };
        if let ClipPath::Shape(shape, _) = clip_path {
            match **shape {
                BasicShape::Circle(_) |
                BasicShape::Ellipse(_) |
                BasicShape::Rect(_) |
                BasicShape::Polygon(_) => self.add_for_basic_shape(
                    shape,
                    layout_rect,
                    parent_scroll_node_id,
                    parent_clip_chain_id,
                ),
                BasicShape::PathOrShape(_) => None,
            }
        } else {
            Some(self.add_rectangular_clip(
                match geometry_box {
                    ShapeBox::MarginBox => compute_margin_box_radius(
                        fragment_builder.border_radius(),
                        layout_rect.size(),
                        fragment_builder.fragment,
                    ),
                    _ => fragment_builder.border_radius(),
                },
                layout_rect,
                parent_scroll_node_id,
                parent_clip_chain_id,
            ))
        }
    }

    #[servo_tracing::instrument(name = "StackingContextClipStore::add_for_basic_shape", skip_all)]
    fn add_for_basic_shape(
        &mut self,
        shape: &BasicShape,
        layout_box: LayoutRect,
        parent_scroll_node_id: ScrollTreeNodeId,
        parent_clip_chain_id: ClipId,
    ) -> Option<ClipId> {
        match shape {
            BasicShape::Rect(rect) => {
                let box_height = Length::new(layout_box.height());
                let box_width = Length::new(layout_box.width());
                let insets = LayoutSideOffsets::new(
                    rect.rect.0.resolve(box_height).px(),
                    rect.rect.1.resolve(box_width).px(),
                    rect.rect.2.resolve(box_height).px(),
                    rect.rect.3.resolve(box_width).px(),
                );

                // `inner_rect()` will cause an assertion failure if the insets are larger than the
                // rectangle dimension.
                let shape_rect = if insets.left + insets.right >= layout_box.width() ||
                    insets.top + insets.bottom > layout_box.height()
                {
                    LayoutRect::from_origin_and_size(layout_box.min, LayoutSize::zero())
                } else {
                    layout_box.to_rect().inner_rect(insets).to_box2d()
                };

                let corner = |corner: &style::values::computed::BorderCornerRadius| {
                    LayoutSize::new(
                        corner.0.width.0.resolve(box_width).px(),
                        corner.0.height.0.resolve(box_height).px(),
                    )
                };
                let radii = webrender_api::BorderRadius {
                    top_left: corner(&rect.round.top_left),
                    top_right: corner(&rect.round.top_right),
                    bottom_left: corner(&rect.round.bottom_left),
                    bottom_right: corner(&rect.round.bottom_right),
                    shape_top_left: 1.0,
                    shape_top_right: 1.0,
                    shape_bottom_left: 1.0,
                    shape_bottom_right: 1.0,
                };
                Some(self.add_rectangular_clip(
                    radii,
                    shape_rect,
                    parent_scroll_node_id,
                    parent_clip_chain_id,
                ))
            },
            BasicShape::Circle(circle) => {
                let center = match &circle.position {
                    GenericPositionOrAuto::Position(position) => position.clone(),
                    GenericPositionOrAuto::Auto => Position::center(),
                };
                let anchor_x = center.horizontal.resolve(Length::new(layout_box.width()));
                let anchor_y = center.vertical.resolve(Length::new(layout_box.height()));
                let center = layout_box
                    .min
                    .add_size(&LayoutSize::new(anchor_x.px(), anchor_y.px()));

                let radius = compute_shape_radius_for_circle(
                    center,
                    &circle.radius,
                    layout_box.min,
                    layout_box.max,
                );
                let radius = LayoutSize::new(radius, radius);
                let radii = webrender_api::BorderRadius {
                    top_left: radius,
                    top_right: radius,
                    bottom_left: radius,
                    bottom_right: radius,
                    shape_top_left: 1.0,
                    shape_top_right: 1.0,
                    shape_bottom_left: 1.0,
                    shape_bottom_right: 1.0,
                };
                let start = center.add_size(&-radius);
                let rect = LayoutRect::from_origin_and_size(start, radius * 2.);
                Some(self.add_rectangular_clip(
                    radii,
                    rect,
                    parent_scroll_node_id,
                    parent_clip_chain_id,
                ))
            },
            BasicShape::Ellipse(ellipse) => {
                let center = match &ellipse.position {
                    GenericPositionOrAuto::Position(position) => position.clone(),
                    GenericPositionOrAuto::Auto => Position::center(),
                };
                let anchor_x = center.horizontal.resolve(Length::new(layout_box.width()));
                let anchor_y = center.vertical.resolve(Length::new(layout_box.height()));
                let center = layout_box
                    .min
                    .add_size(&LayoutSize::new(anchor_x.px(), anchor_y.px()));

                let radius = compute_shape_radius_for_ellipse(
                    center,
                    (&ellipse.semiaxis_x, &ellipse.semiaxis_y),
                    layout_box.min,
                    layout_box.max,
                );

                let radii = webrender_api::BorderRadius {
                    top_left: radius,
                    top_right: radius,
                    bottom_left: radius,
                    bottom_right: radius,
                    shape_top_left: 1.0,
                    shape_top_right: 1.0,
                    shape_bottom_left: 1.0,
                    shape_bottom_right: 1.0,
                };
                let start = center.add_size(&-radius);
                let rect = LayoutRect::from_origin_and_size(start, radius * 2.);
                Some(self.add_rectangular_clip(
                    radii,
                    rect,
                    parent_scroll_node_id,
                    parent_clip_chain_id,
                ))
            },
            BasicShape::Polygon(polygon) => {
                let clip_kind = ClipKind::from_css_polygon(polygon, layout_box);
                Some(self.add_clip(clip_kind, parent_scroll_node_id, parent_clip_chain_id))
            },
            BasicShape::PathOrShape(_shape) => None,
        }
    }
}

fn compute_shape_radius_for_circle(
    center: LayoutPoint,
    radius: &GenericShapeRadius<LengthPercentage>,
    min_edge: LayoutPoint,
    max_edge: LayoutPoint,
) -> f32 {
    let distance_from_min_edge = (min_edge - center).abs();
    let distance_from_max_edge = (max_edge - center).abs();
    match radius {
        GenericShapeRadius::FarthestSide => {
            let x = distance_from_min_edge.x.max(distance_from_max_edge.x);
            let y = distance_from_min_edge.y.max(distance_from_max_edge.y);
            x.max(y)
        },
        GenericShapeRadius::ClosestSide => {
            let x = distance_from_min_edge.x.min(distance_from_max_edge.x);
            let y = distance_from_min_edge.y.min(distance_from_max_edge.y);
            x.min(y)
        },
        GenericShapeRadius::FarthestCorner => {
            let x = distance_from_min_edge.x.max(distance_from_max_edge.x);
            let y = distance_from_min_edge.y.max(distance_from_max_edge.y);
            x.hypot(y)
        },
        GenericShapeRadius::ClosestCorner => {
            let x = distance_from_min_edge.x.min(distance_from_max_edge.x);
            let y = distance_from_min_edge.y.min(distance_from_max_edge.y);
            x.hypot(y)
        },
        GenericShapeRadius::Length(length) => {
            // https://www.w3.org/TR/css-shapes/#direction-agnostic-size
            let size = max_edge - min_edge;
            let basis = size.x.hypot(size.y) / std::f32::consts::SQRT_2;
            length.0.resolve(Length::new(basis)).px()
        },
    }
}

fn compute_shape_radius_for_ellipse(
    center: LayoutPoint,
    radius: (
        &GenericShapeRadius<LengthPercentage>,
        &GenericShapeRadius<LengthPercentage>,
    ),
    min_edge: LayoutPoint,
    max_edge: LayoutPoint,
) -> LayoutSize {
    let distance_from_min_edge = (min_edge - center).abs();
    let distance_from_max_edge = (max_edge - center).abs();

    // FIXME: The logic for FarthestCorner and ClosestCorner matches other browsers,
    // but it incorrectly assumes that the ellipse's aspect ratio should be 1:1.
    // It's also not clear what to do when only one axis is set to a corner value,
    // see <https://github.com/w3c/csswg-drafts/issues/14010>.
    let farthest_corner = LazyCell::new(|| {
        let x = distance_from_min_edge.x.max(distance_from_max_edge.x);
        let y = distance_from_min_edge.y.max(distance_from_max_edge.y);
        x.hypot(y)
    });
    let closest_corner = LazyCell::new(|| {
        let x = distance_from_min_edge.x.min(distance_from_max_edge.x);
        let y = distance_from_min_edge.y.min(distance_from_max_edge.y);
        x.hypot(y)
    });

    let radius_x = match radius.0 {
        GenericShapeRadius::FarthestSide => distance_from_min_edge.x.max(distance_from_max_edge.x),
        GenericShapeRadius::ClosestSide => distance_from_min_edge.x.min(distance_from_max_edge.x),
        GenericShapeRadius::FarthestCorner => *farthest_corner,
        GenericShapeRadius::ClosestCorner => *closest_corner,
        GenericShapeRadius::Length(length) => {
            length.0.resolve(Length::new(max_edge.x - min_edge.x)).px()
        },
    };
    let radius_y = match radius.1 {
        GenericShapeRadius::FarthestSide => distance_from_min_edge.y.max(distance_from_max_edge.y),
        GenericShapeRadius::ClosestSide => distance_from_min_edge.y.min(distance_from_max_edge.y),
        GenericShapeRadius::FarthestCorner => *farthest_corner,
        GenericShapeRadius::ClosestCorner => *closest_corner,
        GenericShapeRadius::Length(length) => {
            length.0.resolve(Length::new(max_edge.y - min_edge.y)).px()
        },
    };
    LayoutSize::new(radius_x, radius_y)
}

/// Resolve geometry box for element with associated CSS layout box.
fn resolve_geometry_box_for_css_layout_box(shape_geometry_box: &ShapeGeometryBox) -> ShapeBox {
    match shape_geometry_box {
        ShapeGeometryBox::ElementDependent => ShapeBox::BorderBox,
        ShapeGeometryBox::ShapeBox(shape_box) => *shape_box,

        // From <https://drafts.csswg.org/css-masking-1/#the-clip-path>
        // > For elements with associated CSS layout box, the used value for fill-box is content-box
        // > and for stroke-box and view-box is border-box.
        ShapeGeometryBox::FillBox => ShapeBox::ContentBox,
        ShapeGeometryBox::StrokeBox | ShapeGeometryBox::ViewBox => ShapeBox::BorderBox,
    }
}
