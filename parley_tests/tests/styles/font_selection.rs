// Copyright 2026 the Parley Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Tests for font selection style properties.

use std::borrow::Cow;

use crate::test_name;
use crate::util::{ColorBrush, TestEnv, samples};
use parley::{
    Blob, FontData,
    font::{FontDescriptors, FontFace, FontResource, UnicodeRangeSet},
};

fn fixture(bytes: &'static [u8]) -> FontResource {
    FontResource::new(FontData::new(Blob::new(std::sync::Arc::new(bytes)), 0)).unwrap()
}
use parley::style::StyleProperty;
use parley::{FontWeight, Layout};

/// Helper to build a layout with a single font size applied
fn build_with_font_size(env: &mut TestEnv, text: &str, size: f32) -> Layout<ColorBrush> {
    let mut builder = env.ranged_builder(text);
    builder.push_default(StyleProperty::FontSize(size));
    let mut layout = builder.build(text);
    layout.break_all_lines(None);
    layout
}

// ============================================================================
// FontSize Tests
// ============================================================================

#[test]
fn style_font_size_values() {
    let mut env = TestEnv::new(test_name!(), None);
    let text = samples::LATIN;

    // Test multiple font sizes
    for size in [12.0, 16.0, 24.0, 36.0, 48.0] {
        let layout = build_with_font_size(&mut env, text, size);

        // Snapshot for visual verification
        env.with_name(&format!("size_{size}"))
            .check_layout_snapshot(&layout);
    }
}

// ============================================================================
// FontWeight Tests
// ============================================================================

#[test]
fn style_font_weight_values() {
    let mut env = TestEnv::new(test_name!(), None);
    let text = samples::LATIN;

    use parley::FontWeight;
    use parley::style::FontFamily;

    for (weight, name) in [
        (FontWeight::THIN, "thin"),
        (FontWeight::LIGHT, "light"),
        (FontWeight::NORMAL, "normal"),
        (FontWeight::MEDIUM, "medium"),
        (FontWeight::SEMI_BOLD, "semibold"),
        (FontWeight::BOLD, "bold"),
        (FontWeight::BLACK, "black"),
    ] {
        let mut builder = env.ranged_builder(text);
        builder.push_default(StyleProperty::FontFamily(FontFamily::named("Roboto Flex")));
        builder.push_default(StyleProperty::FontWeight(weight));
        let mut layout = builder.build(text);
        layout.break_all_lines(None);

        env.with_name(name).check_layout_snapshot(&layout);
    }
}

#[test]
fn style_font_weight_uses_variable_axis_default() {
    use parley::setting::Tag;
    use parley::style::{FontFamily, FontVariation, FontVariations};

    const FAMILY: &str = "Roboto Flex Declared Thin";
    const TEXT: &str = "Variable weight\nVariable weight";

    let mut env = TestEnv::new(test_name!(), None);
    let font = fixture(include_bytes!(
        "../../../parley_dev/assets/fonts/roboto_fonts/RobotoFlex-VariableFont.ttf"
    ));
    let id = env.font_context().register_face(
        FAMILY,
        FontFace {
            descriptors: FontDescriptors {
                weight: Some(FontWeight::THIN.into()),
                ..Default::default()
            },
            ..Default::default()
        },
    );
    env.font_context().supply_face(id, font);
    let mut builder = env.ranged_builder(TEXT);
    builder.push_default(StyleProperty::FontSize(48.0));
    builder.push_default(StyleProperty::FontFamily(FontFamily::named(FAMILY)));
    builder.push_default(StyleProperty::FontWeight(FontWeight::THIN));

    // The first line relies on the face descriptor. Give the second line the
    // equivalent variation explicitly so the snapshot includes a reference.
    let second_line = TEXT.find('\n').unwrap() + 1;
    builder.push(
        StyleProperty::FontVariations(FontVariations::List(Cow::Borrowed(&[FontVariation {
            tag: Tag::new(b"wght"),
            value: FontWeight::THIN.value(),
        }]))),
        second_line..,
    );

    let mut layout = builder.build(TEXT);
    layout.break_all_lines(None);

    env.check_layout_snapshot(&layout);
}

// ============================================================================
// FontWidth Tests
// ============================================================================

#[test]
fn style_font_width_values() {
    let mut env = TestEnv::new(test_name!(), None);
    let text = samples::LATIN;

    use parley::FontWidth;
    use parley::style::FontFamily;

    for (width, name) in [
        (FontWidth::ULTRA_CONDENSED, "ultra_condensed"),
        (FontWidth::CONDENSED, "condensed"),
        (FontWidth::NORMAL, "normal"),
        (FontWidth::EXPANDED, "expanded"),
        (FontWidth::ULTRA_EXPANDED, "ultra_expanded"),
    ] {
        let mut builder = env.ranged_builder(text);
        builder.push_default(StyleProperty::FontFamily(FontFamily::named("Roboto Flex")));
        builder.push_default(StyleProperty::FontWidth(width));
        let mut layout = builder.build(text);
        layout.break_all_lines(None);

        env.with_name(name).check_layout_snapshot(&layout);
    }
}

