/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use app_units::Au;
use euclid::default::Point2D as UntypedPoint2D;
use euclid::{Point2D, Vector2D};
use icu_properties::props::{EnumeratedProperty, VerticalOrientation};
use malloc_size_of_derive::MallocSizeOf;
use style::Zero;
use style::logical_geometry::WritingMode;
use style::properties::ComputedValues;
use style_traits::CSSPixel;
use unicode_script::Script;
use webrender_api::FontInstanceFlags;

use crate::geom::{PhysicalPoint, PhysicalRect};

/// A particular typesetting for glyphs on a line. This determines the physical orientation of the
/// painted glyphs in a text fragment and which physical direction is the line-left <-> line-right
/// axis.
///
/// See <https://www.w3.org/TR/css-writing-modes-3/#vertical-font-features>.
#[derive(Clone, Copy, Debug, Eq, Hash, MallocSizeOf, PartialEq)]
pub enum TypesetOrientation {
    /// The glyphs are painted horizontally.
    Horizontal,
    /// The glyphs are in a vertical run of text and typeset upright i.e. the same physical
    /// orientation as [`Self::Horizontal`]. See
    /// <https://www.w3.org/TR/css-writing-modes-3/#typeset-upright>.
    VerticalUpright,
    /// The glyphs are in a vertical run of text and rotated 90 degrees clockwise from their
    /// upright orientation. See <https://www.w3.org/TR/css-writing-modes-3/#typeset-sideways>.
    VerticalSidewaysRight,
    /// The glyphs are in a vertical run of text and rotated 90 degrees counter-clockwise from their
    /// upright orientation. See <https://www.w3.org/TR/css-writing-modes-3/#typeset-sideways>.
    VerticalSidewaysLeft,
}

impl TypesetOrientation {
    pub(crate) fn from_character_and_style(character: char, parent_style: &ComputedValues) -> Self {
        let writing_mode = parent_style.writing_mode;
        if !writing_mode.is_vertical() {
            Self::Horizontal
        // From <https://searchfox.org/firefox-main/rev/e794f72712e60610a95988e4dd3faf7c86b12d39/gfx/thebes/gfxTextRun.cpp#2950>:
        // > Mongolian and Phags-pa text should ignore text-orientation and always render in its
        // > "native" vertical mode, implemented by fonts as sideways-right (i.e as if shaped
        // > horizontally, and then the entire line is rotated to render vertically).
        } else if matches!(
            Script::from(character),
            Script::Mongolian | Script::Phags_Pa
        ) {
            Self::VerticalSidewaysRight
        } else if writing_mode.is_upright() {
            Self::VerticalUpright
        } else if writing_mode.is_sideways() {
            if writing_mode.contains(WritingMode::WRITING_MODE_SIDEWAYS_LR) {
                Self::VerticalSidewaysLeft
            } else {
                Self::VerticalSidewaysRight
            }
        } else {
            // This case is `text-orientation: mixed`.
            match VerticalOrientation::for_char(character) {
                VerticalOrientation::Rotated | VerticalOrientation::TransformedRotated => {
                    Self::VerticalSidewaysRight
                },
                _ => Self::VerticalUpright,
            }
        }
    }

    /// Convert a glyph offset in a shaped text run into a physical offset. If the glyph is
    /// rotated, the physical offset must be rotated as well.
    pub(crate) fn glyph_offset_to_physical(
        self,
        glyph_offset: UntypedPoint2D<Au>,
    ) -> Vector2D<Au, CSSPixel> {
        match self {
            Self::Horizontal | Self::VerticalUpright => glyph_offset.to_vector().cast_unit(),
            Self::VerticalSidewaysRight | Self::VerticalSidewaysLeft => {
                self.line_right_advance_to_physical(glyph_offset.x) +
                    self.line_under_offset_to_physical(glyph_offset.y)
            },
        }
    }

    /// Convert a distance along the inline axis where positive values move toward line-right in a
    /// shaped text run into a physical offset. If the glyph is rotated, the physical advance must
    /// be rotated as well.
    pub(crate) fn line_right_advance_to_physical(self, advance: Au) -> Vector2D<Au, CSSPixel> {
        match self {
            Self::Horizontal => Vector2D::new(advance, Au::zero()),
            Self::VerticalUpright | Self::VerticalSidewaysRight => {
                Vector2D::new(Au::zero(), advance)
            },
            Self::VerticalSidewaysLeft => Vector2D::new(Au::zero(), -advance),
        }
    }

    /// Convert a distance where positive values mean toward line under in a shaped text run into a
    /// physical offset. If the glyph is rotated, the physical offset must be rotated as well.
    pub(crate) fn line_under_offset_to_physical(self, offset: Au) -> Vector2D<Au, CSSPixel> {
        match self {
            Self::Horizontal => Vector2D::new(Au::zero(), offset),
            Self::VerticalUpright | Self::VerticalSidewaysRight => {
                Vector2D::new(-offset, Au::zero())
            },
            Self::VerticalSidewaysLeft => Vector2D::new(offset, Au::zero()),
        }
    }

    /// Given a rectangle that text with this orientation is supposed to be rendered in, find the
    /// line-left and line-over corner for glyph painting. Note that in some writing modes, the
    /// line-over edge of the rectangle is different than the block start edge.
    pub(crate) fn line_left_and_line_over_corner(
        self,
        rect: &PhysicalRect<Au>,
    ) -> PhysicalPoint<Au> {
        match self {
            Self::Horizontal => rect.origin,
            Self::VerticalUpright | Self::VerticalSidewaysRight => {
                Point2D::new(rect.max_x(), rect.min_y())
            },
            Self::VerticalSidewaysLeft => Point2D::new(rect.min_x(), rect.max_y()),
        }
    }

    /// Given a rectangle that text with this orientation is supposed to be rendered in, find the
    /// line-right and line-under end of glyph painting. Note that in some writing modes, the
    /// line-under edge of the rectangle is different than the block end edge.
    pub(crate) fn line_right_and_line_under_corner(
        self,
        rect: &PhysicalRect<Au>,
    ) -> PhysicalPoint<Au> {
        match self {
            Self::Horizontal => rect.max(),
            Self::VerticalUpright | Self::VerticalSidewaysRight => {
                Point2D::new(rect.min_x(), rect.max_y())
            },
            Self::VerticalSidewaysLeft => Point2D::new(rect.max_x(), rect.min_y()),
        }
    }

    /// Get the extra [`FontInstanceFlags`] that this orientation needs for fonts that it sends to
    /// WebRender.
    pub(crate) fn webrender_font_instance_flags(self) -> FontInstanceFlags {
        match self {
            Self::Horizontal | Self::VerticalUpright => FontInstanceFlags::empty(),
            Self::VerticalSidewaysRight => FontInstanceFlags::TRANSPOSE | FontInstanceFlags::FLIP_X,
            Self::VerticalSidewaysLeft => FontInstanceFlags::TRANSPOSE | FontInstanceFlags::FLIP_Y,
        }
    }
}
