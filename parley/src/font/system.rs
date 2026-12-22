// Copyright 2026 the Parley Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Adapter boundary for installed system fonts, generic families, and fallbacks.
//!
//! Installed family IDs never go back through author name resolution, even when
//! an author shadows the same name.

use alloc::vec::Vec;
use parlance::{FontWeight, FontWidth, GenericFamily, Language, Script};
use read_fonts::{model::attribute::Style, types::Tag};
use smallvec::{SmallVec, smallvec};

use super::descriptors::{FaceStyle, InstalledDescriptors};
use super::{DescriptorRange, FontDescriptors, FontResource, StyleDescriptor};
use crate::FontData;

/// Opaque identifier for an installed family, owned by a [`SystemFonts`] provider.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SystemFamily(pub u32);

/// Opaque identifier for an installed face, owned by a [`SystemFonts`] provider.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SystemFaceId(pub u64);

/// Lightweight metadata for one face in an installed family, before opening bytes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SystemFace {
    /// Provider-owned identifier passed back to [`SystemFonts::open`].
    pub id: SystemFaceId,
    /// Intrinsic CSS Fonts 4 matching capabilities of this face.
    pub descriptors: InstalledDescriptors,
}

/// Platform or embedder boundary for installed fonts, generic families, and fallbacks.
///
/// Return installed families in platform order without applying style matching.
/// All methods take `&self` so a [`FontContext`](super::FontContext) can be shared
/// across concurrent layout workers; providers that lazily discover or open fonts
/// use interior synchronization and release locks before returning.
pub trait SystemFonts: Send + Sync {
    /// Look up an installed family by name.
    fn named(&self, name: &str) -> Option<SystemFamily>;

    /// Append installed families backing `family` in platform preference order.
    fn generic(&self, family: GenericFamily, out: &mut Vec<SystemFamily>);

    /// Append face metadata for `family` without opening font bytes.
    fn faces(&self, family: SystemFamily, out: &mut Vec<SystemFace>);

    /// Return the chosen face's bytes and collection index. Reuse the blob ID
    /// while the bytes are unchanged so each layout worker can reuse its model.
    fn open(&self, face: SystemFaceId) -> Option<FontData>;

    /// Append script/language fallback families in platform preference order.
    ///
    /// Most clusters should only need the platform's script cascade. Consult
    /// [`Self::fallback_for_text`] only after exhausting it.
    fn fallback(&self, script: Script, language: Option<Language>, out: &mut Vec<SystemFamily>);

    /// Last-resort text-specific fallback (e.g. `CTFontCreateForString` / `MapCharacters`).
    fn fallback_for_text(&self, text: &[char], language: Option<Language>) -> Option<SystemFamily>;
}

pub(super) struct Empty;

impl SystemFonts for Empty {
    fn named(&self, _: &str) -> Option<SystemFamily> {
        None
    }
    fn generic(&self, _: GenericFamily, _: &mut Vec<SystemFamily>) {}
    fn faces(&self, _: SystemFamily, _: &mut Vec<SystemFace>) {}
    fn open(&self, _: SystemFaceId) -> Option<FontData> {
        None
    }
    fn fallback(&self, _: Script, _: Option<Language>, _: &mut Vec<SystemFamily>) {}
    fn fallback_for_text(&self, _: &[char], _: Option<Language>) -> Option<SystemFamily> {
        None
    }
}

impl InstalledDescriptors {
    /// Extract intrinsic CSS Fonts 4 matching capabilities from an opened font resource.
    pub fn from_resource(resource: &FontResource) -> Self {
        let font = resource.model();
        let axes = font.axes();
        let range = |tag| {
            let axis = axes.get_by_tag(Tag::new(tag))?;
            Some((axis.min_value(), axis.max_value()))
        };
        Self::from_parts(
            font.default_attributes(),
            range(b"wdth"),
            range(b"wght"),
            range(b"slnt"),
            range(b"ital"),
        )
    }

    pub(super) fn from_parts(
        attrs: read_fonts::model::attribute::Attributes,
        width: Option<(f32, f32)>,
        weight: Option<(f32, f32)>,
        slant: Option<(f32, f32)>,
        ital: Option<(f32, f32)>,
    ) -> Self {
        let width = width.map_or_else(
            || FontWidth::from_ratio(attrs.width.ratio()).into(),
            |(min, max)| {
                DescriptorRange::new(
                    FontWidth::from_percentage(min),
                    FontWidth::from_percentage(max),
                )
            },
        );
        let weight = weight.map_or_else(
            || FontWeight::new(attrs.weight.value()).into(),
            |(min, max)| DescriptorRange::new(FontWeight::new(min), FontWeight::new(max)),
        );
        let has_ital_axis = ital.is_some();
        let italic = ital.map_or(attrs.style == Style::Italic, |(_, max)| max >= 1.);
        let style = if let Some((min, max)) = slant {
            FaceStyle::Slanted {
                angle: DescriptorRange::new(-max, -min),
                italic,
            }
        } else if italic && ital.is_none_or(|(min, _)| min > 0.) {
            FaceStyle::Italic
        } else {
            let angle = match attrs.style {
                Style::Oblique(deg) => deg.filter(|&a| a != 0.0).map_or(14., |a| -a),
                _ => 0.,
            };
            FaceStyle::Slanted {
                angle: angle.into(),
                italic,
            }
        };
        Self {
            width,
            weight,
            style,
            has_ital_axis,
        }
    }

    /// Convert intrinsic capabilities to CSS `@font-face` descriptors.
    ///
    /// A variable face supporting both upright/slanted and italic yields two declarations
    /// (sharing the same resource), matching CSS `@font-face` semantics with exact style matching.
    pub(super) fn to_font_descriptors(self) -> SmallVec<[FontDescriptors; 2]> {
        let base = FontDescriptors {
            width: Some(self.width),
            weight: Some(self.weight),
            style: None,
        };
        match self.style {
            FaceStyle::Italic => smallvec![FontDescriptors {
                style: Some(StyleDescriptor::Italic),
                ..base
            }],
            FaceStyle::Slanted { angle, italic } => {
                let upright_or_oblique = if angle == 0.0.into() {
                    StyleDescriptor::Normal
                } else {
                    StyleDescriptor::Oblique(angle)
                };
                let mut out = smallvec![FontDescriptors {
                    style: Some(upright_or_oblique),
                    ..base
                }];
                if italic {
                    out.push(FontDescriptors {
                        style: Some(StyleDescriptor::Italic),
                        ..base
                    });
                }
                out
            }
        }
    }
}
