// Copyright 2021 the Parley Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Document-local font faces and demand-driven loading.
//!
//! Family and descriptor matching uses declarations, not the identity of the
//! underlying font bytes. An application can supply the same resource for
//! several declarations, or replace a resource between layout passes.

mod descriptors;
mod matching;
mod query;
mod system;

use alloc::{boxed::Box, string::String, vec::Vec};
use core::sync::atomic::{AtomicBool, Ordering};
use hashbrown::HashMap;
use parlance::{
    FontFamilyName, FontFeature, FontStyle, FontVariation, FontWeight, FontWidth, GenericFamily,
};
use read_fonts::{model, types::NameId};
use unicase::UniCase;

use crate::{Blob, FontData};
pub use descriptors::{
    DescriptorRange, FaceStyle, FontDescriptors, InstalledDescriptors, StyleDescriptor,
    UnicodeRangeSet,
};
pub(crate) use query::{Query, Selection};
use system::Empty;
pub use system::{SystemFace, SystemFaceId, SystemFamily, SystemFonts};

#[cfg(test)]
mod tests;

#[derive(Copy, Clone, PartialEq, Default, Debug)]
pub struct Attributes {
    pub width: FontWidth,
    pub style: FontStyle,
    pub weight: FontWeight,
}

/// An opened font. Its read-fonts model owns the bytes. Keep only the
/// renderer's blob ID alongside it so layout can restore the original handle.
#[derive(Clone)]
pub struct FontResource {
    font: model::Font,
    blob_id: u64,
}

impl FontResource {
    /// Open the face at the given collection index.
    pub fn new(data: FontData) -> Option<Self> {
        let (bytes, blob_id) = data.data.into_raw_parts();
        Some(Self {
            font: model::Font::new(bytes, data.index)?,
            blob_id,
        })
    }

    pub(crate) fn model(&self) -> &model::Font {
        &self.font
    }

    pub(crate) fn blob_id(&self) -> u64 {
        self.blob_id
    }

    pub(crate) fn index(&self) -> u32 {
        match self.font.kind() {
            model::Kind::Sfnt(_, index) | model::Kind::Cff(_, index) => index,
            model::Kind::Type1(_) => 0,
        }
    }

    /// Recover the original handle without copying bytes or assigning a new ID.
    pub fn data(&self) -> FontData {
        let model::Source::Blob(model::Blob::Shared(bytes)) = self.font.source() else {
            unreachable!("FontResource::new always takes a shared blob")
        };
        FontData::new(
            Blob::from_raw_parts(bytes.clone(), self.blob_id),
            self.index(),
        )
    }
}

struct CachedInstance {
    epoch: u64,
    base: model::Font,
    variations: Box<[FontVariation]>,
    instance: model::Font,
}

/// Small LRU cache of varied `read-fonts` instances shared by style metrics and shaping.
#[derive(Default)]
pub(crate) struct InstanceCache {
    entries: Vec<CachedInstance>,
    epoch: u64,
}

impl InstanceCache {
    const MAX_ENTRIES: usize = 16;

    pub(crate) fn resolve<'a>(
        &'a mut self,
        base: &'a model::Font,
        variations: &[FontVariation],
    ) -> &'a model::Font {
        if variations.is_empty() {
            base
        } else {
            self.resolve_varied(base, variations)
        }
    }

    /// Resolve a non-empty variation slice against `base`, returning a reference tied only to `self`.
    pub(crate) fn resolve_varied(
        &mut self,
        base: &model::Font,
        variations: &[FontVariation],
    ) -> &model::Font {
        self.epoch += 1;
        let mut oldest_epoch = self.epoch;
        let mut oldest_index = 0;
        for (i, entry) in self.entries.iter().enumerate() {
            if core::ptr::eq(base.source(), entry.base.source())
                && &*entry.variations == variations
            {
                let entry = &mut self.entries[i];
                entry.epoch = self.epoch;
                return &entry.instance;
            }
            if entry.epoch < oldest_epoch {
                oldest_epoch = entry.epoch;
                oldest_index = i;
            }
        }
        let instance = base
            .instance_builder()
            .variations(variations.iter().map(|v| {
                model::Variation::new(read_fonts::types::Tag::new(&v.tag.to_bytes()), v.value)
            }))
            .build();
        let entry = CachedInstance {
            epoch: self.epoch,
            base: base.clone(),
            variations: variations.into(),
            instance,
        };
        if self.entries.len() < Self::MAX_ENTRIES {
            &self.entries.push_mut(entry).instance
        } else {
            self.entries[oldest_index] = entry;
            &self.entries[oldest_index].instance
        }
    }
}

/// A declaration's index in its originating context, stable across loads.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FaceId(usize);

