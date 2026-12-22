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

/// Whether two fonts represent the same opened face at the same variation location.
pub(crate) fn same_instance(a: &Font, b: &Font) -> bool {
    same_face(a, b) && a.normalized_coords() == b.normalized_coords()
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
