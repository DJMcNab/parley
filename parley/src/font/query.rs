// Copyright 2026 the Parley Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! A lazy family cascade shared by first-available metrics and cluster selection.

use alloc::vec::Vec;
use core::sync::atomic::Ordering;
use parlance::{
    FontFeature, FontStyle, FontVariation, GenericFamily, Language, Script, Synthesis, Tag,
};
use parley_engine::shape::{CharCluster, Coverage};
use smallvec::SmallVec;

use super::{
    FaceId, Family, FontContext, FontFace, FontResource, InstanceCache, Rule, Source,
    descriptors::*,
    matching,
    system::{SystemFace, SystemFaceId, SystemFamily},
};
use crate::{
    resolve::{ResolveContext, Resolved, ResolvedStyle},
    style::Brush,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SourceId {
    Rule(FaceId),
    System(SystemFaceId),
}

#[derive(Clone)]
pub(crate) struct Selection<'a> {
    source: SourceId,
    pub(crate) resource: FontResource,
    face: Option<&'a FontFace>,
    matched: MatchedAttributes,
    request: QueryAttributes,
}

impl<'a> Selection<'a> {
    pub(crate) fn same_run(&self, other: &Self) -> bool {
        // Preserve rule boundaries even if two rules refer to the same data.
        // Only compare effective inputs on transitions between requests.
        self.source == other.source
            && (self.request == other.request
                || (self.matched == other.matched && self.synthesis() == other.synthesis()))
    }

    fn includes(&self, ch: char) -> bool {
        self.face.is_none_or(|face| face.includes(ch))
    }

    pub(crate) fn features(&self) -> &'a [FontFeature] {
        self.face.map_or(&[], |f| f.features.as_slice())
    }

    pub(crate) fn synthesis(&self) -> Synthesis {
        let mut s = Synthesis::default();
        if self.matched.embolden {
            s = s.with_embolden(true);
        }
        match self.matched.style {
            MatchedStyle::SyntheticOblique(angle) => s.with_skew(angle as i8),
            MatchedStyle::Normal if self.request.style == FontStyle::Italic => s.with_skew(14),
            _ => s,
        }
    }

    pub(crate) fn variations(
        &self,
        properties: &[FontVariation],
        out: &mut SmallVec<[FontVariation; 4]>,
    ) {
        out.clear();
        let vars = self.matched.variations;
        if let Some(v) = vars.width {
            out.push(FontVariation::new(Tag::new(b"wdth"), v));
        }
        if let Some(v) = vars.weight {
            out.push(FontVariation::new(Tag::new(b"wght"), v));
        }
        match vars.style {
            Some(StyleVariation::Slant(angle)) => {
                out.push(FontVariation::new(Tag::new(b"slnt"), angle));
            }
            Some(StyleVariation::Italic(value)) => {
                out.push(FontVariation::new(Tag::new(b"ital"), value));
            }
            None => {}
        }
        if let Some(face) = self.face {
            out.extend_from_slice(&face.variations);
        }
        out.extend_from_slice(properties);
    }
}

// A cascade can grow while testing a cluster. Keep the winner's position
// until the search finishes, then borrow it from the query.
enum Pick {
    Candidate(usize),
    Emoji(usize),
    Fallback(usize),
    Text,
}

enum Candidate<'a> {
    Loaded(Selection<'a>),
    Generic(Selection<'a>),
    Deferred(&'a Rule),
}

impl Candidate<'_> {
    fn request(rule: &Rule) {
        // No publication of other data: workers only set this bit. Draining
        // requires exclusive access after the parallel layout pass.
        if let Source::Unloaded(flag) = &rule.source {
            flag.store(true, Ordering::Relaxed);
        }
    }
}

/// Lazily memoized sequence of system fallback families, opening at most one face per reached family.
#[derive(Default)]
struct SystemCascade<'a> {
    /// Whether [`Self::families`] was populated.
    populated: bool,
    families: Vec<SystemFamily>,
    resolved: Vec<Selection<'a>>,
    next_family: usize,
}

