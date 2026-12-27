//! The recent searches, newest first, with when each was made and what was taken out: what a linked
//! device needs to end up with the same list (D158). The wire is `sync_searches`
//! (`limusic_core::devicelink`), read by the phone and by the Tauri app 1.6: `personal.ts` there.

use std::collections::HashMap;

use gpui::{prelude::*, App, Entity, Global};
use innertube::BrowseItem;
use limusic_core::db::Db;
use serde_json::{json, Value};

use super::super::nav;

/// A [`Marks`]. A plain list of words before linked devices shared theirs.
pub const KEY: &str = "native_recent_searches";
/// What each of them found first, by its [`key`].
const FACES_KEY: &str = "native_recent_faces";
const MAX: usize = 12;
/// Removals kept, so a device that still has the search learns it went.
const MAX_REMOVED: usize = 50;

/// A search, or its removal, and when (unix ms).
#[derive(Clone, Debug, PartialEq)]
struct Mark {
    q: String,
    at_ms: i64,
}

/// The list as it is kept and as linked devices send it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Marks {
    items: Vec<Mark>,
    removed: Vec<Mark>,
    cleared_at_ms: i64,
}

/// One search however it was typed.
fn key(q: &str) -> String {
    q.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

/// A link was opened, not searched for.
fn is_link(q: &str) -> bool {
    q.starts_with("https://") || q.starts_with("http://")
}

/// The latest mark of each search after `cleared`, newest first. On a tie the earlier in `all` stays.
fn latest(all: impl Iterator<Item = Mark>, cleared: i64) -> Vec<Mark> {
    let mut out: Vec<Mark> = Vec::new();
    for m in all.filter(|m| m.at_ms > cleared) {
        match out.iter_mut().find(|o| key(&o.q) == key(&m.q)) {
            Some(o) if m.at_ms > o.at_ms => *o = m,
            Some(_) => {}
            None => out.push(m),
        }
    }
    out.sort_by_key(|m| std::cmp::Reverse(m.at_ms));
    out
}

impl Marks {
    /// Off the wire or the disk: what does not read is left out.
    fn read(v: &Value) -> Marks {
        let marks = |name: &str| -> Vec<Mark> {
            let list = v[name].as_array().into_iter().flatten();
            list.filter_map(|m| {
                Some(Mark { q: m["q"].as_str()?.into(), at_ms: m["at_ms"].as_i64()? })
            })
            .filter(|m| !m.q.trim().is_empty() && !is_link(&m.q))
            .collect()
        };
        Marks {
            items: marks("items"),
            removed: marks("removed"),
            cleared_at_ms: v["cleared_at_ms"].as_i64().unwrap_or(0),
        }
    }

    /// As it is kept and sent.
    pub fn wire(&self) -> Value {
        let marks = |list: &[Mark]| -> Value {
            list.iter().map(|m| json!({ "q": m.q, "at_ms": m.at_ms })).collect()
        };
        json!({
            "items": marks(&self.items),
            "removed": marks(&self.removed),
            "cleared_at_ms": self.cleared_at_ms,
        })
    }

    /// The Tauri app's (`limusic:personal`). A search it kept as its words alone has no time.
    pub fn classic(p: &serde_json::Map<String, Value>, now: i64) -> Marks {
        let mut m = Marks::read(&json!({
            "items": p.get("searches"),
            "removed": p.get("searchesRemoved"),
            "cleared_at_ms": p.get("searchesClearedAt"),
        }));
        if m.items.is_empty() {
            m.items = undated(p.get("searches").unwrap_or(&Value::Null), now);
        }
        m
    }

    pub fn is_empty(&self) -> bool {
        *self == Marks::default()
    }

    /// The time of a change made here: `now`, or just after the newest one known. A device whose
    /// clock runs ahead would otherwise win the next merge with something older.
    fn stamp(&self, now: i64) -> i64 {
        let seen = self.items.iter().chain(&self.removed).map(|m| m.at_ms);
        now.max(seen.fold(self.cleared_at_ms, i64::max).saturating_add(1))
    }

    /// `theirs` folded in: per search the latest time wins, and one goes when a clear or its removal
    /// came after it. False when nothing changed, which is where the echo between devices ends.
    fn merge(&mut self, theirs: Marks) -> bool {
        let cleared = self.cleared_at_ms.max(theirs.cleared_at_ms);
        let mut removed = latest(self.removed.iter().cloned().chain(theirs.removed), cleared);
        removed.truncate(MAX_REMOVED);
        let gone: HashMap<String, i64> = removed.iter().map(|m| (key(&m.q), m.at_ms)).collect();
        let mut items = latest(self.items.iter().cloned().chain(theirs.items), cleared);
        items.retain(|m| gone.get(&key(&m.q)).is_none_or(|at| m.at_ms > *at));
        items.truncate(MAX);
        let merged = Marks { items, removed, cleared_at_ms: cleared };
        let changed = merged != *self;
        *self = merged;
        changed
    }
}

/// Searches kept as words alone, newest first: in that order, as if made just now.
fn undated(list: &Value, now: i64) -> Vec<Mark> {
    let words = list.as_array().into_iter().flatten().filter_map(Value::as_str);
    words
        .filter(|q| !q.trim().is_empty() && !is_link(q))
        .zip(0..)
        .map(|(q, i)| Mark { q: q.to_owned(), at_ms: now - i })
        .collect()
}

/// The searches and what each found first.
#[derive(Clone, Default)]
pub struct Recents {
    marks: Marks,
    faces: HashMap<String, BrowseItem>,
}

impl Recents {
    fn load(db: &Db) -> Recents {
        let stored = |k: &str| db.get_setting(k).and_then(|v| serde_json::from_str(&v).ok());
        let raw: Value = stored(KEY).unwrap_or_default();
        let faces = stored(FACES_KEY).and_then(|v| serde_json::from_value(v).ok());
        let mut r = Recents { marks: Marks::read(&raw), faces: faces.unwrap_or_default() };
        if raw.is_array() {
            // Kept with their times from here on, or they would be new again at every start.
            r.marks.items = undated(&raw, now());
            r.save(db);
        }
        r
    }

    fn save(&self, db: &Db) {
        db.set_setting(KEY, &self.marks.wire().to_string());
        db.set_setting(FACES_KEY, &serde_json::to_string(&self.faces).unwrap_or_default());
    }

    /// `query` to the front, its runs of spaces collapsed, an earlier copy in any case dropped, at
    /// most [`MAX`], and with `face` what it found. False for a blank one and for a link.
    pub fn note(&mut self, query: &str, face: Option<&BrowseItem>, now: i64) -> bool {
        let q = query.split_whitespace().collect::<Vec<_>>().join(" ");
        if q.is_empty() || is_link(&q) {
            return false;
        }
        let (key_, at_ms) = (key(&q), self.marks.stamp(now));
        self.marks.items.retain(|m| key(&m.q) != key_);
        self.marks.items.insert(0, Mark { q, at_ms });
        self.marks.items.truncate(MAX);
        if let Some(face) = face {
            self.faces.insert(key_, face.clone());
        }
        true
    }

    pub fn forget(&mut self, query: &str, now: i64) -> bool {
        let (key_, at_ms) = (key(query), self.marks.stamp(now));
        self.marks.items.retain(|m| key(&m.q) != key_);
        self.marks.removed.retain(|m| key(&m.q) != key_);
        self.marks.removed.insert(0, Mark { q: query.to_owned(), at_ms });
        self.marks.removed.truncate(MAX_REMOVED);
        true
    }

    pub fn clear(&mut self, now: i64) -> bool {
        self.marks = Marks { cleared_at_ms: self.marks.stamp(now), ..Marks::default() };
        true
    }

    pub fn is_empty(&self) -> bool {
        self.marks.items.is_empty()
    }

    /// Each search and what it found, when that was seen here.
    pub fn list(&self) -> impl Iterator<Item = (&str, Option<&BrowseItem>)> {
        self.marks.items.iter().map(|m| (m.q.as_str(), self.faces.get(&key(&m.q))))
    }

    /// Only the searches still listed keep a picture.
    fn prune(&mut self) {
        let listed: Vec<String> = self.marks.items.iter().map(|m| key(&m.q)).collect();
        self.faces.retain(|q, _| listed.contains(q));
    }
}

pub fn now() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// One list for the app: a linked device changes it with no page or window open.
struct Store(Entity<Recents>);
impl Global for Store {}

/// Read the list and give it to the link, before any device can ask. After the `Ui` global.
pub fn init(cx: &mut App) {
    let state = nav::state(cx);
    let recents = Recents::load(&state.db);
    state.link.sync_searches_changed(recents.marks.wire());
    let recents = cx.new(|_| recents);
    cx.set_global(Store(recents));
}

pub fn model(cx: &App) -> Entity<Recents> {
    cx.global::<Store>().0.clone()
}

/// Change the list: kept, shown and sent to linked devices when `edit` says it changed.
pub fn change(cx: &mut App, edit: impl FnOnce(&mut Recents) -> bool) {
    let state = nav::state(cx);
    model(cx).update(cx, |r, cx| {
        if edit(r) {
            r.prune();
            r.save(&state.db);
            state.link.sync_searches_changed(r.marks.wire());
            cx.notify();
        }
    });
}

/// A search made here, unless a private session is on.
pub fn note(query: &str, face: Option<&BrowseItem>, cx: &mut App) {
    if !crate::ui::topbar::private(cx) {
        change(cx, |r| r.note(query, face, now()));
    }
}

/// A linked device's searches (`link-sync-searches`). What it did not know goes back to it, and on
/// to the others, once.
pub fn arrived(v: &Value, cx: &mut App) {
    let theirs = Marks::read(v);
    change(cx, |r| r.marks.merge(theirs));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::detail::header_item;

    fn words(r: &Recents) -> Vec<&str> {
        r.list().map(|(q, _)| q).collect()
    }

    #[test]
    fn a_recent_search_moves_to_the_front_once_and_the_list_stays_short() {
        let mut r = Recents::default();
        assert!(!r.note("   ", None, 1), "a blank query is not a search");
        assert!(!r.note("https://youtu.be/x", None, 1), "nor is a link");
        let face = BrowseItem { title: "Radiohead".into(), ..header_item() };
        r.note("radiohead", Some(&face), 1);
        r.note("daft punk", None, 2);
        r.note("  RadioHead ", None, 3);
        assert_eq!(words(&r), ["RadioHead", "daft punk"]);
        assert_eq!(r.faces["radiohead"].title, "Radiohead", "its picture stays with it");
        r.note("lo   fi  beats", None, 4);
        assert_eq!(words(&r)[0], "lo fi beats");
        for i in 0..30 {
            r.note(&format!("q{i}"), None, 5);
        }
        r.prune();
        assert_eq!((words(&r).len(), words(&r)[0]), (MAX, "q29"));
        assert!(r.faces.is_empty(), "a search that fell off the list takes its picture along");
    }

    /// The message as the phone writes it (`SearchState` in SyncWire.kt).
    fn phone(items: Value, removed: Value, cleared: i64) -> Marks {
        Marks::read(&json!({
            "kind": "sync_searches", "items": items, "removed": removed, "cleared_at_ms": cleared,
        }))
    }

    #[test]
    fn a_phones_searches_merge_by_time_and_its_removals_hold() {
        let mut r = Recents::default();
        r.note("old here", None, 100);
        r.note("Both", None, 200);
        r.note("gone there", None, 300);
        let theirs = phone(
            json!([{ "q": "both", "at_ms": 400 }, { "q": "there", "at_ms": 250 }]),
            json!([{ "q": "Gone  There", "at_ms": 350 }]),
            0,
        );
        assert!(r.marks.merge(theirs.clone()));
        assert_eq!(words(&r), ["both", "there", "old here"]);
        assert!(!r.marks.merge(theirs), "the same again changes nothing");
        let mine = Marks::read(&r.marks.wire());
        assert!(!r.marks.merge(mine), "nor does our own list coming back: the echo ends");

        // Searched again after the removal, it is back, and an old removal does not take it.
        r.note("gone there", None, 360);
        assert!(!r.marks.merge(phone(json!([]), json!([{ "q": "gone there", "at_ms": 350 }]), 0)));
        assert_eq!(words(&r)[0], "gone there");

        assert!(r.marks.merge(phone(json!([{ "q": "after", "at_ms": 900 }]), json!([]), 800)));
        assert_eq!(words(&r), ["after"], "a clear takes what came before it");
    }

    #[test]
    fn a_removal_here_beats_a_clock_that_runs_ahead() {
        let mut r = Recents::default();
        r.marks.merge(phone(json!([{ "q": "ahead", "at_ms": 9_000 }]), json!([]), 0));
        r.forget("Ahead", 1_000);
        assert!(r.is_empty());
        assert!(!r.marks.merge(phone(json!([{ "q": "ahead", "at_ms": 9_000 }]), json!([]), 0)));
        r.clear(1_000);
        r.note("next", None, 1_000);
        let mine = r.marks.clone();
        assert!(!r.marks.merge(phone(json!([]), json!([]), mine.cleared_at_ms)));
        assert_eq!(words(&r), ["next"], "a search after a clear outlives it");
        // A time at the end of the range does not overflow.
        r.marks.merge(phone(json!([{ "q": "x", "at_ms": i64::MAX }]), json!([]), 0));
        r.note("y", None, 1);
    }

    /// Three devices on one link, each keeping another number of searches (12 here, 50 on the phone,
    /// 10 in the Tauri app): they stop talking.
    #[test]
    fn devices_that_keep_different_lengths_settle() {
        let many = |n: i64, from: i64| -> Value {
            (0..n).map(|i| json!({ "q": format!("q{}", from + i), "at_ms": from + i })).collect()
        };
        let (mut a, mut b) = (Marks::default(), phone(many(50, 100), json!([]), 0));
        b.items.sort_by_key(|m| std::cmp::Reverse(m.at_ms));
        assert!(a.merge(b.clone()));
        assert_eq!((a.items.len(), a.items[0].at_ms), (MAX, 149));
        assert!(!a.merge(b), "the phone's longer list again");
        let mut tauri = a.clone();
        tauri.items.truncate(10);
        assert!(!a.merge(tauri), "the Tauri app's shorter one");
    }

    #[test]
    fn junk_and_links_off_the_wire_are_left_out() {
        let m = Marks::read(&json!({
            "items": [{ "q": "x" }, 5, { "q": " ", "at_ms": 1 }, { "q": "https://a", "at_ms": 2 }],
            "removed": "junk", "cleared_at_ms": null,
        }));
        assert!(m.is_empty());
        assert_eq!(
            phone(json!([{ "q": "a", "at_ms": 1 }]), json!([]), 0).wire(),
            json!({ "items": [{ "q": "a", "at_ms": 1 }], "removed": [], "cleared_at_ms": 0 }),
            "the names the phone and the Tauri app read"
        );
    }

    #[test]
    fn a_list_from_before_the_link_keeps_its_order_and_gets_its_times_once() {
        let db = Db::open(std::path::Path::new(":memory:")).unwrap();
        db.set_setting(KEY, r#"["new","older","https://youtu.be/x"]"#);
        let r = Recents::load(&db);
        assert_eq!(words(&r), ["new", "older"]);
        assert_eq!(Recents::load(&db).marks, r.marks, "the second start reads the same times");
    }
}
