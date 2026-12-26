//! Scrobble rules and edits from other scrobblers (#327): Pano Scrobbler's export and Web
//! Scrobbler's three (edited tracks, regex edits, blocked tags), read into this app's own rules and
//! edits. Offline, and nothing is written here: [`read_file`] says what a file holds,
//! [`Import::merge`] folds it into a config, and the window runs that on a copy for its preview.
//!
//! The formats are what the two projects' source writes: Pano's `ImExporter.kt`, `RegexEdit.kt`,
//! `SimpleEdit.kt`, `BlockedMetadata.kt` and how their DAOs apply them; Web Scrobbler's
//! `util/regex.ts`, `saved-edits.model.ts` and `blocked-tags.ts`. An entry that would do something
//! else here than it did there is left out with a [`Why`], never bent into the nearest rule.

use std::collections::{HashMap, HashSet};
use std::io::Read as _;
use std::path::Path;

use serde_json::{Map, Value};

use crate::lastfm::{Edit, Rule, ScrobbleConfig};

/// Pano pretty-prints about 450 bytes an edit: room for more than [`MAX_EDITS`] of them.
const MAX_BYTES: u64 = 8 * 1024 * 1024;
/// What Pano itself allows, and what Settings can still draw and compile without a wait.
const MAX_RULES: usize = 300;
const MAX_EDITS: usize = 10_000;
/// No name or pattern is this long; a line this long would stall the window that draws it.
const MAX_CHARS: usize = 1_000;
/// The engine matches in linear time, so no pattern can run away. What a hostile one can still do
/// is take long to build (`(\w{99}){99}`): a real rule needs 8 to 256 KB, and 1 MB builds in 7 ms.
const MAX_PATTERN: usize = 1024 * 1024;

/// Which app wrote the file.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Source {
    Pano,
    WebScrobbler,
}

impl Source {
    pub fn name(self) -> &'static str {
        match self {
            Source::Pano => "Pano Scrobbler",
            Source::WebScrobbler => "Web Scrobbler",
        }
    }
}

/// Why a file is refused whole.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Refused {
    Empty,
    TooBig,
    /// Not readable, not UTF-8, or JSON that breaks off.
    Broken,
    /// Fine as a file, but neither app's export.
    Unknown,
    /// An export with no rules, edits or blocks in it (Pano's settings or history export).
    Nothing,
}

/// Why one entry of a file cannot come over.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Why {
    /// Tests or changes several fields at once, or one other than the one it tests.
    Fields,
    /// Asks for the album artist, which is not sent from here.
    AlbumArtist,
    /// Stops a scrobble by pattern: only an edit stops one here.
    Block,
    /// Ends the list when it matches, with rules after it.
    Stops,
    /// Meant for apps other than this one or YouTube.
    Apps,
    /// Lookarounds, back references and the like, or a pattern too big to run.
    Pattern,
    /// One of Pano's built-in presets, in its older exports.
    Preset,
    /// Empties the album: an edit's empty field keeps it here.
    NoAlbum,
    /// A Web Scrobbler edit from another site, under a hash that names no song.
    Site,
    /// Another entry of the same file is for the same song.
    Twice,
    /// Past [`MAX_RULES`] or [`MAX_EDITS`].
    Many,
    /// Damaged, or with nothing to match or change.
    Broken,
}

impl Why {
    /// The last part of its words' key in `en.json` (`settings.scrobbling.import_why_<id>`).
    pub fn id(self) -> &'static str {
        match self {
            Why::Fields => "fields",
            Why::AlbumArtist => "album_artist",
            Why::Block => "block",
            Why::Stops => "stops",
            Why::Apps => "apps",
            Why::Pattern => "pattern",
            Why::Preset => "preset",
            Why::NoAlbum => "no_album",
            Why::Site => "site",
            Why::Twice => "twice",
            Why::Many => "many",
            Why::Broken => "broken",
        }
    }

    pub const ALL: [Why; 12] = [
        Why::Fields,
        Why::AlbumArtist,
        Why::Block,
        Why::Stops,
        Why::Apps,
        Why::Pattern,
        Why::Preset,
        Why::NoAlbum,
        Why::Site,
        Why::Twice,
        Why::Many,
        Why::Broken,
    ];
}

/// An entry that stays behind: what it is called, for the person to find it in the other app.
#[derive(Clone, Debug, PartialEq)]
pub struct Left {
    pub what: String,
    pub why: Why,
}

/// What a file holds that works here, and what does not.
pub struct Import {
    pub source: Source,
    rules: Vec<Rule>,
    edits: Vec<Edit>,
    /// Sorted by reason.
    pub left: Vec<Left>,
}

/// What a merge does to a config.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Counts {
    /// Rules and edits added.
    pub rules: usize,
    pub edits: usize,
    /// Rules and edits that were already there, word for word.
    pub known: usize,
    /// Songs with an edit here that says something else.
    pub differ: usize,
}

type Obj = Map<String, Value>;
type Entry<T> = Result<T, Why>;

/// Read an export. Blocks: call it off the main thread.
pub fn read_file(path: &Path) -> Result<Import, Refused> {
    // `is_file`: a pipe or a device would be read forever.
    if !path.is_file() {
        return Err(Refused::Broken);
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|f| f.take(MAX_BYTES + 1).read_to_end(&mut bytes))
        .map_err(|_| Refused::Broken)?;
    read(&bytes)
}

pub fn read(bytes: &[u8]) -> Result<Import, Refused> {
    if bytes.len() as u64 > MAX_BYTES {
        return Err(Refused::TooBig);
    }
    let text = std::str::from_utf8(bytes).map_err(|_| Refused::Broken)?;
    let text = text.trim_start_matches('\u{feff}').trim();
    if text.is_empty() {
        return Err(Refused::Empty);
    }
    let data = serde_json::from_str(text).map_err(|_| {
        // Not even the start of an export: another kind of file, not a damaged one.
        match text.starts_with(['{', '[']) {
            true => Refused::Broken,
            false => Refused::Unknown,
        }
    })?;
    let mut out = match &data {
        Value::Array(list) if mostly(list.iter(), is_regex_edit) => web_regexes(list),
        Value::Object(o) if PANO_KEYS.iter().any(|k| o.contains_key(*k)) => pano(o)?,
        Value::Object(o) if mostly(o.values(), is_saved_edit) => web_edits(o),
        Value::Object(o) if mostly(o.values(), is_blocked_tags) => web_blocks(o),
        _ => return Err(Refused::Unknown),
    };
    out.trim();
    if out.rules.is_empty() && out.edits.is_empty() && out.left.is_empty() {
        return Err(Refused::Nothing);
    }
    Ok(out)
}

/// Most entries look like it: a damaged one is named later, a file of another app is not ours.
fn mostly<'a>(items: impl Iterator<Item = &'a Value>, is: fn(&Obj) -> bool) -> bool {
    let (mut yes, mut all) = (0, 0);
    for v in items {
        all += 1;
        yes += usize::from(v.as_object().is_some_and(is));
    }
    yes * 2 > all
}

impl Import {
    fn new(source: Source) -> Self {
        Import { source, rules: Vec::new(), edits: Vec::new(), left: Vec::new() }
    }

    fn leave(&mut self, what: String, why: Why) {
        self.left.push(Left { what: what.chars().take(120).collect(), why });
    }

