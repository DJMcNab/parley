// Copyright 2026 the Parley Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Pure `no_std` CSS Fonts 4 §5.2 font matching and §7.2 variation resolution.

use core::cmp::Ordering;
use parlance::{FontStyle, FontWeight, FontWidth, Tag};

use super::descriptors::{
    AxisInfo, DEFAULT_OBLIQUE_ANGLE, DescriptorRange, FaceStyle, FontDescriptors,
    InstalledDescriptors, MatchedAttributes, MatchedStyle, MatchedVariations, QueryAttributes,
    StyleDescriptor, StyleVariation,
};
use read_fonts::model::variation::Axes;

const OBLIQUE_THRESHOLD: f32 = 11.0;

const TAG_WDTH: Tag = Tag::new(b"wdth");
const TAG_WGHT: Tag = Tag::new(b"wght");
const TAG_ITAL: Tag = Tag::new(b"ital");
const TAG_SLNT: Tag = Tag::new(b"slnt");

/// Total-ordering wrapper for `f32` that normalizes `-0.0` to `0.0` so matching never panics.
#[derive(Copy, Clone, Debug)]
struct FloatOrd(f32);

impl FloatOrd {
    #[inline]
    fn new(v: f32) -> Self {
        Self(if v == 0.0 { 0.0 } else { v })
    }
}

impl PartialEq for FloatOrd {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        self.0.total_cmp(&other.0) == Ordering::Equal
    }
}

impl Eq for FloatOrd {}

impl PartialOrd for FloatOrd {
    #[inline]
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for FloatOrd {
    #[inline]
    fn cmp(&self, other: &Self) -> Ordering {
        self.0.total_cmp(&other.0)
    }
}

/// Priority key for CSS Fonts 4 §5.2 step 4b (`font-style`). Smaller is better.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum StyleOrder {
    /// Exact match (`0deg` for `normal`, `italic` for `italic`, or exact angle for `oblique`).
    Exact,
    /// Preferred same-direction non-exact oblique match.
    Preferred(u8, FloatOrd),
    /// Upright (`0deg`) face synthetically obliqued when `synthesize_oblique` is enabled.
    SyntheticOblique,
    /// Alternate style fallback (`italic` for positive oblique when synthesis is disabled,
    /// `italic` for `normal` when no positive oblique exists, or oblique fallback for `italic`).
    Alternate(u8, FloatOrd),
    /// Upright (`0deg`) fallback when no better slanted/italic match exists.
    UprightFallback,
    /// Opposite-direction oblique fallback, ordered closest to `0deg` first.
    OppositeOblique(FloatOrd),
    /// Italic fallback for negative (backslant) `oblique` requests, after upright and positive oblique.
    OppositeItalic,
}

/// Complete §5.2 matching key for a single face/rule, ordered strictly:
/// 1. `font-width` (step 4a)
/// 2. `font-style` (step 4b)
/// 3. `font-weight` (step 4c)
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct MatchKey {
    width: (u8, FloatOrd),
    style: StyleOrder,
    weight: (u8, FloatOrd),
}

/// Clamped style/width/weight selected for an installed face before opening bytes.
#[derive(Copy, Clone, Debug, PartialEq)]
pub(super) struct InstalledMatch {
    pub width: FontWidth,
    pub style: MatchedStyle,
    pub weight: FontWeight,
}

/// Rank an installed face using only its lightweight metadata (without opening font bytes).
pub(super) fn installed_key(
    desc: InstalledDescriptors,
    request: QueryAttributes,
) -> (impl Ord + use<>, InstalledMatch) {
    let (width_order, width) = match_width(desc.width, request.width);
    let (style_order, style) = match_installed_style(desc.style, desc.has_ital_axis, request);
    let (weight_order, weight) = match_weight(desc.weight, request.weight);
    (
        MatchKey {
            width: width_order,
            style: style_order,
            weight: weight_order,
        },
        InstalledMatch {
            width,
            style,
            weight,
        },
    )
}

