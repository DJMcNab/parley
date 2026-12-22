// Copyright 2026 the Parley Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use alloc::{sync::Arc, vec};
use parlance::{FontFamily, FontVariation, Language, Script, Tag};

use super::*;
use crate::{Layout, LayoutContext, StyleProperty};

const REGULAR: &[u8] =
    include_bytes!("../../../parley_dev/assets/fonts/roboto_fonts/Roboto-Regular.ttf");
const FLEX: &[u8] =
    include_bytes!("../../../parley_dev/assets/fonts/roboto_fonts/RobotoFlex-VariableFont.ttf");
const ARIMO: &[u8] =
    include_bytes!("../../../parley_dev/assets/fonts/arimo_fonts/Arimo-VariableFont_wght.ttf");

fn resource(bytes: &'static [u8]) -> FontResource {
    FontResource::new(FontData::new(Blob::new(Arc::new(bytes)), 0)).unwrap()
}

fn add(fonts: &mut FontContext, name: &str, face: FontFace, font: &FontResource) -> FaceId {
    let id = fonts.register_face(name, face);
    fonts.supply_face(id, font.clone());
    id
}

fn layout(fonts: &FontContext, families: &str, text: &str) -> Layout<()> {
    let mut cx = LayoutContext::new();
    let mut builder = cx.ranged_builder(fonts, text, 1., false);
    builder.push_default(StyleProperty::FontFamily(FontFamily::from(families)));
    builder.build(text)
}

fn runs(layout: &Layout<()>) -> Vec<u64> {
    layout
        .data
        .runs
        .iter()
        .map(|r| layout.data.fonts[r.font_index].data.id())
        .collect()
}

fn weight(min: f32, max: f32) -> FontFace {
    FontFace {
        descriptors: FontDescriptors {
            weight: Some(DescriptorRange::new(
                FontWeight::new(min),
                FontWeight::new(max),
            )),
            ..Default::default()
        },
        ..Default::default()
    }
}

fn subset(ch: char) -> FontFace {
    FontFace {
        unicode_range: Some(UnicodeRangeSet::new([ch as u32..=ch as u32])),
        ..Default::default()
    }
}

#[cfg(all(feature = "system", target_os = "macos"))]
#[test]
fn platform_fonts_match_and_share_resources_across_layouts() {
    let fonts = FontContext::with_system_fonts().unwrap();
    let system = &fonts.system;
    let helvetica = system.named("helvetica").unwrap();
    let mut families = vec![SystemFamily(u32::MAX)];
    system.generic(GenericFamily::SansSerif, &mut families);
    assert_eq!(families[1], helvetica);
    let prefix = families.clone();
    system.fallback(Script::from_bytes(*b"Hani"), None, &mut families);
    assert!(families.starts_with(&prefix));
    assert!(families.len() > prefix.len());
    assert_eq!(system.fallback_for_text(&[], None), None);

    let mut faces = Vec::new();
    system.faces(helvetica, &mut faces);
    assert!(faces.len() > 1);
    let named = runs(&layout(&fonts, "Helvetica", "Hello"));
    assert_eq!(named.len(), 1);
    assert_eq!(runs(&layout(&fonts, "sans-serif", "Hello")), named);
    let mut found = false;
    for face in faces {
        let opened = FontResource::new(system.open(face.id).unwrap()).unwrap();
        assert_eq!(face.descriptors, InstalledDescriptors::from_resource(&opened));
        found |= opened.blob_id() == named[0];
    }
    assert!(found, "layout should reuse the installed resource");
    assert!(system.open(SystemFaceId(u64::MAX)).is_none());
}

#[test]
fn reverse_composite_priority_and_reentry() {
    let mut fonts = FontContext::new();
    let a = resource(REGULAR);
    let b = resource(ARIMO);
    add(&mut fonts, "Straße", FontFace::default(), &a);
    add(&mut fonts, "STRASSE", subset('i'), &b);
    let text = layout(&fonts, "straße", "fif");
    assert_eq!(
        runs(&text),
        [a.data().data.id(), b.data().data.id(), a.data().data.id()]
    );

    // Split rules referencing a single resource still break ligatures.
    add(&mut fonts, "Split", subset('f'), &a);
    add(&mut fonts, "Split", subset('i'), &a);
    assert_eq!(runs(&layout(&fonts, "Split", "fi")).len(), 2);
}

