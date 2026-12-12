/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::sync::Arc;

use app_units::Au;
use euclid::default::{Point2D, Vector2D};
use fonts_traits::SkrifaFont;
use harfrust::{
    Advances, Buffer, ClusterLevel, Feature, Language, NominalGlyphs, Script, ShapeOptions,
    ShapePlan, ShapePlanKey, ShaperFont, Tag,
};
use read_fonts::types::GlyphId;

use super::{GlyphShapingResult, unicode_script_to_iso15924_tag};
use crate::{
    Font, ShapedGlyph, ShapedText, ShapingFlags, ShapingOptions, fixed_to_float, float_to_fixed,
};

pub(crate) struct HarfrustGlyphShapingResult {
    data: Buffer,
    is_top_to_bottom: bool,
}

struct ShapedGlyphIterator<'a> {
    /// Whether or not this run was shaped top-to-bottom (i.e. vertically in upright orientation).
    is_top_to_bottom: bool,
    shaped_glyph_data: &'a HarfrustGlyphShapingResult,
    current_glyph_offset: usize,
    /// The current block position, accumulated via non-inline-axis advances. This is a vector in
    /// order to make the math simpler below.
    block_position: Vector2D<Au>,
}

impl<'a> Iterator for ShapedGlyphIterator<'a> {
    type Item = ShapedGlyph;

    fn next(&mut self) -> Option<Self::Item> {
        if self.current_glyph_offset >= self.shaped_glyph_data.len() {
            return None;
        }

        // Increment current_glyph_offset before the potential early returns
        // when accessing the glyph info below
        let offset = self.current_glyph_offset;
        self.current_glyph_offset += 1;

        let glyph_info_i = &self.shaped_glyph_data.data.glyph_infos().get(offset)?;
        let pos_info_i = &self.shaped_glyph_data.data.glyph_positions().get(offset)?;

        let x_offset = Au::from_f64_px(Shaper::fixed_to_float(pos_info_i.x_offset));
        let y_offset = Au::from_f64_px(Shaper::fixed_to_float(pos_info_i.y_offset));
        let x_advance = Au::from_f64_px(Shaper::fixed_to_float(pos_info_i.x_advance));
        let y_advance = Au::from_f64_px(Shaper::fixed_to_float(pos_info_i.y_advance));

        // HarfBuzz advances and offsets are physical with positive y moving upward, so this code
        // compensates for that.
        let y_advance = -y_advance;
        let y_offset = -y_offset;

        let offset = Point2D::new(x_offset, y_offset) + self.block_position;
        let offset = (offset != Point2D::zero()).then_some(offset);

        let inline_advance = if self.is_top_to_bottom {
            self.block_position.x += x_advance;
            y_advance
        } else {
            self.block_position.y += y_advance;
            x_advance
        };

        Some(ShapedGlyph {
            glyph_id: GlyphId::from(glyph_info_i.glyph_id),
            string_byte_offset: glyph_info_i.cluster as usize,
            advance: inline_advance,
            offset,
        })
    }
}

impl GlyphShapingResult for HarfrustGlyphShapingResult {
    fn len(&self) -> usize {
        self.data.len()
    }

    fn is_rtl(&self) -> bool {
        let glyph_infos = self.data.glyph_infos();
        if let Some(first) = glyph_infos.first() &&
            let Some(last) = glyph_infos.last()
        {
            last.cluster < first.cluster
        } else {
            false
        }
    }

    fn iter(&self) -> impl Iterator<Item = ShapedGlyph> {
        ShapedGlyphIterator {
            is_top_to_bottom: self.is_top_to_bottom,
            shaped_glyph_data: self,
            current_glyph_offset: 0,
            block_position: Default::default(),
        }
    }
}

pub(crate) struct Shaper {
    /// The `skrifa::Font` instance to use for this [`Shaper`].
    skrifa_font: Arc<SkrifaFont>,
    /// Point per em (i.e. the font size).
    ppem: f64,
}

impl Shaper {
    pub(crate) fn new(font: &Font) -> Self {
        Self {
            // Set points-per-em. If zero, performs no hinting in that direction.
            ppem: font.descriptor.pt_size.to_f64_px(),
            skrifa_font: font.skrifa_font().clone(),
        }
    }
}

