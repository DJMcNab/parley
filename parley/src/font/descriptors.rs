// Copyright 2026 the Parley Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Pure `no_std` font descriptor, request, and match result types for CSS Fonts 4.

use alloc::{sync::Arc, vec::Vec};
use core::ops::RangeInclusive;
use parlance::{FontStyle, FontWeight, FontWidth};

/// CSS Fonts 4 default oblique angle in degrees (`14deg`).
pub(super) const DEFAULT_OBLIQUE_ANGLE: f32 = 14.0;

/// Inclusive descriptor range; normalizes `(a, b)` on construction so `min <= max`.
///
/// `From<T>` yields a single-point range `[v, v]`.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct DescriptorRange<T> {
    min: T,
    max: T,
}

impl<T: Copy> DescriptorRange<T> {
    /// Creates a single-point range `[value, value]`.
    #[inline]
    pub const fn single(value: T) -> Self {
        Self {
            min: value,
            max: value,
        }
    }

    /// Returns the inclusive lower bound.
    #[inline]
    pub const fn min(self) -> T {
        self.min
    }

    /// Returns the inclusive upper bound.
    #[inline]
    pub const fn max(self) -> T {
        self.max
    }
}

impl<T: Copy + PartialOrd> DescriptorRange<T> {
    /// Creates a normalized inclusive range `[min(a, b), max(a, b)]`.
    #[inline]
    pub fn new(a: T, b: T) -> Self {
        if a <= b {
            Self { min: a, max: b }
        } else {
            Self { min: b, max: a }
        }
    }

    /// Returns `true` if `value` lies within `[min, max]` inclusive.
    #[inline]
    pub fn contains(self, value: T) -> bool {
        value >= self.min && value <= self.max
    }

    /// Clamps `value` to `[min, max]`.
    #[inline]
    pub fn clamp(self, value: T) -> T {
        if value < self.min {
            self.min
        } else if value > self.max {
            self.max
        } else {
            value
        }
    }
}

impl<T: Copy> From<T> for DescriptorRange<T> {
    #[inline]
    fn from(value: T) -> Self {
        Self::single(value)
    }
}

/// Request attributes for a style run (uses `parlance` scalar types directly).
#[derive(Copy, Clone, Debug, PartialEq)]
pub(super) struct QueryAttributes {
    /// Requested font width (`font-width` / `font-stretch`).
    pub width: FontWidth,
    /// Requested font style (`font-style`).
    pub style: FontStyle,
    /// Requested font weight (`font-weight`).
    pub weight: FontWeight,
    /// Mirrors CSS `font-synthesis-style` (`auto` / `oblique-only` vs `none`).
    ///
    /// Must be an input to matching because it changes which face wins when
    /// requesting `oblique` on a family with `[Regular, Italic]`.
    pub synthesize_oblique: bool,
}

impl Default for QueryAttributes {
    #[inline]
    fn default() -> Self {
        Self {
            width: FontWidth::NORMAL,
            style: FontStyle::Normal,
            weight: FontWeight::NORMAL,
            synthesize_oblique: true,
        }
    }
}

/// CSS `@font-face` `font-style` descriptor: `normal | italic | oblique <angle>{0,2}`
/// (wrapped in `Option` inside [`FontDescriptors`] for `auto`).
///
/// CSS Fonts 4 draft `left` / `right` keywords and fractional `ital` axis matching are
/// intentionally deferred.
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum StyleDescriptor {
    /// Upright (`normal`).
    Normal,
    /// Italic (`italic`).
    Italic,
    /// Inclusive clockwise oblique angle range in degrees.
    Oblique(DescriptorRange<f32>),
}

impl StyleDescriptor {
    /// Creates a single-angle oblique descriptor.
    #[inline]
    pub const fn oblique(angle: f32) -> Self {
        Self::Oblique(DescriptorRange::single(angle))
    }

    /// Creates a normalized oblique angle range descriptor.
    #[inline]
    pub fn oblique_range(a: f32, b: f32) -> Self {
        Self::Oblique(DescriptorRange::new(a, b))
    }
}

impl From<FontStyle> for StyleDescriptor {
    #[inline]
    fn from(style: FontStyle) -> Self {
        match style {
            FontStyle::Normal => Self::Normal,
            FontStyle::Italic => Self::Italic,
            FontStyle::Oblique(angle) => Self::oblique(angle.unwrap_or(DEFAULT_OBLIQUE_ANGLE)),
        }
    }
}

/// `@font-face` descriptors. `None` means CSS `auto`:
/// match as normal (`100%` / `normal` / `400`), but do not clamp the corresponding
/// variation axis when resolving CSS Fonts 4 §7.2 variation values.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct FontDescriptors {
    /// `font-width` / `font-stretch` descriptor range, or `None` for `auto`.
    pub width: Option<DescriptorRange<FontWidth>>,
    /// `font-style` descriptor, or `None` for `auto`.
    pub style: Option<StyleDescriptor>,
    /// `font-weight` descriptor range, or `None` for `auto`.
    pub weight: Option<DescriptorRange<FontWeight>>,
}

