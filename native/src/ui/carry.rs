//! The Tauri app's look, pins and saved library, carried over once (D120). That app keeps them in
//! its webview's storage, and since 1.6 copies them into the shared database at every start
//! (`backup::AUTO_WEB_PREFS_KEY`, keyed as localStorage keys them). Someone who never ran 1.6 (a
//! package or a download straight to 2.0) has no copy: WebKit's own file is read then, on Linux and
//! macOS (D143). Windows' webview keeps a LevelDB, which nothing here reads.
//!
//! The first start that finds either writes each value this app understands into its own `native_`
//! row, never over one already set here, and logs what it left out. Nothing is guessed.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use innertube::BrowseItem;
use limusic_core::db::Db;
use limusic_core::{backup, home_layout, saved, shortcuts};
use serde_json::{json, Map, Value};

use super::search::recent;
use super::{
    columns, detail, effects, lyrics, now, playlists, sidebar, sort, theater, together, wallpaper,
    zoom,
};
use crate::theme;

/// Set once the carry has run on this profile: it never runs twice.
pub const DONE_KEY: &str = "native_classic_carried";
/// The same for how its lyrics looked (Enhanced Lyrics), which 2.0.0 had nothing to match with: a
/// profile carried before then gets those alone, once (D151).
const LOOK_DONE_KEY: &str = "native_classic_lyrics_carried";

/// What the Tauri app 1.6 copies (`WEB_PREF_KEYS` in its webprefs.ts).
const WEB_KEYS: [&str; 17] = [
    "mode-watcher-mode",
    "primary-theme",
    "custom-theme",
    "appearance",
    "zoom",
    "limusic_locale",
    "limusic:personal",
    "sidebar_collapsed",
    "track_columns",
    "lyrics_size",
    "lyrics_romanized",
    "lyrics_translated",
    "playlist_sort",
    "new_playlist_where",
    "playlist_suggestions_hidden",
    "limusic:effect-presets",
    "lt_name",
];

/// The Tauri app's pin limit (`MAX_PINS` in personal.ts).
const MAX_PINS: usize = 3;
/// The Tauri app's interface face "System" (`FONTS` in theme.svelte.ts).
const SYSTEM_STACK: &str = "ui-sans-serif";

/// Carries the Tauri app's preferences over, if that app has left them here and this profile has
/// not had them yet. Before anything reads its settings: the theme, the fonts, the zoom.
pub fn run(db: &Db, data_dir: &Path, fonts_dir: &Path) {
    let first = db.get_setting(DONE_KEY).is_none();
    if !first && db.get_setting(LOOK_DONE_KEY).is_some() {
        return;
    }
    let web: BTreeMap<String, String> = match db.get_setting(backup::AUTO_WEB_PREFS_KEY) {
        Some(raw) => match serde_json::from_str(&raw) {
            Ok(web) => web,
            Err(e) => {
                tracing::warn!("carry: the Tauri app's preferences do not read: {e}");
                return;
            }
        },
        // The Tauri app before 1.6, or never run on this profile: then the next start looks again.
        None => match webview_files(data_dir).iter().find_map(|f| webview_prefs(f)) {
            Some(web) => web,
            None => return,
        },
    };
    let mut plan = Plan::default();
    let fonts = if first { adopt_fonts(&web, fonts_dir, &mut plan) } else { HashMap::default() };
    plan.read(&web, &fonts);
    if !first {
        plan.rows.retain(|(key, _)| lyrics::LOOK_KEYS.contains(key));
        plan.left.clear();
    }
    let (mut wrote, mut kept) = (0, 0);
    for (key, value) in &plan.rows {
        if db.get_setting(key).is_some() {
            kept += 1;
        } else {
            db.set_setting(key, value);
            wrote += 1;
        }
    }
    for why in &plan.left {
        tracing::info!("carry: left out {why}");
    }
    tracing::info!("carry: {wrote} preferences taken from the Tauri app, {kept} already set here");
    if first {
        db.set_setting(DONE_KEY, &crate::version());
    }
    db.set_setting(LOOK_DONE_KEY, &crate::version());
}