impl<'a> SystemCascade<'a> {
    fn clear(&mut self) {
        self.populated = false;
        self.families.clear();
        self.resolved.clear();
        self.next_family = 0;
    }

    fn get(
        &mut self,
        index: usize,
        fonts: &'a FontContext,
        request: QueryAttributes,
        face_scratch: &mut Vec<SystemFace>,
        instances: &mut InstanceCache,
        populate: impl FnOnce(&mut Vec<SystemFamily>),
    ) -> Option<&Selection<'a>> {
        if !self.populated {
            populate(&mut self.families);
            self.populated = true;
        }
        while self.resolved.len() <= index {
            let &id = self.families.get(self.next_family)?;
            self.next_family += 1;
            if let Some(selection) =
                resolve_installed_family(fonts, request, id, face_scratch, instances)
            {
                self.resolved.push(selection);
            }
        }
        Some(&self.resolved[index])
    }
}

fn resolve_installed_family<'a>(
    fonts: &'a FontContext,
    request: QueryAttributes,
    family: SystemFamily,
    face_scratch: &mut Vec<SystemFace>,
    instances: &mut InstanceCache,
) -> Option<Selection<'a>> {
    face_scratch.clear();
    fonts.system.faces(family, face_scratch);
    while !face_scratch.is_empty() {
        let (best_idx, (_, matched)) = face_scratch
            .iter()
            .enumerate()
            .map(|(i, face)| (i, matching::installed_key(face.descriptors, request)))
            .min_by(|a, b| a.1.0.cmp(&b.1.0))?;
        let face = face_scratch.swap_remove(best_idx);
        if let Some(data) = fonts.system.open(face.id)
            && let Some(resource) = instances.open(&data)
        {
            let matched = matching::resolve_installed(matched, resource.model().axes(), request);
            return Some(Selection {
                source: SourceId::System(face.id),
                resource,
                matched,
                request,
                face: None,
            });
        }
    }
    None
}

/// The lazily resolved font cascade for the current style.
///
/// Use one query for a whole layout: resolving the cascade is expensive relative to testing a
/// cluster against it, and shaped runs are often only a few characters long.
pub(crate) struct Query<'a> {
    fonts: &'a FontContext,
    rcx: &'a ResolveContext,
    family_stack: Resolved<Family>,
    families: &'a [Family],
    request: QueryAttributes,
    language: Option<Language>,
    // Only the part of the cascade that was actually visited.
    candidates: Vec<Candidate<'a>>,
    next_family: usize,
    pending_generic: Vec<SystemFamily>,
    next_generic: usize,
    emoji: SystemCascade<'a>,
    fallback: SystemCascade<'a>,
    /// The script [`Self::fallback`] is for.
    fallback_script: Option<Script>,
    text_fallback: Option<Selection<'a>>,
    face_scratch: Vec<SystemFace>,
}

impl<'a> Query<'a> {
    /// Creates a query without any families. Call [`Self::set_style`] before selecting fonts.
    pub(crate) fn new(fonts: &'a FontContext, rcx: &'a ResolveContext) -> Self {
        Self {
            fonts,
            rcx,
            family_stack: Resolved::default(),
            families: &[],
            request: QueryAttributes::default(),
            language: None,
            candidates: Vec::new(),
            next_family: 0,
            pending_generic: Vec::new(),
            next_generic: 0,
            emoji: SystemCascade::default(),
            fallback: SystemCascade::default(),
            fallback_script: None,
            text_fallback: None,
            face_scratch: Vec::new(),
        }
    }

    /// Selects fonts for `style` from now on.
    ///
    /// The cascade is kept if the styles only differ in ways that don't affect font selection.
    pub(crate) fn set_style<B: Brush>(&mut self, style: &ResolvedStyle<B>) {
        let request = QueryAttributes {
            width: style.font_width,
            style: style.font_style,
            weight: style.font_weight,
            ..Default::default()
        };
        if self.family_stack == style.font_family
            && self.request == request
            && self.language == style.locale
        {
            return;
        }
        self.family_stack = style.font_family;
        self.families = self.rcx.stack(style.font_family).unwrap_or_default();
        self.request = request;
        self.language = style.locale;

        // Styles can change every few characters, so keep the allocations.
        self.candidates.clear();
        self.next_family = 0;
        self.pending_generic.clear();
        self.next_generic = 0;
        self.emoji.clear();
        self.fallback.clear();
        self.fallback_script = None;
        self.text_fallback = None;
    }