impl Shaper {
    pub(crate) fn shaped_glyph_data(
        &self,
        font: &Font,
        text: &str,
        options: &crate::ShapingOptions,
        font_features: &[(Tag, u32)],
    ) -> HarfrustGlyphShapingResult {
        let is_top_to_bottom = options.flags.contains(ShapingFlags::TOP_TO_BOTTOM);
        let direction = if is_top_to_bottom {
            harfrust::Direction::TopToBottom
        } else if options.flags.contains(ShapingFlags::RTL_FLAG) {
            harfrust::Direction::RightToLeft
        } else {
            harfrust::Direction::LeftToRight
        };
        let script_tag = unicode_script_to_iso15924_tag(options.script);
        let script = Script::from_iso15924_tag(script_tag);
        let language = match options.language_override {
            Some(language_override) => Language::from_tag(language_override),
            None => options.language.as_str().parse::<Language>().ok(),
        };
        let features: Vec<_> = font_features
            .iter()
            .map(|(tag, value)| Feature::new(*tag, *value, ..))
            .collect();

        let shape_plan_key = ShapePlanKey::new(&self.skrifa_font, script, direction)
            .language(language.as_ref())
            .features(&features);
        let shape_plan = self.skrifa_font.shape_plan(shape_plan_key, || {
            ShapePlan::new(
                &self.skrifa_font,
                direction,
                script,
                language.as_ref(),
                &features,
            )
        });

        let mut buffer = Buffer::new();
        buffer.set_cluster_level(ClusterLevel::MonotoneCharacters);
        buffer.set_direction(direction);
        buffer.set_script(script);
        buffer.set_language(language);

        if font.needs_synthetic_small_caps(options.script) {
            // When using synthetic small caps, we modify the text sent to the HarfRust buffer, but
            // ensuring that when a character maps to multiple characters, all of the mapped
            // characters have the same cluster index.
            for (index, character) in text.char_indices() {
                for uppercase_character in character.to_uppercase() {
                    buffer.push(uppercase_character as u32, index as u32);
                }
            }
        } else {
            buffer.push_str(text);
        }

        let font_funcs = FontFuncs { font };
        let shaper_font = ShaperFont::new(&self.skrifa_font)
            .with_scale(Shaper::float_to_fixed(self.ppem))
            .with_font_funcs(Some(&font_funcs));

        harfrust::shape(
            &shaper_font,
            &mut buffer,
            ShapeOptions::new()
                .features(&features)
                .plan(Some(shape_plan.as_ref())),
        )
        .expect("Error shaping text with HarfRust");

        HarfrustGlyphShapingResult {
            data: buffer,
            is_top_to_bottom,
        }
    }

    #[allow(dead_code)]
    pub(crate) fn shape_text(
        &self,
        font: &Font,
        text: &str,
        options: &ShapingOptions,
        font_features: &[(Tag, u32)],
    ) -> ShapedText {
        ShapedText::with_shaped_glyph_data(
            text,
            options,
            &self.shaped_glyph_data(font, text, options, font_features),
        )
    }

    fn float_to_fixed(f: f64) -> i32 {
        float_to_fixed(16, f)
    }

    fn fixed_to_float(i: i32) -> f64 {
        fixed_to_float(16, i)
    }
}

struct FontFuncs<'a> {
    font: &'a Font,
}

impl harfrust::FontFuncs for FontFuncs<'_> {
    fn nominal_glyph(&self, _font: &ShaperFont, codepoint: u32) -> Option<GlyphId> {
        self.font.glyph_index(char::from_u32(codepoint)?)
    }

    fn nominal_glyphs(&self, _font: &ShaperFont, glyphs: NominalGlyphs<'_>) -> usize {
        self.font.nominal_glyphs(glyphs)
    }

    fn glyph_h_advance(&self, _font: &ShaperFont, glyph_id: GlyphId) -> i32 {
        Shaper::float_to_fixed(self.font.glyph_h_advance(glyph_id))
    }

    fn glyph_h_advances(&self, _font: &ShaperFont, advances: Advances<'_>) {
        self.font.glyph_h_advances(advances);
    }
}
