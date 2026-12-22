// Copyright 2026 the Parley Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Adapter boundary for installed system fonts, generic families, and fallbacks.
//!
//! Installed family IDs never go back through author name resolution, even when
//! an author shadows the same name.

use alloc::vec::Vec;
use smallvec::{SmallVec, smallvec};
use parlance::{FontWeight, FontWidth, GenericFamily, Language, Script};
use read_fonts::{model::attribute::Style, types::Tag};

use super::descriptors::{FaceStyle, InstalledDescriptors};
use super::{DescriptorRange, FontDescriptors, FontResource, StyleDescriptor};

/// Opaque identifier for an installed family, owned by a [`SystemFonts`] provider.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SystemFamily(pub u32);

/// Opaque identifier for an installed face, owned by a [`SystemFonts`] provider.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SystemFaceId(pub u32);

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

    /// Open (or retrieve from cache) the font bytes for a single chosen face.
    fn open(&self, face: SystemFaceId) -> Option<FontResource>;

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
    fn open(&self, _: SystemFaceId) -> Option<FontResource> {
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
        let attrs = font.default_attributes();
        let axes = font.axes();
        let width = axes.get_by_tag(Tag::new(b"wdth")).map_or_else(
            || FontWidth::from_ratio(attrs.width.ratio()).into(),
            |a| {
                DescriptorRange::new(
                    FontWidth::from_percentage(a.min_value()),
                    FontWidth::from_percentage(a.max_value()),
                )
            },
        );
        let weight = axes.get_by_tag(Tag::new(b"wght")).map_or_else(
            || FontWeight::new(attrs.weight.value()).into(),
            |a| {
                DescriptorRange::new(
                    FontWeight::new(a.min_value()),
                    FontWeight::new(a.max_value()),
                )
            },
        );
        let slant = axes.get_by_tag(Tag::new(b"slnt"));
        let ital = axes.get_by_tag(Tag::new(b"ital"));
        let has_ital_axis = ital.is_some();
        let italic = ital
            .as_ref()
            .map_or(attrs.style == Style::Italic, |a| a.max_value() >= 1.);
        let style = if let Some(axis) = slant {
            FaceStyle::Slanted {
                angle: DescriptorRange::new(-axis.max_value(), -axis.min_value()),
                italic,
            }
        } else if italic && ital.is_none_or(|a| a.min_value() > 0.) {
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