#[test]
fn missing_font_flushes_only_the_contiguous_prefix() {
    let mut fonts = FontContext::new();
    let a = resource(REGULAR);
    let b = resource(ARIMO);
    add(&mut fonts, "Split", subset('f'), &a);
    add(&mut fonts, "Split", subset('i'), &b);
    add(&mut fonts, "Split", subset('α'), &a);

    // Only 'x' has no eligible face. Finish the second run, but don't
    // continue with the next segment even though it has a font.
    let shaped = layout(&fonts, "Split", "fiixα");
    assert_eq!(runs(&shaped), [a.data().data.id(), b.data().data.id()]);
    assert_eq!(shaped.data.shaped_text.characters().len(), 3);
}

#[test]
fn winning_style_does_not_fall_back_to_regular() {
    let mut fonts = FontContext::new();
    let first = resource(REGULAR);
    let fallback = resource(ARIMO);
    add(&mut fonts, "A", FontFace::default(), &first);
    let mut italic = subset('x');
    italic.descriptors.style = Some(StyleDescriptor::Italic);
    add(&mut fonts, "A", italic, &first);
    add(&mut fonts, "B", FontFace::default(), &fallback);
    let mut cx = LayoutContext::new();
    let mut builder = cx.ranged_builder(&fonts, "xy", 1., false);
    builder.push_default(StyleProperty::FontFamily("A, B".into()));
    builder.push_default(StyleProperty::FontStyle(FontStyle::Italic));
    assert_eq!(
        runs(&builder.build("xy")),
        [first.data().data.id(), fallback.data().data.id()]
    );
}

#[test]
fn ranges_and_weight_search_order() {
    let mut fonts = FontContext::new();
    let a = resource(REGULAR);
    let b = resource(ARIMO);
    let c = resource(FLEX);
    add(&mut fonts, "A", weight(200., 380.), &a);
    add(&mut fonts, "A", weight(490., 490.), &b);
    add(&mut fonts, "A", weight(510., 800.), &c);
    for (value, expected) in [
        (399., &a),
        (400., &b),
        (490., &b),
        (495., &b),
        (500., &b),
        (501., &c),
        (600., &c),
    ] {
        let mut cx = LayoutContext::new();
        let mut builder = cx.ranged_builder(&fonts, "a", 1., false);
        builder.push_default(StyleProperty::FontFamily("A".into()));
        builder.push_default(StyleProperty::FontWeight(FontWeight::new(value)));
        assert_eq!(
            runs(&builder.build("a")),
            [expected.data().data.id()],
            "{value}"
        );
    }
}

#[test]
fn variation_clamping_and_precedence() {
    let font = resource(FLEX);
    let mut fonts = FontContext::new();
    add(&mut fonts, "Auto", FontFace::default(), &font);
    add(&mut fonts, "Limited", weight(300., 500.), &font);
    let mut face = weight(300., 500.);
    let wght = Tag::new(b"wght");
    face.variations.push(FontVariation::new(wght, 650.));
    add(&mut fonts, "Override", face, &font);
    let shape = |name: &str, weight: f32, variation: Option<f32>| {
        let mut cx = LayoutContext::<()>::new();
        let mut b = cx.ranged_builder(&fonts, "ab", 1., false);
        b.push_default(StyleProperty::FontFamily(FontFamily::named(name)));
        b.push_default(StyleProperty::FontWeight(FontWeight::new(weight)));
        if let Some(v) = variation {
            b.push_default(StyleProperty::FontVariations(crate::FontVariations::List(
                vec![FontVariation::new(wght, v)].into(),
            )));
        }
        b.build("ab").data.shaped_text.normalized_coords().to_vec()
    };
    assert_eq!(shape("Limited", 700., None), shape("Auto", 500., None));
    assert_ne!(shape("Limited", 700., None), shape("Auto", 700., None));
    assert_eq!(shape("Override", 700., None), shape("Auto", 650., None));
    assert_eq!(
        shape("Override", 700., Some(350.)),
        shape("Auto", 350., None)
    );
}

