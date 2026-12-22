// Copyright 2026 the Parley Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use std::{borrow::Cow, path::PathBuf, sync::Arc};

use parlance::FontFamilyName;
use peniko::Blob;

use crate::FontContext;

// TODO: `FONT_FAMILY_LIST`, `load_fonts`, and `create_font_context` are
// duplicated between this crate and `parley_tests`. We can't move the in-crate
// tests into `parley_tests` because they use private APIs, but should eventually
// figure out some way to reduce the duplication.
pub(crate) const FONT_FAMILY_LIST: &[FontFamilyName<'_>] = &[
    FontFamilyName::Named(Cow::Borrowed("Roboto")),
    FontFamilyName::Named(Cow::Borrowed("Noto Kufi Arabic")),
    FontFamilyName::Named(Cow::Borrowed("Noto Sans CJK SC")),
];

pub(crate) fn load_fonts(
    collection: &mut FontContext,
    font_dirs: impl Iterator<Item = PathBuf>,
) -> std::io::Result<()> {
    for dir in font_dirs {
        let paths = std::fs::read_dir(dir)?;
        for entry in paths {
            let entry = entry?;
            if !entry.metadata()?.is_file() {
                continue;
            }
            let path = entry.path();
            if path
                .extension()
                .and_then(|ext| ext.to_str())
                .is_none_or(|ext| !["ttf", "otf", "ttc", "otc"].contains(&ext))
            {
                continue;
            }
            let font_data = std::fs::read(&path)?;
            collection.register_fonts(Blob::new(Arc::new(font_data)));
        }
    }
    Ok(())
}

pub(crate) fn create_font_context() -> FontContext {
    let mut collection = FontContext::new();
    load_fonts(&mut collection, parley_dev::font_dirs()).unwrap();
    collection
}