// ============================================================================
// FontStyle Tests
// ============================================================================

#[test]
fn style_font_style_values() {
    let mut env = TestEnv::new(test_name!(), None);
    let text = samples::LATIN;

    use parley::FontStyle;
    use parley::style::FontFamily;

    // Note Roboto Flex has a `slnt` axis but no `ital` axis, so italic and oblique get a `slnt`
    // variation.
    for (style, name) in [
        (FontStyle::Normal, "normal"),
        (FontStyle::Italic, "italic"),
        (FontStyle::Oblique(None), "oblique"),
    ] {
        let mut builder = env.ranged_builder(text);
        builder.push_default(StyleProperty::FontFamily(FontFamily::named("Roboto Flex")));
        builder.push_default(StyleProperty::FontStyle(style));
        let mut layout = builder.build(text);
        layout.break_all_lines(None);

        env.with_name(name).check_layout_snapshot(&layout);
    }
}

// ============================================================================
// FontFamily Tests
// ============================================================================

#[test]
fn style_font_family_named() {
    let mut env = TestEnv::new(test_name!(), None);
    let text = samples::LATIN;

    use parley::style::FontFamily;

    // Test with Roboto (should be available in test fonts)
    let mut builder = env.ranged_builder(text);
    builder.push_default(StyleProperty::FontFamily(FontFamily::named("Roboto")));
    let mut layout = builder.build(text);
    layout.break_all_lines(None);

    env.with_name("roboto").check_layout_snapshot(&layout);
}

// ============================================================================
// unicode-range Tests
// ============================================================================

/// A font whose `unicode-range` excludes "é" but includes its decomposition can serve it.
#[test]
fn style_font_unicode_range_decomposition() {
    use parley::PositionedLayoutItem;
    use parley::style::FontFamily;

    let mut env = TestEnv::new(test_name!(), None);
    let roboto = fixture(include_bytes!(
        "../../../parley_dev/assets/fonts/roboto_fonts/Roboto-Regular.ttf"
    ));
    let arimo = fixture(include_bytes!(
        "../../../parley_dev/assets/fonts/arimo_fonts/Arimo-VariableFont_wght.ttf"
    ));
    let range = UnicodeRangeSet::new([0x65..=0x65, 0x301..=0x301]);
    for (font, unicode_range) in [(roboto, None), (arimo.clone(), Some(range))] {
        let id = env.font_context().register_face(
            "Composite",
            FontFace {
                unicode_range,
                ..Default::default()
            },
        );
        env.font_context().supply_face(id, font);
    }

    for (text, from_arimo) in [("x", false), ("\u{e9}", true)] {
        let mut builder = env.ranged_builder(text);
        builder.push_default(StyleProperty::FontFamily(FontFamily::named("Composite")));
        let mut layout = builder.build(text);
        layout.break_all_lines(None);
        let item = layout.lines().next().unwrap().items().next().unwrap();
        let PositionedLayoutItem::GlyphRun(run) = item else {
            unreachable!()
        };
        assert_eq!(
            run.run().font().data.id() == arimo.data().data.id(),
            from_arimo,
            "{text}"
        );
    }
}

/// Text requests the first deferred font it is in range of, and is shaped with the other fonts.
#[test]
fn style_font_deferred() {
    let mut env = TestEnv::new(test_name!(), None);
    let mut register = |family, range| {
        env.font_context().register_face(
            family,
            FontFace {
                unicode_range: Some(UnicodeRangeSet::new([range])),
                ..Default::default()
            },
        )
    };
    register("Space", 0x20..=0x20);
    let space = register("Space", 0x20..=0x20);
    let digits = register("Digits", 0x30..=0x39);
    register("Other", 0x30..=0x39);

    // Returns the fonts that `text` requests, and whether it was shaped.
    let mut build = |families: &'static str, text| {
        let mut builder = env.ranged_builder(text);
        builder.push_default(StyleProperty::FontFamily(families.into()));
        let mut layout = builder.build(text);
        layout.break_all_lines(None);
        let requests = env.font_context().drain_font_requests();
        (requests.collect::<Vec<_>>(), layout.width() > 0.0)
    };
    // The second list has no font to use. No deferred font has U+4E00 in range, and a tab has no
    // character to shape. Only the first deferred font is requested.
    // Test with no loaded font first (before `digits` is drained into `Requested`).
    assert_eq!(build("Digits, Other", "\u{4e00}\t").0, []);
    assert_eq!(build("Digits, Other", "1").0, [digits]);
    // Once `digits` is in-flight, it continues to suppress requesting `Other`.
    assert_eq!(build("Digits, Other, Roboto", "\u{4e00}\t").0, []);
    assert_eq!(build("Digits, Other, Roboto", "1").0, []);
    // Meanwhile, the text is shaped with the fonts after the deferred one.
    assert!(build("Digits, Roboto", "1").1);
    // Only the first available font is requested for its metrics.
    assert_eq!(build("Space, Roboto", "x").0, [space]);
}
