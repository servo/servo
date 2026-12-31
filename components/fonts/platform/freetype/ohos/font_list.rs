/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */
use std::collections::HashMap;
use std::ffi::OsStr;
use std::fs::File;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::{fs, io, thread};

use log::{debug, error, warn};
use read_fonts::FileRef::{Collection, Font as OHOS_Font};
use read_fonts::{FileRef, FontRef, TableProvider};
use serde::{Deserialize, Serialize};
use servo_base::text::UnicodeBlockMethod;
use skrifa::{GlyphId, MetadataProvider};
use style::Atom;
use style::values::computed::font::GenericFontFamily;
use style::values::computed::{
    FontStyle as StyleFontStyle, FontWeight as StyleFontWeight, FontWidth as StyleFontWidth,
};

use crate::platform::freetype::ohos::font_cache::{
    font_file_cached_on_disk, read_from_disk, serialize_and_write_to_disk_wrapper,
};
use crate::{
    EmojiPresentationPreference, FallbackFontSelectionOptions, FontIdentifier, FontTemplate,
    FontTemplateDescriptor, LocalFontIdentifier, LowercaseFontFamilyName,
};

static FONT_LIST: LazyLock<FontList> = LazyLock::new(FontList::new);

/// The length of [`UnicodeBlockSet`]'s array.
/// Currently, there are 328 different unicode blocks supported by Servo (from `shared/base/unicode_block.rs`),
/// so they can be represented by 64 * 6 = 384 bits.
const UNICODE_BLOCK_SET_WORDS: usize = 6;

/// When testing the ohos font code on linux, we can pass the fonts directory of the SDK
/// via an environment variable.
#[cfg(ohos_mock)]
static OHOS_FONTS_DIR: &str = env!("OHOS_SDK_FONTS_DIR");

/// On OpenHarmony devices the fonts are always located here.
#[cfg(not(ohos_mock))]
static OHOS_FONTS_DIR: &str = "/system/fonts";

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
// HarmonyOS only comes in Condensed and Normal variants
// NOTE: If you modify this, you need to update CACHE_REVISION under [`font_cache.rs`].
enum FontWidth {
    Condensed,
    #[default]
    Normal,
}

