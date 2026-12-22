// Copyright 2026 the Parley Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Shaping of text.

use alloc::vec::Vec;
use core::range::Range;
use harfrust::ShapeOptions as HarfShapeOptions;
use parlance::{FontFeature, Language};
use read_fonts::model::Font;

use crate::{
    Analysis, CharInfo, ShapedText,
    itemize::{Segment, TextRange},
    lru_cache::LruStore,
    shape::{CharCluster, cache},
};

/// A [`FontFeature`] applied to a range of characters within a run.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RangedFeature {
    /// The OpenType font feature setting.
    pub feature: FontFeature,
    /// The range of character indices (unicode scalar values) within the font run
    /// to which [`Self::feature`] applies.
    ///
    /// Must be non-empty and within the run (`start < end && end <= len`).
    pub range: Range<u32>,
}

impl RangedFeature {
    fn to_harfrust(self, run_len: u32) -> harfrust::Feature {
        assert!(
            self.range.start < self.range.end && self.range.end <= run_len,
            "feature range {:?} is invalid for run of length {run_len}",
            self.range,
        );
        // If a feature spans the entire run, we convert them into a HarfRust feature with global
        // range. That uses slightly faster code paths in HarfRust.
        let end = if self.range.start == 0 && self.range.end == run_len {
            harfrust::Feature::GLOBAL_END
        } else {
            self.range.end
        };
        harfrust::Feature {
            tag: harfrust::Tag::new(&self.feature.tag.to_bytes()),
            value: u32::from(self.feature.value),
            start: self.range.start,
            end,
        }
    }
}

/// Shaping options for one font run, returned by [`FontSelector::select_font`].
///
/// Put a shaping boundary wherever these options change independently of segment or font
/// boundaries, see [`Shaper::shape_text`].
pub struct ShapeOptions<'a> {
    /// The selected font (already at the desired variation location) for this prefix.
    pub font: &'a Font,
    /// Caller-defined metadata copied onto the resulting [`ShapedRun`][crate::ShapedRun].
    pub user_data: u32,
    /// The font size to shape the run with.
    ///
    /// This is a number of device/physical points, i.e. the logical font size
    /// multiplied by any active scale factor.
    pub font_size: f32,
    /// The logical font size in points (CSS pixels), i.e. ignoring any scale factor.
    ///
    /// Used by size-dependent shaping, such as the AAT `trak` table's tracking.
    pub point_size: f32,
    /// The language to shape the run with.
    pub language: Option<Language>,
    /// The font features to shape the run with.
    ///
    /// If there are overlapping font features with duplicate [tags][`FontFeature::tag`], later
    /// values override earlier values.
    pub features: &'a [RangedFeature],
}

impl core::fmt::Debug for ShapeOptions<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("ShapeOptions")
            .field("coords", &self.font.normalized_coords())
            .field("user_data", &self.user_data)
            .field("font_size", &self.font_size)
            .field("point_size", &self.point_size)
            .field("language", &self.language)
            .field("features", &self.features)
            .finish_non_exhaustive()
    }
}

/// Reusable scratch to shape text using [`Self::shape_text`].
pub struct Shaper {
    shape_plan_cache: LruStore<(Font, harfrust::ShapePlan)>,
    buffer: harfrust::Buffer,
    features: Vec<harfrust::Feature>,
    char_cluster: CharCluster,
}

impl Default for Shaper {
    fn default() -> Self {
        const MAX_ENTRIES: usize = 16;
        Self {
            shape_plan_cache: LruStore::new(MAX_ENTRIES),
            buffer: harfrust::Buffer::new(),
            features: Vec::new(),
            char_cluster: CharCluster::default(),
        }
    }
}

impl core::fmt::Debug for Shaper {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Shaper").finish_non_exhaustive()
    }
}

impl Shaper {