    /// Returns the system fallback font at `index` in the cascade for `script`.
    fn fallback(
        &mut self,
        index: usize,
        script: Script,
        instances: &mut InstanceCache,
    ) -> Option<&Selection<'a>> {
        if self.fallback_script != Some(script) {
            self.fallback.clear();
            self.fallback_script = Some(script);
        }
        self.fallback.get(
            index,
            self.fonts,
            self.request,
            &mut self.face_scratch,
            instances,
            |out| self.fonts.system.fallback(script, self.language, out),
        )
    }

    fn installed(
        &mut self,
        family: SystemFamily,
        instances: &mut InstanceCache,
    ) -> Option<Selection<'a>> {
        resolve_installed_family(
            self.fonts,
            self.request,
            family,
            &mut self.face_scratch,
            instances,
        )
    }

    fn expand(&mut self, family: &Family, instances: &mut InstanceCache) {
        match family {
            Family::Generic(generic) => {
                self.pending_generic.clear();
                self.next_generic = 0;
                self.fonts
                    .system
                    .generic(*generic, &mut self.pending_generic);
            }
            Family::Named(name) => {
                let Some(ids) = self.fonts.families.get(name) else {
                    if let Some(id) = self.fonts.system.named(name)
                        && let Some(font) = self.installed(id, instances)
                    {
                        self.candidates.push(Candidate::Loaded(font));
                    }
                    return;
                };
                // Failed declarations still shadow the installed family.
                let rules = ids
                    .iter()
                    .rev()
                    .map(|&id| (id, &self.fonts.rules[id.0]))
                    .filter(|(_, r)| !matches!(r.source, Source::Failed));
                let Some(winner_key) = rules
                    .clone()
                    .map(|(_, r)| matching::rule_key(r.face.descriptors, self.request))
                    .min()
                else {
                    return;
                };
                // Only the winning composite participates in coverage. Never
                // fall back to another style (e.g. Regular) within this family.
                for (id, rule) in rules.filter(|(_, r)| {
                    matching::rule_key(r.face.descriptors, self.request) == winner_key
                }) {
                    let Some(data) = rule.data() else {
                        self.candidates.push(Candidate::Deferred(rule));
                        continue;
                    };
                    if let Some(resource) = instances.open(data) {
                        self.candidates.push(Candidate::Loaded(Selection {
                            source: SourceId::Rule(id),
                            face: Some(&rule.face),
                            request: self.request,
                            matched: matching::resolve_rule_member(
                                rule.face.descriptors,
                                resource.model().axes(),
                                self.request,
                            ),
                            resource,
                        }));
                    }
                }
            }
        }
    }

    fn candidate(&mut self, index: usize, instances: &mut InstanceCache) -> Option<&Candidate<'a>> {
        while self.candidates.len() <= index {
            if let Some(&id) = self.pending_generic.get(self.next_generic) {
                self.next_generic += 1;
                if let Some(font) = self.installed(id, instances) {
                    self.candidates.push(Candidate::Generic(font));
                }
                continue;
            }
            let family = self.families.get(self.next_family)?;
            self.next_family += 1;
            self.expand(family, instances);
        }
        Some(&self.candidates[index])
    }

    /// CSS first available font checks space against unicode-range, not cmap.
    pub(crate) fn first_available(
        &mut self,
        instances: &mut InstanceCache,
    ) -> Option<Selection<'a>> {
        let mut requested = false;
        for i in 0.. {
            match self.candidate(i, instances) {
                None => break,
                Some(Candidate::Loaded(font) | Candidate::Generic(font)) if font.includes(' ') => {
                    return Some(font.clone());
                }
                Some(Candidate::Deferred(rule)) if !requested && rule.face.includes(' ') => {
                    Candidate::request(rule);
                    requested = true;
                }
                _ => {}
            }
        }
        // Fall back to the platform default cascade when no family in `font-family`
        // provided an available face covering U+0020.
        self.fallback(0, Script::from_bytes(*b"Latn"), instances)
            .cloned()
    }

    pub(crate) fn select(
        &mut self,
        cluster: &mut CharCluster,
        script: Script,
        instances: &mut InstanceCache,
    ) -> Option<&Selection<'a>> {
        match self.pick(cluster, script, instances)? {
            Pick::Candidate(i) => match &self.candidates[i] {
                Candidate::Loaded(font) | Candidate::Generic(font) => Some(font),
                Candidate::Deferred(_) => unreachable!("only loaded fonts can be selected"),
            },
            Pick::Emoji(i) => Some(&self.emoji.resolved[i]),
            Pick::Fallback(i) => Some(&self.fallback.resolved[i]),
            Pick::Text => self.text_fallback.as_ref(),
        }
    }

    fn pick(
        &mut self,
        cluster: &mut CharCluster,
        script: Script,
        instances: &mut InstanceCache,
    ) -> Option<Pick> {
        let private = cluster.chars().iter().any(|c| {
            matches!(c.ch as u32,
            0xe000..=0xf8ff | 0xf0000..=0xffffd | 0x100000..=0x10fffd)
        });
        let mut best = None;
        let mut coverage = Coverage::NONE;
        let mut requested = false;
        let mut consider = |pick: Pick, font: &Selection<'a>, cluster: &mut CharCluster| {
            let mut map = None;
            let value = cluster.calculate_coverage(|ch| {
                font.includes(ch)
                    && map
                        .get_or_insert_with(|| font.resource.model().charmap())
                        .map_unicode(ch)
                        .is_some_and(|id| id.to_u32() != 0)
            });
            // Don't use a face even for .notdef if its unicode-range
            // excludes the entire cluster: the font may actually map it.
            if map.is_none() && !value.is_complete() {
                return false;
            }
            if best.is_none() || value > coverage {
                best = Some(pick);
                coverage = value;
            }
            value.is_complete()
        };
        for i in 0.. {
            match self.candidate(i, instances) {
                None => break,
                Some(Candidate::Generic(_)) if private => continue,
                Some(Candidate::Loaded(font) | Candidate::Generic(font)) => {
                    if consider(Pick::Candidate(i), font, cluster) {
                        return best;
                    }
                }
                Some(Candidate::Deferred(rule)) if !requested => {
                    // Use the same decomposition and space substitutions as cmap coverage.
                    let mut eligible = false;
                    cluster.calculate_coverage(|ch| {
                        eligible |= rule.face.includes(ch);
                        false
                    });
                    if eligible {
                        Candidate::request(rule);
                        requested = true;
                    }
                }
                _ => {}
            }
        }
        // Private-use characters may only use explicitly named families.
        if private {
            return best;
        }
        if cluster.is_emoji() {
            for i in 0.. {
                let Some(font) = self.emoji.get(
                    i,
                    self.fonts,
                    self.request,
                    &mut self.face_scratch,
                    instances,
                    |out| self.fonts.system.generic(GenericFamily::Emoji, out),
                ) else {
                    break;
                };
                if consider(Pick::Emoji(i), font, cluster) {
                    return best;
                }
            }
        }
        for i in 0.. {
            let Some(font) = self.fallback(i, script, instances) else {
                break;
            };
            if consider(Pick::Fallback(i), font, cluster) {
                return best;
            }
        }
        let chars: SmallVec<[char; 8]> = cluster.chars().iter().map(|c| c.ch).collect();
        if let Some(id) = self.fonts.system.fallback_for_text(&chars, self.language)
            && let Some(font) = self.installed(id, instances)
        {
            consider(Pick::Text, &font, cluster);
            self.text_fallback = Some(font);
        }
        best
    }
}