    fn rule(&mut self, what: String, rule: Entry<Rule>) {
        match rule {
            Ok(r) => self.rules.push(r),
            Err(why) => self.leave(what, why),
        }
    }

    fn edit(&mut self, what: String, edit: Entry<Edit>) {
        let long = |e: &Edit| {
            [&e.from_artist, &e.from_title, &e.from_album, &e.artist, &e.title, &e.album]
                .iter()
                .any(|s| s.chars().count() > MAX_CHARS)
        };
        match edit {
            Ok(e) if long(&e) => self.leave(what, Why::Broken),
            Ok(e) => self.edits.push(e),
            Err(why) => self.leave(what, why),
        }
    }

    /// One edit a song, the first, which is the one that would win; and the limits.
    fn trim(&mut self) {
        let mut seen = HashMap::new();
        let edits = std::mem::take(&mut self.edits);
        for e in edits {
            let same = seen.get(&target(&e)).map(|kept: &Edit| same_outcome(kept, &e));
            match same {
                Some(true) => {}
                Some(false) => self.leave(edit_name(&e), Why::Twice),
                None if seen.len() == MAX_EDITS => self.leave(edit_name(&e), Why::Many),
                None => {
                    seen.insert(target(&e), e.clone());
                    self.edits.push(e);
                }
            }
        }
        for r in self.rules.split_off(self.rules.len().min(MAX_RULES)) {
            self.leave(r.find, Why::Many);
        }
        self.left.sort_by_key(|l| l.why);
    }

    /// Fold it into `cfg`, after what is there: the listener's own rules run first and their own
    /// edits win. Where both have an edit for a song, theirs stays unless `replace`.
    pub fn merge(&self, cfg: &mut ScrobbleConfig, replace: bool) -> Counts {
        let mut n = Counts::default();
        let id = |r: &Rule| (r.field.clone(), r.find.clone(), r.replace.clone());
        let mut have: HashSet<_> = cfg.rules.iter().map(id).collect();
        for r in &self.rules {
            if have.insert(id(r)) {
                cfg.rules.push(r.clone());
                n.rules += 1;
            } else {
                n.known += 1;
            }
        }
        let mut at = HashMap::new();
        for (i, e) in cfg.edits.iter().enumerate() {
            at.entry(target(e)).or_insert(i); // the first is the one that applies
        }
        for e in &self.edits {
            let Some(&i) = at.get(&target(e)) else {
                cfg.edits.push(e.clone());
                n.edits += 1;
                continue;
            };
            let mine = &mut cfg.edits[i];
            if same_outcome(mine, e) {
                n.known += 1;
                continue;
            }
            n.differ += 1;
            if replace {
                mine.artist = e.artist.clone();
                mine.title = e.title.clone();
                mine.album = e.album.clone();
                mine.skip = e.skip;
            }
        }
        n
    }
}

/// The song an edit is for: its video, or the names it matches on as `Edit::matches` reads them.
fn target(e: &Edit) -> [String; 3] {
    if !e.key.is_empty() {
        return [e.key.clone(), String::new(), "\0key".into()];
    }
    [&e.from_artist, &e.from_title, &e.from_album].map(|s| s.trim().to_lowercase())
}

fn same_outcome(a: &Edit, b: &Edit) -> bool {
    let of = |e: &Edit| [&e.artist, &e.title, &e.album].map(|s| s.trim().to_owned());
    a.skip == b.skip && (a.skip || of(a) == of(b))
}

fn edit_name(e: &Edit) -> String {
    let name = joined(&[&e.from_artist, &e.from_title, &e.from_album]);
    if name.is_empty() {
        e.key.clone()
    } else {
        name
    }
}

fn joined(parts: &[&str]) -> String {
    parts.iter().filter(|p| !p.trim().is_empty()).copied().collect::<Vec<_>>().join(" · ")
}

fn text<'a>(o: &'a Obj, key: &str) -> &'a str {
    o.get(key).and_then(Value::as_str).unwrap_or("")
}

fn flag(o: &Obj, key: &str, default: bool) -> bool {
    o.get(key).and_then(Value::as_bool).unwrap_or(default)
}

fn some<'a>(o: &'a Obj, key: &str) -> Option<&'a Value> {
    o.get(key).filter(|v| !v.is_null())
}

// --- Pano Scrobbler -------------------------------------------------------------------------

/// `edits` and `regex_edits` are what its older versions wrote, and it still reads.
const PANO_KEYS: [&str; 5] =
    ["pano_version", "simple_edits", "regex_rules", "blocked_metadata", "regex_edits"];

fn pano(o: &Obj) -> Result<Import, Refused> {
    let mut out = Import::new(Source::Pano);
    let list = |keys: &[&str]| match keys.iter().find_map(|k| some(o, k)) {
        Some(Value::Array(l)) => Ok(l.as_slice()),
        Some(_) => Err(Refused::Broken),
        None => Ok(&[][..]),
    };
    // Blocks first: Pano asks its blocklist before its edits, and here the first match decides.
    for (i, v) in list(&["blocked_metadata"])?.iter().enumerate() {
        let b = v.as_object();
        let name =
            b.map(|b| joined(&["artist", "track", "album", "albumArtist"].map(|k| text(b, k))));
        out.edit(name_or(name, i), b.ok_or(Why::Broken).and_then(pano_block));
    }
    // Pano picks the edit that names the most fields, then the newest; the file is oldest first.
    let mut edits: Vec<_> = list(&["simple_edits", "edits"])?.iter().enumerate().rev().collect();
    let named = |v: &Value| {
        v.as_object().map_or(0, |o| {
            ["hasOrigTrack", "hasOrigArtist", "hasOrigAlbum"]
                .iter()
                .filter(|k| flag(o, k, true))
                .count()
        })
    };
    edits.sort_by_key(|(_, v)| std::cmp::Reverse(named(v)));
    for (i, v) in edits {
        let e = v.as_object();
        let name = e.map(|e| joined(&["origArtist", "origTrack", "origAlbum"].map(|k| text(e, k))));
        out.edit(name_or(name, i), e.ok_or(Why::Broken).and_then(pano_edit));
    }
    let rules = list(&["regex_rules"])?;
    // Its own import takes the older list when the file has one.
    let old = list(&["regex_edits"])?;
    let rules = if old.is_empty() { rules.to_vec() } else { old.iter().flat_map(modern).collect() };
    for (i, v) in rules.iter().enumerate() {
        let r = v.as_object();
        let last = i + 1 == rules.len();
        let name = r.map(|r| text(r, "name").to_owned());
        out.rule(name_or(name, i), r.ok_or(Why::Broken).and_then(|r| pano_rule(r, last)));
    }
    Ok(out)
}

/// An entry with no name goes by its place in the file.
fn name_or(name: Option<String>, i: usize) -> String {
    name.filter(|n| !n.trim().is_empty()).unwrap_or_else(|| format!("#{}", i + 1))
}

fn pano_block(b: &Obj) -> Entry<Edit> {
    // Without the album artist it would block more than it did.
    if !text(b, "albumArtist").trim().is_empty() {
        return Err(Why::AlbumArtist);
    }
    let get = |k| text(b, k).trim().to_owned();
    let e = Edit {
        from_artist: get("artist"),
        from_title: get("track"),
        from_album: get("album"),
        skip: true,
        ..Default::default()
    };
    matches_something(e)
}