    /// Shape text into glyphs, overwriting `shaped_text`.
    ///
    /// The `text` passed in must be the same as used for producing `analysis`.
    ///
    /// Shaping first partitions the text into [`Segment`]s, which are slices with a constant bidi
    /// level and script. You can also provide `shaping_boundaries` at which segments end. These are
    /// byte indices in `text`, and should be used to split when shaping-relevant styles and
    /// properties change (e.g. font size and language). They must be in strictly ascending order
    /// and on character boundaries of `text`. See also
    /// [`AnalysisOptions::grapheme_segmentation_resets`](crate::AnalysisOptions::grapheme_segmentation_resets).
    ///
    /// Each segment is then further split into 'font runs', which are maximal slices of the segment
    /// with a given font, resolved using [`FontSelector::select_font`].
    /// Each selected prefix is shaped with its returned options, producing one
    /// [`ShapedRun`][crate::ShapedRun].
    ///
    /// `char_style_indices` holds per-character style indices; these are copied onto
    /// [`Character`][super::Character`] and [`ShapedCluster`][super::ShapedCluster]. A shaped
    /// cluster's style index is that of its logically first constituent character.
    ///
    /// # Reshaping
    ///
    /// If `produce_safe_to_concat_flags` is `true`, shaping records which shaped clusters are [safe
    /// to concatenate before](super::ShapedCluster::is_safe_to_concat_before), and
    /// [`ShapedText::has_safe_to_concat_flags`] will be `true`. These flags can be used to perform
    /// bounded reshapes with the result remaining fully correct, but producing them increases
    /// shaping time under some fonts. Note that a font examining a neighboring character clears the
    /// flag, even if the resulting glyph or kerning was unaffected. For fonts like Roboto, that can
    /// result in entire lines needing reshaping. Reshaping from the nearest
    /// [`ShapedCluster::is_safe_to_break_before`](super::ShapedCluster::is_safe_to_break_before)
    /// cluster can be much cheaper, and almost always gives the same result.
    ///
    /// # Panics
    ///
    /// Panics under the conditions documented on the methods of [`FontSelector`].
    pub fn shape_text(
        &mut self,
        text: &str,
        analysis: &Analysis,
        // TODO: rename to something like `user_data` (s.t. we don't assume it's a style per se).
        char_style_indices: &[u16],
        shaping_boundaries: &[usize],
        mut select_font: impl FontSelector,
        produce_safe_to_concat_flags: bool,
        shaped_text: &mut ShapedText,
    ) {
        shaped_text.clear();
        shaped_text.has_safe_to_concat_flags = produce_safe_to_concat_flags;
        shaped_text.reserve(text.len());

        let char_count = analysis.char_info().len();
        debug_assert_eq!(
            char_style_indices.len(),
            char_count,
            "The number of character style indices must be equal to the character count"
        );

        let mut itemizer = analysis.itemize(text, shaping_boundaries);
        while let Some(segment) = itemizer.next() {
            if shape_segment(
                self,
                text,
                &segment,
                &mut select_font,
                analysis.char_info(),
                char_style_indices,
                shaped_text,
            )
            .is_err()
            {
                // Abort on error. This happens iff `FontSelector::select_font` failed to return a
                // font. By aborting we ensure `ShapedText` covers the source text contiguously (as
                // we need a font to construct `ShapedRun`).
                return;
            };
        }
        debug_assert_eq!(
            shaped_text.characters().len(),
            char_count,
            "All characters must have been processed"
        );
    }
}

/// Shape one segment.
///
/// Returns `Err(())` if shaping should be aborted, which happens iff [`FontSelector::select_font`]
/// returned `None`.
fn shape_segment<S: FontSelector>(
    scx: &mut Shaper,
    text: &str,
    segment: &Segment,
    select_font: &mut S,
    char_info: &[CharInfo],
    char_style_indices: &[u16],
    shaped_text: &mut ShapedText,
) -> Result<(), ()> {
    let text_range = segment.range.byte_range;
    let char_range = segment.range.char_range;

    let mut cursor = ClusterCursor {
        text,
        char_info,
        char_style_indices,
        cluster: &mut scx.char_cluster,
        run: TextRange {
            byte_range: (text_range.start..text_range.start).into(),
            char_range: (char_range.start..char_range.start).into(),
        },
        end: char_range.end,
        next_byte: text_range.start,
        next_char: char_range.start,
    };

    // Shaping inputs that are constant over the segment.
    let direction = if segment.bidi_level.is_rtl() {
        harfrust::Direction::RightToLeft
    } else {
        harfrust::Direction::LeftToRight
    };
    let hb_script = script_to_harfrust(segment.script);

    while cursor.run.char_range.end < cursor.end {
        cursor.run.byte_range.start = cursor.run.byte_range.end;
        cursor.run.char_range.start = cursor.run.char_range.end;
        let options = select_font.select_font(segment, &mut cursor).ok_or(())?;
        let range = cursor.consumed();
        assert!(
            !range.char_range.is_empty(),
            "font selector must consume a non-empty prefix"
        );
        let instance = options.font;
        let language = language_to_harfrust(options.language.as_ref());
        let run_len = (range.char_range.end - range.char_range.start) as u32;
        scx.features.clear();
        scx.features
            .extend(options.features.iter().map(|f| f.to_harfrust(run_len)));

        let plan_key = harfrust::ShapePlanKey::new(instance, Some(hb_script), direction)
            .language(language.as_ref())
            .features(&scx.features);
        let (_, shaper_plan) = scx
            .shape_plan_cache
            // ShapePlanKey does not check that the right face is used.
            .entry(|(cached_face, plan)| {
                cache::same_face(instance, cached_face) && plan_key.matches(plan)
            })
            .or_insert_with(|| {
                let plan = harfrust::ShapePlan::new(
                    instance,
                    direction,
                    Some(hb_script),
                    language.as_ref(),
                    &scx.features,
                );
                (instance.clone(), plan)
            });

        // Prepare harfrust buffer
        let buffer = &mut scx.buffer;
        buffer.clear();
        buffer.set_cluster_level(harfrust::ClusterLevel::MonotoneCharacters);
        buffer.set_flags(if shaped_text.has_safe_to_concat_flags {
            harfrust::BufferFlags::PRODUCE_UNSAFE_TO_CONCAT
        } else {
            harfrust::BufferFlags::empty()
        });

        // Use the entire run text including newlines.
        let run_text = &text[range.byte_range];
        buffer.reserve(run_text.len());
        for (i, ch) in run_text.chars().enumerate() {
            // Ensure that each cluster's index matches the index into `infos`. This is required
            // for efficient cluster lookup within `data.rs`.
            //
            // In other words, instead of using `buffer.push_str`, which iterates `run_text`
            // with `char_indices`, push each char individually via `.chars` with a cluster index
            // that matches its `infos` counterpart. This allows us to lookup `infos` via cluster
            // index in `data.rs`.
            buffer.push(ch.into(), i as u32);
        }

        buffer.set_pre_context(&text[..range.byte_range.start]);
        buffer.set_post_context(&text[range.byte_range.end..]);
        buffer.set_direction(direction);
        buffer.set_script(Some(hb_script));
        buffer.set_language(language);

        harfrust::shape(
            &harfrust::ShaperFont::new(instance),
            buffer,
            HarfShapeOptions::new()
                .plan(Some(shaper_plan))
                .features(&scx.features)
                .point_size(Some(options.point_size)),
        )
        .expect("buffer direction and script match the shape plan");

        shaped_text.push_run(
            text,
            range,
            segment,
            &options,
            char_info,
            char_style_indices,
            buffer,
            &scx.features,
        );
    }
    Ok(())
}

