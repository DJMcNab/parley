// Copyright 2026 the Parley Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use read_fonts::model::attribute::Attributes;

/// Effective face attributes and raw OpenType axis ranges.
///
/// Non-normal font attributes and variable axes take precedence. For static
/// attributes reported as normal, the platform can supply a more specific value.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FaceMetadata {
    /// Default instance attributes, including platform corrections.
    pub attributes: Attributes,
    /// Minimum and maximum `wdth` in percentages.
    pub width: Option<(f32, f32)>,
    /// Minimum and maximum `wght`.
    pub weight: Option<(f32, f32)>,
    /// Minimum and maximum `slnt` in OpenType degrees.
    pub slant: Option<(f32, f32)>,
    /// Minimum and maximum `ital`.
    pub italic: Option<(f32, f32)>,
}

impl FaceMetadata {
    #[cfg(not(target_family = "wasm"))]
    pub(crate) fn reconcile(file: Option<Self>, platform: Option<Self>) -> Option<Self> {
        let (Some(mut metadata), Some(platform)) = (file, platform) else {
            return file.or(platform);
        };
        // Match Fontique's fallback for fonts with missing or uninformative
        // attributes. A platform instance must not redefine a variable axis.
        let normal = Attributes::default();
        let attrs = &mut metadata.attributes;
        if metadata.width.is_none() && attrs.width == normal.width {
            attrs.width = platform.attributes.width;
        }
        if metadata.weight.is_none() && attrs.weight == normal.weight {
            attrs.weight = platform.attributes.weight;
        }
        if metadata.slant.is_none() && metadata.italic.is_none() && attrs.style == normal.style {
            attrs.style = platform.attributes.style;
        }
        Some(metadata)
    }

    pub(crate) fn from_font(font: &read_fonts::FontRef<'_>) -> Option<Self> {
        use read_fonts::TableProvider as _;

        // Don't let a font without a usable cmap win style matching.
        font.cmap().ok()?.best_subtable()?;
        let mut metadata = Self {
            attributes: default_attributes(font),
            ..Self::default()
        };
        if let Ok(axes) = font.fvar().and_then(|table| table.axes()) {
            for axis in axes {
                let range = Some((axis.min_value().to_f32(), axis.max_value().to_f32()));
                match &axis.axis_tag().to_be_bytes() {
                    b"wdth" => metadata.width = range,
                    b"wght" => metadata.weight = range,
                    b"slnt" => metadata.slant = range,
                    b"ital" => metadata.italic = range,
                    _ => {}
                }
            }
        }
        Some(metadata)
    }
}

// Mirror read-fonts' Font::default_attributes on borrowed tables, avoiding
// construction of an owning model and its caches for every installed face.
fn default_attributes(font: &read_fonts::FontRef<'_>) -> Attributes {
    use read_fonts::{
        TableProvider as _,
        model::attribute::{Style, Weight, Width},
        tables::{head::MacStyle, os2::SelectionFlags},
    };
    let mut attrs = Attributes::default();
    if let Ok(os2) = font.os2() {
        attrs.weight = Weight::new(os2.us_weight_class() as f32);
        attrs.width = match os2.us_width_class() {
            0..=1 => Width::ULTRA_CONDENSED,
            2 => Width::EXTRA_CONDENSED,
            3 => Width::CONDENSED,
            4 => Width::SEMI_CONDENSED,
            5 => Width::NORMAL,
            6 => Width::SEMI_EXPANDED,
            7 => Width::EXPANDED,
            8 => Width::EXTRA_EXPANDED,
            _ => Width::ULTRA_EXPANDED,
        };
        let flags = os2.fs_selection();
        if flags.contains(SelectionFlags::ITALIC) {
            attrs.style = Style::Italic;
        } else if flags.contains(SelectionFlags::OBLIQUE) {
            attrs.style = Style::Oblique(font.post().ok().map(|post| post.italic_angle().to_f32()));
        }
    } else if let Ok(head) = font.head() {
        let flags = head.mac_style();
        if flags.contains(MacStyle::BOLD) {
            attrs.weight = Weight::BOLD;
        }
        if flags.contains(MacStyle::ITALIC) {
            attrs.style = Style::Italic;
        }
    }
    attrs
}

#[cfg(all(test, not(target_family = "wasm")))]
#[test]
fn platform_fills_only_normal_static_attributes() {
    use crate::attribute::{Style, Weight, Width};

    let platform = FaceMetadata {
        attributes: Attributes {
            width: Width::CONDENSED,
            weight: Weight::BOLD,
            style: Style::Italic,
        },
        ..FaceMetadata::default()
    };
    let mut file = FaceMetadata::default();
    file.attributes.weight = Weight::LIGHT;
    let effective = FaceMetadata::reconcile(Some(file), Some(platform)).unwrap();
    assert_eq!(effective.attributes.width, Width::CONDENSED);
    assert_eq!(effective.attributes.weight, Weight::LIGHT);
    assert_eq!(effective.attributes.style, Style::Italic);

    let variable = FaceMetadata {
        width: Some((75., 125.)),
        weight: Some((100., 900.)),
        slant: Some((-12., 0.)),
        italic: Some((0., 1.)),
        ..FaceMetadata::default()
    };
    assert_eq!(
        FaceMetadata::reconcile(Some(variable), Some(platform)),
        Some(variable)
    );
    assert_eq!(
        FaceMetadata::reconcile(None, Some(platform)),
        Some(platform)
    );
    assert_eq!(FaceMetadata::reconcile(Some(file), None), Some(file));
    assert_eq!(FaceMetadata::reconcile(None, None), None);
}

#[cfg(all(test, not(target_family = "wasm")))]
#[test]
fn scan_preserves_variable_ranges() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../parley_dev/assets/fonts/roboto_fonts/RobotoFlex-VariableFont.ttf");
    let mut faces = Vec::new();
    crate::scan::scan_file(&path, &mut faces);
    let metadata = faces[0].face.metadata.unwrap();
    let face = &faces[0].face;
    let font = read_fonts::model::Font::new(face.map_file().unwrap(), face.index).unwrap();
    assert_eq!(metadata.attributes, font.default_attributes());
    assert_eq!(metadata.weight, Some((100., 1000.)));
    assert_eq!(metadata.width, Some((25., 151.)));
    assert_eq!(metadata.slant, Some((-10., 0.)));
    assert_eq!(metadata.italic, None);
}
