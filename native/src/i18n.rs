//! `t()` over the web UI's catalogs (`ui/src/lib/locales`), with its rules: dot paths, English for
//! anything the active catalog lacks or leaves blank, `{name}` interpolation. New keys go in
//! `en.json` only; the other catalogs belong to Weblate.

use std::sync::RwLock;

use serde_json::Value;

/// The registered languages (`LOCALES` in `locales/index.ts`) and their catalog files. A test holds
/// this to index.ts, so a locale registered there and not here fails the build's tests.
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
    ("ar", include_str!("../../ui/src/lib/locales/ar.json")),
];

struct Catalogs {
    en: Value,
    active: Option<Value>,
}

static CATALOG: RwLock<Option<Catalogs>> = RwLock::new(None);

fn parse(json: &str) -> Value {
    serde_json::from_str(json).expect("catalogs are valid JSON")
}

/// Pick the language: the `locale` setting the web UI writes, else English. Settings calls it
/// again to switch, and the window then redraws every view.
pub fn init(locale: Option<&str>) {
    // A debug build draws any catalog file, registered or not, and leaves the setting alone:
    // `LIMUSIC_CATALOG=../ui/src/lib/locales/he.json cargo run`.
    let file = std::env::var_os("LIMUSIC_CATALOG").filter(|_| cfg!(debug_assertions));
    let mut active = match file {
        Some(path) => Some(parse(&std::fs::read_to_string(path).expect("LIMUSIC_CATALOG"))),
        None => locale
            .filter(|l| *l != "en")
            .and_then(|l| CATALOGS.iter().find(|(id, _)| *id == l))
            .map(|(_, json)| parse(json)),
    };
    if let Some(active) = &mut active {
        keep_direction(active);
    }
    let mut c = CATALOG.write().unwrap();
    let en = c.take().map_or_else(|| parse(CATALOGS[0].1), |c| c.en);
    *c = Some(Catalogs { en, active });
}

/// Puts a right-to-left mark (U+200F, which draws nothing) before each Arabic string that opens
/// with a Latin word or a `{placeholder}`: text reads in the direction of its first letter
/// (DECISIONS.md D132), so "Last.fm غير متصل" would read from the left. A string with no Arabic in
/// it, and English where the catalog has nothing, stay as they are.
fn keep_direction(v: &mut Value) {
    match v {
        Value::Object(m) => m.values_mut().for_each(keep_direction),
        Value::String(s)
            if !gpui::reads_right_to_left(s)
                && s.split_whitespace().any(gpui::reads_right_to_left) =>
        {
            s.insert(0, '\u{200F}');
        }
        _ => {}
    }
}

/// The language the window speaks, as the `locale` setting stores it.
pub fn current(setting: Option<&str>) -> &'static str {
    let id = setting.unwrap_or("en");
    CATALOGS.iter().find(|(l, _)| *l == id).map_or("en", |(l, _)| l)
}

/// Every language, as the web UI's picker lists them: (id, own name, English name).
pub fn locales() -> Vec<(&'static str, &'static str, &'static str)> {
    const INDEX: &str = include_str!("../../ui/src/lib/locales/index.ts");
    let field = |line: &'static str, key: &str| {
        let at = line.find(&format!("{key}: '"))? + key.len() + 3;
        line[at..].split('\'').next()
    };
    INDEX
        .lines()
        .filter(|l| l.contains("nativeLabel:"))
        .filter_map(|l| {
            Some((field(l, "id")?, field(l, "nativeLabel")?, field(l, "englishLabel")?))
        })
        .collect()
}

fn lookup<'a>(catalog: &'a Value, key: &str) -> Option<&'a str> {
    key.split('.').try_fold(catalog, |v, part| v.get(part))?.as_str().filter(|s| !s.is_empty())
}

/// The string for `key`, or the key itself when even English lacks it.
pub fn t(key: &str) -> String {
    if CATALOG.read().unwrap().is_none() {
        init(None);
    }
    let c = CATALOG.read().unwrap();
    let c = c.as_ref().expect("set above");
    c.active
        .as_ref()
        .and_then(|a| lookup(a, key))
        .or_else(|| lookup(&c.en, key))
        .unwrap_or(key)
        .to_owned()
}

/// The English string for `key`, whatever the window speaks: Settings search matches both, so an
/// English word still finds a row in another language (`tEn`).
pub fn t_en(key: &str) -> String {
    if CATALOG.read().unwrap().is_none() {
        init(None);
    }
    let c = CATALOG.read().unwrap();
    lookup(&c.as_ref().expect("set above").en, key).unwrap_or(key).to_owned()
}