/// Where the Tauri app's webview keeps localStorage: a file per site it showed.
fn webview_files(data_dir: &Path) -> Vec<PathBuf> {
    match std::env::consts::OS {
        "linux" => vec![data_dir.join("localstorage/tauri_localhost_0.localstorage")],
        "macos" => {
            // .../WebsiteData/<store>/<hash>/<hash>/LocalStorage/localstorage.sqlite3, the folders
            // between changing with the macOS version. Beside Application Support, which holds the
            // profile, so a test's folder has none.
            let Some(library) = data_dir.ancestors().nth(2) else { return vec![] };
            let mut found = vec![];
            let mut dirs = vec![(library.join("WebKit/com.limusic.desktop"), 0)];
            while let Some((dir, depth)) = dirs.pop() {
                for path in std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path())
                {
                    if path.ends_with("localstorage.sqlite3") {
                        found.push(path);
                    } else if depth < 7 && path.is_dir() {
                        dirs.push((path, depth + 1));
                    }
                }
            }
            found
        }
        _ => vec![],
    }
}

/// The preferences in one of them. `None` for another site's: the sign-in window's have none.
fn webview_prefs(file: &Path) -> Option<BTreeMap<String, String>> {
    if !file.is_file() {
        return None;
    }
    let web = backup::webkit_storage(file, &WEB_KEYS)
        .inspect_err(|e| tracing::warn!("carry: {} does not read: {e}", file.display()))
        .ok()?;
    (!web.is_empty()).then_some(web)
}

/// The rows to write, and what was left out and why.
#[derive(Default, Debug)]
struct Plan {
    rows: Vec<(&'static str, String)>,
    left: Vec<String>,
}

impl Plan {
    fn put(&mut self, key: &'static str, value: impl Into<String>) {
        self.rows.push((key, value.into()));
    }

    fn skip(&mut self, what: impl Into<String>) {
        self.left.push(what.into());
    }

    fn flag(&mut self, key: &'static str, on: bool) {
        self.put(key, if on { "1" } else { "0" });
    }

    /// `fonts`: the Tauri app's family for each font file it loaded, to the family that file adds
    /// here ([`adopt_fonts`]).
    fn read(&mut self, web: &BTreeMap<String, String>, fonts: &HashMap<String, String>) {
        for (key, raw) in web {
            let raw = raw.as_str();
            match key.as_str() {
                "primary-theme" => self.preset(raw),
                "custom-theme" => self.custom(raw, fonts),
                "appearance" => self.appearance(raw),
                // Not copied by the Tauri app before S4 names it in `WEB_PREF_KEYS`; read once it is.
                "mode-watcher-mode" => match raw {
                    "light" | "dark" | "system" => self.put(theme::MODE_KEY, raw),
                    _ => self.skip(format!("mode {raw:?}")),
                },
                "zoom" => match raw.parse::<f32>().ok().filter(|z| zoom::LEVELS.contains(z)) {
                    Some(z) => self.put(zoom::KEY, z.to_string()),
                    None => self.skip(format!("zoom {raw:?}")),
                },
                "track_columns" => self.columns(raw),
                "lyrics_size" => {
                    match raw.parse::<f32>().ok().filter(|s| lyrics::SIZES.contains(s)) {
                        Some(s) => self.put(lyrics::SIZE_KEY, s.to_string()),
                        None => self.skip(format!("lyrics_size {raw:?}")),
                    }
                }
                "lyrics_romanized" => self.switch(lyrics::ROMANIZED_KEY, key, raw),
                "lyrics_translated" => self.switch(lyrics::TRANSLATED_KEY, key, raw),
                "sidebar_collapsed" => self.switch(sidebar::FOLDED_KEY, key, raw),
                "playlist_suggestions_hidden" => match raw {
                    // This app keeps it as a word.
                    "1" => self.put(detail::picks::HIDDEN_KEY, "true"),
                    "0" => self.put(detail::picks::HIDDEN_KEY, "false"),
                    _ => self.skip(format!("{key} {raw:?}")),
                },
                "playlist_sort" => self.sorts(raw),
                "new_playlist_where" => match raw {
                    "device" | "account" => self.put(playlists::WHERE_KEY, raw),
                    _ => self.skip(format!("{key} {raw:?}")),
                },
                "limusic:effect-presets" => match effects::presets_valid(raw) {
                    true => self.put(effects::PRESETS_KEY, raw),
                    false => self.skip("effect presets: one does not read here"),
                },
                "lt_name" => {
                    let name = raw.trim();
                    if !name.is_empty() && name.chars().count() <= together::NAME_MAX {
                        self.put(together::NAME_KEY, name);
                    }
                }
                "limusic:personal" => self.personal(raw),
                // The language is a setting both apps share already.
                "limusic_locale" => {}
                other => self.skip(format!("{other}: nothing here keeps it")),
            }
        }
    }

