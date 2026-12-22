// Copyright 2025 the Parley Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use read_fonts::model::Font;

/// read-fonts keeps the source inside the shared face, not the variation
/// instance. Clones and derived instances share it; independently opened
/// faces (including different indices in a collection) don't. Compare only
/// live fonts: retaining a bare address would allow reuse after eviction.
pub(crate) fn same_face(a: &Font, b: &Font) -> bool {
    core::ptr::eq(a.source(), b.source())
}

/// Layout workers may independently open the same face over shared bytes.
/// For shaped output (unlike plan reuse), those instances are equivalent.
pub(crate) fn same_instance(a: &Font, b: &Font) -> bool {
    use alloc::sync::Arc;
    use read_fonts::model::{Blob, Kind, Source};

    if !same_face(a, b) {
        let (Source::Blob(Blob::Shared(x)), Source::Blob(Blob::Shared(y))) =
            (a.source(), b.source())
        else {
            return false;
        };
        if !Arc::ptr_eq(x, y) {
            return false;
        }
        match (a.kind(), b.kind()) {
            (Kind::Sfnt(_, i), Kind::Sfnt(_, j)) | (Kind::Cff(_, i), Kind::Cff(_, j)) if i == j => {
            }
            (Kind::Type1(_), Kind::Type1(_)) => {}
            _ => return false,
        }
    }
    a.normalized_coords() == b.normalized_coords()
}

#[test]
fn cache_identity_is_shared_by_clones_and_derived_locations() {
    let bytes: &[u8] =
        include_bytes!("../../../parley_dev/assets/fonts/roboto_fonts/RobotoFlex-VariableFont.ttf");
    let base = Font::new(bytes, 0).unwrap();
    let derived = base
        .instance_builder()
        .variations([read_fonts::model::Variation::new(
            read_fonts::types::Tag::new(b"wght"),
            700.,
        )])
        .build();
    assert!(same_face(&base, &base.clone()));
    assert!(same_face(&base, &derived));
    assert!(!same_face(&base, &Font::new(bytes, 0).unwrap()));
}
