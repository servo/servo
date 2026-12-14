/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

#![deny(unsafe_code)]

mod font_descriptor;
mod font_identifier;
mod font_template;
mod system_font_service_proxy;
pub mod tag;

use std::ops::Deref;
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;

pub use font_descriptor::*;
pub use font_identifier::*;
pub use font_template::*;
use fontsan::TableAction;
use malloc_size_of_derive::MallocSizeOf;
pub use memmap2::Mmap;
use parking_lot::RwLock;
use read_fonts::tables::layout::ScriptTags;
use read_fonts::{FontRef, ReadError, TableProvider};
use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};
use servo_arc::Arc as ServoArc;
use servo_base::generic_channel::GenericSharedMemory;
use skrifa::Tag;
use skrifa::font::Source;
use style::font_face::Descriptors;
use style::stylesheets::LockedFontFaceRule;
pub use system_font_service_proxy::*;

/// A data structure that holds a single [`skrifa::Font`].
#[derive(MallocSizeOf)]
pub struct SkrifaFont {
    font: skrifa::Font,
    /// A cache of [`harfrust::ShapePlan`]s to avoid having to continually rebuild them.
    #[conditional_malloc_size_of]
    shape_plans: RwLock<Vec<Arc<harfrust::ShapePlan>>>,
    /// A cache of supported OpenType features from this font, keyed by the script tag and the
    /// feature tag.
    supported_features: RwLock<FxHashMap<(Tag, Tag), bool>>,
}

impl SkrifaFont {
    pub fn new(source: impl Into<Source>, index: u32) -> Option<Arc<Self>> {
        Some(
            Self {
                font: skrifa::Font::new(source, index)?,
                shape_plans: Default::default(),
                supported_features: Default::default(),
            }
            .into(),
        )
    }

    /// Return a cached `ShapePlan` for the given `ShapePlanKey` or create the `ShapePlan`
    /// and add it to the cache, returning it.
    pub fn shape_plan(
        &self,
        key: harfrust::ShapePlanKey,
        create_function: impl FnOnce() -> harfrust::ShapePlan,
    ) -> Arc<harfrust::ShapePlan> {
        if let Some(plan) = self
            .shape_plans
            .read()
            .iter()
            .find(|plan| key.matches(plan))
        {
            return plan.clone();
        }

        let plan = Arc::new(create_function());
        let mut cache = self.shape_plans.write();
        if let Some(plan) = cache.iter().find(|plan| key.matches(plan)) {
            return plan.clone();
        }
        cache.push(plan.clone());
        plan
    }

    /// Returns `None` when table data is missing.
    fn supports_open_type_feature_inner(&self, script_tag: Tag, feature_tag: Tag) -> Option<bool> {
        let gsub = self.font.tables().gsub().ok()?;
        let script_list = gsub.script_list().ok()?;
        let feature_list = gsub.feature_list().ok()?;
        let script_tags = ScriptTags::from_unicode(script_tag);
        let selected_script = script_list.select(&script_tags)?;
        let script = script_list.get(selected_script.index).ok()?;
        let lang_sys = script.default_lang_sys()?.ok()?;

        Some(
            lang_sys
                .feature_index_for_tag(&feature_list, feature_tag)
                .is_some(),
        )
    }

    /// Whether or not the script represented by the given `script_tag` supports the feature
    /// represented by the given `feature_tag` in this font. For example, whether or not a given
    /// script supports the `SMCP` small caps feature.
    pub fn supports_open_type_feature(&self, script_tag: Tag, feature_tag: Tag) -> bool {
        let key = (script_tag, feature_tag);
        if let Some(supported) = self.supported_features.read().get(&key) {
            return *supported;
        }

        let supported = self
            .supports_open_type_feature_inner(script_tag, feature_tag)
            .unwrap_or(false);
        self.supported_features.write().insert(key, supported);
        supported
    }
}

impl From<skrifa::Font> for SkrifaFont {
    fn from(font: skrifa::Font) -> Self {
        Self {
            font,
            shape_plans: Default::default(),
            supported_features: Default::default(),
        }
    }
}

