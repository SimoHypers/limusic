//! `t()` over the catalogs in `locales/`, with three rules: dot paths, English for
//! anything the active catalog lacks or leaves blank, `{name}` interpolation. New keys go in
//! `en.json` only; the other catalogs belong to Weblate.

use std::borrow::Cow;
use std::sync::RwLock;

use serde_json::Value;

/// The languages in the picker, in its order: id, own name, English name, catalog. The English name
/// is not translated on purpose: somebody who landed in a script they cannot read finds their way
/// out by it.
///
/// The files are named by Weblate's codes (`pt_BR`), the ids are BCP-47 (`pt-BR`). The id is also
/// what goes to YouTube as `hl`: one it does not know answers 400 to every browse, not English
/// (#274), so check a new id against music.youtube.com before adding it here.
const CATALOGS: &[(&str, &str, &str, &str)] = &[
    ("en", "English", "English", include_str!("../../locales/en.json")),
    ("ar", "العربية", "Arabic", include_str!("../../locales/ar.json")),
    ("bg", "Български", "Bulgarian", include_str!("../../locales/bg.json")),
    ("cs", "Čeština", "Czech", include_str!("../../locales/cs.json")),
    ("de", "Deutsch", "German", include_str!("../../locales/de.json")),
    ("es", "Español", "Spanish", include_str!("../../locales/es.json")),
    ("et", "Eesti", "Estonian", include_str!("../../locales/et.json")),
    ("fr", "Français", "French", include_str!("../../locales/fr.json")),
    ("hu", "Magyar", "Hungarian", include_str!("../../locales/hu.json")),
    ("id", "Bahasa Indonesia", "Indonesian", include_str!("../../locales/id.json")),
    ("it", "Italiano", "Italian", include_str!("../../locales/it.json")),
    ("ja", "日本語", "Japanese", include_str!("../../locales/ja.json")),
    ("ko", "한국어", "Korean", include_str!("../../locales/ko.json")),
    ("ml", "മലയാളം", "Malayalam", include_str!("../../locales/ml.json")),
    ("pl", "Polski", "Polish", include_str!("../../locales/pl.json")),
    (
        "pt-BR",
        "Português (Brasil)",
        "Portuguese (Brazil)",
        include_str!("../../locales/pt_BR.json"),
    ),
    (
        "pt-PT",
        "Português (Portugal)",
        "Portuguese (Portugal)",
        include_str!("../../locales/pt.json"),
    ),
    ("ro", "Română", "Romanian", include_str!("../../locales/ro.json")),
    ("ru", "Русский", "Russian", include_str!("../../locales/ru.json")),
    ("sq", "Shqip", "Albanian", include_str!("../../locales/sq.json")),
    ("ta", "தமிழ்", "Tamil", include_str!("../../locales/ta.json")),
    ("th", "ภาษาไทย", "Thai", include_str!("../../locales/th.json")),
    ("tr", "Türkçe", "Turkish", include_str!("../../locales/tr.json")),
    ("uk", "Українська", "Ukrainian", include_str!("../../locales/uk.json")),
    ("vi", "Tiếng Việt", "Vietnamese", include_str!("../../locales/vi.json")),
    ("zh-Hans", "简体中文", "Chinese (Simplified)", include_str!("../../locales/zh_Hans.json")),
    ("zh-Hant", "繁體中文", "Chinese (Traditional)", include_str!("../../locales/zh_Hant.json")),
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
    // `LIMUSIC_CATALOG=../locales/he.json cargo run`.
    let file = std::env::var_os("LIMUSIC_CATALOG").filter(|_| cfg!(debug_assertions));
    let mut active = match file {
        Some(path) => Some(parse(&std::fs::read_to_string(path).expect("LIMUSIC_CATALOG"))),
        None => locale
            .filter(|l| *l != "en")
            .and_then(|l| CATALOGS.iter().find(|c| c.0 == l))
            .map(|c| parse(c.3)),
    };
    if let Some(active) = &mut active {
        keep_direction(active);
    }
    let mut c = CATALOG.write().unwrap();
    let en = c.take().map_or_else(|| parse(CATALOGS[0].3), |c| c.en);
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
    CATALOGS.iter().find(|c| c.0 == id).map_or("en", |c| c.0)
}