    fn switch(&mut self, to: &'static str, key: &str, raw: &str) {
        match raw {
            "1" | "0" => self.put(to, raw),
            _ => self.skip(format!("{key} {raw:?}")),
        }
    }

    fn preset(&mut self, raw: &str) {
        match raw {
            _ if theme::PRESETS.iter().any(|(id, _)| *id == raw) => self.put(theme::THEME_KEY, raw),
            _ => self.skip(format!("theme {raw:?}")),
        }
    }

    /// `Custom` in theme.svelte.ts: null is the preset's, and stays unset here.
    fn custom(&mut self, raw: &str, fonts: &HashMap<String, String>) {
        let Some(c) = object(raw) else { return self.skip("custom-theme: not an object") };
        match c.get("accent") {
            Some(Value::String(hex)) if theme::parse_hex(hex).is_some() => {
                self.put(theme::ACCENT_KEY, hex.to_lowercase())
            }
            None | Some(Value::Null) => {}
            Some(other) => self.skip(format!("accent {other}")),
        }
        for (name, key, range) in
            [("hue", theme::HUE_KEY, 0.0..=360.), ("radius", theme::RADIUS_KEY, 0.0..=1.5)]
        {
            match c.get(name) {
                Some(Value::Number(n)) if n.as_f64().is_some_and(|v| range.contains(&v)) => {
                    self.put(key, n.to_string())
                }
                None | Some(Value::Null) => {}
                Some(other) => self.skip(format!("{name} {other}")),
            }
        }
        for (name, key) in [("fontSans", theme::SANS_KEY), ("fontHeading", theme::HEADING_KEY)] {
            match c.get(name).and_then(Value::as_str).filter(|v| !v.trim().is_empty()) {
                Some(css) => match face(css, fonts) {
                    Some(face) => self.put(key, face),
                    None => self.skip(format!("{name} {css:?}")),
                },
                None => {}
            }
        }
    }

    /// The `appearance` object: the switches this app has, by the names it keeps them under.
    fn appearance(&mut self, raw: &str) {
        let Some(a) = object(raw) else { return self.skip("appearance: not an object") };
        let switches = [
            ("classicPlayer", now::CLASSIC_KEY),
            ("tabbedPlayer", now::TABBED_KEY),
            ("playerAlbum", now::ALBUM_KEY),
            ("coverLyric", now::COVER_KEY),
            ("coverLyricRomanized", lyrics::COVER_ROMAN_KEY),
            ("emptyClickTogglesPlayer", now::EMPTY_CLICK_KEY),
            ("openPlayerOnPlay", now::OPEN_ON_PLAY_KEY),
            ("artworkBackground", now::ARTWORK_BG_KEY),
            ("blurPlaylistHeader", detail::BLUR_HEADER_KEY),
            ("nowPlayingPill", detail::NOW_PILL_KEY),
            ("artworkAccent", theme::ARTWORK_KEY),
            ("matugen", wallpaper::KEY),
            ("theaterLyrics", theater::LYRICS_KEY),
            ("theaterQueue", theater::QUEUE_KEY),
            ("theaterClock", theater::CLOCK_KEY),
        ];
        for (name, value) in &a {
            if let Some((_, key)) = switches.iter().find(|(n, _)| n == name) {
                match value.as_bool() {
                    Some(on) => self.flag(key, on),
                    None => self.skip(format!("{name} {value}")),
                }
                continue;
            }
            match (name.as_str(), value) {
                (n, _) if n.starts_with("lyrics") || n.starts_with("enhancedLyrics") => {}
                ("theaterClockSide", Value::String(s)) if s == "left" || s == "right" => {
                    self.put(theater::CLOCK_SIDE_KEY, s.as_str())
                }
                ("theaterClockFormat", Value::String(s))
                    if ["auto", "12", "24"].contains(&&**s) =>
                {
                    self.put(theater::CLOCK_FORMAT_KEY, s.as_str())
                }
                _ => self.skip(format!("appearance.{name}")),
            }
        }
        self.lyrics_look(&a);
    }