fn pano_edit(e: &Obj) -> Entry<Edit> {
    if flag(e, "hasOrigAlbumArtist", false) {
        return Err(Why::AlbumArtist);
    }
    let from = |has: &str, key: &str| match flag(e, has, true) {
        true => text(e, key).trim().to_owned(),
        false => String::new(), // any
    };
    let get = |k| text(e, k).trim().to_owned();
    let edit = Edit {
        from_artist: from("hasOrigArtist", "origArtist"),
        from_title: from("hasOrigTrack", "origTrack"),
        from_album: from("hasOrigAlbum", "origAlbum"),
        artist: get("artist"),
        title: get("track"),
        album: get("album"),
        ..Default::default()
    };
    let edit = matches_something(edit)?;
    // "No artist" or "no title" as the thing to match; empty means any here.
    let whole = !edit.from_artist.is_empty() && !edit.from_title.is_empty();
    let unnamed = |has: &str, v: &str| flag(e, has, true) && v.is_empty();
    if unnamed("hasOrigArtist", &edit.from_artist) || unnamed("hasOrigTrack", &edit.from_title) {
        return Err(Why::Broken);
    }
    // "No album" says little about the song: which player named one. With both names it is still
    // that song; without, it would take in every album.
    if unnamed("hasOrigAlbum", &edit.from_album) && !whole {
        return Err(Why::Broken);
    }
    let clears = some(e, "album").is_some() && edit.album.is_empty();
    if clears && !unnamed("hasOrigAlbum", &edit.from_album) {
        return Err(Why::NoAlbum);
    }
    changes_something(edit, e)
}

fn matches_something(e: Edit) -> Entry<Edit> {
    match e.from_artist.is_empty() && e.from_title.is_empty() && e.from_album.is_empty() {
        true => Err(Why::Broken),
        false => Ok(e),
    }
}

/// One that sets only the album artist has nothing to change here.
fn changes_something(e: Edit, from: &Obj) -> Entry<Edit> {
    if !(e.artist.is_empty() && e.title.is_empty() && e.album.is_empty()) {
        return Ok(e);
    }
    Err(if text(from, "albumArtist").trim().is_empty() { Why::Broken } else { Why::AlbumArtist })
}

const PANO_FIELDS: [(&str, &str); 4] =
    [("Track", "title"), ("Artist", "artist"), ("Album", "album"), ("AlbumArtist", "")];

fn pano_rule(r: &Obj, last: bool) -> Entry<Rule> {
    if some(r, "preset").is_some() {
        return Err(Why::Preset);
    }
    if some(r, "blockPlayerAction").is_some() {
        return Err(Why::Block);
    }
    let apps = r.get("appIds").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    let ours = |a: &Value| {
        let a = a.as_str().unwrap_or("").to_lowercase();
        a.contains("youtube") || a.contains("limusic")
    };
    if !apps.is_empty() && !apps.iter().any(ours) {
        return Err(Why::Apps);
    }
    if !flag(r, "continueMatching", true) && !last {
        return Err(Why::Stops);
    }
    let search = r.get("search").and_then(Value::as_object).ok_or(Why::Broken)?;
    let tests: Vec<_> = PANO_FIELDS
        .iter()
        .map(|(name, field)| (*name, *field, text(search, &format!("search{name}"))))
        .filter(|(.., find)| !find.is_empty())
        .collect();
    let (name, field, find) = match tests[..] {
        [] => return Err(Why::Broken),
        [(_, "", _)] => return Err(Why::AlbumArtist),
        [one] => one,
        _ => return Err(Why::Fields),
    };
    let rule = |find, replace| Rule {
        enabled: flag(r, "enabled", true),
        field: field.to_owned(),
        find,
        replace,
    };
    let exact = flag(r, "caseSensitive", false);
    let Some(replacement) = some(r, "replacement") else {
        // Extraction: Pano applies it only when it found both. It also drops the album the player
        // named when the pattern has none; here YouTube's own stays.
        if !find.contains("(?<track>") || !find.contains("(?<artist>") {
            return Err(Why::Broken);
        }
        let p = translate(find, Flavour::Java, &|n| match n {
            "track" => "title".into(),
            "title" => "title_".into(),
            n => n.into(),
        });
        let p = p.ok_or(Why::Pattern)?;
        return Ok(rule(checked(p.text, exact)?, String::new()));
    };
    let replacement = replacement.as_object().ok_or(Why::Broken)?;
    // Pano matches an empty search at the start, so this one writes in front of another field.
    let elsewhere =
        |n: &str| n != name && !text(replacement, &format!("replacement{n}")).is_empty();
    if PANO_FIELDS.iter().any(|(n, _)| elsewhere(n)) {
        return Err(Why::Fields);
    }
    let with = text(replacement, &format!("replacement{name}"));
    let all = flag(replacement, "replaceAll", false);
    let (find, replace) = replacing(find, with, Flavour::Java, all, exact)?;
    Ok(rule(find, replace))
}

/// An older export's rule in today's shape, as Pano's own import turns it: one for each field.
fn modern(v: &Value) -> Vec<Value> {
    let Some(o) = v.as_object() else { return vec![v.clone()] };
    let mut base = Map::new();
    let name = Some(text(o, "name")).filter(|n| !n.is_empty()).unwrap_or(text(o, "preset"));
    base.insert("name".into(), name.into());
    for (from, to) in
        [("preset", "preset"), ("packages", "appIds"), ("caseSensitive", "caseSensitive")]
    {
        if let Some(v) = some(o, from) {
            base.insert(to.into(), v.clone());
        }
    }
    let with = |search: Map<String, Value>, replacement: Option<Map<String, Value>>| {
        let mut r = base.clone();
        r.insert("search".into(), search.into());
        if let Some(rep) = replacement {
            r.insert("replacement".into(), rep.into());
        }
        r
    };
    if let Some(x) = some(o, "extractionPatterns").and_then(Value::as_object) {
        let search = PANO_FIELDS
            .iter()
            .map(|(n, _)| (format!("search{n}"), text(x, &format!("extraction{n}")).into()))
            .collect();
        let mut r = with(search, None);
        r.insert("continueMatching".into(), flag(o, "continueMatching", false).into());
        return vec![r.into()];
    }
    let fields = o.get("fields").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    let known = fields.iter().filter_map(|f| {
        let f = f.as_str()?;
        PANO_FIELDS.iter().map(|(n, _)| *n).find(|n| n.eq_ignore_ascii_case(f))
    });
    let mut out: Vec<Value> = known
        .map(|n| {
            let one = |k: String, v: &str| Map::from_iter([(k, Value::from(v))]);
            let mut rep = one(format!("replacement{n}"), text(o, "replacement"));
            rep.insert("replaceAll".into(), flag(o, "replaceAll", false).into());
            with(one(format!("search{n}"), text(o, "pattern")), Some(rep)).into()
        })
        .collect();
    if out.is_empty() {
        out.push(with(Map::new(), None).into()); // named as damaged, or as a preset
    }
    out
}

// --- Web Scrobbler --------------------------------------------------------------------------

fn is_regex_edit(o: &Obj) -> bool {
    ["search", "replace"].iter().all(|k| o.get(*k).is_some_and(Value::is_object))
}

fn is_saved_edit(o: &Obj) -> bool {
    let word = |k: &str| o.get(k).is_some_and(|v| v.is_string() || v.is_null());
    word("artist") && word("track")
}

