// Copyright 2021 the Parley Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Text shaping implementation using `harfrust`for shaping
//! and `icu` for text analysis.

use crate::font::{InstanceCache, Query};
use alloc::vec::Vec;
use parley_engine::{Analysis, ClusterCursor, RangedFeature, ShapeOptions, Shaper};
use smallvec::SmallVec;

use super::layout::Layout;
use super::resolve::{ResolveContext, ResolvedStyle, StyleRun};
use super::style::{Brush, FontFeature};
use crate::FloatedBox;
use crate::text_spacing_trim::push_trim_features;
use crate::{FontContext, FontData, Spacing};

use parlance::{FontVariation, Synthesis, Tag};

/// If these font features are passed to the shaper, optional ligatures are not applied.
///
/// Required ligation such as is common in cursive scripts' fonts is still applied.
///
/// Following [CSS Text 3 § 7.2][css-letter-spacing], pass these features if you are going to apply
/// something like `letter-spacing`. Unfortunately, that specification doesn't say which font
/// features specifically should be disabled. Here, we disable the OpenType features for "common",
/// "discretionary" and "historic" ligatures as given by [CSS Fonts 4 § 6.4][css-fonts-ligatures].
///
/// As of writing, this list matches Gecko. Blink additionally disables contextual alternates
/// (`calt`), but that's perhaps not desirable: disabling contextual alternates potentially makes
/// text render wrong.
///
/// [css-letter-spacing]: https://www.w3.org/TR/css-text-3/#letter-spacing-property
/// [css-fonts-ligatures]: https://www.w3.org/TR/css-fonts-4/#font-variant-ligatures-prop
const OPTIONAL_LIGATURES_OFF: [FontFeature; 4] = [
    FontFeature::new(Tag::new(b"liga"), 0),
    FontFeature::new(Tag::new(b"clig"), 0),
    FontFeature::new(Tag::new(b"dlig"), 0),
    FontFeature::new(Tag::new(b"hlig"), 0),
];

/// Push shaping boundaries at shaping-relevant style changes and at floated boxes onto
/// `shaping_splits`.
///
/// These boundaries ensure that our [`FontSelector`] has the opportunity to change shaping options
/// at these exact locations.
pub(crate) fn push_shaping_boundaries<B: Brush>(
    text: &str,
    styles: &[ResolvedStyle<B>],
    style_runs: &[StyleRun],
    floated_boxes: &[FloatedBox],
    shaping_splits: &mut Vec<usize>,
) {
    let mut style_runs = style_runs.iter().filter(|run| !run.range.is_empty());
    if let Some(first) = style_runs.next() {
        let mut item_style = &styles[usize::from(first.style_index)];
        for style_run in style_runs {
            let style = &styles[usize::from(style_run.style_index)];
            // TODO: we probably shouldn't itemize on word and letter spacing: we should just ensure
            // we don't ligate if they're non-zero.
            if style.font_size != item_style.font_size
                || style.locale != item_style.locale
                || style.font_variations != item_style.font_variations
                || style.font_features != item_style.font_features
                || style.letter_spacing != item_style.letter_spacing
                || style.word_spacing != item_style.word_spacing
            {
                shaping_splits.push(style_run.range.start);
                item_style = style;
            }
        }
    }
    // A floated box that is not at a character boundary gets no shaping boundary.
    let floated_boxes = floated_boxes.iter().map(|floated_box| floated_box.index);
    shaping_splits.extend(floated_boxes.filter(|&index| text.is_char_boundary(index)));
}

pub(crate) fn shape_text<'a, B: Brush>(
    rcx: &'a ResolveContext,
    fcx: &'a FontContext,
    styles: &'a [ResolvedStyle<B>],
    shaping_splits: &[usize],
    analysis: &Analysis,
    char_style_indices: &[u16],
    scx: &mut Shaper,
    instances: &mut InstanceCache,
    text: &str,
    layout: &mut Layout<B>,
    features_scratch: &mut Vec<RangedFeature>,
) {
    let scale = layout.data.scale;

    // Do nothing if there is no text or styles (there should always be a default style)
    if text.is_empty() || styles.is_empty() {
        return;
    }

    let mut run_meta = SmallVec::new();
    {
        let font_selector = FontSelector {
            fonts: &mut layout.data.fonts,
            run_meta: &mut run_meta,
            instances,
            fcx,
            rcx,
            styles,
            char_style_indices,
            analysis,
            features_scratch,
            scale,
            variations: SmallVec::new(),
            active_font: None,
            pending: None,
        };
        scx.shape_text(
            text,
            analysis,
            char_style_indices,
            shaping_splits,
            font_selector,
            false,
            &mut layout.data.shaped_text,
        );
    }

    for shaped_run_idx in 0..layout.data.shaped_text.runs().len() {
        let shaped_run = &layout.data.shaped_text.runs()[shaped_run_idx];
        let (font_index, synthesis) = run_meta[shaped_run.user_data as usize];
        let run_style_index = char_style_indices[shaped_run.range.char_range.start];
        let run_style = &styles[usize::from(run_style_index)];

        layout.data.process_shaped_run(
            shaped_run_idx,
            font_index,
            synthesis,
            run_style,
            Spacing::new(
                run_style.word_spacing,
                run_style.letter_spacing,
                shaped_run.script,
            ),
            char_style_indices,
        );
    }
}