impl From<FontWidth> for StyleFontWidth {
    fn from(value: FontWidth) -> Self {
        match value {
            FontWidth::Condensed => Self::CONDENSED,
            FontWidth::Normal => Self::NORMAL,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
// NOTE: If you modify this, you need to update CACHE_REVISION under [`font_cache.rs`].
struct UnicodeBlockSet([u64; UNICODE_BLOCK_SET_WORDS]);

impl UnicodeBlockSet {
    fn insert(&mut self, index: usize) {
        self.0[index / 64] |= 1u64 << (index % 64);
    }

    fn contains(&self, index: usize) -> bool {
        (self.0[index / 64] & (1u64 << (index % 64))) != 0
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
// NOTE: If you modify this, you need to update CACHE_REVISION under [`font_cache.rs`].
struct Font {
    // `LocalFontIdentifier` uses `Atom` for string interning and requires a String or str, so we
    // already require a String here, instead of using a PathBuf.
    filepath: String,
    face_index: u16,
    weight: Option<i32>,
    style: Option<String>,
    width: FontWidth,
    unicode_range: UnicodeBlockSet,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
// NOTE: If you modify this, you need to update CACHE_REVISION under [`font_cache.rs`].
struct FontFamily {
    name: String,
    fonts: Vec<Font>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
// NOTE: If you modify this, you need to update CACHE_REVISION under [`font_cache.rs`].
struct FontAlias {
    from: String,
    to: String,
    weight: Option<i32>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
// NOTE: If you modify this, you need to update CACHE_REVISION under [`font_cache.rs`].
pub(super) struct FontList {
    families: Vec<FontFamily>,
    aliases: Vec<FontAlias>,
}

fn enumerate_font_files() -> io::Result<Vec<PathBuf>> {
    let mut font_list = vec![];
    for elem in fs::read_dir(OHOS_FONTS_DIR)?.flatten() {
        if elem.file_type().is_ok_and(|file_type| file_type.is_file()) {
            let name = elem.file_name();
            let raw_name = name.as_bytes();
            if raw_name.ends_with(b".ttf".as_ref()) || raw_name.ends_with(b".ttc".as_ref()) {
                debug!(
                    "Found font: {}",
                    String::from_utf8_lossy(elem.file_name().as_bytes())
                );
                font_list.push(elem.path())
            }
        }
    }
    Ok(font_list)
}

fn detect_hos_font_style(font: &FontRef, file_path: &str) -> Option<String> {
    // This implementation uses the postscript (post) table, which is one of the mandatory tables
    // according to TrueType's reference manual (https://developer.apple.com/fonts/TrueType-Reference-Manual/RM06/Chap6.html).
    // Therefore, raise an error if Fontations fails to read this table for some reason.

    // If angle is 0, then the font style is normal. otherwise, italic.
    if font
        .post()
        .unwrap_or_else(|_| {
            panic!("Failed to read {:?}'s postscript table!", file_path);
        })
        .italic_angle() !=
        (0_i32).into()
    {
        Some("italic".to_string())
    } else {
        None
    }
}

fn detect_hos_font_weight_alias(font: &FontRef) -> Option<i32> {
    // According to TrueType's reference manual (https://developer.apple.com/fonts/TrueType-Reference-Manual/RM06/Chap6.html),
    // os2 is an optional table. Therefore, if Fontations fails to read this table, we don't treat this as an error
    // and we simply return `None`.
    match font.os2() {
        Ok(result) => Some(result.us_weight_class() as i32),
        Err(_) => None,
    }
}

fn detect_hos_font_width(font: &FontRef) -> FontWidth {
    // According to TrueType's reference manual (https://developer.apple.com/fonts/TrueType-Reference-Manual/RM06/Chap6.html),
    // os2 is an optional table. Therefore, if Fontations fails to read this table, we don't treat this as an error
    // and we simply return `FontWidth::Normal` as a default.
    match font.os2() {
        Ok(result) => {
            let font_width = result.us_width_class();
            // According to https://learn.microsoft.com/en-us/typography/opentype/spec/os2#uswidthclass,
            // value between 1 & 4 inclusive represents condensed type.
            if (1..=4).contains(&font_width) {
                FontWidth::Condensed
            } else {
                FontWidth::Normal
            }
        },
        Err(_) => FontWidth::Normal,
    }
}

/// Use the font's cmap table (<https://developer.apple.com/fonts/TrueType-Reference-Manual/RM06/Chap6cmap.html>)
/// to obtain the range of unicode blocks the font supports, which will be used during coarse filtering by `fallback_font_families()`.
///
/// Although OS/2 table is more suitable for the task, it is found via testing that this table is not accurate in some HarmonyOS fonts
/// (e.g. A HarmonyOS font's OS/2 table may claim that it supports CJK block, eventhough it doesn't).
/// So cmap table is used instead as a form of optimization.
fn detect_hos_font_unicode_range(font: &FontRef) -> UnicodeBlockSet {
    // Conceptually, during initialization (if cache file doesn't exist or needs updating), Servo will traverse the font files
    // one by one and check its cmap table, which lets us check all the codepoints that is available in a given font.
    // From here, we map each codepoint to its respective unicode block and then mark an element of `bits`.
    //
    // `bits` represents the range of unicode block a font supports. For example, if the second LSB of `bits`' first
    // word is set to 1, it means that at least one codepoint from `Latin1Supplement` block is supported by the font.
    let mut bits = UnicodeBlockSet::default();
    for (codepoint, glyph) in font.charmap().mappings() {
        if glyph == GlyphId::NOTDEF {
            continue;
        }
        if let Some(block) = char::from_u32(codepoint).and_then(|c| c.block()) {
            bits.insert(block as usize);
        }
    }
    bits
}

/// This function generates list of `FontFamily` based on font files with the extension `.otf`, `.ttc`, or `.otf`.
/// If a font file's extension is .ttc, then all the font within it will be processed one by one.
#[servo_tracing::instrument(skip_all)]
fn get_system_font_families(font_files: Vec<PathBuf>) -> Vec<FontFamily> {
    let mut families: HashMap<String, Vec<Font>> = HashMap::new();

    let font_files: Vec<PathBuf> = font_files
        .into_iter()
        .filter(|file_path| {
            if let Some(extension) = file_path.extension() {
                // whitelist of extensions we expect to be fonts
                let valid_font_extensions =
                    [OsStr::new("ttf"), OsStr::new("ttc"), OsStr::new("otf")];
                if valid_font_extensions.contains(&extension) {
                    return true;
                }
            }
            false
        })
        .collect();

    let mut all_families = Vec::new();

    for font_file in font_files.iter() {
        let Ok(font_bytes) =
            File::open(font_file).and_then(|file| unsafe { memmap2::Mmap::map(&file) })
        else {
            continue;
        };
        let Ok(file_ref) = FileRef::new(&font_bytes) else {
            continue;
        };

        match file_ref {
            OHOS_Font(font) => {
                // We have a single font, hence the hardcoded 0.
                let face_index = 0;
                if let Some(result) =
                    get_family_name_and_generate_font_struct(&font, face_index, font_file)
                {
                    all_families.push(result);
                }
            },
            Collection(font_collection) => {
                // Process all the font files within the collection one by one.
                for (index, font_ref) in font_collection.iter().enumerate() {
                    debug_assert!(index <= u16::MAX as usize);
                    if let Ok(font_ref) = font_ref {
                        if let Some(result) = get_family_name_and_generate_font_struct(
                            &font_ref,
                            index as u16,
                            font_file,
                        ) {
                            all_families.push(result);
                        };
                    } else {
                        warn!("Broken font at index {index} in {:?}", font_file);
                    }
                }
            },
        }
    }

    for (family_name, font) in all_families {
        if let Some(font_list) = families.get_mut(&family_name) {
            font_list.push(font);
        } else {
            families.insert(family_name, vec![font]);
        }
    }

    families
        .into_iter()
        .map(|(name, fonts)| FontFamily { name, fonts })
        .collect()
}

fn get_family_name_and_generate_font_struct(
    font_ref: &FontRef,
    face_index: u16,
    file_path: &Path,
) -> Option<(String, Font)> {
    // Parse the file path to string. If this fails, then skip this font.
    let file_path_string_slice = file_path.to_str()?;
    let file_path_str = file_path_string_slice.to_string();

    // Obtain the font's styling
    let style = detect_hos_font_style(font_ref, file_path_string_slice);
    let weight = detect_hos_font_weight_alias(font_ref);
    let width = detect_hos_font_width(font_ref);
    let unicode_range = detect_hos_font_unicode_range(font_ref);

    // Get the family name via the name table. According to TrueType's reference manual (https://developer.apple.com/fonts/TrueType-Reference-Manual/RM06/Chap6.html),
    // the name table is a mandatory table. Therefore, if Fontations fails to read this table for whatever reason, return `None` to skip this font altogether.
    let font_name_table = font_ref.name().ok()?;
    let family_name = font_name_table
        .name_record()
        .iter()
        .filter(|record| record.name_id().to_u16() == 1) // According to the reference manual, name identifier code (nameID) `1` is the font family name.
        .find_map(|record| {
            record
                .string(font_name_table.string_data())
                .ok()
                .map(|s| s.to_string())
        })?;

    let font = Font {
        filepath: file_path_str,
        face_index,
        weight,
        style,
        width,
        unicode_range,
    };
    Some((family_name, font))
}

impl FontList {
    fn new() -> FontList {
        if !font_file_cached_on_disk() {
            let font_list = FontList {
                families: Self::detect_installed_font_families(),
                aliases: Self::fallback_font_aliases(),
            };

            let font_list_clone = font_list.clone();
            thread::spawn(move || serialize_and_write_to_disk_wrapper(font_list_clone));
            return font_list;
        }

        read_from_disk().unwrap_or_else(|e| {
            error!("Servo failed to read cached FontList from disk: {:?}", e);

            // Since reading from disk failed, we have no choice but to generate the FontList...
            FontList {
                families: Self::detect_installed_font_families(),
                aliases: Self::fallback_font_aliases(),
            }
        })
    }

    /// Detect available fonts or fallback to a hardcoded list and sort the resulting list in a way
    /// that allows `HarmonyOS` & `HMOS` font families to be placed at the front of the list.
    /// The reason is optimization: the ordering of the list returned by `Fontations` is random,
    /// so we pre-sort the list since we want to prioritize the use of HarmonyOS fonts.
    fn detect_installed_font_families() -> Vec<FontFamily> {
        let mut families = enumerate_font_files()
            .inspect_err(|e| error!("Failed to enumerate font files due to `{e:?}`"))
            .map(get_system_font_families)
            .unwrap_or_else(|_| FontList::fallback_font_families());
        families.sort_by(|a, b| a.name.cmp(&b.name));
        families
    }

    fn fallback_font_families() -> Vec<FontFamily> {
        warn!("Falling back to hardcoded fallback font families...");
        let alternatives = [
            ("HarmonyOS Sans", "HarmonyOS_Sans.ttf"),
            ("HarmonyOS Sans SC", "HarmonyOS_Sans_SC.ttf"),
            ("serif", "NotoSerif[wdth,wght].ttf"),
        ];

        alternatives
            .iter()
            .filter(|item| Path::new(&Self::font_absolute_path(item.1)).exists())
            .map(|item| FontFamily {
                name: item.0.into(),
                fonts: vec![Font {
                    filepath: item.1.into(),
                    ..Default::default()
                }],
            })
            .collect()
    }

    fn font_absolute_path(filename: &str) -> String {
        if filename.starts_with("/") {
            String::from(filename)
        } else {
            format!("{OHOS_FONTS_DIR}/{filename}")
        }
    }

    fn fallback_font_aliases() -> Vec<FontAlias> {
        let aliases = vec![
            // Note: ideally the aliases should be read from fontconfig.json
            FontAlias {
                from: "serif".to_string(),
                to: "Noto Serif".to_string(),
                weight: None,
            },
            FontAlias {
                from: "sans-serif".to_string(),
                to: "HarmonyOS Sans".to_string(),
                weight: None,
            },
            FontAlias {
                from: "monospace".to_string(),
                to: "Noto Sans Mono".to_string(),
                weight: Some(400),
            },
            FontAlias {
                from: "HarmonyOS-Sans-Condensed".to_string(),
                to: "HarmonyOS Sans Condensed".to_string(),
                weight: None,
            },
            FontAlias {
                from: "HarmonyOS-Sans-Digit".to_string(),
                to: "HarmonyOS Sans Digit".to_string(),
                weight: None,
            },
        ];
        aliases
    }

    fn find_family(&self, name: &str) -> Option<&FontFamily> {
        self.families
            .iter()
            .find(|family| family.name.eq_ignore_ascii_case(name))
    }

    fn find_alias(&self, name: &str) -> Option<&FontAlias> {
        self.aliases
            .iter()
            .find(|family| family.from.eq_ignore_ascii_case(name))
    }
}

// Functions used by SystemFontService
pub(crate) fn for_each_available_family<F>(mut callback: F)
where
    F: FnMut(&str),
{
    for family in &FONT_LIST.families {
        callback(&family.name);
    }
    for alias in &FONT_LIST.aliases {
        callback(&alias.from);
    }
}

pub(crate) fn for_each_variation<F>(family_name: &str, mut callback: F)
where
    F: FnMut(FontTemplate),
{
    let mut produce_font = |font: &Font| {
        let local_font_identifier = LocalFontIdentifier {
            path: Atom::from(font.filepath.clone()),
            face_index: font.face_index,
            named_instance_index: 0,
        };
        let width = font.width.into();
        let weight = font
            .weight
            .map(|w| StyleFontWeight::from_float(w as f32))
            .unwrap_or(StyleFontWeight::NORMAL);
        let style = match font.style.as_deref() {
            Some("italic") => StyleFontStyle::ITALIC,
            Some("normal") => StyleFontStyle::NORMAL,
            Some(value) => {
                warn!(
                    "unknown value \"{value}\" for \"style\" attribute in the font {}",
                    font.filepath
                );
                StyleFontStyle::NORMAL
            },
            None => StyleFontStyle::NORMAL,
        };
        let descriptor = FontTemplateDescriptor::new(weight, width, style);
        callback(FontTemplate::new(
            FontIdentifier::Local(local_font_identifier),
            descriptor,
            None,
        ));
    };

    if let Some(family) = FONT_LIST.find_family(family_name) {
        for font in &family.fonts {
            produce_font(font);
        }
        return;
    }

    if let Some(alias) = FONT_LIST.find_alias(family_name) &&
        let Some(family) = FONT_LIST.find_family(&alias.to)
    {
        for font in &family.fonts {
            match (alias.weight, font.weight) {
                (None, _) => produce_font(font),
                (Some(w1), Some(w2)) if w1 == w2 => produce_font(font),
                _ => {},
            }
        }
    }
}

/// Generate a list of candidate fallback fonts.
///
/// TODO: in the future, consider other factors such as language. And use multithreading to improve performance.
pub fn fallback_font_families(options: FallbackFontSelectionOptions) -> Vec<&'static str> {
    let mut families = vec![];

    if options.presentation_preference == EmojiPresentationPreference::Emoji {
        families.push("HMOS Color Emoji");
        families.push("HMOS Color Emoji Flags");
    }

    match options.character.block() {
        Some(unicode_block) => {
            let index = unicode_block as usize;
            for font_family in &FONT_LIST.families {
                for font in &font_family.fonts {
                    if font.unicode_range.contains(index) {
                        families.push(&font_family.name);
                        break;
                    }
                }
            }
        },
        None => {
            for font_family in &FONT_LIST.families {
                families.push(&font_family.name);
            }
        },
    }

    families
}

pub(crate) fn default_system_generic_font_family(
    generic: GenericFontFamily,
) -> LowercaseFontFamilyName {
    let default_font = "HarmonyOS Sans".into();

    // TODO: This enum matching is not exhaustive as there are some generic families (such as Math) that are still feature gated in stylo.
    // In the future, when their feature gates have been removed, add those generic families here.
    let name = match generic {
        GenericFontFamily::Serif => "serif",
        GenericFontFamily::SansSerif => "sans-serif",
        GenericFontFamily::Monospace => "monospace",
        GenericFontFamily::Cursive => "cursive",
        GenericFontFamily::Fantasy => "fantasy",
        _ => return default_font,
    };
    if FONT_LIST.find_alias(name).is_some() {
        name.into()
    } else {
        default_font
    }
}

#[cfg(test)]
mod test {
    use std::path::PathBuf;

    #[test]
    fn test_get_system_font_families() {
        use super::get_system_font_families;
        let fonts_dir = PathBuf::from(super::OHOS_FONTS_DIR);
        let families = get_system_font_families(vec![fonts_dir.join("NotoSansCJK-Regular.ttc")]);
        assert_eq!(families.len(), 10);
        let sorted_families = families
            .iter()
            .sorted_by_key(|family| &family.face_index)
            .collect();
        // This is not a great test, since there probably is nothing forcing this order.
        // But it's useful enough for now to just check that we get the expected differing
        // family names.
        assert_eq!(sorted_families[0].name, "Noto Sans CJK JP".to_string());
        assert_eq!(sorted_families[1].name, "Noto Sans CJK KR".to_string());

        let families_paths = [
            "NotoSerifGeorgian[wdth,wght].ttf",
            "HarmonyOS_Sans_Naskh_Arabic_UI.ttf",
            "HarmonyOS_Sans_Condensed.ttf",
            "HarmonyOS_Sans_Condensed_Italic.ttf",
            "NotoSansDevanagariUI-Bold.ttf",
            "NotoSansDevanagariUI-Medium.ttf",
            "NotoSansDevanagariUI-Regular.ttf",
            "NotoSansDevanagariUI-SemiBold.ttf",
        ]
        .map(|filename| fonts_dir.join(filename))
        .to_vec();
        let families = get_system_font_families(families_paths);
        assert_eq!(families.len(), 4);
    }

    #[test]
    fn print_detected_families() {
        let list = super::FontList::detect_installed_font_families();
        println!("The fallback FontList is: {list:?}");
    }
}
