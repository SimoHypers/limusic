//! `t()` over the web UI's catalogs (`ui/src/lib/locales`), with its rules: dot paths, English for
//! anything the active catalog lacks or leaves blank, `{name}` interpolation. New keys go in
//! `en.json` only; the other catalogs belong to Weblate.

use std::sync::OnceLock;

use serde_json::Value;

/// The registered languages (`LocaleId` in `locales/index.ts`) and their catalog files.
// shortcut: a hand-kept copy of index.ts's list; read it from there once a locale lands that this misses.
const CATALOGS: &[(&str, &str)] = &[
    ("en", include_str!("../../ui/src/lib/locales/en.json")),
    ("es", include_str!("../../ui/src/lib/locales/es.json")),
    ("fr", include_str!("../../ui/src/lib/locales/fr.json")),
    ("tr", include_str!("../../ui/src/lib/locales/tr.json")),
    ("pt-PT", include_str!("../../ui/src/lib/locales/pt.json")),
    ("pt-BR", include_str!("../../ui/src/lib/locales/pt_BR.json")),
    ("id", include_str!("../../ui/src/lib/locales/id.json")),
    ("ro", include_str!("../../ui/src/lib/locales/ro.json")),
    ("ko", include_str!("../../ui/src/lib/locales/ko.json")),
    ("ru", include_str!("../../ui/src/lib/locales/ru.json")),
    ("uk", include_str!("../../ui/src/lib/locales/uk.json")),
    ("zh-Hant", include_str!("../../ui/src/lib/locales/zh_Hant.json")),
    ("pl", include_str!("../../ui/src/lib/locales/pl.json")),
    ("de", include_str!("../../ui/src/lib/locales/de.json")),
    ("it", include_str!("../../ui/src/lib/locales/it.json")),
    ("ja", include_str!("../../ui/src/lib/locales/ja.json")),
    ("vi", include_str!("../../ui/src/lib/locales/vi.json")),
    ("zh-Hans", include_str!("../../ui/src/lib/locales/zh_Hans.json")),
    ("ta", include_str!("../../ui/src/lib/locales/ta.json")),
    ("hu", include_str!("../../ui/src/lib/locales/hu.json")),
    ("ml", include_str!("../../ui/src/lib/locales/ml.json")),
    ("cs", include_str!("../../ui/src/lib/locales/cs.json")),
    ("sq", include_str!("../../ui/src/lib/locales/sq.json")),
    ("et", include_str!("../../ui/src/lib/locales/et.json")),
    ("th", include_str!("../../ui/src/lib/locales/th.json")),
    ("bg", include_str!("../../ui/src/lib/locales/bg.json")),
];

struct Catalogs {
    en: Value,
    active: Option<Value>,
}

static CATALOG: OnceLock<Catalogs> = OnceLock::new();

/// Pick the language once, at startup: the `locale` setting the web UI writes, else English.
// shortcut: no live language switch yet; Settings (M3) restarts the window or makes this an RwLock.
pub fn init(locale: Option<&str>) {
    let parse = |s: &str| serde_json::from_str(s).expect("catalogs are valid JSON");
    let active = locale
        .filter(|l| *l != "en")
        .and_then(|l| CATALOGS.iter().find(|(id, _)| *id == l))
        .map(|(_, json)| parse(json));
    let _ = CATALOG.set(Catalogs { en: parse(CATALOGS[0].1), active });
}

fn lookup<'a>(catalog: &'a Value, key: &str) -> Option<&'a str> {
    key.split('.').try_fold(catalog, |v, part| v.get(part))?.as_str().filter(|s| !s.is_empty())
}

/// The string for `key`, or the key itself when even English lacks it.
pub fn t(key: &str) -> String {
    let c = CATALOG.get_or_init(|| Catalogs {
        en: serde_json::from_str(CATALOGS[0].1).expect("en.json is valid JSON"),
        active: None,
    });
    c.active
        .as_ref()
        .and_then(|a| lookup(a, key))
        .or_else(|| lookup(&c.en, key))
        .unwrap_or(key)
        .to_owned()
}

/// [`t`] with `{name}` placeholders filled; an unknown one is left as written.
pub fn tf(key: &str, params: &[(&str, &str)]) -> String {
    let mut s = t(key);
    for (k, v) in params {
        s = s.replace(&format!("{{{k}}}"), v);
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn falls_back_and_interpolates() {
        let fr: Value = serde_json::json!({ "nav": { "home": "Accueil", "search": "" } });
        let en: Value = serde_json::json!({ "nav": { "home": "Home", "search": "Search" } });
        assert_eq!(lookup(&fr, "nav.home"), Some("Accueil"));
        // Weblate writes an untranslated string as "": that is missing, not blank.
        assert_eq!(lookup(&fr, "nav.search"), None);
        assert_eq!(lookup(&en, "nav.search"), Some("Search"));
        assert_eq!(lookup(&en, "nav"), None);
        assert_eq!(tf("common.no_results", &[("query", "abc")]), "No results for “abc”.");
        assert_eq!(t("no.such.key"), "no.such.key");
    }
}