#[test]
fn features_apply_only_to_the_selected_rule() {
    let mut fonts = FontContext::new();
    let a = resource(REGULAR);
    add(&mut fonts, "A", FontFace::default(), &a);
    let liga = Tag::new(b"liga");
    let face = FontFace {
        features: vec![FontFeature::new(liga, 0)],
        ..Default::default()
    };
    add(&mut fonts, "B", face, &a);
    let count = |l: Layout<()>| l.data.shaped_text.shaped_clusters().len();
    assert_eq!(count(layout(&fonts, "A", "fi")), 1);
    assert_eq!(count(layout(&fonts, "B", "fi")), 2);
    let mut cx = LayoutContext::new();
    let mut b = cx.ranged_builder(&fonts, "fi", 1., false);
    b.push_default(StyleProperty::FontFamily("B".into()));
    b.push_default(StyleProperty::FontFeatures(crate::FontFeatures::List(
        vec![FontFeature::new(liga, 1)].into(),
    )));
    assert_eq!(count(b.build("fi")), 1);
}

#[test]
fn concurrent_demand_is_deduplicated_until_failure() {
    let mut fonts = FontContext::new();
    let first = fonts.register_face("A", subset('a'));
    let second = fonts.register_face("B", subset('a'));
    add(
        &mut fonts,
        "Fallback",
        FontFace::default(),
        &resource(REGULAR),
    );
    let shape =
        |fonts: &FontContext| assert_eq!(runs(&layout(fonts, "A, B, Fallback", "a")).len(), 1);
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| shape(&fonts));
        }
    });
    assert!(fonts.drain_font_requests().eq([first]));
    shape(&fonts);
    assert!(fonts.drain_font_requests().next().is_none());
    fonts.fail_face(first);
    shape(&fonts);
    assert!(fonts.drain_font_requests().eq([second]));
}

struct LazyFace {
    descriptors: InstalledDescriptors,
    resource: Option<FontResource>,
    opens: usize,
}

struct MemoryState {
    families: Vec<Vec<SystemFaceId>>,
    faces: Vec<LazyFace>,
}

struct Memory {
    state: Arc<std::sync::Mutex<MemoryState>>,
}

impl Memory {
    fn new(families: Vec<Vec<(InstalledDescriptors, Option<FontResource>)>>) -> (Self, Arc<std::sync::Mutex<MemoryState>>) {
        let mut faces = Vec::new();
        let mut family_faces = Vec::new();
        for family in families {
            let mut ids = Vec::new();
            for (descriptors, resource) in family {
                let id = SystemFaceId(faces.len() as u64);
                faces.push(LazyFace {
                    descriptors,
                    resource,
                    opens: 0,
                });
                ids.push(id);
            }
            family_faces.push(ids);
        }
        let state = Arc::new(std::sync::Mutex::new(MemoryState {
            families: family_faces,
            faces,
        }));
        (Self { state: state.clone() }, state)
    }
}

impl SystemFonts for Memory {
    fn named(&self, name: &str) -> Option<SystemFamily> {
        name.eq_ignore_ascii_case("System")
            .then_some(SystemFamily(0))
    }

    fn generic(&self, generic: GenericFamily, out: &mut Vec<SystemFamily>) {
        if generic == GenericFamily::Serif {
            out.push(SystemFamily(0));
            out.push(SystemFamily(1));
        }
    }

    fn faces(&self, id: SystemFamily, out: &mut Vec<SystemFace>) {
        let state = self.state.lock().unwrap();
        for &face_id in &state.families[id.0 as usize] {
            out.push(SystemFace {
                id: face_id,
                descriptors: state.faces[face_id.0 as usize].descriptors,
            });
        }
    }

    fn open(&self, id: SystemFaceId) -> Option<FontData> {
        let mut state = self.state.lock().unwrap();
        let face = &mut state.faces[id.0 as usize];
        face.opens += 1;
        face.resource.as_ref().map(FontResource::data)
    }

    fn fallback(&self, _: Script, _: Option<Language>, out: &mut Vec<SystemFamily>) {
        out.push(SystemFamily(1));
    }

    fn fallback_for_text(&self, text: &[char], _: Option<Language>) -> Option<SystemFamily> {
        (text == ['a']).then_some(SystemFamily(0))
    }
}