/// Resolve CSS Fonts 4 §7.2 variation values once the winning installed face is opened.
pub(super) fn resolve_installed(
    matched: InstalledMatch,
    axes: Axes<'_>,
    request: QueryAttributes,
) -> MatchedAttributes {
    let (variations, effective_weight) =
        resolve_installed_variations(axes, matched.width, matched.style, matched.weight);
    MatchedAttributes {
        width: matched.width,
        style: matched.style,
        weight: matched.weight,
        variations,
        embolden: request.weight.value() > effective_weight + 200.0,
    }
}

pub(super) fn rule_key(
    descriptors: FontDescriptors,
    request: QueryAttributes,
) -> impl Ord + use<> {
    evaluate_rule_key(descriptors, request).0
}

/// Resolves [`MatchedAttributes`] (including CSS Fonts 4 §7.2 variation settings) for a single
/// **loaded** member of a winning `@font-face` composite.
///
/// This is called independently for each loaded composite member because a composite can mix
/// static and variable resources (e.g., one subset has a `slnt` axis while another is static).
pub(super) fn resolve_rule_member(
    descriptors: FontDescriptors,
    axes: Axes<'_>,
    request: QueryAttributes,
) -> MatchedAttributes {
    let (_, width, mut style, weight) = evaluate_rule_key(descriptors, request);
    if descriptors.style.is_none() {
        // `font-style: auto` matches as `normal` during §5.2 selection, but does not
        // clamp `ital` / `slnt` axes during §7.2 variation resolution.
        style = resolve_auto_style(axes, request, style);
    } else if matches!(descriptors.style, Some(StyleDescriptor::Italic))
        && matches!(
            request.style,
            FontStyle::Oblique(angle) if angle.unwrap_or(DEFAULT_OBLIQUE_ANGLE) != 0.0
        )
        && find_axis(axes, TAG_ITAL).is_some()
    {
        // Per CSS Fonts 4 §7.2, never activate an `ital` axis for an `oblique` request.
        style = MatchedStyle::Normal;
    }
    let (variations, effective_weight) =
        resolve_rule_variations(descriptors, axes, request, width, style, weight);
    MatchedAttributes {
        width,
        weight,
        style,
        variations,
        embolden: request.weight.value() > effective_weight + 200.0,
    }
}

fn resolve_auto_style(
    axes: Axes<'_>,
    request: QueryAttributes,
    fallback: MatchedStyle,
) -> MatchedStyle {
    let slnt_clockwise = find_axis(axes, TAG_SLNT)
        .map(|slnt| DescriptorRange::new(-slnt.max, -slnt.min));
    match request.style {
        FontStyle::Italic => {
            if find_axis(axes, TAG_ITAL).is_some_and(|ax| ax.max > 0.0) {
                return MatchedStyle::Italic;
            }
            if let Some(slnt_range) = slnt_clockwise {
                let clamped = slnt_range.clamp(OBLIQUE_THRESHOLD);
                if clamped > 0.0 {
                    return MatchedStyle::Oblique(clamped);
                }
            }
            fallback
        }
        FontStyle::Oblique(angle) => {
            let deg = angle.unwrap_or(DEFAULT_OBLIQUE_ANGLE);
            if deg != 0.0
                && let Some(slnt_range) = slnt_clockwise
            {
                let aligned = if deg < 0.0 {
                    DescriptorRange::new(-slnt_range.max(), -slnt_range.min())
                } else {
                    slnt_range
                };
                let sv = aligned.clamp(deg.abs());
                if sv > 0.0 {
                    return MatchedStyle::Oblique(if deg < 0.0 { -sv } else { sv });
                }
            }
            fallback
        }
        FontStyle::Normal => fallback,
    }
}

fn evaluate_rule_key(
    descriptors: FontDescriptors,
    request: QueryAttributes,
) -> (MatchKey, FontWidth, MatchedStyle, FontWeight) {
    let width_range = descriptors
        .width
        .unwrap_or(DescriptorRange::single(FontWidth::NORMAL));
    let weight_range = descriptors
        .weight
        .unwrap_or(DescriptorRange::single(FontWeight::NORMAL));

    let (width_ord, width_val) = match_width(width_range, request.width);
    let (style_ord, style_val) = match_rule_style(descriptors.style, request);
    let (weight_ord, weight_val) = match_weight(weight_range, request.weight);

    (
        MatchKey {
            width: width_ord,
            style: style_ord,
            weight: weight_ord,
        },
        width_val,
        style_val,
        weight_val,
    )
}