/// Every language, as the picker lists them: (id, own name, English name).
pub fn locales() -> Vec<(&'static str, &'static str, &'static str)> {
    CATALOGS.iter().map(|&(id, own, english, _)| (id, own, english)).collect()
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
        let en = count(&parse(CATALOGS[0].3), false).max(1) as f32;
        CATALOGS.iter().map(|c| (c.0, count(&parse(c.3), true) as f32 / en)).collect()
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

/// `said`, a sentence from the engine or the Listen Together server, in the window's language. They
/// write English and know no other, so the sentence itself is the key: en.json's `engine` holds each
/// one as it is written there, `{name}` where a title or a name goes, and the longest that fits is
/// the one. `None` for a sentence that is not listed, and always in English.
pub fn engine(said: &str) -> Option<String> {
    engine_in(CATALOG.read().unwrap().as_ref().filter(|c| c.active.is_some())?, said)
}

fn engine_in(c: &Catalogs, said: &str) -> Option<String> {
    let listed = c.en.get("engine")?.as_object()?;
    let (key, parts) = (listed.iter())
        .filter_map(|(key, english)| Some((key, parts(english.as_str()?, said)?)))
        // What the placeholders took is the part of the sentence nobody recognised.
        .min_by_key(|(_, parts)| parts.iter().map(|(_, v)| v.len()).sum::<usize>())?;
    let mut s = lookup(c.active.as_ref()?, &format!("engine.{key}"))?.to_owned();
    for (name, value) in parts {
        // An error inside an error has words of its own.
        let inner = if name == "error" { engine_in(c, value) } else { None };
        s = s.replace(&format!("{{{name}}}"), inner.as_deref().unwrap_or(value));
    }
    Some(s)
}

/// What stands in `said` for each placeholder of `template`, when the two fit.
fn parts<'a>(template: &'a str, said: &'a str) -> Option<Vec<(&'a str, &'a str)>> {
    let mut pieces = template.split('{');
    let mut rest = said.strip_prefix(pieces.next()?)?;
    let mut out = Vec::new();
    let mut pieces = pieces.peekable();
    while let Some(piece) = pieces.next() {
        let (name, text) = piece.split_once('}')?;
        let at = match pieces.peek() {
            Some(_) => rest.find(text)?,
            None => rest.strip_suffix(text)?.len(),
        };
        out.push((name, &rest[..at]));
        rest = &rest[at + text.len()..];
    }
    rest.is_empty().then_some(out)
}

/// The words the kit draws by itself (a text field's right-click menu), out of our catalogs: its
/// own has five of our languages. A key not listed here stays the kit's.
struct KitWords;

impl rust_i18n::Backend for KitWords {
    fn available_locales(&self) -> Vec<Cow<'_, str>> {
        Vec::new()
    }

    fn translate(&self, _locale: &str, key: &str) -> Option<Cow<'_, str>> {
        let ours = match key.strip_prefix("gpui_component.Input.")? {
            "Cut" => "common.cut",
            "Copy" => "settings.about.copy",
            "Paste" => "common.paste",
            "Select All" => "import.select_all",
            "Clear" => "selection.clear",
            _ => return None,
        };
        Some(t(ours).into())
    }

    fn messages_for_locale(&self, _locale: &str) -> Option<Vec<(Cow<'_, str>, Cow<'_, str>)>> {
        None
    }
}

