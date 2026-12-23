//! Localized strings from the React app's i18next catalogs
//! (`assets/ui/locales/<lang>/<ns>.json`), so both shells show the same
//! words in every language.
//!
//! `build.rs` flattens each language to `ns:key` and deflates it; a bundle is
//! inflated the first time its language is used and kept for the life of the
//! process, which is what lets [`t`] hand out `&'static str`. Lookups fall
//! back to English, then to the key itself (i18next's `fallbackLng: "en"`).
//!
//! The language is the `language` app setting (default `en`), the same key
//! the desktop app's Settings → General writes.

use std::collections::HashMap;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

#[cfg(test)]
pub mod source;

mod bundles {
    include!(concat!(env!("OUT_DIR"), "/locales.rs"));
}

/// The languages in `claudette::i18n`, in the picker's order.
pub const SUPPORTED: [&str; 7] = ["en", "es", "pt-BR", "ja", "zh-CN", "de", "fr"];

/// The `language` setting's default.
pub const DEFAULT_LANGUAGE: &str = "en";

type Catalog = HashMap<String, &'static str>;

static CATALOGS: [OnceLock<Catalog>; SUPPORTED.len()] = [const { OnceLock::new() }; 7];
#[cfg(not(test))]
static ACTIVE: AtomicUsize = AtomicUsize::new(0);

// Tests run on parallel threads; a per-thread language keeps one test's
// switch from leaking into another's lookups.
#[cfg(test)]
thread_local! {
    static ACTIVE_T: AtomicUsize = const { AtomicUsize::new(0) };
}

#[cfg(not(test))]
fn active() -> usize {
    ACTIVE.load(Ordering::Relaxed)
}

#[cfg(not(test))]
fn set_active(index: usize) {
    ACTIVE.store(index, Ordering::Relaxed);
}

#[cfg(test)]
fn active() -> usize {
    ACTIVE_T.with(|a| a.load(Ordering::Relaxed))
}

#[cfg(test)]
fn set_active(index: usize) {
    ACTIVE_T.with(|a| a.store(index, Ordering::Relaxed));
}

fn index_of(lang: &str) -> Option<usize> {
    SUPPORTED.iter().position(|l| *l == lang)
}

fn catalog(index: usize) -> &'static Catalog {
    CATALOGS[index].get_or_init(|| load(SUPPORTED[index]))
}

fn load(lang: &str) -> Catalog {
    use std::io::Read;
    let Some((_, bytes)) = bundles::BUNDLES.iter().find(|(l, _)| *l == lang) else {
        return Catalog::new();
    };
    let mut json = Vec::new();
    if let Err(e) = flate2::read::DeflateDecoder::new(*bytes).read_to_end(&mut json) {
        tracing::warn!(target: "claudette::egui", lang, error = %e, "locale bundle is corrupt");
        return Catalog::new();
    }
    let map: HashMap<String, String> = serde_json::from_slice(&json).unwrap_or_default();
    // Bounded: at most seven catalogs, each loaded once per process.
    map.into_iter()
        .map(|(k, v)| (k, &*Box::leak(v.into_boxed_str())))
        .collect()
}

/// Switch the interface language. Unknown codes fall back to English,
/// as `isSupportedLanguage` does in the React app.
pub fn set_language(lang: &str) {
    let index = index_of(lang).unwrap_or(0);
    // Inflate before publishing, so the next frame never waits on it.
    let _ = catalog(index);
    set_active(index);
}

/// The active language code.
pub fn language() -> &'static str {
    SUPPORTED[active()]
}

fn lookup_in(index: usize, full: &str) -> Option<&'static str> {
    catalog(index).get(full).copied()
}

fn lookup(index: usize, full: &str) -> Option<&'static str> {
    lookup_in(index, full).or_else(|| (index != 0).then(|| lookup_in(0, full)).flatten())
}

/// The string for `ns:key` in the active language, falling back to English
/// and then to the key.
pub fn t(ns: &str, key: &'static str) -> &'static str {
    t_in(active(), ns, key)
}

/// [`t`] in the language at `index` of [`SUPPORTED`].
pub fn t_in(index: usize, ns: &str, key: &'static str) -> &'static str {
    lookup(index, &format!("{ns}:{key}")).unwrap_or(key)
}

/// [`t`] for a key that may be missing: `None` instead of the key.
pub fn try_t(ns: &str, key: &str) -> Option<&'static str> {
    lookup(active(), &format!("{ns}:{key}"))
}

/// The CLDR plural category i18next picks for `count` (`_one` / `_other`).
fn plural_suffix(lang: &str, count: i64) -> &'static str {
    match lang {
        // No grammatical plural.
        "ja" | "zh-CN" => "other",
        // French and Brazilian Portuguese treat 0 as singular.
        "fr" | "pt-BR" if count == 0 || count == 1 => "one",
        _ if count == 1 => "one",
        _ => "other",
    }
}