struct FontSelector<'a, 's, B: Brush> {
    fonts: &'s mut Vec<FontData>,
    run_meta: &'s mut SmallVec<[(usize, Synthesis); 4]>,
    instances: &'s mut InstanceCache,
    fcx: &'a FontContext,
    rcx: &'a ResolveContext,
    styles: &'a [ResolvedStyle<B>],
    char_style_indices: &'a [u16],
    analysis: &'a Analysis,
    features_scratch: &'a mut Vec<RangedFeature>,
    variations: SmallVec<[FontVariation; 4]>,
    active_font: Option<parley_engine::Font>,
    scale: f32,
    // The first cluster of the next run has already been tested.
    pending: Option<crate::font::Selection<'a>>,
}

impl<B: Brush> parley_engine::FontSelector for FontSelector<'_, '_, B> {
    fn select_font(
        &mut self,
        segment: &parley_engine::itemize::Segment,
        clusters: &mut ClusterCursor<'_>,
    ) -> Option<ShapeOptions<'_>> {
        let first = clusters.peek()?;
        let mut index = first.style_index();
        let style = &self.styles[usize::from(index)];
        let mut query = Query::new(self.fcx, self.rcx, style);
        let selected = self
            .pending
            .take()
            .or_else(|| query.select(first, segment.script))?;
        clusters.advance();
        while let Some(cluster) = clusters.peek() {
            if index != cluster.style_index() {
                index = cluster.style_index();
                query = Query::new(self.fcx, self.rcx, &self.styles[usize::from(index)]);
            }
            // Revisit higher-priority candidates, even if the current face
            // would cover this cluster too.
            let Some(next) = query.select(cluster, segment.script) else {
                break;
            };
            if !selected.same_run(&next) {
                self.pending = Some(next);
                break;
            }
            clusters.advance();
        }
        let run = clusters.consumed();
        let style_features = self.rcx.features(style.font_features).unwrap_or(&[]);

        let whole_run = (0..(run.char_range.end - run.char_range.start) as u32).into();
        self.features_scratch.clear();
        self.features_scratch
            .extend(selected.features().iter().map(|&feature| RangedFeature {
                feature,
                range: whole_run,
            }));
        // Merge font features with letter-spacing ligature suppression.
        if style.letter_spacing != 0. && !segment.script.is_cursive() {
            self.features_scratch
                .extend(OPTIONAL_LIGATURES_OFF.iter().map(|&feature| RangedFeature {
                    feature,
                    range: whole_run,
                }));
        }
        push_trim_features(
            run.char_range,
            segment.bidi_level,
            self.analysis,
            self.styles,
            self.char_style_indices,
            self.features_scratch,
        );
        // User-provided features override those we apply above.
        self.features_scratch
            .extend(style_features.iter().map(|&feature| RangedFeature {
                feature,
                range: whole_run,
            }));

        selected.variations(
            self.rcx
                .variations(style.font_variations)
                .unwrap_or_default(),
            &mut self.variations,
        );
        let font_index = self
            .fonts
            .iter()
            .position(|f| {
                f.data.id() == selected.resource.blob_id() && f.index == selected.resource.index()
            })
            .unwrap_or_else(|| {
                let index = self.fonts.len();
                self.fonts.push(selected.resource.data());
                index
            });
        let meta = (font_index, selected.synthesis());
        let user_data = self
            .run_meta
            .iter()
            .position(|&m| m == meta)
            .unwrap_or_else(|| {
                let index = self.run_meta.len();
                self.run_meta.push(meta);
                index
            }) as u32;
        let font = if self.variations.is_empty() {
            self.active_font.insert(selected.resource.model().clone())
        } else {
            self.instances
                .resolve_varied(selected.resource.model(), &self.variations)
        };
        Some(ShapeOptions {
            font,
            user_data,
            language: style.locale,
            font_size: style.font_size,
            // TODO: Keep the logical font size in `ResolvedStyle` instead of
            // dividing the scale back out.
            point_size: style.font_size / self.scale,
            features: self.features_scratch.as_slice(),
        })
    }
}