/// Once, at startup: the kit refuses a second one. A language picked later needs nothing, each word
/// is looked up as it is drawn.
pub fn translate_kit() {
    // What `rust_i18n::extend!` expands to, without a second catalog of its own.
    gpui_component::_rust_i18n_extend(&KitWords, "gpui_component");
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The kit asks by its own keys, so a kit bump that renames one would bring English back.
    #[test]
    fn the_kit_asks_for_the_words_we_answer() {
        use rust_i18n::Backend;
        let kit = include_str!("../vendor/gpui-component/src/input/input.rs");
        for word in ["Cut", "Copy", "Paste", "Select All"] {
            assert!(kit.contains(&format!("t!(\"Input.{word}\")")), "{word}");
            let ours = KitWords.translate("en", &format!("gpui_component.Input.{word}")).unwrap();
            assert_eq!(ours.to_lowercase(), word.to_lowercase());
        }
        assert_eq!(KitWords.translate("en", "gpui_component.Dialog.ok"), None);
        // And the kit does take ours: its own says "Select All".
        translate_kit();
        assert_eq!(gpui_component::_rust_i18n_translate("en", "Input.Select All"), "Select all");
        assert_eq!(gpui_component::_rust_i18n_translate("en", "Dialog.ok"), "OK");
    }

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
    fn an_engine_sentence_is_taken_apart() {
        let fits = |t, s| parts(t, s).map(|p| p.iter().map(|p| p.1.to_owned()).collect::<Vec<_>>());
        assert_eq!(fits("No room with that code.", "No room with that code."), Some(vec![]));
        assert_eq!(fits("No room with that code.", "No room with that code. Hm"), None);
        assert_eq!(
            fits("{name} added {title}", "Ann added Song (added later)"),
            Some(vec!["Ann".into(), "Song (added later)".into()])
        );
        assert_eq!(
            fits("{title} is gone", "It is gone, is gone"),
            Some(vec!["It is gone,".into()])
        );
        assert_eq!(fits("Skipped (unavailable): {title}", "Skipped (sign-in needed): A"), None);
    }

    /// The English in `engine` is what the engine and the server write, word for word: changed on one
    /// side only, that sentence would be English in every language again.
    #[test]
    fn the_engine_still_says_what_is_listed() {
        let mut said = String::new();
        let mut stack: Vec<_> = ["core", "innertube", "sync-server"]
            .map(|c| {
                std::path::PathBuf::from(format!(
                    "{}/../crates/{c}/src",
                    env!("CARGO_MANIFEST_DIR")
                ))
            })
            .into();
        while let Some(path) = stack.pop() {
            if path.is_dir() {
                stack.extend(std::fs::read_dir(&path).unwrap().map(|e| e.unwrap().path()));
            } else if path.extension().is_some_and(|e| e == "rs") {
                said += &std::fs::read_to_string(&path).unwrap();
            }
        }
        let en = parse(CATALOGS[0].3);
        // `emit_skip` puts its reason in.
        said += "Skipped (unavailable): Skipped (sign-in needed): Skipped (its server did not answer): ";
        for reason in ["unavailable", "sign-in needed", "its server did not answer"] {
            assert!(said.contains(&format!("\"{reason}\"")), "{reason}");
        }
        for (key, english) in en["engine"].as_object().unwrap() {
            for piece in english.as_str().unwrap().split(['{', '}']).step_by(2) {
                assert!(said.contains(piece), "engine.{key}: nothing says {piece:?}");
            }
        }
    }

    #[test]
    fn a_language_is_found_by_its_id() {
        assert_eq!(locales()[0], ("en", "English", "English"));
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
        for (id, _, _, json) in CATALOGS {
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
        let en = parse(CATALOGS[0].3);
        let sections: Vec<&str> = en.as_object().unwrap().keys().map(String::as_str).collect();
        let mut stack = vec![std::path::PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/src"))];
        let mut checked = 0;
        while let Some(path) = stack.pop() {
            if path.is_dir() {
                stack.extend(std::fs::read_dir(&path).unwrap().map(|e| e.unwrap().path()));
                continue;
            }
            if path.extension().is_none_or(|e| e != "rs") {
                continue; // a test's data file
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