/// Descriptors on an author rule. Omitted matching descriptors are CSS
/// `auto`, not values inferred from the resource. Sources are caller-managed.
#[derive(Clone, Debug, Default)]
pub struct FontFace {
    pub descriptors: FontDescriptors,
    /// `None` covers all code points. An explicit empty set covers none.
    pub unicode_range: Option<UnicodeRangeSet>,
    pub features: Vec<FontFeature>,
    pub variations: Vec<FontVariation>,
}

impl FontFace {
    fn includes(&self, ch: char) -> bool {
        self.unicode_range.as_ref().is_none_or(|r| r.contains(ch))
    }
}

enum Source {
    Unloaded(AtomicBool),
    Requested,
    Loaded(FontResource),
    Failed,
}

struct Rule {
    face: FontFace,
    source: Source,
}

impl Rule {
    fn resource(&self) -> Option<&FontResource> {
        match &self.source {
            Source::Loaded(font) => Some(font),
            _ => None,
        }
    }
}

// Keep author names distinct from generics all the way to selection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Family {
    Named(UniCase<String>),
    Generic(GenericFamily),
}

impl From<&FontFamilyName<'_>> for Family {
    fn from(value: &FontFamilyName<'_>) -> Self {
        match value {
            FontFamilyName::Named(name) => Self::Named(UniCase::new(name.as_ref().into())),
            FontFamilyName::Generic(generic) => Self::Generic(*generic),
        }
    }
}

/// A font environment shared by any number of concurrent layout workers.
/// Registration and changing resources happen between layout passes.
pub struct FontContext {
    families: HashMap<UniCase<String>, Vec<FaceId>>,
    rules: Vec<Rule>,
    system: Box<dyn SystemFonts>,
}

impl Default for FontContext {
    fn default() -> Self {
        Self {
            families: HashMap::new(),
            rules: Vec::new(),
            system: Box::new(Empty),
        }
    }
}

impl FontContext {
    /// Create an empty font environment with no system fonts.
    pub fn new() -> Self {
        Self::default()
    }

    /// Create a font environment backed by a custom or platform [`SystemFonts`] provider.
    pub fn with_system(system: impl SystemFonts + 'static) -> Self {
        Self {
            families: HashMap::new(),
            rules: Vec::new(),
            system: Box::new(system),
        }
    }

    /// Append an unloaded declaration in stylesheet order.
    pub fn register_face(&mut self, family: &str, face: FontFace) -> FaceId {
        let id = FaceId(self.rules.len());
        self.rules.push(Rule {
            face,
            source: Source::Unloaded(AtomicBool::new(false)),
        });
        self.families
            .entry(UniCase::new(family.into()))
            .or_default()
            .push(id);
        id
    }

    /// Supply or replace a declaration's resource without changing its priority.
    pub fn supply_face(&mut self, id: FaceId, resource: FontResource) {
        self.rules[id.0].source = Source::Loaded(resource);
    }

    /// Mark all sources exhausted. This family still shadows installed fonts.
    pub fn fail_face(&mut self, id: FaceId) {
        self.rules[id.0].source = Source::Failed;
    }

    /// Yield newly requested faces, once each. In-flight requests continue to
    /// suppress speculative downloads of lower priority candidates.
    pub fn drain_font_requests(&mut self) -> impl Iterator<Item = FaceId> + '_ {
        self.rules.iter_mut().enumerate().filter_map(|(i, rule)| {
            if let Source::Unloaded(flag) = &rule.source
                && flag.load(Ordering::Relaxed)
            {
                rule.source = Source::Requested;
                Some(FaceId(i))
            } else {
                None
            }
        })
    }

    /// Register all named faces in bundled bytes using intrinsic descriptors.
    /// Use explicit rules instead to avoid loading font data before layout.
    pub fn register_fonts(&mut self, data: Blob<u8>) -> Vec<FaceId> {
        let count = read_fonts::CollectionRef::new(data.as_ref()).map_or(1, |c| c.len());
        let mut ids = Vec::new();
        for index in 0..count {
            let Some(resource) = FontResource::new(FontData::new(data.clone(), index)) else {
                continue;
            };
            let names = resource.model().names();
            let Some(name) = [NameId::TYPOGRAPHIC_FAMILY_NAME, NameId::FAMILY_NAME]
                .into_iter()
                .find_map(|id| names.get(id)?.english_or_first())
            else {
                continue;
            };
            let family: String = name.name().chars().collect();
            for descriptors in InstalledDescriptors::from_resource(&resource).to_font_descriptors()
            {
                let id = self.register_face(
                    &family,
                    FontFace {
                        descriptors,
                        ..Default::default()
                    },
                );
                self.supply_face(id, resource.clone());
                ids.push(id);
            }
        }
        ids
    }
}