pub(crate) fn language_to_harfrust(language: Option<&Language>) -> Option<harfrust::Language> {
    language.and_then(|lang| lang.as_str().parse::<harfrust::Language>().ok())
}

pub(crate) fn script_to_harfrust(script: parlance::Script) -> harfrust::Script {
    harfrust::Script::from_iso15924_tag(harfrust::Tag::new(&script.to_bytes()))
        .unwrap_or(harfrust::Script::UNKNOWN)
}

/// A segment prefix under consideration. Lookahead stays available to the next
/// selection, even when the current run ends before the peeked cluster.
#[derive(Debug)]
pub struct ClusterCursor<'a> {
    text: &'a str,
    char_info: &'a [CharInfo],
    char_style_indices: &'a [u16],
    cluster: &'a mut CharCluster,
    run: TextRange,
    end: usize,
    next_byte: usize,
    next_char: usize,
}

impl ClusterCursor<'_> {
    /// Peek at the next cluster. Inline objects must form their own runs.
    pub fn peek(&mut self) -> Option<&mut CharCluster> {
        let start = self.run.char_range.end;
        if start == self.end
            || (start != self.run.char_range.start
                && (self.char_info[start].is_inline_object()
                    || self.char_info[start - 1].is_inline_object()))
        {
            return None;
        }
        if start == self.next_char {
            self.next_char += 1;
            while self.next_char < self.end && !self.char_info[self.next_char].is_grapheme_start() {
                self.next_char += 1;
            }
            let chars = self.text[self.next_byte..]
                .chars()
                .zip(start..self.next_char)
                .map(|(ch, i)| (ch, self.char_info[i], self.char_style_indices[i]));
            self.cluster.fill(chars, &mut self.next_byte);
        }
        Some(self.cluster)
    }

    /// Consume a cluster, returning false at a mandatory boundary.
    pub fn advance(&mut self) -> bool {
        if self.peek().is_none() {
            return false;
        }
        self.run.char_range.end = self.next_char;
        self.run.byte_range.end = self.next_byte;
        true
    }

    /// The complete prefix consumed by this call to the selector.
    pub fn consumed(&self) -> TextRange {
        self.run
    }
}

/// Resolve each successive font run for [`Shaper::shape_text`].
pub trait FontSelector {
    /// Consume a nonempty prefix of the remaining clusters and return its options.
    /// Return `None` to abort shaping, leaving a contiguous partial result.
    /// Feature ranges are relative to the consumed prefix.
    ///
    /// # Panics
    /// The shaper panics if options are returned without consuming any clusters,
    /// or if a feature range is empty or outside the prefix.
    fn select_font(
        &mut self,
        segment: &Segment,
        clusters: &mut ClusterCursor<'_>,
    ) -> Option<ShapeOptions<'_>>;
}