fn is_blocked_tags(o: &Obj) -> bool {
    ["tracks", "albums"].iter().any(|k| o.get(*k).is_some_and(Value::is_object))
}

/// Regex edits: `{search, replace}` with a pattern or null for each field, and flags. It runs them
/// last to first, so they go in the other way round.
// shortcut: it lets only one of them change a field and here each runs on the last one's output;
// add an "only the first" switch to rules if someone's set needs it.
fn web_regexes(list: &[Value]) -> Import {
    let mut out = Import::new(Source::WebScrobbler);
    for (i, v) in list.iter().enumerate().rev() {
        let r = v.as_object();
        let name = r
            .and_then(|r| r.get("search")?.as_object())
            .map(|s| joined(&["track", "artist", "album", "albumArtist"].map(|k| text(s, k))));
        out.rule(name_or(name, i), r.ok_or(Why::Broken).and_then(web_regex));
    }
    out
}

fn web_regex(r: &Obj) -> Entry<Rule> {
    let part = |k: &str| r.get(k).and_then(Value::as_object).ok_or(Why::Broken);
    let (search, with) = (part("search")?, part("replace")?);
    let tests: Vec<_> =
        [("track", "title"), ("artist", "artist"), ("album", "album"), ("albumArtist", "")]
            .into_iter()
            .filter_map(|(k, field)| Some((k, field, search.get(k)?.as_str()?)))
            .collect();
    let (key, field, find) = match tests[..] {
        [] => return Err(Why::Broken),
        [(_, "", _)] => return Err(Why::AlbumArtist),
        [one] => one,
        _ => return Err(Why::Fields),
    };
    // A replacement for a field it does not search never does anything there either.
    let with = with.get(key).and_then(Value::as_str).ok_or(Why::Fields)?;
    if find.is_empty() {
        return Err(Why::Broken);
    }
    let literal = flag(r, "isRegexDisabled", false).then(|| escape_js(find));
    let find = literal.as_deref().unwrap_or(find);
    let all = flag(r, "isGlobal", false);
    // Without the flag it has to match the whole field. No group around it: `a|b` is `^a|b$` there.
    let find = if all { find.to_owned() } else { format!("^{find}$") };
    let exact = !flag(r, "isCaseInsensitive", false);
    let (find, replace) = replacing(&find, with, Flavour::Js, all, exact)?;
    Ok(Rule { enabled: true, field: field.to_owned(), find, replace })
}