    /// Enhanced Lyrics, in the display panel's terms (D151). With its switch off, what is stored
    /// under it is only that app's defaults.
    fn lyrics_look(&mut self, a: &Map<String, Value>) {
        let on = |name: &str| a.get(name).and_then(Value::as_bool) == Some(true);
        // #825's switch is the Highlight's Line here (D115); off is this app's default.
        let whole = on("lyricsWholeLine");
        if whole {
            self.put(lyrics::FILL_KEY, "line");
        }
        if !on("enhancedLyrics") {
            return;
        }
        if on("enhancedLyricsLineSync") {
            self.put(lyrics::GUESS_KEY, "1");
        }
        match a.get("lyricsStyle").and_then(Value::as_str) {
            Some(style @ ("crisp" | "word")) if !whole => self.put(lyrics::FILL_KEY, style),
            Some("accent") => self.put(lyrics::TINT_KEY, "1"),
            _ => {}
        }
        // The names are the same, and what is out of range or unknown reads as the default.
        if let Some(anim) = a.get("lyricsAnim").and_then(Value::as_str) {
            self.put(lyrics::ANIM_KEY, anim);
        }
        for (name, key) in
            [("lyricsAnimStrength", lyrics::STRENGTH_KEY), ("lyricsGlow", lyrics::GLOW_KEY)]
        {
            if let Some(percent) = a.get(name).and_then(Value::as_f64) {
                self.put(key, percent.to_string());
            }
        }
    }

    fn columns(&mut self, raw: &str) {
        let Ok(names) = serde_json::from_str::<Vec<String>>(raw) else {
            return self.skip(format!("track_columns {raw:?}"));
        };
        let (known, other): (Vec<String>, Vec<String>) =
            names.into_iter().partition(|n| columns::COLUMNS.iter().any(|c| c.name() == n));
        for name in other {
            // Duration: this app always shows a song's length.
            self.skip(format!("column {name:?}"));
        }
        self.put(columns::KEY, json!(known).to_string());
    }

    /// `{playlist: {sort, desc}}`, the same shape here; an order this app does not have is left out.
    fn sorts(&mut self, raw: &str) {
        let Some(all) = object(raw) else { return self.skip("playlist_sort: not an object") };
        let mut out = Map::new();
        for (id, entry) in all {
            let sort = entry.get("sort").and_then(Value::as_str);
            match sort.filter(|s| sort::Key::parse(s).is_some()) {
                Some(sort) => {
                    let desc = entry.get("desc").and_then(Value::as_bool).unwrap_or(false);
                    out.insert(id, json!({ "sort": sort, "desc": desc }));
                }
                None => self.skip(format!("playlist sort {entry}")),
            }
        }
        if !out.is_empty() {
            self.put(sort::STORE, Value::Object(out).to_string());
        }
    }

    /// `limusic:personal`: the saved library, the pins, the Shortcuts, Edit Home and the recent
    /// searches. The searches come with their removals: a linked device that was away when the list
    /// was cleared there would bring it all back here (D158). Recents stay there.
    fn personal(&mut self, raw: &str) {
        let Some(p) = object(raw) else { return self.skip("limusic:personal: not an object") };
        let cards = |name: &str, keep: &dyn Fn(&Value, &BrowseItem) -> bool| -> Vec<BrowseItem> {
            let mut out: Vec<BrowseItem> = Vec::new();
            for v in p.get(name).and_then(Value::as_array).into_iter().flatten() {
                let Ok(card) = serde_json::from_value::<BrowseItem>(v.clone()) else { continue };
                if !card.id.is_empty() && keep(v, &card) && !out.iter().any(|c| c.id == card.id) {
                    out.push(BrowseItem { play_count: None, ..card });
                }
            }
            out
        };
        let saved = cards("saved", &|_, c| saved::savable(c.kind));
        // `manual: false` is a tile the old auto-seeding build put there, which that app drops.
        let picks = cards("picks", &|v, c| {
            v.get("manual") != Some(&Value::Bool(false))
                && matches!(c.kind, "song" | "album" | "playlist" | "artist")
        });
        let pins: Vec<BrowseItem> = p
            .get("pins")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .take(MAX_PINS)
            .map(|id| {
                let known = saved.iter().chain(&picks).find(|c| c.id == id && c.kind == "playlist");
                // Only playlists were pinned there. One met nowhere else waits for the library to
                // name it (`Sidebar::pinned`).
                known.cloned().unwrap_or_else(|| stub(id))
            })
            .collect();
        if !saved.is_empty() {
            self.put(saved::KEY, json!(saved).to_string());
        }
        if !pins.is_empty() {
            self.put(sidebar::PINS_KEY, json!(pins).to_string());
        }
        if !picks.is_empty() {
            let picks = &picks[..picks.len().min(shortcuts::MOST)];
            self.put(shortcuts::KEY, json!(picks).to_string());
        }
        let searches = recent::Marks::classic(&p, recent::now());
        if !searches.is_empty() {
            self.put(recent::KEY, searches.wire().to_string());
        }
        if let Some(home) = p.get("home").and_then(Value::as_object) {
            self.home(home);
        }
    }