#[test]
fn layout_worker_follows_provider_and_resource_changes() {
    let latin = resource(REGULAR);
    let other = resource(ARIMO);
    let provider = |font: &FontResource| {
        let face = (InstalledDescriptors::from_resource(font), Some(font.clone()));
        FontContext::with_system(Memory::new(vec![vec![face]]).0)
    };
    let mut worker = LayoutContext::<()>::new();
    let mut check = |fonts: &FontContext, expected: &FontResource| {
        let mut builder = worker.ranged_builder(fonts, "a", 1., false);
        builder.push_default(FontFamily::named("System"));
        assert_eq!(runs(&builder.build("a")), [expected.blob_id()]);
    };

    // Both providers assign SystemFaceId(0) to their only face.
    let mut fonts = provider(&latin);
    check(&fonts, &latin);
    check(&provider(&other), &other);
    check(&fonts, &latin);

    let id = add(&mut fonts, "System", FontFace::default(), &other);
    check(&fonts, &other);
    fonts.supply_face(id, latin.clone());
    check(&fonts, &latin);
}

#[test]
fn workers_share_bytes_but_reuse_only_their_own_models() {
    let data = resource(REGULAR).data();
    let mut worker = InstanceCache::default();
    let a = worker.open(&data).unwrap();
    let b = worker.open(&data).unwrap();
    let c = InstanceCache::default().open(&data).unwrap();
    assert!(core::ptr::eq(a.model().source(), b.model().source()));
    assert!(!core::ptr::eq(a.model().source(), c.model().source()));
    assert_eq!(a.data(), c.data());
}

#[test]
fn installed_origins_and_two_tier_fallback() {
    let latin = resource(REGULAR);
    let arabic = resource(include_bytes!(
        "../../../parley_dev/assets/fonts/noto_fonts/NotoKufiArabic-Regular.otf"
    ));
    let (system, _) = Memory::new(vec![
        vec![(InstalledDescriptors::from_resource(&latin), Some(latin.clone()))],
        vec![(
            InstalledDescriptors::from_resource(&arabic),
            Some(arabic.clone()),
        )],
    ]);
    let mut fonts = FontContext::with_system(system);
    assert_eq!(
        runs(&layout(&fonts, "System", "x")),
        [latin.data().data.id()]
    );
    let failed = fonts.register_face("System", FontFace::default());
    fonts.fail_face(failed);
    // Failed rule shadows the installed name; fallback still sees installed IDs.
    assert_eq!(
        runs(&layout(&fonts, "System", "x")),
        [arabic.data().data.id()]
    );
    assert_eq!(
        runs(&layout(&fonts, "serif", "x")),
        [latin.data().data.id()]
    );
    assert_eq!(
        runs(&layout(&fonts, "Missing", "ب")),
        [arabic.data().data.id()]
    );
    assert_eq!(
        runs(&layout(&fonts, "Missing", "a")),
        [latin.data().data.id()]
    );
}

#[test]
fn lazy_system_provider_opens_only_winning_faces_and_retries_open_failure() {
    let regular = resource(REGULAR);
    let bold = resource(ARIMO);
    let arabic = resource(include_bytes!(
        "../../../parley_dev/assets/fonts/noto_fonts/NotoKufiArabic-Regular.otf"
    ));
    let desc = |weight: f32| InstalledDescriptors {
        width: FontWidth::NORMAL.into(),
        style: FaceStyle::Slanted {
            angle: 0.0.into(),
            italic: false,
        },
        weight: FontWeight::new(weight).into(),
        has_ital_axis: false,
    };
    // Family 0: Regular (400), Bold (700), and a broken ExtraBold (800) whose open() returns None.
    // Family 1: Arabic fallback.
    let (system, state) = Memory::new(vec![
        vec![
            (desc(400.0), Some(regular.clone())),
            (desc(700.0), Some(bold.clone())),
            (desc(800.0), None),
        ],
        vec![(
            InstalledDescriptors::from_resource(&arabic),
            Some(arabic.clone()),
        )],
    ]);
    let fonts = FontContext::with_system(system);

    // Generic `serif` expands lazily to [Family 0, Family 1]: shaping Latin opens only Regular
    // (face 0), never Bold (face 1), broken ExtraBold (face 2), or Family 1 (face 3).
    assert_eq!(
        runs(&layout(&fonts, "serif", "hello")),
        [regular.data().data.id()]
    );
    {
        let s = state.lock().unwrap();
        assert!(s.faces[0].opens > 0);
        assert_eq!(s.faces[1].opens, 0);
        assert_eq!(s.faces[2].opens, 0);
        assert_eq!(s.faces[3].opens, 0);
    }

    // Requesting weight 800 tries ExtraBold (fails open) and falls back to Bold (face 1).
    let shape_800 = || {
        let mut cx = LayoutContext::<()>::new();
        let mut b = cx.ranged_builder(&fonts, "hello", 1., false);
        b.push_default(StyleProperty::FontFamily("System".into()));
        b.push_default(StyleProperty::FontWeight(FontWeight::EXTRA_BOLD));
        runs(&b.build("hello"))
    };
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| assert_eq!(shape_800(), [bold.data().data.id()]));
        }
    });
    {
        let s = state.lock().unwrap();
        assert!(s.faces[1].opens > 0);
        assert!(s.faces[2].opens > 0);
        assert_eq!(s.faces[3].opens, 0);
    }

    // Shaping a 5-character Arabic fallback run opens the fallback family once for shaping
    // (memoized across all 5 clusters) and once for `first_available` style metrics (2 total, not 6).
    assert_eq!(
        runs(&layout(&fonts, "Missing", "مرحبا")),
        [arabic.data().data.id()]
    );
    {
        let s = state.lock().unwrap();
        assert_eq!(s.faces[3].opens, 2);
    }
}