fn escape_js(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if "/-\\^$*+?.()|[]{}".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Edited tracks, by the site's own id for the song. YouTube's is the video id; a site without ids
/// has an MD5 of its names, which leads back to no song.
fn web_edits(o: &Obj) -> Import {
    let mut out = Import::new(Source::WebScrobbler);
    for (key, v) in o {
        let e = v.as_object();
        let name = e.map(|e| joined(&["artist", "track", "album"].map(|k| text(e, k))));
        let name = name.filter(|n| !n.is_empty()).unwrap_or_else(|| key.clone());
        let video = key.len() == 11
            && key.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'));
        let edit = e.ok_or(Why::Broken).and_then(|e| {
            if !video {
                return Err(Why::Site);
            }
            let get = |k| text(e, k).trim().to_owned();
            let edit = Edit {
                key: key.clone(),
                artist: get("artist"),
                title: get("track"),
                album: get("album"),
                ..Default::default()
            };
            changes_something(edit, e)
        });
        out.edit(name, edit);
    }
    out
}

/// Blocked tags: `{artist: {disabled, tracks: {name: true}, albums: {name: true}}}`.
fn web_blocks(o: &Obj) -> Import {
    let mut out = Import::new(Source::WebScrobbler);
    for (artist, v) in o {
        let Some(b) = v.as_object().filter(|_| !artist.trim().is_empty()) else {
            out.leave(artist.clone(), Why::Broken);
            continue;
        };
        let skip = |title: &str, album: &str| Edit {
            from_artist: artist.trim().to_owned(),
            from_title: title.trim().to_owned(),
            from_album: album.trim().to_owned(),
            skip: true,
            ..Default::default()
        };
        if flag(b, "disabled", false) {
            out.edit(artist.clone(), Ok(skip("", "")));
        }
        for (kind, is_track) in [("tracks", true), ("albums", false)] {
            for name in b.get(kind).and_then(Value::as_object).into_iter().flat_map(Map::keys) {
                let edit = match (name.trim().is_empty(), is_track) {
                    (true, _) => Err(Why::Broken), // it would block the whole artist
                    (_, true) => Ok(skip(name, "")),
                    (_, false) => Ok(skip("", name)),
                };
                out.edit(joined(&[artist, name]), edit);
            }
        }
    }
    out
}

// --- Patterns -------------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq)]
enum Flavour {
    /// Kotlin's, on Android or a JVM. Android's `\w` and `\d` know every alphabet, as here.
    Java,
    /// JavaScript's, without the `u` flag.
    Js,
}

struct Pattern {
    text: String,
    /// It can match once at most, being tied to an end of the text.
    once: bool,
}

/// A find and its replacement in this engine's words. Rules here replace every match; one that
/// replaced only the first there takes the rest of the text along and puts it back.
fn replacing(
    find: &str,
    with: &str,
    from: Flavour,
    all: bool,
    exact: bool,
) -> Entry<(String, String)> {
    // A group with one of our field names would turn the rule into an extraction.
    let name = |n: &str| match n {
        "artist" | "title" | "album" => format!("{n}_"),
        n => n.to_owned(),
    };
    let p = translate(find, from, &name).ok_or(Why::Pattern)?;
    let find = checked(p.text.clone(), exact)?;
    let re = regex::Regex::new(&find).map_err(|_| Why::Pattern)?;
    let (mut with, whole) = replacement(with, from, &re, &name).ok_or(Why::Pattern)?;
    if with.chars().count() > MAX_CHARS {
        return Err(Why::Broken);
    }
    if all || p.once {
        return Ok((find, with));
    }
    if whole {
        return Err(Why::Pattern); // the whole match has the rest in it now
    }
    with += &format!("${{{}}}", re.captures_len());
    Ok((checked(format!("(?:{})(?s:(.*))", p.text), exact)?, with))
}

/// The pattern as the scrobbler will build it, if it can.
fn checked(find: String, exact: bool) -> Entry<String> {
    let find = if exact { format!("(?-i){find}") } else { find };
    if find.chars().count() > MAX_CHARS || find.contains(['\n', '\r']) {
        return Err(Why::Pattern);
    }
    regex::RegexBuilder::new(&find)
        .case_insensitive(true)
        .size_limit(MAX_PATTERN)
        .build()
        .map(|_| find)
        .map_err(|_| Why::Pattern)
}

/// `pat` with the same meaning in Rust's syntax. `None` when it has none, or when Rust would build
/// it into something else: what neither accepts is left for [`checked`] to refuse. `name` renames
/// the named groups.
fn translate(pat: &str, from: Flavour, name: &dyn Fn(&str) -> String) -> Option<Pattern> {
    let js = from == Flavour::Js;
    let c: Vec<char> = pat.chars().collect();
    let at = |i: usize| c.get(i).copied().unwrap_or('\0');
    let mut out = String::new();
    let (mut depth, mut class) = (0i32, 0);
    let (mut either, mut flags, mut end) = (false, false, false);
    // What a quantifier here would follow: 0 a thing, 1 a quantifier, 2 a lazy one.
    let mut quant = 0;
    let mut i = 0;
    while i < c.len() {
        let was = std::mem::take(&mut quant);
        end = false;
        match c[i] {
            '\\' => {
                i += 1;
                let n = *c.get(i)?;
                let set = |inside: &str, not: bool| match (class > 0, not) {
                    (true, false) => inside.to_owned(),
                    (_, true) => format!("[^{inside}]"),
                    (false, false) => format!("[{inside}]"),
                };
                let hex = |len: usize| {
                    c.get(i + 1..i + 1 + len).is_some_and(|h| h.iter().all(char::is_ascii_hexdigit))
                };
                match n {
                    // `\<` is a word's start to Rust, and an escaped letter past ASCII an error.
                    '<' | '>' => out.push(n),
                    n if !n.is_ascii() => out.push(n),
                    n if !n.is_ascii_alphanumeric() => out.extend(['\\', n]),
                    'd' | 'D' if js => out += &set("0-9", n == 'D'),
                    'w' | 'W' if js => out += &set("0-9A-Za-z_", n == 'W'),
                    'b' | 'B' if class > 0 => return None,
                    'b' if js => out += "(?-u:\\b)",
                    's' | 'S' | 't' | 'n' | 'r' | 'f' | 'v' if js => out.extend(['\\', n]),
                    'x' if js && hex(2) => out += "\\x",
                    'u' if js && hex(4) => out += "\\u",
                    'v' => return None, // any line break, to Java
                    _ if js => return None,
                    // `\p{L}`: its braces are no count.
                    'p' | 'P' if at(i + 1) == '{' => {
                        let close = i + c[i..].iter().position(|c| *c == '}')?;
                        out.push('\\');
                        out.extend(&c[i..=close]);
                        i = close;
                    }
                    n => out.extend(['\\', n]),
                }
            }
            '[' if class > 0 && js => out += "\\[",
            '[' => {
                class += 1;
                out.push('[');
                if at(i + 1) == '^' {
                    i += 1;
                    out.push('^');
                }
                if at(i + 1) == ']' {
                    if js {
                        return None; // `[]` never matches there, `[^]` always does
                    }
                    i += 1;
                    out += "\\]";
                }
            }
            ']' if class > 0 => {
                class -= 1;
                out.push(']');
            }
            // Set operations in Rust, plain characters there.
            '-' if class > 0 && at(i + 1) == '-' => return None,
            '~' if class > 0 => out += "\\~",
            '&' if class > 0 && js => out += "\\&",
            ch if class > 0 => out.push(ch),
            '(' => {
                depth += 1;
                out.push('(');
                if at(i + 1) == '?' {
                    if at(i + 2) == '<' {
                        let close = i + 3 + c.get(i + 3..)?.iter().position(|c| *c == '>')?;
                        let group: String = c[i + 3..close].iter().collect();
                        if group.is_empty() || group.starts_with(['=', '!']) {
                            return None;
                        }
                        out += &format!("?<{}>", name(&group));
                        i = close;
                    } else {
                        let close =
                            i + 2 + c.get(i + 2..)?.iter().position(|c| matches!(c, ':' | ')'))?;
                        let set: String = c[i + 2..close].iter().filter(|c| **c != 'u').collect();
                        // Lookarounds, atomic groups, and flags Rust reads another way.
                        if !set.chars().all(|c| "ims-".contains(c)) || (js && close > i + 2) {
                            return None;
                        }
                        flags |= !set.is_empty();
                        match (set.is_empty(), c[close]) {
                            (true, ')') => {
                                out.pop(); // `(?u)`: always so here
                                depth -= 1;
                            }
                            (_, end) => {
                                out += &format!("?{set}{end}");
                                depth -= i32::from(end == ')');
                            }
                        }
                        i = close;
                    }
                }
            }
            ')' => {
                depth -= 1;
                out.push(')');
            }
            '|' => {
                either |= depth == 0;
                out.push('|');
            }
            '$' => {
                end = depth == 0;
                out.push('$');
            }
            // Possessive to Java (`.*+`), an error to JavaScript, a repeated repeat to Rust.
            '*' | '+' if was > 0 => return None,
            ch @ ('*' | '+') => {
                quant = 1;
                out.push(ch);
            }
            '?' => {
                if was == 2 {
                    return None;
                }
                quant = was + 1;
                out.push('?');
            }
            '{' => {
                let close = c[i..].iter().position(|c| *c == '}').map(|n| i + n);
                let count = close.map(|n| c[i + 1..n].iter().collect::<String>());
                let count = count.filter(|n| {
                    n.starts_with(|c: char| c.is_ascii_digit())
                        && n.chars().all(|c| c.is_ascii_digit() || c == ',')
                        && n.matches(',').count() < 2
                });
                match (count, close) {
                    (Some(_), _) if was > 0 => return None,
                    (Some(n), Some(close)) => {
                        quant = 1;
                        out += &format!("{{{n}}}");
                        i = close;
                    }
                    _ if js => out += "\\{", // just a brace there
                    _ => return None,
                }
            }
            ch => out.push(ch),
        }
        i += 1;
    }
    if class > 0 {
        return None;
    }
    let start = c.first() == Some(&'^') && !matches!(at(1), '*' | '+' | '?' | '{');
    Some(Pattern { text: out, once: !either && !flags && (start || end) })
}

/// A replacement's references in Rust's words: `${1}`, `$$` for a dollar. `None` where the other
/// app stops with an error or means something there is no word for. Also whether it puts the whole
/// match back.
fn replacement(
    with: &str,
    from: Flavour,
    re: &regex::Regex,
    name: &dyn Fn(&str) -> String,
) -> Option<(String, bool)> {
    let c: Vec<char> = with.chars().collect();
    let groups = re.captures_len() - 1;
    let has = |n: &str| re.capture_names().flatten().any(|g| g == n);
    let (mut out, mut whole) = (String::new(), false);
    let mut i = 0;
    let push = |out: &mut String, ch: char| match ch {
        '$' => *out += "$$",
        ch => out.push(ch),
    };
    // `$1`, or `${1}` before a character Rust would read into the name.
    let group = |n: usize, after: usize| match c.get(after) {
        Some(c) if c.is_ascii_alphanumeric() || matches!(c, '_' | '\\') => format!("${{{n}}}"),
        _ => format!("${n}"),
    };
    // The longest number that names a group, as both read it; JavaScript stops at two digits.
    let number = |i: usize, most: usize| {
        let (mut n, mut len) = (0, 0);
        while let Some(d) = c.get(i + len).and_then(|d| d.to_digit(10)).filter(|_| len < most) {
            let next = n * 10 + d as usize;
            if len > 0 && next > groups {
                break;
            }
            (n, len) = (next, len + 1);
        }
        (n, len)
    };
    while i < c.len() {
        let next = c.get(i + 1).copied();
        match (c[i], next, from) {
            ('\\', _, Flavour::Java) => {
                push(&mut out, next?);
                i += 2;
            }
            ('$', Some('{'), Flavour::Java) => {
                let end = i + c[i..].iter().position(|c| *c == '}')?;
                let named = name(&c[i + 2..end].iter().collect::<String>());
                if !has(&named) {
                    return None;
                }
                out += &format!("${{{named}}}");
                i = end + 1;
            }
            ('$', Some(d), Flavour::Java) if d.is_ascii_digit() => {
                let (n, len) = number(i + 1, usize::MAX);
                if n > groups {
                    return None;
                }
                whole |= n == 0;
                i += 1 + len;
                out += &group(n, i);
            }
            ('$', _, Flavour::Java) => return None,
            ('$', Some('$'), Flavour::Js) => {
                out += "$$";
                i += 2;
            }
            ('$', Some('&'), Flavour::Js) => {
                whole = true;
                i += 2;
                out += &group(0, i);
            }
            ('$', Some('`' | '\''), Flavour::Js) => return None,
            ('$', Some('<'), Flavour::Js) if re.capture_names().flatten().next().is_some() => {
                match c[i..].iter().position(|c| *c == '>') {
                    Some(n) => {
                        let named = name(&c[i + 2..i + n].iter().collect::<String>());
                        if has(&named) {
                            out += &format!("${{{named}}}");
                        }
                        i += n + 1;
                    }
                    None => {
                        out += "$$";
                        i += 1;
                    }
                }
            }
            ('$', Some(d), Flavour::Js) if d.is_ascii_digit() => {
                let (n, len) = number(i + 1, 2);
                if n == 0 || n > groups {
                    out += "$$";
                    i += 1;
                } else {
                    i += 1 + len;
                    out += &group(n, i);
                }
            }
            (ch, ..) => {
                push(&mut out, ch);
                i += 1;
            }
        }
    }
    Some((out, whole))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::lastfm::{resolve, Track};

    fn track(title: &str, artist: &str) -> Track {
        Track::from(&innertube::SongItem {
            title: title.into(),
            artists: artist.into(),
            ..Default::default()
        })
    }

    fn from(v: Value) -> Import {
        read(v.to_string().as_bytes()).unwrap_or_else(|e| panic!("{e:?}: {v}"))
    }

    fn whys(i: &Import) -> Vec<(&str, Why)> {
        i.left.iter().map(|l| (l.what.as_str(), l.why)).collect()
    }

    /// The title the import's rules make of `title`.
    fn title(i: &Import, title: &str) -> String {
        let mut cfg = ScrobbleConfig::default();
        i.merge(&mut cfg, false);
        let r = resolve(&track(title, "A"), &cfg);
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        r.title
    }

    fn pano_rules(rules: Value) -> Import {
        from(json!({ "pano_version": 400, "regex_rules": rules }))
    }

    /// One Pano rule on the title.
    fn pano_title(find: &str, replace: &str, all: bool) -> Import {
        pano_rules(json!([{
            "name": "r",
            "search": { "searchTrack": find, "searchAlbum": "", "searchArtist": "", "searchAlbumArtist": "" },
            "replacement": {
                "replacementTrack": replace, "replacementAlbum": "", "replacementArtist": "",
                "replacementAlbumArtist": "", "replaceAll": all, "fetchAlbum": false
            }
        }]))
    }

    fn web_title(find: &str, replace: &str, flags: Value) -> Import {
        let mut r = json!({
            "search": { "track": find, "artist": null, "album": null, "albumArtist": null },
            "replace": { "track": replace, "artist": null, "album": null, "albumArtist": null }
        });
        for (k, v) in flags.as_object().unwrap() {
            r[k] = v.clone();
        }
        from(json!([r]))
    }

    /// The Tauri app's fixture, plus what Pano's exporter writes besides (`encodeDefaults`).
    #[test]
    fn a_pano_export() {
        let search = |t: &str, a: &str| json!({ "searchTrack": t, "searchAlbum": "", "searchArtist": a, "searchAlbumArtist": "" });
        let to = |t: &str, a: &str| json!({ "replacementTrack": t, "replacementAlbum": "", "replacementArtist": a, "replacementAlbumArtist": "", "replaceAll": false });
        let i = from(json!({
            "pano_version": 400,
            "simple_edits": [
                { "hasOrigTrack": true, "origTrack": "fire meets fate", "hasOrigArtist": true, "origArtist": "alexias788",
                  "hasOrigAlbum": false, "origAlbum": "ignored", "track": "Fire Meets Fate", "artist": "Ruelle" },
                { "hasOrigTrack": false, "hasOrigArtist": false, "hasOrigAlbum": false, "track": "x" },
                { "hasOrigTrack": true, "origTrack": "t", "hasOrigArtist": true, "origArtist": "a",
                  "hasOrigAlbumArtist": true, "origAlbumArtist": "aa", "track": "x" },
                { "origTrack": "t2", "origArtist": "a2", "origAlbum": "lp", "track": "T2", "album": "" }
            ],
            "blocked_metadata": [
                { "artist": "white noise co", "album": "", "albumArtist": "", "track": "", "blockPlayerAction": "ignore" },
                { "artist": "x", "album": "", "albumArtist": "various", "track": "" }
            ],
            "regex_rules": [
                { "name": "Remastered", "search": search("^(.+) - remastered$", ""), "replacement": to("$1", ""),
                  "caseSensitive": true, "enabled": false, "order": 0 },
                { "name": "Parse", "search": search("^(?<artist>.+) - (?<track>.+)$", "") },
                { "name": "Two fields", "search": search("a", "b"), "replacement": to("", "") },
                { "name": "Elsewhere", "search": search("a", ""), "replacement": to("", "b") },
                { "name": "Block", "search": search("podcast", ""), "blockPlayerAction": "ignore" },
                { "name": "Half", "search": search("^(?<artist>.+) - ", "") },
                { "name": "Spotify", "search": search("a", ""), "replacement": to("", ""), "appIds": ["com.spotify.music"] },
                { "name": "Music", "search": search("feat", ""), "replacement": to("ft", ""),
                  "appIds": ["com.spotify.music", "com.google.android.apps.youtube.music"] },
                { "name": "Stops", "search": search("a", ""), "replacement": to("", ""), "continueMatching": false },
                { "name": "Lookahead", "search": search("a(?=b)", ""), "replacement": to("", "") },
                { "name": "Last", "search": search("b$", ""), "replacement": to("", ""), "continueMatching": false }
            ],
            "artists_with_delimiters": ["Tyler, The Creator"],
            "scrobble_sources": null
        }));
        assert_eq!(i.source, Source::Pano);
        // The block first: Pano asks its blocklist before its edits.
        assert_eq!(i.edits.len(), 2);
        assert!(i.edits[0].skip && i.edits[0].from_artist == "white noise co");
        let e = &i.edits[1];
        assert_eq!((e.from_artist.as_str(), e.from_album.as_str()), ("alexias788", ""));
        assert_eq!((e.artist.as_str(), e.key.as_str()), ("Ruelle", ""));
        let rules: Vec<_> = i.rules.iter().map(|r| (r.find.as_str(), r.replace.as_str())).collect();
        assert_eq!(
            rules,
            [
                ("(?-i)^(.+) - remastered$", "$1"),
                ("^(?<artist>.+) - (?<title>.+)$", ""),
                ("(?:feat)(?s:(.*))", "ft${1}"),
                ("b$", ""),
            ]
        );
        assert!(!i.rules[0].enabled && i.rules[1].enabled);
        assert_eq!(
            whys(&i),
            [
                ("Two fields", Why::Fields),
                ("Elsewhere", Why::Fields),
                ("x · various", Why::AlbumArtist),
                ("a · t", Why::AlbumArtist),
                ("Block", Why::Block),
                ("Stops", Why::Stops),
                ("Spotify", Why::Apps),
                ("Lookahead", Why::Pattern),
                ("a2 · t2 · lp", Why::NoAlbum),
                ("#2", Why::Broken),
                ("Half", Why::Broken),
            ]
        );
    }

    /// What its versions before `regex_rules` wrote, which the Tauri app left out without a word.
    #[test]
    fn an_older_pano_export() {
        let i = from(json!({
            "pano_version": 268,
            "edits": [{ "origTrack": "t", "origArtist": "a", "origAlbum": "", "track": "T", "album": "", "albumArtist": "", "artist": "A" }],
            "regex_edits": [
                { "order": 0, "preset": "remastered" },
                { "order": 1, "name": "Topic", "pattern": " - Topic$", "replacement": "", "fields": ["artist", "albumartist"] },
                { "order": 2, "name": "Split", "continueMatching": true,
                  "extractionPatterns": { "extractionTrack": "(?<artist>.+) - (?<track>.+)", "extractionAlbum": "", "extractionArtist": "", "extractionAlbumArtist": "" } }
            ],
            "blocked_metadata": []
        }));
        assert_eq!((i.edits.len(), i.edits[0].title.as_str()), (1, "T"));
        let rules: Vec<_> = i.rules.iter().map(|r| (r.field.as_str(), r.find.as_str())).collect();
        assert_eq!(rules, [("artist", " - Topic$"), ("title", "(?<artist>.+) - (?<title>.+)")]);
        assert_eq!(whys(&i), [("Topic", Why::AlbumArtist), ("remastered", Why::Preset)]);
    }

    /// Pano takes the edit that names the most, then the newest. Here the first one wins.
    #[test]
    fn pano_edits_keep_their_order_of_precedence() {
        let any = |artist: &str, to: &str| json!({ "hasOrigTrack": false, "origArtist": artist, "hasOrigAlbum": false, "artist": to });
        let i = from(json!({ "pano_version": 400, "simple_edits": [
            any("a", "Wide"),
            { "origTrack": "t", "origArtist": "a", "hasOrigAlbum": false, "artist": "Exact" }
        ]}));
        let mut cfg = ScrobbleConfig::default();
        i.merge(&mut cfg, false);
        assert_eq!(resolve(&track("T", "A"), &cfg).artist, "Exact");
        assert_eq!(resolve(&track("Other", "A"), &cfg).artist, "Wide");
    }

    #[test]
    fn pano_replaces_the_first_match_unless_told_all() {
        assert_eq!(title(&pano_title("a", "x", false), "banana"), "bxnana");
        assert_eq!(title(&pano_title("a", "x", true), "banana"), "bxnxnx");
        assert_eq!(title(&pano_title("(b)|(n)", "[$1$2]", false), "banana"), "[b]anana");
        assert_eq!(title(&pano_title("(a)n", "$11", false), "banana"), "ba1ana");
        assert_eq!(title(&pano_title("a$", "\\$x", false), "banana"), "banan$x");
        // Its own group names must not turn a replacement into an extraction.
        assert_eq!(
            title(&pano_title("^(?<artist>b)(.*)$", "${artist}-$2", false), "banana"),
            "b-anana"
        );
    }

    #[test]
    fn web_scrobbler_regexes() {
        let i = web_title(r"(.*) \(Official Video\)", "$1", json!({ "isCaseInsensitive": true }));
        assert_eq!(i.rules[0].find, r"^(.*) \(Official Video\)$");
        assert_eq!(i.rules[0].replace, "$1");
        assert_eq!(title(&i, "Song (official video)"), "Song");
        assert_eq!(title(&i, "Song (Official Video) x"), "Song (Official Video) x");

        let all = json!({ "isGlobal": true, "isRegexDisabled": true });
        let i = web_title("a.b", "[$&]", all.clone());
        assert_eq!(title(&i, "a.b axb A.B a.b"), "[a.b] axb A.B [a.b]");
        // `$1st` is group 1 and "st" there, a group called "1st" to Rust.
        let on = json!({ "isGlobal": true });
        assert_eq!(title(&web_title("(a)", "$1st $$ $2", on.clone()), "a"), "ast $ $2");
        assert_eq!(title(&web_title("(?<title>a)b", "$<title>c", on.clone()), "ab"), "ac");
        // No group around the pattern: `^a|b$`, and only its first match.
        assert_eq!(title(&web_title("a|b", "x", json!({})), "acb"), "xcb");
        // Only its own alphabet, and a `[` in a class is a bracket.
        assert_eq!(title(&web_title(r"\w+", "x", on.clone()), "é ab"), "é x");
        assert_eq!(title(&web_title(r"[[(]a[)\]]", "", on.clone()), "b [a] (a)"), "b");
        assert_eq!(title(&web_title("a{b", "x", on), "a{b"), "x");
    }

    #[test]
    fn web_scrobbler_runs_its_list_from_the_end() {
        let edit = |find: &str, to: &str| json!({ "search": { "track": find, "artist": null }, "replace": { "track": to, "artist": null } });
        let field = json!({ "search": { "track": null, "artist": "Ruelle" }, "replace": { "track": null, "artist": null, "album": "OST" } });
        let i = from(json!([edit("a", "1"), edit("b", "2"), field, 5]));
        let finds: Vec<_> = i.rules.iter().map(|r| r.find.as_str()).collect();
        assert_eq!(finds, ["(?-i)^b$", "(?-i)^a$"]);
        assert_eq!(whys(&i), [("Ruelle", Why::Fields), ("#4", Why::Broken)]);
    }

    #[test]
    fn web_scrobbler_edits_and_blocks() {
        let i = from(json!({
            "T1Vkc5w79-M": { "artist": "Ruelle", "track": "Fire Meets Fate", "album": null, "albumArtist": null },
            "aaaaaaaaaaa": { "artist": "", "track": "", "album": null, "albumArtist": "x" },
            "5d41402abc4b2a76b9719d911017c592": { "artist": "A", "track": "B", "album": null, "albumArtist": null }
        }));
        assert_eq!(i.edits.len(), 1);
        assert_eq!((i.edits[0].key.as_str(), i.edits[0].album.as_str()), ("T1Vkc5w79-M", ""));
        assert_eq!(whys(&i), [("aaaaaaaaaaa", Why::AlbumArtist), ("A · B", Why::Site)]);

        let i = from(json!({
            "Loud": { "disabled": true, "tracks": {}, "albums": {} },
            "Some": { "tracks": { "Rain": true }, "albums": { "Storm": true, "": true } }
        }));
        let mut cfg = ScrobbleConfig::default();
        assert_eq!(i.merge(&mut cfg, false).edits, 3);
        assert_eq!(resolve(&track("x", "loud"), &cfg).skip, Some("edit"));
        assert_eq!(resolve(&track("Rain", "Some"), &cfg).skip, Some("edit"));
        assert_eq!(resolve(&track("Sun", "Some"), &cfg).skip, None);
        assert_eq!(whys(&i), [("Some", Why::Broken)]);
    }

    /// What another engine reads differently is refused, never built into something else.
    #[test]
    fn patterns_without_an_equal_here_are_left_out() {
        for p in [
            "a++b", "a*+", "(?>a)", "(?!a)", "(?<=a)b", r"(a)\1", r"\Qa\E", r"\v", "[a--b]",
            "(?U)a", "(?x)a b", "(", "[a",
        ] {
            assert_eq!(whys(&pano_title(p, "", true)), [("r", Why::Pattern)], "{p}");
        }
        for p in ["[]a]", "[^]a", r"\a", r"\z", r"\p{L}", r"\k<a>", "a**", "(?i)a", r"[\b]", "a???"]
        {
            let i = web_title(p, "", json!({ "isGlobal": true }));
            assert_eq!(whys(&i), [(p, Why::Pattern)], "{p}");
        }
        assert_eq!(whys(&pano_title("(a)", "$2", true)), [("r", Why::Pattern)]);
        assert_eq!(whys(&pano_title("a", "[$0]", false)), [("r", Why::Pattern)]);
        // And what has one is kept, every escaped mark included.
        for p in [
            r"\p{Lu}\d\h?".replace(r"\h?", ""),
            r"[a-z&&[^b]]".into(),
            "(?iu)a".into(),
            "(?u)a".into(),
            "a{1,2}?".into(),
        ] {
            assert!(pano_title(&p, "", true).left.is_empty(), "{p}");
        }
        let marks: String =
            (' '..='~').filter(char::is_ascii_punctuation).flat_map(|c| ['\\', c]).collect();
        let raw: String = (' '..='~').filter(char::is_ascii_punctuation).collect();
        assert_eq!(title(&pano_title(&marks, "x", true), &raw), "x");
        assert_eq!(
            title(
                &web_title(&format!("{marks}\\ "), "x", json!({ "isGlobal": true })),
                &format!("{raw} b")
            ),
            "xb"
        );
    }

    /// Patterns that hang a backtracking engine, and ones that take forever to build.
    #[test]
    fn no_pattern_can_hang_the_scrobbler() {
        let long = "a".repeat(5_000) + "!";
        let started = std::time::Instant::now();
        for p in ["(a+)+$", "(a|aa)+$", "(.*)*x", "^(([a-z])+.)+[A-Z]([a-z])+$"] {
            title(&pano_title(p, "", true), &long);
        }
        for p in [r"(\w{99}){99}", r"((\p{L}{50}){50}){50}", &"a".repeat(1_001)] {
            assert_eq!(whys(&pano_title(p, "", true)), [("r", Why::Pattern)]);
        }
        assert!(started.elapsed().as_secs() < 5, "{:?}", started.elapsed());
    }

    #[test]
    fn files_that_are_no_export() {
        let why = |b: &[u8]| read(b).err();
        assert_eq!(why(b""), Some(Refused::Empty));
        assert_eq!(why("\u{feff} \n".as_bytes()), Some(Refused::Empty));
        assert_eq!(why(b"not json"), Some(Refused::Unknown));
        assert_eq!(why(b"{\"pano_version\": 400, \"simple_ed"), Some(Refused::Broken));
        assert_eq!(why(&[0xff, 0xfe, b'{', 0, b'}', 0]), Some(Refused::Broken));
        assert_eq!(why("[".repeat(100_000).as_bytes()), Some(Refused::Broken));
        assert_eq!(why(&vec![b' '; MAX_BYTES as usize + 1]), Some(Refused::TooBig));
        assert_eq!(why(br#"{"pano_version":400,"simple_edits":"x"}"#), Some(Refused::Broken));
        assert_eq!(
            why(br#"{"pano_version":400,"simple_edits":[],"settings":{}}"#),
            Some(Refused::Nothing)
        );
        for other in [
            r#"{"theme":"dark"}"#,
            "[]",
            "{}",
            "5",
            r#"[{"endTime":"x","artistName":"a","trackName":"t"}]"#,
            // Spotify's own files, which the window's drop hands to the Spotify import.
            r#"{"playlists":[{"name":"a","items":[{"track":{"trackName":"t","artistName":"a"}}]}]}"#,
            r#"{"tracks":[{"artist":"a","album":"b","track":"t","uri":"u"}],"albums":[],"shows":[]}"#,
            r#"[{"platform":"x","searchTime":"t","searchQuery":"q"}]"#,
        ] {
            assert_eq!(why(other.as_bytes()), Some(Refused::Unknown), "{other}");
        }
        assert!(read_file(Path::new("/")).is_err());
        assert!(read_file(Path::new("/nowhere.json")).is_err());
    }

    #[test]
    fn the_same_file_twice_adds_nothing_and_nothing_of_yours_goes_unasked() {
        let i = from(json!({ "pano_version": 400,
            "simple_edits": [
                { "origTrack": "t", "origArtist": "a", "hasOrigAlbum": false, "title": "", "track": "New" },
                { "origTrack": "u", "origArtist": "a", "hasOrigAlbum": false, "track": "U" }
            ],
            "regex_rules": [{ "name": "r", "search": { "searchTrack": "x$" }, "replacement": { "replacementTrack": "" } }]
        }));
        let mut cfg = ScrobbleConfig::parse(
            r#"{"rules":[{"find":"mine"}],"edits":[{"from_artist":"A","from_title":"T","title":"Mine"}]}"#,
        );
        let n = i.merge(&mut cfg, false);
        assert_eq!(n, Counts { rules: 1, edits: 1, known: 0, differ: 1 });
        assert_eq!((cfg.rules[0].find.as_str(), cfg.edits[0].title.as_str()), ("mine", "Mine"));
        let before = serde_json::to_string(&cfg).unwrap();
        assert_eq!(i.merge(&mut cfg, false), Counts { rules: 0, edits: 0, known: 2, differ: 1 });
        assert_eq!(serde_json::to_string(&cfg).unwrap(), before);

        i.merge(&mut cfg, true);
        assert_eq!((cfg.edits.len(), cfg.edits[0].title.as_str()), (2, "New"));
        assert_eq!(cfg.edits[0].from_artist, "A");
        assert_eq!(i.merge(&mut cfg, true), Counts { known: 3, ..Default::default() });
    }

    #[test]
    fn a_file_of_everything_is_cut_at_the_limits() {
        let edits: Vec<_> = (0..MAX_EDITS + 5)
            .map(|n| json!({ "origTrack": format!("t{n}"), "origArtist": "a", "hasOrigAlbum": false, "track": "x" }))
            .chain([json!({ "origTrack": "T1", "origArtist": "A", "hasOrigAlbum": false, "track": "other" })])
            .collect();
        let rules: Vec<_> = (0..MAX_RULES + 1)
            .map(|n| json!({ "name": "r", "search": { "searchTrack": format!("(.+) {n}$") }, "replacement": { "replacementTrack": "$1" } }))
            .collect();
        let i = from(json!({ "pano_version": 400, "simple_edits": edits, "regex_rules": rules }));
        assert_eq!((i.edits.len(), i.rules.len()), (MAX_EDITS, MAX_RULES));
        // The newest edit for a song is the one Pano would use.
        assert_eq!(i.edits[0].title, "other");
        let n = |w| i.left.iter().filter(|l| l.why == w).count();
        assert_eq!((n(Why::Many), n(Why::Twice)), (6, 1));
        let mut cfg = ScrobbleConfig::default();
        i.merge(&mut cfg, false);
        assert_eq!(resolve(&track("a 299", "b"), &cfg).title, "a");
    }

    #[test]
    fn every_reason_has_its_words() {
        let en: Value = serde_json::from_str(include_str!("../../../locales/en.json")).unwrap();
        for w in Why::ALL {
            let key = format!("import_why_{}", w.id());
            assert!(en["settings"]["scrobbling"][&key].is_string(), "{key}");
        }
    }
}