#[inline]
fn below_then_above(value: f32, target: f32) -> (u8, FloatOrd) {
    if value <= target {
        (0, FloatOrd::new(-value))
    } else {
        (1, FloatOrd::new(value))
    }
}

#[inline]
fn above_then_below(value: f32, target: f32) -> (u8, FloatOrd) {
    if value >= target {
        (0, FloatOrd::new(value))
    } else {
        (1, FloatOrd::new(-value))
    }
}

/// CSS Fonts 4 §5.2 step 4a: `font-width` / `font-stretch`.
fn match_width(
    range: DescriptorRange<FontWidth>,
    requested: FontWidth,
) -> ((u8, FloatOrd), FontWidth) {
    let matched = range.clamp(requested);
    let target = requested.percentage();
    let value = matched.percentage();
    let order = if target <= 100.0 {
        below_then_above(value, target)
    } else {
        above_then_below(value, target)
    };
    (order, matched)
}

/// CSS Fonts 4 §5.2 step 4c: `font-weight`.
fn match_weight(
    range: DescriptorRange<FontWeight>,
    requested: FontWeight,
) -> ((u8, FloatOrd), FontWeight) {
    let matched = range.clamp(requested);
    let target = requested.value();
    let value = matched.value();
    let order = if target < 400.0 {
        below_then_above(value, target)
    } else if target > 500.0 {
        above_then_below(value, target)
    } else if value > 500.0 {
        (2, FloatOrd::new(value))
    } else {
        above_then_below(value, target)
    };
    (order, matched)
}

#[inline]
fn find_axis(axes: Axes<'_>, tag: Tag) -> Option<AxisInfo> {
    let axis = axes.get_by_tag(read_fonts::types::Tag::new(&tag.to_bytes()))?;
    Some(AxisInfo {
        min: axis.min_value(),
        max: axis.max_value(),
        default: axis.default_value(),
    })
}

/// CSS Fonts 4 §5.2 step 4b for an installed face (whose intrinsic `FaceStyle` carries its
/// upright/oblique angle range and/or italic capability directly).
fn match_installed_style(
    face_style: FaceStyle,
    has_ital_axis: bool,
    request: QueryAttributes,
) -> (StyleOrder, MatchedStyle) {
    match face_style {
        FaceStyle::Italic => {
            // Static italic face (no upright/oblique range).
            score_italic_capability(request, true)
        }
        FaceStyle::Slanted { angle, italic } => {
            let oblique_score = score_oblique_range(angle, request);
            if italic {
                // Per CSS Fonts 4 §7.2, never activate an `ital` axis to satisfy an
                // `oblique` request; only use `italic` capability for `oblique` if it
                // is NOT driven by an `ital` axis.
                let allow_italic_for_oblique = !has_ital_axis;
                let italic_score = score_italic_capability(request, allow_italic_for_oblique);
                if italic_score.0 < oblique_score.0 {
                    italic_score
                } else {
                    oblique_score
                }
            } else {
                oblique_score
            }
        }
    }
}

/// CSS Fonts 4 §5.2 step 4b for an author `@font-face` rule.
///
/// `None` (`font-style: auto`) matches as `Normal` (`0deg`) during selection;
/// unclamped `ital` / `slnt` axes are resolved later in [`resolve_rule_member`].
fn match_rule_style(
    descriptor: Option<StyleDescriptor>,
    request: QueryAttributes,
) -> (StyleOrder, MatchedStyle) {
    match descriptor {
        None | Some(StyleDescriptor::Normal) => {
            score_oblique_range(DescriptorRange::single(0.0), request)
        }
        Some(StyleDescriptor::Italic) => score_italic_capability(request, true),
        Some(StyleDescriptor::Oblique(range)) => score_oblique_range(range, request),
    }
}