/// Runs can be very short, so the cascade must not be resolved again for each of them.
#[test]
fn font_query_is_shared_by_the_whole_layout() {
    let latin = resource(REGULAR);
    let arabic = resource(include_bytes!(
        "../../../parley_dev/assets/fonts/noto_fonts/NotoKufiArabic-Regular.otf"
    ));
    let family = |font: &FontResource| {
        vec![(InstalledDescriptors::from_resource(font), Some(font.clone()))]
    };
    let (system, state) = Memory::new(vec![family(&latin), family(&arabic)]);
    let fonts = FontContext::with_system(system);

    let text = "aبaبaب";
    let mut cx = LayoutContext::<()>::new();
    let mut builder = cx.ranged_builder(&fonts, text, 1., false);
    builder.push_default(StyleProperty::FontFamily("serif".into()));
    // This doesn't affect font selection.
    builder.push(StyleProperty::Underline(true), 3..6);
    assert_eq!(runs(&builder.build(text)).len(), 6);

    let state = state.lock().unwrap();
    assert_eq!(state.faces[0].opens, 1);
    assert_eq!(state.faces[1].opens, 1);
}

#[test]
fn matching_order_is_width_then_style_then_weight() {
    use descriptors::QueryAttributes;
    let request = QueryAttributes {
        style: FontStyle::Italic,
        ..Default::default()
    };
    let regular = FontDescriptors::default();
    let italic = FontDescriptors {
        style: Some(StyleDescriptor::Italic),
        weight: Some(FontWeight::BLACK.into()),
        ..regular
    };
    let narrow = FontDescriptors {
        width: Some(FontWidth::CONDENSED.into()),
        ..italic
    };
    let key = |d| matching::rule_key(d, request);
    assert!(key(italic) < key(regular));
    assert!(key(regular) < key(narrow));

    let width = |desired, value| {
        matching::rule_key(
            FontDescriptors {
                width: Some(FontWidth::from_percentage(value).into()),
                ..regular
            },
            QueryAttributes {
                width: FontWidth::from_percentage(desired),
                ..request
            },
        )
    };
    assert!(width(100., 80.) < width(100., 101.));
    assert!(width(101., 125.) < width(101., 100.));
}

#[test]
fn oblique_search_mirrors_at_zero_and_changes_direction_at_eleven() {
    use descriptors::QueryAttributes;
    for direction in [1_f32, -1.] {
        let key = |desired, angle| {
            matching::rule_key(
                FontDescriptors {
                    style: Some(StyleDescriptor::oblique(direction * angle)),
                    ..Default::default()
                },
                QueryAttributes {
                    style: FontStyle::Oblique(Some(direction * desired)),
                    ..Default::default()
                },
            )
        };
        assert!(key(11., 20.) < key(11., 10.));
        assert!(key(10., 2.) < key(10., 11.));
        assert!(key(10., 11.) < key(10., -10.));
    }
}

#[test]
fn variable_style_clamps_and_inverts_slant() {
    use descriptors::{QueryAttributes, StyleVariation};
    let font = resource(FLEX);
    let matched = matching::resolve_rule_member(
        FontDescriptors {
            style: Some(StyleDescriptor::oblique_range(2., 7.)),
            ..Default::default()
        },
        font.model().axes(),
        QueryAttributes {
            style: FontStyle::Oblique(Some(20.)),
            ..Default::default()
        },
    );
    assert_eq!(matched.variations.style, Some(StyleVariation::Slant(-7.)));
}