/// Style capabilities of an actual font face (from OS/2, head, post, and `fvar`).
///
/// Only two variants so neither-italic-nor-oblique is unrepresentable.
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum FaceStyle {
    /// Static italic only (no upright or oblique angles).
    Italic,
    /// Upright (`0.0..=0.0`) and/or clockwise oblique angle range in degrees,
    /// optionally also supporting italic (e.g. a variable font with an `ital` axis).
    Slanted {
        /// Inclusive clockwise slant angle range in degrees.
        angle: DescriptorRange<f32>,
        /// Whether this face also supports true italic (e.g. via an `ital` axis).
        italic: bool,
    },
}

/// Intrinsic matching capabilities of an installed face, available without opening font bytes.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct InstalledDescriptors {
    /// Intrinsic width range (from `wdth` axis or OS/2 width class).
    pub width: DescriptorRange<FontWidth>,
    /// Intrinsic style capabilities (from `slnt`/`ital` axes or OS/2/head/post).
    pub style: FaceStyle,
    /// Intrinsic weight range (from `wght` axis or OS/2/head weight class).
    pub weight: DescriptorRange<FontWeight>,
    /// Whether this face has a variable `ital` axis (which CSS §7.2 forbids
    /// activating for an `oblique` request).
    pub has_ital_axis: bool,
}

/// An axis of variation for a variable font.
#[derive(Copy, Clone, Debug, PartialEq)]
pub(super) struct AxisInfo {
    /// Inclusive minimum value of the axis in user-space coordinates.
    pub min: f32,
    /// Inclusive maximum value of the axis in user-space coordinates.
    pub max: f32,
    /// Default value of the axis in user-space coordinates.
    pub default: f32,
}

/// Style resolved by CSS Fonts 4 §5.2 matching.
#[derive(Copy, Clone, Debug, PartialEq)]
pub(super) enum MatchedStyle {
    /// Upright (`0deg`). Also returned when an `italic` request fell back to an upright
    /// face so the caller can distinguish `font-synthesis-style: auto` vs `oblique-only`.
    Normal,
    /// True italic face (or variable `ital` axis).
    Italic,
    /// Native oblique angle in clockwise degrees (static oblique or variable `slnt` axis).
    Oblique(f32),
    /// Upright face selected to be synthetically obliqued at the given clockwise angle in degrees.
    SyntheticOblique(f32),
}

/// Mutually exclusive CSS Fonts 4 §7.2 style variation setting (`ital` or `slnt`, never both).
#[derive(Copy, Clone, Debug, PartialEq)]
pub(super) enum StyleVariation {
    /// OpenType `ital` axis value (`0.0` or `1.0`).
    Italic(f32),
    /// OpenType `slnt` axis value (negative = clockwise, opposite sign of CSS oblique).
    Slant(f32),
}

/// CSS Fonts 4 §7.2 variation settings implied by matching.
///
/// Encodes the CSS §7.2 rule that `font-style` never sets both `ital` and `slnt`.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub(super) struct MatchedVariations {
    /// OpenType `wdth` axis value (percentage), if differing from the axis default.
    pub width: Option<f32>,
    /// OpenType `wght` axis value, if differing from the axis default.
    pub weight: Option<f32>,
    /// OpenType `ital` or `slnt` axis value, if differing from the axis default.
    pub style: Option<StyleVariation>,
}

/// A set of Unicode codepoints, used for `@font-face` `unicode-range`.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct UnicodeRangeSet {
    ranges: Arc<[(u32, u32)]>,
    /// The first and last codepoint of [`Self::ranges`] to reject codepoints quickly.
    /// `1` and `0` if empty.
    min: u32,
    max: u32,
}

impl UnicodeRangeSet {
    /// Creates a set of codepoints in the given ranges.
    ///
    /// Ranges may overlap, be adjacent, or be in any order.
    pub fn new(ranges: impl IntoIterator<Item = RangeInclusive<u32>>) -> Self {
        let mut ranges: Vec<_> = ranges
            .into_iter()
            .filter(|r| !r.is_empty())
            .map(|r| (*r.start(), *r.end()))
            .collect();
        ranges.sort_unstable();
        ranges.dedup_by(|&mut (start, end), (_, prev_end)| {
            let merge = start <= prev_end.saturating_add(1);
            if merge {
                *prev_end = (*prev_end).max(end);
            }
            merge
        });
        let min = ranges.first().map_or(1, |r| r.0);
        let max = ranges.last().map_or(0, |r| r.1);
        Self {
            ranges: ranges.into(),
            min,
            max,
        }
    }

    /// Returns `true` if the set contains the given codepoint.
    #[inline]
    pub fn contains(&self, codepoint: impl Into<u32>) -> bool {
        let c = codepoint.into();
        if c < self.min || c > self.max {
            return false;
        }
        let i = self.ranges.partition_point(|&(_, end)| end < c);
        self.ranges.get(i).is_some_and(|&(start, _)| start <= c)
    }
}

/// Facts produced by CSS Fonts 4 §5.2 matching + §7.2 axis resolution (only for loaded faces).
#[derive(Copy, Clone, Debug, PartialEq)]
pub(super) struct MatchedAttributes {
    /// Clamped width value selected by matching.
    pub width: FontWidth,
    /// Clamped weight value selected by matching.
    pub weight: FontWeight,
    /// Resolved style (`Normal`, `Italic`, `Oblique`, or `SyntheticOblique`).
    pub style: MatchedStyle,
    /// CSS §7.2 variation settings, respecting `auto` descriptors and `fvar` defaults.
    pub variations: MatchedVariations,
    /// Whether faux bold should be synthesized because the effective weight falls short.
    pub embolden: bool,
}
