// Copyright 2026 the Parley Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Adapt a `fontique_system` snapshot without doing any style matching here.

use alloc::{string::String, vec::Vec};
use fontique_system::{FamilyIndex, SystemFonts as Catalog};
use hashbrown::HashMap;
use parlance::{GenericFamily, Language, Script};
use std::{
    ffi::{OsStr, OsString},
    io,
    sync::{Arc, Mutex, OnceLock},
};

use super::{
    FontContext, InstalledDescriptors, SystemFace, SystemFaceId, SystemFamily, SystemFonts,
};
use crate::{Blob, FontData};

impl FontContext {
    /// Discover installed fonts and enable platform fallback. Unlike [`Self::new`],
    /// this can fail if the platform has no supported font backend.
    pub fn with_system_fonts() -> io::Result<Self> {
        Ok(Self::with_system(FontiqueSystem::from(Catalog::new()?)))
    }
}

/// An installed-font provider backed by a `fontique_system` snapshot.
/// Recent files are shared across workers and faces of the same collection.
pub struct FontiqueSystem {
    catalog: Catalog,
    files: Mutex<FileCache>,
}

#[derive(Default)]
struct FileCache {
    clock: u64,
    // Not `PathBuf`, because hashing one parses its components. This is looked up often.
    files: HashMap<OsString, (u64, Arc<CachedFile>)>,
}

impl FileCache {
    // Bound mappings, not faces: a TTC containing many faces is still one file.
    const CAPACITY: usize = 128;

    fn get(&mut self, path: &OsStr) -> Arc<CachedFile> {
        self.clock += 1;
        if let Some((used, file)) = self.files.get_mut(path) {
            *used = self.clock;
            return file.clone();
        }
        if self.files.len() == Self::CAPACITY {
            let oldest = self.files.values().map(|(used, _)| *used).min().unwrap();
            self.files.retain(|_, (used, _)| *used != oldest);
        }
        let file = Arc::new(CachedFile::new());
        self.files
            .insert(path.to_os_string(), (self.clock, file.clone()));
        file
    }
}

type CachedFile = OnceLock<Option<Blob<u8>>>;

impl From<Catalog> for FontiqueSystem {
    fn from(catalog: Catalog) -> Self {
        Self {
            files: Mutex::default(),
            catalog,
        }
    }
}

fn family_id(index: FamilyIndex) -> Option<SystemFamily> {
    Some(SystemFamily(index.to_usize().try_into().ok()?))
}

impl SystemFonts for FontiqueSystem {
    fn named(&self, name: &str) -> Option<SystemFamily> {
        family_id(self.catalog.family_index(name)?)
    }

    fn generic(&self, family: GenericFamily, out: &mut Vec<SystemFamily>) {
        out.extend(
            self.catalog
                .generic_families(family)
                .iter()
                .copied()
                .filter_map(family_id),
        );
    }

    fn faces(&self, family: SystemFamily, out: &mut Vec<SystemFace>) {
        let Some(index) = self.catalog.family_at(family.0 as usize) else {
            return;
        };
        for (slot, face) in self.catalog.faces(index).iter().enumerate() {
            let (Ok(slot), Some(m)) = (u32::try_from(slot), face.metadata) else {
                continue;
            };
            // Family and face positions are stable for the snapshot. The slot
            // is *not* the collection index: most families span multiple files.
            out.push(SystemFace {
                id: SystemFaceId((u64::from(family.0) << 32) | u64::from(slot)),
                descriptors: InstalledDescriptors::from_parts(
                    m.attributes,
                    m.width,
                    m.weight,
                    m.slant,
                    m.italic,
                ),
            });
        }
    }

    fn open(&self, face: SystemFaceId) -> Option<FontData> {
        let family = (face.0 >> 32) as usize;
        let slot = face.0 as u32 as usize;
        let faces = self.catalog.faces(self.catalog.family_at(family)?);
        let face = faces.get(slot)?;
        // No I/O under the global lock. Only workers opening the same file wait.
        let file = self.files.lock().unwrap().get(face.path.as_os_str());
        let data = file.get_or_init(|| face.map_file().map(Blob::new));
        Some(FontData::new(data.clone()?, face.index))
    }

    fn fallback(&self, script: Script, language: Option<Language>, out: &mut Vec<SystemFamily>) {
        out.extend(
            self.catalog
                .fallback_family(script, language)
                .and_then(family_id),
        );
    }

    fn fallback_for_text(&self, text: &[char], language: Option<Language>) -> Option<SystemFamily> {
        if let [ch] = text {
            let mut buf = [0; 4];
            return family_id(
                self.catalog
                    .fallback_for_text(ch.encode_utf8(&mut buf), language)?,
            );
        }
        let text: String = text.iter().collect();
        family_id(self.catalog.fallback_for_text(&text, language)?)
    }
}

#[test]
fn file_cache_evicts_the_least_recently_used_mapping() {
    let mut cache = FileCache::default();
    let hot = cache.get(OsStr::new("hot.ttc"));
    let cold = cache.get(OsStr::new("cold.ttf"));
    for i in 2..FileCache::CAPACITY {
        cache.get(OsStr::new(&alloc::format!("{i}.ttf")));
    }
    assert!(Arc::ptr_eq(&hot, &cache.get(OsStr::new("hot.ttc"))));
    cache.get(OsStr::new("new.ttf"));
    assert_eq!(cache.files.len(), FileCache::CAPACITY);
    assert!(Arc::ptr_eq(&hot, &cache.get(OsStr::new("hot.ttc"))));
    assert!(!Arc::ptr_eq(&cold, &cache.get(OsStr::new("cold.ttf"))));
}