#[test]
fn prefix_ends_at_effective_weight_changes() {
    let mut fonts = FontContext::new();
    add(
        &mut fonts,
        "Static",
        FontFace::default(),
        &resource(REGULAR),
    );
    add(&mut fonts, "Variable", FontFace::default(), &resource(FLEX));
    for (family, expected) in [("Static", 1), ("Variable", 2)] {
        let mut cx = LayoutContext::new();
        let mut b = cx.ranged_builder(&fonts, "fi", 1., false);
        b.push_default(FontFamily::named(family));
        b.push(StyleProperty::FontWeight(FontWeight::MEDIUM), 1..);
        assert_eq!(runs(&b.build("fi")).len(), expected, "{family}");
    }
}

#[test]
fn renderer_handles_retain_blob_identity_and_are_shared_across_runs() {
    let data = FontData::new(Blob::new(Arc::new(REGULAR)), 0);
    let font = FontResource::new(data.clone()).unwrap();
    let mut fonts = FontContext::new();
    add(&mut fonts, "Split", subset('f'), &font);
    add(&mut fonts, "Split", subset('i'), &font);

    let mut shaped = layout(&fonts, "Split", "fi");
    shaped.break_all_lines(None);
    drop(fonts);
    drop(font);

    let line = shaped.lines().next().unwrap();
    let mut runs = line.runs();
    let first = runs.next().unwrap().font();
    let second = runs.next().unwrap().font();
    assert_eq!(first, &data);
    assert!(core::ptr::eq(first, second));
    assert_eq!(shaped.data.fonts.len(), 1);
}

#[test]
fn composite_ties_on_match_key_across_variable_and_static_subsets() {
    let mut fonts = FontContext::new();
    let var = resource(FLEX);
    let static_font = resource(REGULAR);

    // Variable Latin subset covering 100..=900, and static subset for 'i' at 400.
    let mut latin = weight(100., 900.);
    latin.unicode_range = Some(UnicodeRangeSet::new([0x00..=0x7F]));
    add(&mut fonts, "Mixed", latin, &var);

    let mut i_only = weight(400., 400.);
    i_only.unicode_range = Some(UnicodeRangeSet::new(['i' as u32..='i' as u32]));
    add(&mut fonts, "Mixed", i_only, &static_font);

    // At weight 400 both rules tie on MatchKey (exact 400), so both form the composite
    // with the later 'i' rule taking priority for 'i'.
    let at_400 = layout(&fonts, "Mixed", "fif");
    assert_eq!(
        runs(&at_400),
        [
            var.data().data.id(),
            static_font.data().data.id(),
            var.data().data.id()
        ]
    );

    // At weight 700 only the variable rule matches 700; the static 400 rule is excluded.
    let mut cx = LayoutContext::<()>::new();
    let mut b = cx.ranged_builder(&fonts, "fif", 1., false);
    b.push_default(StyleProperty::FontFamily("Mixed".into()));
    b.push_default(StyleProperty::FontWeight(FontWeight::BOLD));
    assert_eq!(runs(&b.build("fif")), [var.data().data.id()]);
}

#[test]
fn clamped_variable_weight_emboldens_and_auto_style_uses_slnt() {
    use descriptors::{QueryAttributes, StyleVariation};
    let font = resource(FLEX);

    // Clamped font-weight: 400 on a variable font (default 400) requesting 700 must embolden.
    let clamped = matching::resolve_rule_member(
        FontDescriptors {
            weight: Some(FontWeight::NORMAL.into()),
            ..Default::default()
        },
        font.model().axes(),
        QueryAttributes {
            weight: FontWeight::BOLD,
            ..Default::default()
        },
    );
    assert!(clamped.embolden);
    assert_eq!(clamped.variations.weight, None);

    // font-style: auto (`None`) on RobotoFlex resolves its `slnt` axis rather than synthetic skew.
    let auto_oblique = matching::resolve_rule_member(
        FontDescriptors::default(),
        font.model().axes(),
        QueryAttributes {
            style: FontStyle::Oblique(Some(14.)),
            ..Default::default()
        },
    );
    assert_eq!(
        auto_oblique.variations.style,
        Some(StyleVariation::Slant(-10.))
    );
}