    /// Edit Home: the same section keys; `backdrop` is the header's light here.
    fn home(&mut self, h: &Map<String, Value>) {
        let keys = |name: &str| -> Vec<String> {
            let list = h.get(name).and_then(Value::as_array).into_iter().flatten();
            list.filter_map(Value::as_str).map(str::to_owned).collect()
        };
        let flag = |name: &str| h.get(name).and_then(Value::as_bool).unwrap_or(true);
        let layout = home_layout::Layout {
            order: arranged(keys("order")),
            hidden: keys("hidden"),
            chips: flag("chips"),
            light: flag("backdrop"),
        };
        match h.get("cards").and_then(Value::as_str) {
            None | Some("medium") => {}
            Some(size) => self.skip(format!("Home's card size {size:?}")),
        }
        if !layout.is_default() {
            self.put(home_layout::KEY, json!(layout).to_string());
        }
    }
}

fn object(raw: &str) -> Option<Map<String, Value>> {
    match serde_json::from_str(raw) {
        Ok(Value::Object(map)) => Some(map),
        _ => None,
    }
}

/// A pinned playlist known by its id alone.
fn stub(id: &str) -> BrowseItem {
    serde_json::from_value(json!({ "kind": "playlist", "id": id, "title": "" }))
        .expect("a playlist card")
}

/// Home's order as the Tauri app reads it (`hydrate`: Familiar after Jump back in, Shortcuts on
/// top), with this app's own rows where Home puts them: Top picks under Shortcuts, then Heavy
/// rotation, Latest and This hour after the familiar artists. Unranked, they would sink to the end.
fn arranged(mut order: Vec<String>) -> Vec<String> {
    if order.is_empty() {
        return order;
    }
    let has = |o: &[String], k: &str| o.iter().any(|x| x == k);
    if !has(&order, "@familiar") {
        let at = order.iter().position(|k| k == "@recent").map_or(order.len(), |i| i + 1);
        order.insert(at, "@familiar".into());
    }
    if !has(&order, "@shortcuts") {
        order.insert(0, "@shortcuts".into());
    }
    for (anchor, key) in [
        ("@shortcuts", "@picks"),
        ("@familiar", "@rotation"),
        ("@rotation", "@latest"),
        ("@latest", "@hour"),
    ] {
        if !has(&order, key) {
            let at = order.iter().position(|k| k == anchor).map_or(order.len(), |i| i + 1);
            order.insert(at, key.into());
        }
    }
    order
}

/// A font value of the Tauri app (`FONTS`, or a loaded file's `'<name>', sans-serif`) as this
/// app's family name.
fn face(css: &str, fonts: &HashMap<String, String>) -> Option<String> {
    let first = css.split(',').next()?.trim().trim_matches('\'');
    if first == SYSTEM_STACK {
        return Some("System".into());
    }
    theme::face(css).map(str::to_owned).or_else(|| fonts.get(first).cloned())
}

/// The font files the Tauri app loaded, copied into this app's fonts folder (which is its list):
/// its family for each (`fileFamily`, the file's name) to the family the file adds here.
fn adopt_fonts(
    web: &BTreeMap<String, String>,
    dir: &Path,
    plan: &mut Plan,
) -> HashMap<String, String> {
    let files = web.get("custom-theme").and_then(|raw| object(raw)).and_then(|c| {
        let list = c.get("fontFiles")?.as_array()?.clone();
        Some(list.into_iter().filter_map(|v| v.as_str().map(PathBuf::from)).collect::<Vec<_>>())
    });
    let mut out = HashMap::new();
    for path in files.unwrap_or_default() {
        match theme::adopt_font_file(&path, dir) {
            Ok(family) => drop(out.insert(file_family(&path), family)),
            Err(e) => plan.skip(format!("font file: {e}")),
        }
    }
    out
}

/// `fileFamily` in theme.svelte.ts: the file's name without its extension or anything CSS-unsafe.
fn file_family(path: &Path) -> String {
    let name = path.file_stem().map(|s| s.to_string_lossy()).unwrap_or_default();
    let safe: String =
        name.chars().filter(|c| c.is_alphanumeric() || matches!(c, '_' | ' ' | '-')).collect();
    match safe.trim() {
        "" => "Custom font".into(),
        s => s.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A Tauri 1.6 profile's copy (the maintainer's, 2026-12-19), names, paths and ids replaced,
    /// recents and searches cut, a saved library and pins added.
    const SNAPSHOT: &str = include_str!("carry/classic-1.6.json");

    fn web() -> BTreeMap<String, String> {
        serde_json::from_str(SNAPSHOT).unwrap()
    }

    fn plan() -> Plan {
        let fonts = HashMap::from([("Terminal Propo-Regular".into(), "Terminal Propo".into())]);
        let mut p = Plan::default();
        p.read(&web(), &fonts);
        p
    }

    fn row(p: &Plan, key: &str) -> Option<String> {
        p.rows.iter().find(|(k, _)| *k == key).map(|(_, v)| v.clone())
    }

    fn db_with(p: &Plan) -> Db {
        let db = Db::open(Path::new(":memory:")).unwrap();
        for (k, v) in &p.rows {
            db.set_setting(k, v);
        }
        db
    }

    #[test]
    fn recent_searches_come_with_their_removals() {
        let read = |personal: Value| {
            let mut p = Plan::default();
            p.personal(&personal.to_string());
            row(&p, recent::KEY).map(|v| serde_json::from_str::<Value>(&v).unwrap())
        };
        let (kept, gone) = (json!([{ "q": "a", "at_ms": 7 }]), json!([{ "q": "b", "at_ms": 8 }]));
        let got =
            read(json!({ "searches": kept, "searchesRemoved": gone, "searchesClearedAt": 5 }));
        assert_eq!(got, Some(json!({ "items": kept, "removed": gone, "cleared_at_ms": 5 })));
        // Before linked devices a search was its words alone.
        let old = read(json!({ "searches": ["new", "older"] })).unwrap();
        assert_eq!(
            (&old["items"][0]["q"], &old["items"][1]["q"]),
            (&json!("new"), &json!("older"))
        );
        assert_eq!(read(json!({ "searches": [] })), None);
    }

    #[test]
    fn the_theme_and_its_custom_layer_read_back() {
        let p = plan();
        assert_eq!(row(&p, theme::THEME_KEY).as_deref(), Some("catppuccin"));
        let custom = theme::Custom::load(&db_with(&p));
        assert_eq!(custom.accent.as_deref(), Some("#d68bf9"));
        assert_eq!(custom.radius, Some(0.75));
        assert_eq!(custom.hue, None, "null stays the preset's");
        assert_eq!(custom.sans.as_deref(), Some("IBM Plex Sans"));
        assert_eq!(
            custom.heading.as_deref(),
            Some("Terminal Propo"),
            "a loaded file, by its family"
        );
    }

    #[test]
    fn material_you_comes_over_and_an_unknown_font_is_left_out() {
        let mut w = web();
        w.insert("primary-theme".into(), "material".into());
        w.insert("custom-theme".into(), r#"{"fontSans":"'Gone', sans-serif"}"#.into());
        let mut p = Plan::default();
        p.read(&w, &HashMap::new());
        assert_eq!(row(&p, theme::THEME_KEY).as_deref(), Some("material"));
        assert_eq!(row(&p, theme::SANS_KEY), None);
        assert!(p.left.iter().any(|l| l.contains("Gone")));
        let mut w = web();
        w.insert(
            "custom-theme".into(),
            r#"{"fontSans":"ui-sans-serif, system-ui, sans-serif"}"#.into(),
        );
        let mut p = Plan::default();
        p.read(&w, &HashMap::new());
        assert_eq!(row(&p, theme::SANS_KEY).as_deref(), Some("System"));
    }

    #[test]
    fn the_player_switches_read_back() {
        let p = plan();
        let db = db_with(&p);
        assert_eq!(db.get_setting(now::CLASSIC_KEY).as_deref(), Some("1"));
        assert_eq!(db.get_setting(now::TABBED_KEY).as_deref(), Some("0"));
        assert_eq!(db.get_setting(now::ALBUM_KEY).as_deref(), Some("1"));
        assert_eq!(db.get_setting(now::OPEN_ON_PLAY_KEY).as_deref(), Some("1"));
        assert_eq!(db.get_setting(now::ARTWORK_BG_KEY).as_deref(), Some("1"));
        assert_eq!(db.get_setting(detail::BLUR_HEADER_KEY).as_deref(), Some("0"));
        assert_eq!(db.get_setting(theater::CLOCK_KEY).as_deref(), Some("1"));
        assert_eq!(db.get_setting(theater::CLOCK_SIDE_KEY).as_deref(), Some("left"));
        assert_eq!(db.get_setting(theater::CLOCK_FORMAT_KEY).as_deref(), Some("24"));
        assert_eq!(db.get_setting(wallpaper::KEY).as_deref(), Some("0"));
    }

    #[test]
    fn the_lyrics_read_back() {
        let prefs = lyrics::Prefs::load(&db_with(&plan()));
        assert_eq!(prefs.size, 1.15);
        assert!(prefs.romanized && !prefs.translated && prefs.cover_romanized);
        assert_eq!(prefs.fill, lyrics::Fill::Line);
        assert_eq!(row(&plan(), lyrics::ANIM_KEY), None, "Enhanced Lyrics was off");
    }

    /// Someone who had Enhanced Lyrics on and is already on this app from before it had any: the
    /// lyrics' look comes over, once, and nothing else is touched.
    #[test]
    fn enhanced_lyrics_come_over_to_a_profile_already_carried() {
        let mut w = web();
        w.insert(
            "appearance".into(),
            json!({
                "classicPlayer": true, "enhancedLyrics": true, "enhancedLyricsLineSync": true,
                "lyricsAnim": "wave", "lyricsStyle": "crisp", "lyricsAnimStrength": 150,
                "lyricsGlow": 40, "lyricsWholeLine": false,
            })
            .to_string(),
        );
        let db = db_with(&Plan::default());
        db.set_setting(backup::AUTO_WEB_PREFS_KEY, &json!(w).to_string());
        db.set_setting(DONE_KEY, "2.0.0");
        let nowhere = Path::new("/nonexistent");
        run(&db, nowhere, nowhere);
        let prefs = lyrics::Prefs::load(&db);
        assert_eq!((prefs.fill, prefs.anim), (lyrics::Fill::Crisp, lyrics::Anim::Wave));
        assert_eq!((prefs.strength, prefs.glow, prefs.guess), (150., 40., true));
        assert_eq!(prefs.tint, lyrics::Tint::Text);
        assert_eq!(db.get_setting(now::CLASSIC_KEY), None);

        db.set_setting(lyrics::ANIM_KEY, "none");
        run(&db, nowhere, nowhere);
        assert_eq!(lyrics::Prefs::load(&db).anim, lyrics::Anim::None, "never twice");
    }

    #[test]
    fn zoom_columns_and_small_switches_read_back() {
        let p = plan();
        assert_eq!(row(&p, zoom::KEY).as_deref(), Some("1.25"));
        assert_eq!(row(&p, columns::KEY).as_deref(), Some(r#"["album","added","plays","by"]"#));
        assert!(p.left.iter().any(|l| l == "column \"duration\""));
        assert_eq!(row(&p, sidebar::FOLDED_KEY).as_deref(), Some("1"));
        assert_eq!(row(&p, detail::picks::HIDDEN_KEY).as_deref(), Some("true"));
        assert_eq!(row(&p, playlists::WHERE_KEY).as_deref(), Some("device"));
        assert_eq!(row(&p, together::NAME_KEY).as_deref(), Some("Sam"));
        assert!(effects::presets_valid(&row(&p, effects::PRESETS_KEY).unwrap()));
    }

    #[test]
    fn playlist_sorts_keep_the_orders_this_app_has() {
        let sorts: Value = serde_json::from_str(&row(&plan(), sort::STORE).unwrap()).unwrap();
        assert_eq!(sorts["VLPLaaa"], json!({ "sort": "plays", "desc": false }));
        assert_eq!(sorts["LOCALPLAYLIST:1"], json!({ "sort": "default", "desc": false }));
        assert!(sorts.get("VLPLbad").is_none(), "an order this app lacks");
    }

    #[test]
    fn the_saved_library_pins_and_shortcuts_come_over() {
        let p = plan();
        let db = db_with(&p);
        let saved: Vec<String> = saved::list(&db).into_iter().map(|c| c.id).collect();
        assert_eq!(saved, ["MPREalbum", "UCartist", "VLPLsaved"], "a song is not saved");
        let pins: Vec<BrowseItem> =
            serde_json::from_str(&db.get_setting(sidebar::PINS_KEY).unwrap()).unwrap();
        assert_eq!(pins[0].title, "Saved list", "a saved playlist's card");
        assert_eq!((pins[1].id.as_str(), pins[1].title.as_str()), ("VLPLmine", ""));
        let picks: Vec<String> = shortcuts::list(&db).into_iter().map(|c| c.id).collect();
        assert_eq!(picks, ["LIMUSIC_ON_REPEAT", "MPREpick"], "the seeded tile is dropped");
    }

    #[test]
    fn home_keeps_its_order_with_this_apps_rows_in_place() {
        let layout = home_layout::load(&db_with(&plan()));
        assert_eq!(
            layout.order[..10],
            [
                "@shortcuts",
                "@picks",
                "quick_picks",
                "@recent",
                "@familiar",
                "@rotation",
                "@latest",
                "@hour",
                "@forgotten",
                "from_library",
            ]
        );
        assert_eq!(layout.hidden, ["An Artist"]);
        assert!(layout.chips && !layout.light);
    }

    #[test]
    fn a_file_name_is_the_tauri_apps_family() {
        assert_eq!(file_family(Path::new("/f/Big Blue-Term_437.ttf")), "Big Blue-Term_437");
        assert_eq!(file_family(Path::new("/f/(é).otf")), "é");
        assert_eq!(file_family(Path::new("/f/().otf")), "Custom font");
    }

    #[test]
    fn it_runs_once_and_never_over_a_setting_made_here() {
        let dir = std::env::temp_dir().join(format!("limusic-carry-{}", std::process::id()));
        let db = Db::open(Path::new(":memory:")).unwrap();
        run(&db, &dir, &dir);
        assert_eq!(db.get_setting(DONE_KEY), None, "no copy yet: it looks again next start");
        db.set_setting(backup::AUTO_WEB_PREFS_KEY, SNAPSHOT);
        db.set_setting(theme::THEME_KEY, "neon");
        run(&db, &dir, &dir);
        assert_eq!(db.get_setting(theme::THEME_KEY).as_deref(), Some("neon"));
        assert_eq!(db.get_setting(zoom::KEY).as_deref(), Some("1.25"));
        assert!(db.get_setting(DONE_KEY).is_some());
        db.delete_setting(zoom::KEY);
        run(&db, &dir, &dir);
        assert_eq!(db.get_setting(zoom::KEY), None, "once only");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The file WebKitGTK writes for the Tauri app, as one from 1.5.0 looks (`webview.localstorage`,
    /// made from `SNAPSHOT` with the same table and encoding).
    #[test]
    #[cfg(target_os = "linux")]
    fn someone_who_never_ran_1_6_keeps_their_look() {
        let dir = std::env::temp_dir().join(format!("limusic-carry-webkit-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("localstorage")).unwrap();
        let file = dir.join("localstorage/tauri_localhost_0.localstorage");
        std::fs::write(&file, include_bytes!("carry/webview.localstorage")).unwrap();
        let here = Db::open(Path::new(":memory:")).unwrap();
        run(&here, &dir, &dir);
        let copied = Db::open(Path::new(":memory:")).unwrap();
        copied.set_setting(backup::AUTO_WEB_PREFS_KEY, SNAPSHOT);
        run(&copied, &dir, &dir);
        assert!(here.get_setting(DONE_KEY).is_some());
        for (key, _) in plan().rows {
            assert_eq!(here.get_setting(key), copied.get_setting(key), "{key}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_loaded_font_file_is_copied_and_named_by_its_family() {
        let dir = std::env::temp_dir().join(format!("limusic-carry-fonts-{}", std::process::id()));
        let src = dir.join("src");
        std::fs::create_dir_all(&src).unwrap();
        let file = src.join("My Font.ttf");
        std::fs::write(&file, include_bytes!("../../assets/fonts/IBMPlexSans-500.ttf")).unwrap();
        let web = BTreeMap::from([(
            "custom-theme".to_owned(),
            json!({ "fontFiles": [file, src.join("gone.ttf")] }).to_string(),
        )]);
        let mut p = Plan::default();
        let fonts = adopt_fonts(&web, &dir.join("fonts"), &mut p);
        assert_eq!(fonts.get("My Font").map(String::as_str), Some("IBM Plex Sans"));
        assert!(dir.join("fonts/My Font.ttf").exists());
        assert!(p.left.iter().any(|l| l.contains("gone.ttf")));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