/// [`t`] with i18next `{{name}}` interpolation. A `count` argument also
/// selects the plural form (`key_one` / `key_other`) when the catalog has one.
pub fn tf(ns: &str, key: &'static str, args: &[(&str, &dyn std::fmt::Display)]) -> String {
    let count = args
        .iter()
        .find(|(k, _)| *k == "count")
        .and_then(|(_, v)| v.to_string().parse::<i64>().ok());
    let template = count
        .and_then(|n| {
            let lang = language();
            let suffix = plural_suffix(lang, n);
            try_t(ns, &format!("{key}_{suffix}")).or_else(|| {
                (n == 0)
                    .then(|| try_t(ns, &format!("{key}_zero")))
                    .flatten()
            })
        })
        .unwrap_or_else(|| t(ns, key));
    interpolate(template, args)
}

/// Replace `{{name}}` (spaces and a `, format` suffix tolerated) with the
/// matching argument; unknown placeholders are left as they are.
pub fn interpolate(template: &str, args: &[(&str, &dyn std::fmt::Display)]) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let Some(end) = after.find("}}") else {
            out.push_str(&rest[start..]);
            return out;
        };
        let inner = &after[..end];
        let name = inner.split(',').next().unwrap_or_default().trim();
        match args.iter().find(|(k, _)| *k == name) {
            Some((_, v)) => {
                let _ = write!(out, "{v}");
            }
            None => out.push_str(&rest[start..start + 4 + end]),
        }
        rest = &after[end + 2..];
    }
    out.push_str(rest);
    out
}

/// A value built once per language and kept for the life of the process, for
/// text that is drawn every frame. The active language picks the slot, so a
/// switch shows on the next frame with nothing to drop.
pub struct PerLanguage<T>([OnceLock<T>; SUPPORTED.len()]);

impl<T> PerLanguage<T> {
    pub const fn new() -> Self {
        Self([const { OnceLock::new() }; SUPPORTED.len()])
    }

    /// `build` gets the language's index in [`SUPPORTED`] and must use it:
    /// another thread may switch the active language in the meantime.
    pub fn get(&self, build: impl FnOnce(usize) -> T) -> &T {
        let index = active();
        self.0[index].get_or_init(|| build(index))
    }
}

/// [`t`] for text drawn every frame: the key is looked up once per language
/// at this place in the code, then read without a lookup or an allocation.
macro_rules! word {
    ($ns:literal, $key:literal) => {{
        static WORD: $crate::i18n::PerLanguage<&'static str> = $crate::i18n::PerLanguage::new();
        *WORD.get(|index| $crate::i18n::t_in(index, $ns, $key))
    }};
}
pub(crate) use word;