/// Scores an italic capability against `request`.
fn score_italic_capability(
    request: QueryAttributes,
    allow_for_oblique: bool,
) -> (StyleOrder, MatchedStyle) {
    match request.style {
        FontStyle::Italic => (StyleOrder::Exact, MatchedStyle::Italic),
        FontStyle::Normal => (
            StyleOrder::Alternate(0, FloatOrd::new(0.0)),
            MatchedStyle::Italic,
        ),
        FontStyle::Oblique(angle) => {
            let deg = angle.unwrap_or(DEFAULT_OBLIQUE_ANGLE);
            if deg == 0.0 {
                (
                    StyleOrder::Alternate(0, FloatOrd::new(0.0)),
                    MatchedStyle::Italic,
                )
            } else if !allow_for_oblique {
                // Disallowed (variable `ital` axis on an `oblique` request): rank worst so
                // upright / slant always takes precedence.
                (StyleOrder::OppositeItalic, MatchedStyle::Italic)
            } else if deg > 0.0 {
                (
                    StyleOrder::Alternate(0, FloatOrd::new(0.0)),
                    MatchedStyle::Italic,
                )
            } else {
                (StyleOrder::OppositeItalic, MatchedStyle::Italic)
            }
        }
    }
}

/// Scores a clockwise oblique angle range against `request`.
fn score_oblique_range(
    range: DescriptorRange<f32>,
    request: QueryAttributes,
) -> (StyleOrder, MatchedStyle) {
    match request.style {
        FontStyle::Normal => score_normal_against_range(range),
        FontStyle::Oblique(Some(0.0)) => score_normal_against_range(range),
        FontStyle::Italic => {
            let v = range.clamp(OBLIQUE_THRESHOLD);
            if v >= OBLIQUE_THRESHOLD {
                (
                    StyleOrder::Alternate(0, FloatOrd::new(v)),
                    MatchedStyle::Oblique(v),
                )
            } else if v > 0.0 {
                (
                    StyleOrder::Alternate(1, FloatOrd::new(-v)),
                    MatchedStyle::Oblique(v),
                )
            } else if v == 0.0 {
                (StyleOrder::UprightFallback, MatchedStyle::Normal)
            } else {
                (
                    StyleOrder::OppositeOblique(FloatOrd::new(-v)),
                    MatchedStyle::Oblique(v),
                )
            }
        }
        FontStyle::Oblique(angle) => {
            let deg = angle.unwrap_or(DEFAULT_OBLIQUE_ANGLE);
            let sign = if deg < 0.0 { -1.0 } else { 1.0 };
            let target = deg.abs();

            // Mirror range when requesting backslant (deg < 0) so the search always runs in
            // the positive direction.
            let aligned = if sign < 0.0 {
                DescriptorRange::new(-range.max(), -range.min())
            } else {
                range
            };
            let v = aligned.clamp(target);

            if v == target {
                return (StyleOrder::Exact, MatchedStyle::Oblique(deg));
            }
            if v > 0.0 {
                let (phase, val) = if target >= OBLIQUE_THRESHOLD {
                    above_then_below(v, target)
                } else {
                    below_then_above(v, target)
                };
                return (
                    StyleOrder::Preferred(phase, val),
                    MatchedStyle::Oblique(sign * v),
                );
            }
            if v == 0.0 {
                if request.synthesize_oblique {
                    return (
                        StyleOrder::SyntheticOblique,
                        MatchedStyle::SyntheticOblique(deg),
                    );
                }
                return (StyleOrder::UprightFallback, MatchedStyle::Normal);
            }
            // Opposite-sign oblique: closest to 0deg first (`v < 0`, so `-v > 0` minimized).
            (
                StyleOrder::OppositeOblique(FloatOrd::new(-v)),
                MatchedStyle::Oblique(sign * v),
            )
        }
    }
}

fn score_normal_against_range(range: DescriptorRange<f32>) -> (StyleOrder, MatchedStyle) {
    let v = range.clamp(0.0);
    if v == 0.0 {
        (StyleOrder::Exact, MatchedStyle::Normal)
    } else if v > 0.0 {
        (
            StyleOrder::Preferred(0, FloatOrd::new(v)),
            MatchedStyle::Oblique(v),
        )
    } else {
        (
            StyleOrder::OppositeOblique(FloatOrd::new(-v)),
            MatchedStyle::Oblique(v),
        )
    }
}

