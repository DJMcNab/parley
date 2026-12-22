// Copyright 2024 the Parley Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use crate::{FamilyIndex, Language, Script};
use hashbrown::HashMap;
use std::sync::Mutex;

type Key = (Script, Option<Language>);

#[derive(Debug, Default)]
pub(crate) struct Cache(Mutex<HashMap<Key, Option<FamilyIndex>>>);

impl Cache {
    pub(crate) fn get(
        &self,
        script: Script,
        language: Option<Language>,
        lookup: impl FnOnce(Option<Language>) -> Option<FamilyIndex>,
    ) -> Option<FamilyIndex> {
        let locale = language.and_then(|lang| canonical_locale(script, lang));
        let key = (script, locale);
        if let Some(&result) = self.0.lock().unwrap().get(&key) {
            return result;
        }
        // Never hold the cache lock across a platform call. Cache misses too.
        let result = lookup(locale);
        // Scripts can be arbitrary four-byte tags, not just known Unicode scripts.
        let mut entries = self.0.lock().unwrap();
        if entries.len() >= 256 {
            entries.clear();
        }
        entries.insert(key, result);
        result
    }
}

// Match Fontique's FallbackKey. Only script fallback uses these equivalence
// classes; text fallback gets the original language and is never cached here.
fn canonical_locale(script: Script, locale: Language) -> Option<Language> {
    let lang = locale.language();
    let region = locale.region().unwrap_or_default();
    let tag = match (&script.to_bytes(), lang, region) {
        (b"Hani", "ja" | "ko", _) => lang,
        (b"Hani", "zh", "HK") => "zh-HK",
        (b"Hani", "zh", "TW") => "zh-TW",
        (b"Hani", "zh", "MO") => "zh-MO",
        (b"Hani", "zh", "SG") => "zh-SG",
        (b"Hani", "zh", _) if locale.script() == Some("Hant") => "zh-TW",
        (b"Hani", "zh", _) => "zh-CN",
        (b"Arab", "ar", "IR") => "ar-IR",
        (b"Arab", "ku", "IQ") => "ku-IQ",
        (b"Arab", "ku", "IR") => "ku-IR",
        (b"Arab", "pa", "PK") => "pa-PK",
        (b"Arab", "ps", "AF") => "ps-AF",
        (b"Arab", "ps", "PK") => "ps-PK",
        (b"Ethi", "ti", "ER") => "ti-ER",
        (b"Ethi", "ti", "ET") => "ti-ET",
        (b"Arab", "ar" | "fa" | "ks" | "la" | "ota" | "sd" | "ug" | "ur", "")
        | (b"Beng", "bn" | "as" | "mni", "")
        | (
            b"Deva",
            "hi" | "bh" | "bho" | "brx" | "doi" | "hne" | "kok" | "mai" | "mr" | "bne" | "sa"
            | "sat",
            "",
        )
        | (b"Ethi", "gez" | "am" | "byn" | "sid" | "tig" | "wal", "")
        | (b"Hebr", "he" | "yi", "")
        | (b"Tibt", "bo" | "dz", "") => lang,
        _ => return None,
    };
    if tag == locale.as_str() {
        Some(locale)
    } else {
        Language::parse(tag).ok()
    }
}

#[test]
fn caches_results_and_misses_by_canonical_locale() {
    let cache = Cache::default();
    let han = Script::from_bytes(*b"Hani");
    let lang = |tag| Some(Language::parse(tag).unwrap());
    let family = Some(FamilyIndex(1));
    assert_eq!(
        cache.get(han, lang("zh-Hant"), |locale| {
            assert_eq!(locale, lang("zh-TW"));
            family
        }),
        family
    );
    assert_eq!(cache.get(han, lang("zh-TW"), |_| unreachable!()), family);
    assert_eq!(
        cache.get(han, lang("zh"), |locale| {
            assert_eq!(locale, lang("zh-CN"));
            None
        }),
        None
    );
    assert_eq!(cache.get(han, lang("zh-CN"), |_| unreachable!()), None);
}