/// Every key in a namespace for the active language merged over English,
/// sorted (search, tests).
#[cfg(test)]
pub fn keys(ns: &str) -> Vec<&'static str> {
    let prefix = format!("{ns}:");
    let mut out: Vec<&'static str> = catalog(0)
        .keys()
        .filter_map(|k| k.strip_prefix(&prefix))
        .map(|k| &*Box::leak(k.to_string().into_boxed_str()))
        .collect();
    out.sort_unstable();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    // One test touches the global language, so they can't race each other.
    #[test]
    fn lookup_fallback_interpolation_and_plurals() {
        set_language("en");
        assert_eq!(t("settings", "appearance_title"), "Appearance");
        assert_eq!(t("settings", "nav_group_interface"), "Interface");
        assert_eq!(
            t("settings", "attribution"),
            "Claudette is not affiliated with Anthropic. Claude® and Claude Code® are trademarks of Anthropic, PBC."
        );
        // Missing keys fall back to the key.
        assert_eq!(t("settings", "no_such_key_xyz"), "no_such_key_xyz");
        assert_eq!(try_t("settings", "no_such_key_xyz"), None);
        // Interpolation.
        assert_eq!(
            tf(
                "settings",
                "appearance_ui_font_size_desc_mac",
                &[("min", &10), ("max", &20), ("default", &13)]
            ),
            "10–20px (default: 13). ⌘+/– to adjust."
        );

        // French translates, and falls back to English for keys it lacks.
        set_language("fr");
        assert_eq!(language(), "fr");
        assert_ne!(t("settings", "appearance_follow_system"), "Follow system");
        let fr_missing = keys("settings")
            .into_iter()
            .find(|k| try_t_in(6, k).is_none());
        if let Some(k) = fr_missing {
            assert_eq!(
                t("settings", k),
                lookup_in(0, &format!("settings:{k}")).unwrap()
            );
        }

        // Japanese has one plural form; unknown codes resolve to English.
        assert_eq!(plural_suffix("ja", 1), "other");
        assert_eq!(plural_suffix("fr", 0), "one");
        assert_eq!(plural_suffix("en", 0), "other");
        set_language("xx");
        assert_eq!(language(), "en");
        assert_eq!(t("common", "back_to_app"), "Back to app");
    }

    /// Places outside the rich blocks that once spelled their English out.
    /// This list only: it says nothing of other text in these files.
    #[test]
    fn translated_places_keep_reading_their_key() {
        let sites = [
            ("views/chat/composer.rs", "chat:plan_chip"),
            ("views/sidebar/menu.rs", "sidebar:view_projects_count"),
            ("state.rs", "sidebar:create_workspace_failed"),
            ("backend/remote/host.rs", "sidebar:start_server_failed"),
            ("terminal/actions.rs", "common:terminal_open_failed"),
            ("views/factory/board.rs", "factory:board.empty"),
            ("views/factory/board.rs", "factoryDetail:header.round"),
            ("views/factory/drawer.rs", "factoryDetail:header.round"),
            (
                "views/factory/overview.rs",
                "factoryOverview:finished.open_pr_aria",
            ),
            ("factory_state.rs", "factory:create.error_budget_zero"),
            (
                "backend/factory/create.rs",
                "factory:create.recipe_source_repo",
            ),
            (
                "backend/factory/create.rs",
                "factory:create.recipe_source_template",
            ),
            (
                "backend/factory/create.rs",
                "factory:create.recipe_source_default",
            ),
            ("views/update_banner.rs", "common:update_waiting_detail"),
            (
                "views/settings/sections/system/general.rs",
                "settings:general_update_waiting",
            ),
            ("chat_state.rs", "chat:plan_approval_label"),
            ("chat_state.rs", "chat:agent_question_title"),
        ];
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        for (file, full) in sites {
            let code = std::fs::read_to_string(src.join(file)).unwrap();
            let key = full.split_once(':').unwrap().1;
            assert!(code.contains(&format!("\"{key}\"")), "{file} lost {full}");
            let english = lookup_in(0, full)
                .or_else(|| lookup_in(0, &format!("{full}_one")))
                .unwrap();
            let english = source::open(english);
            for s in source::literals(&code) {
                let s = source::open(&s);
                // One word may well be part of another text ("Plan mode").
                let spelled =
                    s == english || (english.contains(' ') && source::holds(&s, &english));
                assert!(!spelled, "{file} spells out {full}: {s:?}");
            }
        }
    }

    #[test]
    fn a_word_is_looked_up_once_per_language_and_follows_a_switch() {
        let read = || word!("chat", "rich_block_recommended");
        set_language("en");
        let en = read();
        assert_eq!(en, "Recommended");
        set_language("fr");
        assert_eq!(read(), "Recommandé");
        // French only: German shows the English text.
        set_language("de");
        assert_eq!(read(), "Recommended");
        set_language("en");
        assert!(std::ptr::eq(en, read()));

        let built = std::cell::Cell::new(0);
        let slot = PerLanguage::new();
        for lang in ["en", "fr", "en", "fr"] {
            set_language(lang);
            assert_eq!(*slot.get(|_| (built.set(built.get() + 1), lang).1), lang);
        }
        assert_eq!(built.get(), 2);

        // Switched while the text is looked up: each slot keeps its own.
        let slot = PerLanguage::new();
        let read = |switch_to: &str| {
            *slot.get(|index| {
                set_language(switch_to);
                t_in(index, "chat", "rich_block_recommended")
            })
        };
        set_language("en");
        assert_eq!(read("fr"), "Recommended");
        assert_eq!(read("en"), "Recommandé");
        assert_eq!(read("en"), "Recommended");
    }

    fn try_t_in(index: usize, key: &str) -> Option<&'static str> {
        lookup_in(index, &format!("settings:{key}"))
    }

    #[test]
    fn interpolate_leaves_unknown_placeholders() {
        assert_eq!(
            interpolate("{{a}} and {{ b }}", &[("a", &1)]),
            "1 and {{ b }}"
        );
        assert_eq!(
            interpolate("{{count, number}} left", &[("count", &3)]),
            "3 left"
        );
        assert_eq!(interpolate("open {{", &[]), "open {{");
    }

    #[test]
    fn every_supported_language_is_bundled() {
        for lang in SUPPORTED {
            assert!(
                bundles::BUNDLES.iter().any(|(l, _)| *l == lang),
                "{lang} missing from the bundle"
            );
            assert!(!load(lang).is_empty(), "{lang} bundle is empty");
        }
    }
}