/// CSS Fonts 4 §7.2 variation resolution for an installed face.
/// Also returns the effective achieved weight for embolden calculation.
fn resolve_installed_variations(
    axes: Axes<'_>,
    matched_width: FontWidth,
    matched_style: MatchedStyle,
    matched_weight: FontWeight,
) -> (MatchedVariations, f32) {
    let width = find_axis(axes, TAG_WDTH).and_then(|axis| {
        let val = matched_width.percentage().clamp(axis.min, axis.max);
        (val != axis.default).then_some(val)
    });

    let (weight, effective_weight) = if let Some(axis) = find_axis(axes, TAG_WGHT) {
        let val = matched_weight.value().clamp(axis.min, axis.max);
        ((val != axis.default).then_some(val), val)
    } else {
        (None, matched_weight.value())
    };

    let style = resolve_style_variation(axes, matched_style);

    (
        MatchedVariations {
            width,
            weight,
            style,
        },
        effective_weight,
    )
}

/// CSS Fonts 4 §7.2 variation resolution for a loaded `@font-face` rule.
///
/// Explicit descriptors clamp the axis to the descriptor range; `None` (`auto`) descriptors
/// pass the requested property value straight through to the font's `fvar` axis range.
/// Also returns the effective achieved weight for embolden calculation.
fn resolve_rule_variations(
    descriptors: FontDescriptors,
    axes: Axes<'_>,
    request: QueryAttributes,
    matched_width: FontWidth,
    matched_style: MatchedStyle,
    matched_weight: FontWeight,
) -> (MatchedVariations, f32) {
    let width = find_axis(axes, TAG_WDTH).and_then(|axis| {
        let desired = if descriptors.width.is_some() {
            matched_width.percentage()
        } else {
            // `font-width: auto` does not clamp the `wdth` variation axis.
            request.width.percentage()
        };
        let val = desired.clamp(axis.min, axis.max);
        (val != axis.default).then_some(val)
    });

    let (weight, effective_weight) = if let Some(axis) = find_axis(axes, TAG_WGHT) {
        let desired = if descriptors.weight.is_some() {
            matched_weight.value()
        } else {
            // `font-weight: auto` does not clamp the `wght` variation axis.
            request.weight.value()
        };
        let val = desired.clamp(axis.min, axis.max);
        ((val != axis.default).then_some(val), val)
    } else {
        (None, matched_weight.value())
    };

    let style = resolve_style_variation(axes, matched_style);

    (
        MatchedVariations {
            width,
            weight,
            style,
        },
        effective_weight,
    )
}

/// Resolves the mutually exclusive `ital` or `slnt` variation setting per CSS Fonts 4 §7.2.
fn resolve_style_variation(axes: Axes<'_>, matched_style: MatchedStyle) -> Option<StyleVariation> {
    match matched_style {
        MatchedStyle::Italic => find_axis(axes, TAG_ITAL).and_then(|axis| {
            let val = 1.0_f32.clamp(axis.min, axis.max);
            (val != axis.default).then_some(StyleVariation::Italic(val))
        }),
        MatchedStyle::Oblique(deg) => find_axis(axes, TAG_SLNT).and_then(|axis| {
            // OpenType `slnt` is counter-clockwise positive; CSS oblique is clockwise positive.
            let val = (-deg).clamp(axis.min, axis.max);
            (val != axis.default).then_some(StyleVariation::Slant(val))
        }),
        MatchedStyle::Normal | MatchedStyle::SyntheticOblique(_) => {
            if let Some(axis) = find_axis(axes, TAG_ITAL) {
                let val = 0.0_f32.clamp(axis.min, axis.max);
                if val != axis.default {
                    return Some(StyleVariation::Italic(val));
                }
            }
            if let Some(axis) = find_axis(axes, TAG_SLNT) {
                let val = 0.0_f32.clamp(axis.min, axis.max);
                if val != axis.default {
                    return Some(StyleVariation::Slant(val));
                }
            }
            None
        }
    }
}