/// How much of English a catalog has translated, 0..1 (the web's `COVERAGE`): Weblate writes an
/// untranslated string as "".
pub fn coverage(id: &str) -> f32 {
    fn count(v: &Value, filled: bool) -> usize {
        match v {
            Value::Object(m) => m.values().map(|v| count(v, filled)).sum(),
            Value::String(s) => usize::from(!filled || !s.is_empty()),
            _ => 0,
        }
    }
    static ALL: std::sync::LazyLock<Vec<(&'static str, f32)>> = std::sync::LazyLock::new(|| {
        let en = count(&parse(CATALOGS[0].1), false).max(1) as f32;
        CATALOGS.iter().map(|(id, json)| (*id, count(&parse(json), true) as f32 / en)).collect()
    });
    ALL.iter().find(|(l, _)| *l == id).map_or(1., |(_, c)| c.min(1.))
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

    #[test]
    fn every_registered_language_has_its_catalog() {
        let listed = locales();
        assert!(listed.len() >= 20 && listed[0] == ("en", "English", "English"));
        for (id, _, _) in &listed {
            assert!(CATALOGS.iter().any(|(c, _)| c == id), "{id} has no catalog in CATALOGS");
        }
        assert_eq!(listed.len(), CATALOGS.len());
        assert_eq!(current(Some("pt-BR")), "pt-BR");
        assert_eq!(current(Some("xx")), "en");
    }

    #[test]
    fn arabic_that_opens_with_a_latin_word_reads_from_the_right() {
        // Every string of a catalog, with its key.
        fn strings(v: &Value, key: &str, out: &mut Vec<(String, String)>) {
            match v {
                Value::Object(m) => {
                    m.iter().for_each(|(k, v)| strings(v, &format!("{key}.{k}"), out))
                }
                Value::String(s) => out.push((key.into(), s.clone())),
                _ => {}
            }
        }
        let mut changed = 0;
        for (id, json) in CATALOGS {
            let (mut raw, mut read) = (Vec::new(), Vec::new());
            let mut v = parse(json);
            strings(&v, "", &mut raw);
            keep_direction(&mut v);
            strings(&v, "", &mut read);
            for ((key, before), (_, after)) in raw.iter().zip(&read) {
                if before != after {
                    assert_eq!(*id, "ar", "{key}");
                    assert_eq!(*after, format!("\u{200F}{before}"), "{key}");
                    assert!(gpui::reads_right_to_left(after), "{key}: {before}");
                    changed += 1;
                } else if before.chars().any(|c| matches!(c, '\u{621}'..='\u{64a}')) {
                    assert!(gpui::reads_right_to_left(after), "{key}: {before}");
                }
            }
        }
        assert!(changed > 10, "{changed}");
        // What the catalog leaves in English, or empty, is not its to turn around.
        let mut v = serde_json::json!({ "a": "Last.fm.", "b": "", "c": "{count}", "d": "عربي." });
        let before = v.clone();
        keep_direction(&mut v);
        assert_eq!(v, before);
    }

    /// Every key this app names (a `"ns.key"` literal whose first part is one of en.json's top
    /// sections) is in en.json: a typo would draw the raw key, in every language.
    #[test]
    fn every_key_used_is_in_en_json() {
        let en = parse(CATALOGS[0].1);
        let sections: Vec<&str> = en.as_object().unwrap().keys().map(String::as_str).collect();
        let mut stack = vec![std::path::PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/src"))];
        let mut checked = 0;
        while let Some(path) = stack.pop() {
            if path.is_dir() {
                stack.extend(std::fs::read_dir(&path).unwrap().map(|e| e.unwrap().path()));
                continue;
            }
            let src = std::fs::read_to_string(&path).unwrap();
            for lit in src.split('\x22').skip(1).step_by(2) {
                let Some((ns, rest)) = lit.split_once('.') else { continue };
                let keyish = !rest.is_empty()
                    && lit.bytes().all(|b| {
                        b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'.'
                    });
                if keyish && sections.contains(&ns) {
                    assert!(
                        lookup(&en, lit).is_some(),
                        "{} names {lit}, which en.json lacks",
                        path.display()
                    );
                    checked += 1;
                }
            }
        }
        assert!(checked > 50, "only {checked} keys found; is the scan broken?");
    }
}