impl Deref for SkrifaFont {
    type Target = skrifa::Font;
    fn deref(&self) -> &Self::Target {
        &self.font
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum WebFontLoadEvent {
    LoadedSuccessfully,
    UnblockedFontReadyPromise,
}

pub type StylesheetWebFontLoadFinishedCallback =
    Arc<dyn Fn(WebFontLoadEvent) + Send + Sync + 'static>;

#[derive(Serialize, Deserialize)]
struct SerializableFontData(Arc<GenericSharedMemory>);

impl From<FontData> for SerializableFontData {
    fn from(value: FontData) -> Self {
        match value {
            FontData::MemoryMapped(mmap) => {
                SerializableFontData(Arc::new(GenericSharedMemory::from_bytes(&mmap)))
            },
            FontData::SharedMemory(generic_shared_memory) => {
                SerializableFontData(generic_shared_memory)
            },
        }
    }
}

impl From<SerializableFontData> for FontData {
    fn from(value: SerializableFontData) -> Self {
        FontData::SharedMemory(value.0)
    }
}

/// A data structure to store data for fonts. Data is stored internally in an
/// [`GenericSharedMemory`] handle, so that it can be sent without serialization
/// across IPC channels.
#[derive(Clone, Debug, Deserialize, Serialize, MallocSizeOf)]
#[serde(from = "SerializableFontData", into = "SerializableFontData")]
pub enum FontData {
    MemoryMapped(#[conditional_malloc_size_of] Arc<Mmap>),
    SharedMemory(#[conditional_malloc_size_of] Arc<GenericSharedMemory>),
}

impl FontData {
    pub fn from_bytes(bytes: &[u8]) -> Self {
        Self::SharedMemory(Arc::new(GenericSharedMemory::from_bytes(bytes)))
    }

    pub fn from_mmap(mmap: Mmap) -> Self {
        Self::MemoryMapped(Arc::new(mmap))
    }

    pub fn as_ipc_shared_memory(self) -> Arc<GenericSharedMemory> {
        match self {
            FontData::MemoryMapped(mmap) => Arc::new(GenericSharedMemory::from_bytes(&mmap)),
            FontData::SharedMemory(generic_shared_memory) => generic_shared_memory,
        }
    }

    /// This is in single process mode more efficient because we do not have to copy the vector.
    pub fn from_vec(bytes: Vec<u8>) -> Self {
        Self::SharedMemory(Arc::new(GenericSharedMemory::from_vec(bytes)))
    }

    /// Create a new [`FontData`] with the given byte slice, first trying to sanitize
    /// it with `fontsan`.
    pub fn sanitized(bytes: &[u8]) -> Result<Self, fontsan::Error> {
        let mut bytes = fontsan::process(bytes, &|tag| match &tag.to_be_bytes() {
            // We always want to preserve the BASE table and it's only read by Skrifa, so it is
            // safe to pass it through unsanitized like other browsers do.
            b"BASE" => TableAction::Passthru,
            _ => TableAction::Default,
        })?;
        bytes.shrink_to_fit();
        Ok(Self::from_vec(bytes))
    }
}

impl AsRef<[u8]> for FontData {
    fn as_ref(&self) -> &[u8] {
        match &self {
            FontData::MemoryMapped(mmap) => mmap,
            FontData::SharedMemory(generic_shared_memory) => generic_shared_memory,
        }
    }
}

/// Raw font data and an index
///
/// If the font data is of a TTC (TrueType collection) file, then the index of a specific font within
/// the collection. If the font data is for a single font then the index will always be 0.
#[derive(Debug, Deserialize, Clone, Serialize, MallocSizeOf)]
pub struct FontDataAndIndex {
    /// The raw font file data (.ttf, .otf, .ttc, etc)
    pub data: FontData,
    /// The index of the font within the file. This will always be zero if the file is not
    /// a TTC file.
    pub index: u32,
}

impl FontDataAndIndex {
    pub fn font_ref(&self) -> Result<FontRef<'_>, ReadError> {
        FontRef::from_index(self.data.as_ref(), self.index)
    }
}

#[derive(Copy, Clone, Debug, PartialEq)]
pub enum FontDataError {
    FailedToLoad,
}

/// Describes how the set of active `@font-face` rules was changed after a call to `FontContext::rebuild_font_face_set`.
#[derive(Clone, Default)]
pub struct WebFontSetDifference {
    /// A list of `@font-face` rules that were added in this update.
    pub added_font_faces: Vec<ServoArc<FontFaceRuleInfo>>,
    /// A list of `@font-face` rules that were removed in this update.
    pub removed_font_faces: Vec<ServoArc<FontFaceRuleInfo>>,
    /// Whether the cascade index of any `@font-face` rule changed during this update.
    ///
    /// This can cause different fonts to be selected during font matching.
    pub cascade_index_of_any_rule_changed: bool,
}

impl WebFontSetDifference {
    /// Returns `true` iff the font face set remained unchanged by the update.
    pub fn is_empty(&self) -> bool {
        self.added_font_faces.is_empty() && self.removed_font_faces.is_empty()
    }
}

#[derive(MallocSizeOf)]
pub struct FontFaceRuleInfo {
    /// The index of this `@font-face` in the cascade, relative to all
    /// other `@font-face` rules.
    pub cascade_index: AtomicUsize,
    /// The descriptors on the `@font-face` rule.
    pub descriptors: Descriptors,
    /// The CSS rule that created this `@font-face`.
    ///
    /// This does *not* uniquely identify this struct across updates
    /// to the set of live `@font-face` rules.
    #[conditional_malloc_size_of]
    pub rule: ServoArc<LockedFontFaceRule>,
}
