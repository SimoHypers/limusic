//! The bell in Home's header (and in the top bar, for who puts it there) and the card it opens:
//! what came in for this listener. An update to
//! install, the update that just installed, new releases from the artists the account subscribes
//! to, and what reviewers decided about their Limusic Lyrics (the web keeps those last ones in
//! Settings ▸ Contributing only). While automatic backups keep failing, that too: the web only
//! toasts it, and a toast is gone before someone back from the tray sees it.
//!
//! Releases cost no request of their own beyond the artists' pages Home already keeps
//! (`artists::refresh`, at most every three days an artist): a release is new when a page read
//! again lists one it did not list before. The first read of an artist only learns what is there.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use gpui::{
    div, img, prelude::*, px, Anchor, AnyElement, App, Entity, FontWeight, Global, Hsla, Pixels,
    Window,
};
use gpui_base::Easing;
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::popover::Popover;
use gpui_component::{ActiveTheme as _, Icon, Sizable as _};
use innertube::BrowseItem;
use limusic_core::friends::ItemKind;
use limusic_core::limusic::Note;
use limusic_core::state::AppState;

use super::artists::{self, Known};
use super::backup::Backups;
use super::stats::Dates;
use super::tracks::Hi;
use super::updates::{self, Updates};
use super::widgets::{button, ghost, icon, placeholder, thumb};
use super::{cards, covers, friends, motion, nav};
use crate::i18n::{t, tf};
use crate::theme;
use crate::update::Update;

/// The first look waits for Home's own requests; then one every six hours.
const FIRST_AFTER: std::time::Duration = std::time::Duration::from_secs(90);
const EVERY: std::time::Duration = std::time::Duration::from_secs(6 * 60 * 60);
/// The most notices kept on disk, newest first.
const KEEP: usize = 50;
const PANEL_W: f32 = 380.;
const PIC: f32 = 40.;

/// The view counts worth a notice.
const MILESTONES: [i64; 15] = [
    10, 50, 100, 250, 500, 1_000, 2_500, 5_000, 10_000, 25_000, 50_000, 100_000, 250_000, 500_000,
    1_000_000,
];

/// The highest milestone `views` has passed, 0 for none.
fn milestone(views: i64) -> i64 {
    MILESTONES.iter().rev().find(|&&m| views >= m).copied().unwrap_or(0)
}

/// A notice kept between sessions.
#[derive(Clone, Debug)]
enum Item {
    /// `item` came out, by `artist` (their name).
    Release { artist: String, item: BrowseItem, at: i64 },
    /// This copy was updated to `version`.
    Updated { version: String, at: i64 },
    /// One of the user's Limusic lyrics was seen `milestone` times.
    Views { video_id: String, title: String, milestone: i64, at: i64 },
}

impl Item {
    fn at(&self) -> i64 {
        match self {
            Item::Release { at, .. } | Item::Updated { at, .. } | Item::Views { at, .. } => *at,
        }
    }

    fn key(&self) -> String {
        match self {
            Item::Release { item, .. } => format!("r:{}", item.id),
            Item::Updated { version, .. } => format!("u:{version}"),
            Item::Views { video_id, milestone, .. } => format!("v:{video_id}:{milestone}"),
        }
    }
}

pub(super) struct Bell {
    /// The bell whose card is open, by its id.
    open: Option<&'static str>,
    items: Vec<Item>,
    /// The reviewers' notes, as Limusic Lyrics keeps them (it keeps what is read, too).
    notes: Vec<Note>,
    /// Every kept notice at or before this is read.
    read_at: i64,
    /// The update whose notice was seen; the banner keeps its own ✕.
    update_seen: Option<String>,
    /// What was unread when the card opened: their dots stay while it is open.
    lit: Vec<String>,
    /// The failing backup's error the card was last opened on: a new error is unread again.
    backup_seen: Option<String>,
    /// The releases already known of each subscribed artist, by channel.
    seen: HashMap<String, Vec<String>>,
    /// The view milestone each of the user's lyrics last passed, by video id.
    views: HashMap<String, i64>,
    /// The reviewers' notes cleared from the card. The service keeps them, so they are hidden
    /// here as they arrive; an id the service no longer lists is forgotten.
    hidden: Vec<i64>,
    /// Songs from friends cleared from the card: they still wait under the title bar.
    kept: Vec<String>,
    /// When the card last opened: its rows fade in one after another from there.
    opened: Option<Instant>,
    /// Notices on their way off the card, each with when its fade starts.
    going: Vec<(String, Instant)>,
    /// A look at the releases is owed (`releases`), and one is out.
    due: bool,
    asking: bool,
    /// Filled with samples (`LIMUSIC_BELL_DEMO`): never saved, never asks anything.
    demo: bool,
}

/// The bell, for whoever draws it. Its view observes it: the count and the card follow it.
pub(super) struct Model(pub Entity<Bell>);

impl Global for Model {}

pub(super) fn model(cx: &App) -> Entity<Bell> {
    cx.global::<Model>().0.clone()
}

fn path() -> std::path::PathBuf {
    crate::data_dir().join("native-notifications.json")
}

type Loaded = (
    Vec<Item>,
    i64,
    Option<String>,
    HashMap<String, Vec<String>>,
    HashMap<String, i64>,
    Vec<i64>,
    Vec<String>,
);

fn load() -> Loaded {
    let v: serde_json::Value = std::fs::read(path())
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    let items = v["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|i| {
            let at = i["at"].as_i64()?;
            let text = |k: &str| i[k].as_str().map(str::to_owned);
            Some(match i["kind"].as_str()? {
                "release" => Item::Release {
                    artist: text("artist")?,
                    item: serde_json::from_value(i["item"].clone()).ok()?,
                    at,
                },
                "updated" => Item::Updated { version: text("version")?, at },
                "views" => Item::Views {
                    video_id: text("video_id")?,
                    title: text("title").unwrap_or_default(),
                    milestone: i["milestone"].as_i64()?,
                    at,
                },
                _ => return None,
            })
        })
        .collect();
    let seen = serde_json::from_value(v["seen"].clone()).unwrap_or_default();
    let update_seen = v["update_seen"].as_str().map(str::to_owned);
    let views = serde_json::from_value(v["views"].clone()).unwrap_or_default();
    let hidden = serde_json::from_value(v["hidden"].clone()).unwrap_or_default();
    let kept = serde_json::from_value(v["kept"].clone()).unwrap_or_default();
    (items, v["read_at"].as_i64().unwrap_or(0), update_seen, seen, views, hidden, kept)
}

impl Bell {
    /// Written whole and moved into place, as `artists::save`.
    fn save(&self) {
        if self.demo {
            return;
        }
        let items: Vec<serde_json::Value> = self
            .items
            .iter()
            .map(|i| match i {
                Item::Release { artist, item, at } => {
                    serde_json::json!({ "kind": "release", "artist": artist, "item": item, "at": at })
                }
                Item::Updated { version, at } => {
                    serde_json::json!({ "kind": "updated", "version": version, "at": at })
                }
                Item::Views { video_id, title, milestone, at } => serde_json::json!({
                    "kind": "views", "video_id": video_id, "title": title, "milestone": milestone, "at": at
                }),
            })
            .collect();
        let json = serde_json::json!({
            "items": items,
            "read_at": self.read_at,
            "update_seen": self.update_seen,
            "seen": self.seen,
            "views": self.views,
            "hidden": self.hidden,
            "kept": self.kept,
        });
        let tmp = path().with_extension("json.tmp");
        let written = serde_json::to_vec(&json)
            .map_err(std::io::Error::other)
            .and_then(|bytes| std::fs::write(&tmp, bytes))
            .and_then(|_| std::fs::rename(&tmp, path()));
        if let Err(e) = written {
            tracing::warn!("bell: could not keep the notifications: {e}");
        }
    }

    /// The milestones the user's live lyrics passed since the last look, as notices. A lyric seen
    /// for the first time is only noted: its count so far is not news.
    fn passed(&mut self, list: &[limusic_core::limusic::MyLyric], now: i64) -> bool {
        let mut changed = false;
        for l in list.iter().filter(|l| l.live) {
            let m = milestone(l.views);
            match self.views.get(&l.video_id) {
                Some(&prev) if m > prev => {
                    let title =
                        if l.title.is_empty() { l.video_id.clone() } else { l.title.clone() };
                    let video_id = l.video_id.clone();
                    self.items.insert(0, Item::Views { video_id, title, milestone: m, at: now });
                }
                Some(_) => continue,
                None => {}
            }
            self.views.insert(l.video_id.clone(), m);
            changed = true;
        }
        self.items.truncate(KEEP);
        changed
    }

    /// Takes one notice off the card, by its `key`. The update on offer has none to take: it is
    /// an action, and the banner keeps its own ✕.
    fn dismiss(&mut self, key: &str) {
        self.items.retain(|i| i.key() != key);
        self.kept.extend(key.strip_prefix("f:").map(str::to_owned));
        if let Some(id) = key.strip_prefix("n:").and_then(|id| id.parse().ok()) {
            self.notes.retain(|n| n.id != id);
            self.hidden.push(id);
        }
        self.lit.retain(|k| k != key);
        self.going.retain(|(k, _)| k != key);
        self.save();
    }

    /// Takes every notice off the card but the update on offer.
    fn clear(&mut self) {
        self.items.clear();
        self.hidden.extend(self.notes.drain(..).map(|n| n.id));
        self.lit.retain(|k| k.starts_with("a:"));
        self.going.clear();
        self.save();
    }

    /// The notes the service sent, less those cleared here.
    fn take_notes(&mut self, notes: Vec<Note>) {
        self.hidden.retain(|id| notes.iter().any(|n| n.id == *id));
        self.notes = notes.into_iter().filter(|n| !self.hidden.contains(&n.id)).collect();
    }

    /// The keys of what is unread, the update offered among them.
    fn unread(&self, offered: Option<&Update>) -> Vec<String> {
        let update = offered
            .filter(|u| self.update_seen.as_deref() != Some(u.version.as_str()))
            .map(|u| format!("a:{}", u.version));
        let items = self.items.iter().filter(|i| i.at() > self.read_at).map(Item::key);
        let notes = self.notes.iter().filter(|n| n.unread).map(|n| format!("n:{}", n.id));
        update.into_iter().chain(items).chain(notes).collect()
    }
}

/// The update on offer, as the banner has it but whether or not its ✕ was pressed.
fn offered(cx: &App) -> Option<Update> {
    cx.try_global::<Updates>().and_then(|u| u.available.clone())
}

/// The automatic backups' error while they are on and failing. It goes when one succeeds.
fn failing(cx: &App) -> Option<String> {
    let b = cx.try_global::<Backups>()?;
    b.status.schedule.enabled.then(|| b.status.error.clone()).flatten()
}

const BACKUP_KEY: &str = "b:backup";

pub(super) fn init(state: &AppState, library: &Entity<crate::model::Library>, cx: &mut App) {
    let (mut items, read_at, update_seen, seen, views, hidden, mut kept) = load();
    // Nothing waits longer than two weeks: the newest ids are all that can still matter.
    kept.drain(..kept.len().saturating_sub(200));
    // An update just installed says so once, with its notes a click away. A first launch has
    // nothing to compare with.
    let version = env!("CARGO_PKG_VERSION");
    let last = state.db.get_setting("native_last_version");
    if last.as_deref() != Some(version) {
        if last.is_some() {
            let at = chrono::Utc::now().timestamp();
            items.insert(0, Item::Updated { version: version.into(), at });
            items.truncate(KEEP);
            super::changelog::after_update(version.into(), cx);
        }
        state.db.set_setting("native_last_version", version);
    }
    let demo = cfg!(debug_assertions) && std::env::var_os("LIMUSIC_BELL_DEMO").is_some();
    let mut bell = Bell {
        open: None,
        items,
        notes: Vec::new(),
        read_at,
        update_seen,
        lit: Vec::new(),
        backup_seen: None,
        seen,
        views,
        hidden,
        kept,
        opened: None,
        going: Vec::new(),
        due: false,
        asking: false,
        demo,
    };
    if demo {
        samples(&mut bell, state, cx);
    }
    bell.save();
    let bell = cx.new(|_| bell);
    cx.set_global(Model(bell.clone()));
    // An update found, or installing: the count and its row follow.
    let b = bell.clone();
    cx.observe_global::<Updates>(move |cx| b.update(cx, |_, cx| cx.notify())).detach();
    let b = bell.clone();
    cx.observe_global::<Backups>(move |cx| {
        // Recovered: the next failure is news again, even with the same error.
        let recovered = failing(cx).is_none();
        b.update(cx, |b, cx| {
            if recovered {
                b.backup_seen = None;
            }
            cx.notify()
        })
    })
    .detach();
    if demo {
        return;
    }
    // The subscriptions arrived, or were asked for by `look`.
    cx.observe(library, |_, cx| releases(cx)).detach();
    let library = library.clone();
    cx.spawn(async move |cx| {
        cx.background_executor().timer(FIRST_AFTER).await;
        loop {
            cx.update(|cx| look(&library, cx));
            cx.background_executor().timer(EVERY).await;
        }
    })
    .detach();
}

/// `LIMUSIC_BELL_DEMO=1` (debug builds): a sample of every kind, to judge the card by eye. The
/// releases are the newest Home keeps for the artists it knows, the notes are on songs from this
/// device's history, the update on offer is made up.
fn samples(bell: &mut Bell, state: &AppState, cx: &mut App) {
    let now = chrono::Utc::now().timestamp();
    cx.update_global::<Updates, _>(|u, _| u.available = Some(Update::sample("2.0.0-alpha.9")));
    let ago = [5 * 60, 26 * 3_600, 9 * 86_400];
    let mut items: Vec<Item> = artists::load()
        .into_values()
        .filter(|k| !k.name.is_empty())
        .filter_map(|k| Some((k.name, k.latest?)))
        .zip(ago)
        .map(|((artist, item), ago)| Item::Release { artist, item, at: now - ago })
        .collect();
    let version = env!("CARGO_PKG_VERSION").to_owned();
    items.push(Item::Updated { version, at: now - 3 * 3_600 });
    bell.items = items;
    // Under two days old is unread.
    bell.read_at = now - 2 * 86_400;
    let mut songs: Vec<innertube::SongItem> = Vec::new();
    for (json, ..) in state.db.listened_songs(now - 90 * 86_400, now) {
        let Ok(song) = serde_json::from_str::<innertube::SongItem>(&json) else { continue };
        if !songs.iter().any(|s| s.video_id == song.video_id) {
            songs.push(song);
        }
    }
    let note = |ix: usize, verdict: &str, fixed: bool, reason: Option<&str>, at: i64| {
        let song = songs.get(ix).cloned().unwrap_or_default();
        Note {
            id: ix as i64 + 1,
            revision: 0,
            video_id: song.video_id,
            title: song.title,
            artist: song.artists,
            verdict: verdict.into(),
            fixed,
            reason: reason.map(str::to_owned),
            at: now - at,
            unread: at < 2 * 86_400,
        }
    };
    bell.notes = vec![
        note(0, "reject", false, Some("The timing drifts after the second chorus."), 40 * 60),
        note(1, "approve", true, None, 4 * 86_400),
        note(2, "takedown", false, None, 12 * 86_400),
    ];
}

/// One look: the reviewers' notes, and the releases once the subscriptions are here.
fn look(library: &Entity<crate::model::Library>, cx: &mut App) {
    let st = nav::state(cx);
    let bell = model(cx);
    // Signed out of Limusic Lyrics this asks nothing: `notes` fails before any request.
    let job = limusic_core::rt::spawn({
        let st = st.clone();
        async move { limusic_core::limusic::notes(&st, true).await }
    });
    let b = bell.clone();
    let st_views = st.clone();
    cx.spawn(async move |cx| {
        let got = job.await.unwrap_or_else(|e| Err(e.to_string()));
        let signed_in = got.is_ok();
        b.update(cx, |b, cx| match got {
            Ok(notes) => {
                b.take_notes(notes);
                b.save();
                cx.notify();
            }
            Err(e) if e == "unauthorized" && !b.notes.is_empty() => {
                b.notes.clear();
                cx.notify();
            }
            // Unreachable: the last ones stay.
            Err(_) => {}
        });
        // Signed in: how often each of the user's lyrics was seen, for its milestones.
        if signed_in {
            let mine = limusic_core::rt::spawn(async move {
                limusic_core::limusic::my_lyrics(&st_views, None).await
            })
            .await;
            if let Ok(Ok((list, _))) = mine {
                let now = chrono::Utc::now().timestamp();
                b.update(cx, |b, cx| {
                    if b.passed(&list, now) {
                        b.save();
                        cx.notify();
                    }
                });
            }
        }
    })
    .detach();

    bell.update(cx, |b, _| b.due = true);
    let lib = library.read(cx);
    let ask = lib.loaded && !lib.extras_loaded && !lib.extras_loading;
    // Asked for here once a look, never from the observer: a failing load would ask forever.
    if ask && st.it.is_logged_in() {
        library.update(cx, |l, cx| l.load_extras(&st, cx));
    }
    releases(cx);
}

/// Reads the pages of the subscribed artists that are stale, then compares (`compare`). Waits for
/// the subscriptions to have loaded, and does nothing unless a look asked for it.
fn releases(cx: &mut App) {
    let bell = model(cx);
    let lib = cx.global::<nav::Ui>().library.read(cx);
    let b = bell.read(cx);
    if !b.due || b.asking || !lib.extras_loaded {
        return;
    }
    let subs: Vec<(String, String)> =
        lib.subscriptions.iter().map(|a| (a.id.clone(), a.title.clone())).collect();
    bell.update(cx, |b, _| {
        b.due = false;
        b.asking = true;
    });
    let st = nav::state(cx);
    let now = chrono::Utc::now().timestamp();
    let ids: Vec<String> = subs.iter().map(|(id, _)| id.clone()).collect();
    let job = limusic_core::rt::spawn(async move {
        let known = artists::load();
        let stale = artists::stale(&known, &ids, now);
        if stale.is_empty() {
            known
        } else {
            artists::refresh(st, stale, now).await
        }
    });
    cx.spawn(async move |cx| {
        let known = job.await.unwrap_or_default();
        bell.update(cx, |b, cx| {
            b.asking = false;
            // Dated when found, not when asked: a card opened meanwhile has not shown them.
            let found = chrono::Utc::now().timestamp().max(b.read_at + 1);
            if compare(&mut b.seen, &mut b.items, &subs, &known, found) {
                // Arriving in the open card: their dots, as the ones it opened with.
                if b.open.is_some() {
                    let new: Vec<String> =
                        b.items.iter().filter(|i| i.at() == found).map(Item::key).collect();
                    b.lit.extend(new);
                }
                b.save();
                cx.notify();
            }
        });
    })
    .detach();
}

/// Puts each release a subscribed artist's page lists for the first time into `items`, newest
/// first, and remembers it in `seen`. An artist met for the first time is only learned, and one
/// no longer subscribed is forgotten. True when anything changed.
fn compare(
    seen: &mut HashMap<String, Vec<String>>,
    items: &mut Vec<Item>,
    subs: &[(String, String)],
    known: &HashMap<String, Known>,
    now: i64,
) -> bool {
    let before = seen.len();
    seen.retain(|id, _| subs.iter().any(|(s, _)| s == id));
    let mut changed = seen.len() != before;
    for (id, title) in subs {
        let Some(k) = known.get(id) else { continue };
        // A page kept before releases were: wait for its next read.
        let Some(recent) = &k.recent else { continue };
        let Some(had) = seen.get_mut(id) else {
            seen.insert(id.clone(), recent.iter().map(|r| r.id.clone()).collect());
            changed = true;
            continue;
        };
        for r in recent {
            if had.contains(&r.id) {
                continue;
            }
            // Kept for good: a release that drops off the page and comes back is not new again.
            had.push(r.id.clone());
            let artist = if k.name.is_empty() { title.clone() } else { k.name.clone() };
            items.insert(0, Item::Release { artist, item: r.clone(), at: now });
            changed = true;
        }
    }
    items.truncate(KEEP);
    changed
}

fn set_open(open: Option<&'static str>, cx: &mut App) {
    let up = offered(cx);
    let failed = failing(cx);
    let bell = model(cx);
    if bell.read(cx).open == open {
        return;
    }
    let mut seen_note = None;
    let sent = theirs(cx).into_iter().filter(|(_, new)| *new).map(|(i, _)| format!("f:{}", i.id));
    let sent: Vec<String> = sent.collect();
    if open.is_some() {
        nav::state(cx).friends.mark_seen();
    }
    bell.update(cx, |b, cx| {
        b.open = open;
        if open.is_some() {
            b.opened = Some(Instant::now());
            b.lit = b.unread(up.as_ref());
            b.lit.extend(sent);
            if failed.is_some() && b.backup_seen != failed {
                b.lit.push(BACKUP_KEY.into());
            }
            b.backup_seen = failed;
            b.read_at = chrono::Utc::now().timestamp();
            b.update_seen = up.map(|u| u.version);
            b.save();
            // Newest first: the first is as far as there is to read.
            seen_note = b.notes.first().filter(|n| n.unread).map(|n| n.id);
            b.notes.iter_mut().for_each(|n| n.unread = false);
        } else {
            b.lit.clear();
        }
        cx.notify();
    });
    if let Some(last) = seen_note {
        let st = nav::state(cx);
        limusic_core::rt::spawn(async move {
            if let Err(e) = limusic_core::limusic::notes_seen(&st, last).await {
                tracing::info!("bell: the notes stay unread on the service: {e}");
            }
        });
    }
}

/// The rows' cascade: each starts this much after the one above, up to [`STAGGER_MAX`] rows.
const STAGGER: Duration = Duration::from_millis(30);
const STAGGER_MAX: u32 = 6;

/// 0..1 eased from `from`, asking for another frame until it lands. A start still ahead is 0.
fn since(from: Instant, dur: Duration, easing: &Easing, window: &mut Window) -> f32 {
    let now = Instant::now();
    let p = now.saturating_duration_since(from).as_secs_f32() / dur.as_secs_f32().max(1e-3);
    if p >= 1. {
        return 1.;
    }
    window.request_animation_frame();
    easing.sample(p)
}

/// Fades `keys` out, top first, and takes them off the card once gone: every notice when `all`
/// (the update on offer stays either way).
fn leave(keys: Vec<String>, all: bool, cx: &mut App) {
    let bell = model(cx);
    let start = Instant::now();
    let mut last = start;
    bell.update(cx, |b, cx| {
        for (ix, key) in keys.into_iter().enumerate() {
            if b.going.iter().any(|(k, _)| *k == key) {
                continue;
            }
            last = start + STAGGER * (ix as u32).min(STAGGER_MAX);
            b.going.push((key, last));
        }
        cx.notify();
    });
    let wait = last.saturating_duration_since(start) + motion::fast(cx);
    let keys: Vec<String> = bell.read(cx).going.iter().map(|(k, _)| k.clone()).collect();
    // What is done with once read. A song somebody sent still waits under the title bar.
    let done = theirs(cx).into_iter().filter(|(i, _)| i.kind != ItemKind::Song);
    let done: Vec<String> =
        done.filter(|(i, _)| keys.contains(&format!("f:{}", i.id))).map(|(i, _)| i.id).collect();
    cx.spawn(async move |cx| {
        cx.background_executor().timer(wait).await;
        cx.update(|cx| {
            friends::dismiss(done, cx);
            bell.update(cx, |b, cx| {
                keys.iter().for_each(|k| b.dismiss(k));
                if all {
                    b.clear();
                }
                cx.notify();
            })
        });
    })
    .detach();
}

const HOME: &str = "home-bell";
const TITLE: &str = "title-bell";

/// Home's bell and the card it opens, with the unread count over its corner. The view drawing it
/// observes `model(cx)`.
pub(super) fn button_with_card(window: &mut Window, cx: &mut App) -> impl IntoElement {
    let trigger = button(HOME)
        .outline()
        .icon(Icon::new(Hi("Notification01Icon")))
        .with_size(px(20. / 0.75))
        .size(px(36.));
    with_card(HOME, trigger, Anchor::TopRight, px(-3.), window, cx)
}

/// The bell in the top bar, its card hanging by `anchor`.
pub(super) fn title_button(anchor: Anchor, window: &mut Window, cx: &mut App) -> impl IntoElement {
    let muted = cx.theme().muted_foreground;
    let trigger = button(TITLE)
        .custom(ghost(cx.theme().foreground, cx))
        .h(px(35.))
        .w_8()
        .p_0()
        .child(icon("Notification01Icon").size(px(16.)).text_color(muted));
    with_card(TITLE, trigger, anchor, px(3.), window, cx)
}

/// `trigger` with the card under it and the unread count, `inset` from its top right corner.
fn with_card(
    id: &'static str,
    trigger: Button,
    anchor: Anchor,
    inset: Pixels,
    window: &mut Window,
    cx: &mut App,
) -> impl IntoElement {
    let bell = model(cx);
    let (count, open) = {
        let b = bell.read(cx);
        let failed = failing(cx);
        let unseen = failed.is_some() && b.backup_seen != failed;
        let sent = theirs(cx).iter().filter(|(_, new)| *new).count();
        (b.unread(offered(cx).as_ref()).len() + usize::from(unseen) + sent, b.open == Some(id))
    };
    let small = id == TITLE;
    let shown = motion::follow(
        motion::key(id, "count"),
        count > 0,
        motion::fast(cx),
        motion::enter(cx),
        false,
        window,
        cx,
    );
    let trigger = trigger.tooltip(t("notifications.title"));
    let theme = cx.theme();
    let badge = (count > 0).then(|| {
        div()
            .absolute()
            .top(inset)
            .right(inset)
            .min_w(px(if small { 14. } else { 16. }))
            .h(px(if small { 14. } else { 16. }))
            .px(px(if small { 3. } else { 4. }))
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .bg(theme.primary)
            .text_color(theme.primary_foreground)
            .text_size(px(if small { 9. } else { 10. }))
            .font_weight(FontWeight::BOLD)
            .opacity(shown)
            .child(if count > 9 { "9+".to_owned() } else { count.to_string() })
    });
    div()
        .relative()
        .flex_none()
        .child(
            Popover::new(motion::key(id, "card"))
                .anchor(anchor)
                .open(open)
                .on_open_change(move |open, _, cx| set_open(open.then_some(id), cx))
                .trigger(trigger)
                .w(px(PANEL_W))
                .p_0()
                .rounded(theme::radius_xl())
                .content(move |_, window, cx| card(&bell, window, cx)),
        )
        .children(badge)
}

/// What a row of the card shows, newest first after the update on offer.
enum Entry {
    Offered(Update),
    /// Automatic backups failing, with the error: not cleared, it goes once one succeeds.
    Backup(String),
    Kept(Item),
    Note(Note),
    /// Something a friend sent, and whether it is new.
    Friend(friends::Item),
}

impl Entry {
    fn key(&self) -> String {
        match self {
            Entry::Offered(up) => format!("a:{}", up.version),
            Entry::Backup(_) => BACKUP_KEY.into(),
            Entry::Kept(item) => item.key(),
            Entry::Note(n) => format!("n:{}", n.id),
            Entry::Friend(i) => format!("f:{}", i.id),
        }
    }
}

/// What friends sent, newest first, less the songs cleared here, and which of it is new.
fn theirs(cx: &App) -> Vec<(friends::Item, bool)> {
    let model = friends::model(cx);
    let view = &model.read(cx).view;
    let kept = &self::model(cx).read(cx).kept;
    let items = view.items.iter().enumerate().map(|(n, i)| (i.clone(), n < view.unseen));
    items.filter(|(i, _)| !kept.contains(&i.id)).collect()
}

fn card(bell: &Entity<Bell>, window: &mut Window, cx: &mut App) -> AnyElement {
    // Cleared to nothing: the empty card fades in where the rows were.
    let sent = theirs(cx);
    let empty = bell.read(cx).items.is_empty() && bell.read(cx).notes.is_empty() && sent.is_empty();
    let empty = empty && offered(cx).is_none();
    let fade = motion::arrive(
        "home-bell-empty",
        empty,
        motion::normal(cx),
        &motion::enter(cx),
        window,
        cx,
    );
    let b = bell.read(cx);
    let mut dated: Vec<(i64, Entry)> =
        b.items.iter().map(|i| (i.at(), Entry::Kept(i.clone()))).collect();
    dated.extend(b.notes.iter().map(|n| (n.at, Entry::Note(n.clone()))));
    dated.extend(sent.into_iter().map(|(i, _)| (i.at, Entry::Friend(i))));
    dated.sort_by_key(|(at, _)| std::cmp::Reverse(*at));
    let entries: Vec<Entry> = offered(cx)
        .map(Entry::Offered)
        .into_iter()
        .chain(failing(cx).map(Entry::Backup))
        .chain(dated.into_iter().map(|(_, e)| e))
        .collect();
    let lit = b.lit.clone();
    let theme = cx.theme();
    let clearable = entries.iter().any(|e| !matches!(e, Entry::Offered(_) | Entry::Backup(_)));
    let fresh = (!lit.is_empty()).then(|| {
        div()
            .flex_none()
            .px_2()
            .rounded(theme::radius_4xl())
            .bg(theme.primary.opacity(0.14))
            .text_color(theme.primary)
            .text_size(px(11.))
            .font_weight(FontWeight::SEMIBOLD)
            .child(tf("notifications.unread", &[("count", &lit.len().to_string())]))
    });
    let head = div()
        .h(px(48.))
        .pl_4()
        .pr_2()
        .flex()
        .items_center()
        .gap_2()
        .border_b_1()
        .border_color(theme.border)
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .child(t("notifications.title")),
        )
        .children(fresh)
        .child(div().flex_1())
        .when(clearable, |d| {
            d.child(
                button("home-bell-clear")
                    .ghost()
                    .px_3()
                    .flex_none()
                    .label(t("notifications.clear_all"))
                    .on_click({
                        let keys: Vec<String> = entries
                            .iter()
                            .filter(|e| !matches!(e, Entry::Offered(_) | Entry::Backup(_)))
                            .map(Entry::key)
                            .collect();
                        move |_, _, cx| leave(keys.clone(), true, cx)
                    }),
            )
        });
    if entries.is_empty() {
        return div()
            .flex()
            .flex_col()
            .child(head)
            .child(
                div()
                    .opacity(fade)
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_2()
                    .px_6()
                    .pt_4()
                    .pb_8()
                    .text_center()
                    .child(
                        div()
                            .size(px(44.))
                            .mb_1()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .bg(theme.muted)
                            .child(
                                icon("Notification01Icon")
                                    .size(px(20.))
                                    .text_color(theme.muted_foreground),
                            ),
                    )
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .child(t("notifications.empty")),
                    )
                    .child(
                        div()
                            .w_full()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(t("notifications.empty_hint")),
                    ),
            )
            .into_any_element();
    }
    let st = nav::state(cx);
    let dates = Dates::new(crate::i18n::current(st.db.get_setting("locale").as_deref()));
    let now = chrono::Utc::now().timestamp();
    // Rows cascade in as the card opens, and fade out as they are dismissed.
    let (fast, normal, easing) = (motion::fast(cx), motion::normal(cx), motion::enter(cx));
    let (opened, going) = (b.opened, b.going.clone());
    let rows: Vec<AnyElement> = entries
        .into_iter()
        .enumerate()
        .map(|(ix, e)| {
            let delay = STAGGER * (ix as u32).min(STAGGER_MAX);
            let shown = opened.map_or(1., |at| since(at + delay, normal, &easing, window));
            let key = e.key();
            let out = going
                .iter()
                .find(|(k, _)| *k == key)
                .map_or(0., |(_, at)| since(*at, fast, &easing, window));
            entry(ix, e, shown * (1. - out), &lit, &dates, now, cx)
        })
        .collect();
    div()
        .flex()
        .flex_col()
        .child(head)
        .child(
            div()
                .id("home-bell-list")
                .max_h(px(440.))
                .overflow_y_scroll()
                .p_1p5()
                .flex()
                .flex_col()
                .gap_0p5()
                .children(rows),
        )
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn entry(
    ix: usize,
    e: Entry,
    shown: f32,
    lit: &[String],
    dates: &Dates,
    now: i64,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let (muted, primary) = (theme.muted_foreground, theme.primary);
    let line =
        |s: String| div().min_w_0().truncate().text_sm().font_weight(FontWeight::MEDIUM).child(s);
    let detail = |s: String| div().text_xs().line_clamp(2).text_color(muted).child(s);
    match e {
        Entry::Offered(up) => {
            let page = up.page();
            let actions = div()
                .mt_2()
                .flex()
                .flex_wrap()
                .gap_2()
                .child(updates::action("home-bell-install", &up, cx))
                .child(
                    button("home-bell-notes")
                        .ghost()
                        .px_3()
                        .label(t("settings.sections.whats_new"))
                        .on_click(move |_, _, cx| cx.open_url(&page)),
                );
            let key = format!("a:{}", up.version);
            let body = div()
                .child(line(tf("settings.about.update_available", &[("version", &up.version)])))
                .child(actions);
            row(
                ix,
                mark("Download04Icon", primary),
                body,
                None,
                lit.contains(&key),
                None,
                None,
                shown,
                dates,
                now,
                cx,
            )
        }
        Entry::Backup(error) => {
            let body = div()
                .child(line(t("settings.data.auto_backup")))
                .child(detail(tf("settings.data.auto_backup_failed", &[("error", &error)])));
            let go: Click = Box::new(super::open_backup_settings);
            let m = mark("Alert02Icon", theme.danger);
            let lit = lit.iter().any(|k| k == BACKUP_KEY);
            row(ix, m, body, None, lit, Some(go), None, shown, dates, now, cx)
        }
        Entry::Kept(item) => {
            let key = item.key();
            let at = item.at();
            match item {
                Item::Release { artist, item, .. } => {
                    let picture = match item.thumbnail.as_deref() {
                        Some(url) => picture(covers::net(thumb(url, 96)), cx),
                        None => placeholder(px(PIC), theme::radius_md(), cx).into_any_element(),
                    };
                    let sub = match item.subtitle.as_deref() {
                        Some(s) => format!("{} · {s}", item.title),
                        None => item.title.clone(),
                    };
                    let body = div()
                        .child(line(tf("notifications.new_release", &[("artist", &artist)])))
                        .child(detail(sub));
                    let go: Click = Box::new(move |cx| cards::open_item(&item, cx));
                    let lit = lit.contains(&key);
                    row(
                        ix,
                        picture,
                        body,
                        Some(at),
                        lit,
                        Some(go),
                        Some(key),
                        shown,
                        dates,
                        now,
                        cx,
                    )
                }
                Item::Updated { version, .. } => {
                    let body = div()
                        .child(line(tf("notifications.updated", &[("version", &version)])))
                        .child(detail(t("notifications.updated_hint")));
                    let go: Click =
                        Box::new(move |cx| super::changelog::show(Some(version.clone()), cx));
                    let m = mark("SparklesIcon", primary);
                    let lit = lit.contains(&key);
                    row(ix, m, body, Some(at), lit, Some(go), Some(key), shown, dates, now, cx)
                }
                Item::Views { video_id, title, milestone, .. } => {
                    let count = super::settings::compact_count(milestone);
                    let body = div()
                        .child(line(tf(
                            "notifications.views_milestone",
                            &[("count", &count), ("title", &title)],
                        )))
                        .child(detail(t("notifications.views_hint")));
                    let go: Click = Box::new(super::open_contributing);
                    let p = video_picture(&video_id, cx);
                    let lit = lit.contains(&key);
                    row(ix, p, body, Some(at), lit, Some(go), Some(key), shown, dates, now, cx)
                }
            }
        }
        Entry::Friend(i) => {
            let key = format!("f:{}", i.id);
            let (picture, said, under) = friends::told(&i, PIC, cx);
            // One line alone stands in the middle of the picture beside it.
            let alone = under.is_none();
            let body = div().child(line(said)).children(under.map(detail));
            let body = body.when(alone, |d| d.min_h(px(PIC)).flex().flex_col().justify_center());
            // A song plays, a question gets its yes; a new friend is only told.
            let go = friends::action_of(&i).map(|(_, go)| -> Click { Box::new(move |cx| go(cx)) });
            let lit = lit.contains(&key);
            row(ix, picture, body, Some(i.at), lit, go, Some(key), shown, dates, now, cx)
        }
        Entry::Note(n) => {
            let key = format!("n:{}", n.id);
            let (badge, colour) = match (n.verdict.as_str(), n.fixed) {
                ("reject", _) => ("limusic.note_rejected", theme.danger),
                ("takedown", _) => ("limusic.note_taken_down", theme.danger),
                (_, true) => ("limusic.note_fixed", primary),
                _ => ("limusic.note_approved", primary),
            };
            let said = match (&n.reason, n.verdict.as_str()) {
                (Some(r), _) => tf("limusic.note_quote", &[("reason", r)]),
                (None, "approve") if n.fixed => t("limusic.note_fixed_silent"),
                // A plain approval (asked for with `approvals`): the lyric is live.
                (None, "approve") => t("limusic.note_approved_live"),
                _ => t("limusic.note_no_reason"),
            };
            let picture = video_picture(&n.video_id, cx);
            let title = if n.artist.is_empty() {
                n.title.clone()
            } else {
                format!("{} · {}", n.title, n.artist)
            };
            let body = div()
                .child(
                    div().flex().items_center().gap_2().child(line(title).flex_1()).child(
                        div()
                            .flex_none()
                            .px_2()
                            .rounded(theme::radius_4xl())
                            .bg(colour.opacity(0.14))
                            .text_color(colour)
                            .text_size(px(11.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(t(badge)),
                    ),
                )
                .child(detail(said));
            // Settings ▸ Contributing, where the lyric and its views are, as the web opens it.
            let go: Click = Box::new(super::open_contributing);
            let lit = lit.contains(&key);
            row(ix, picture, body, Some(n.at), lit, Some(go), Some(key), shown, dates, now, cx)
        }
    }
}

type Click = Box<dyn Fn(&mut App)>;

/// YouTube's thumbnail for a video, 16:9: the square crops its middle, the cover.
fn video_picture(video_id: &str, cx: &App) -> AnyElement {
    if limusic_core::limusic::plausible_id(video_id) {
        picture(covers::net(format!("https://i.ytimg.com/vi/{video_id}/mqdefault.jpg")), cx)
    } else {
        placeholder(px(PIC), theme::radius_md(), cx).into_any_element()
    }
}

/// One row: the picture, the words, and on the right how long ago and the unread dot. An unread
/// row keeps a faint primary wash. A row that goes somewhere washes in on hover and closes the
/// card on its click; one that can be `dismiss`ed trades its time for a ✕ while hovered.
#[allow(clippy::too_many_arguments)]
fn row(
    ix: usize,
    picture: AnyElement,
    body: gpui::Div,
    at: Option<i64>,
    unread: bool,
    go: Option<Click>,
    dismiss: Option<String>,
    shown: f32,
    dates: &Dates,
    now: i64,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let (muted, primary, accent) = (theme.muted_foreground, theme.primary, theme.accent);
    let radius = theme::radius_lg();
    let stamp = at.map(|at| ago(at, now, dates));
    motion::hovered(("home-bell-row", ix), move |h, _, cx| {
        let lit = if go.is_some() { h.t } else { 0. };
        // Faded by opacity, never hidden: the ✕ keeps its listeners (rule 6).
        let close = dismiss.map(|key| {
            let label = t("notifications.dismiss");
            super::widgets::icon_button(
                ("home-bell-dismiss", ix),
                "Cancel01Icon",
                14.,
                label,
                muted,
                cx,
                move |_, _, cx| leave(vec![key.clone()], false, cx),
            )
            .size(px(26.))
            .absolute()
            .top(px(-5.))
            .right(px(-5.))
            .opacity(h.t)
        });
        let away = if close.is_some() { 1. - h.t } else { 1. };
        let side = div()
            .relative()
            .flex_none()
            .min_w(px(16.))
            .flex()
            .flex_col()
            .items_end()
            .gap_1p5()
            .pt(px(2.))
            .text_xs()
            .text_color(muted)
            .children(stamp.map(|s| div().opacity(away).child(s)))
            .when(unread, |d| d.child(div().size(px(8.)).rounded_full().bg(primary)))
            .children(close);
        let rest = if unread { primary.opacity(0.06) } else { accent.opacity(0.) };
        let el = div()
            .id(("home-bell-row-el", ix))
            .opacity(shown)
            .flex()
            .items_start()
            .gap_3()
            .p_2p5()
            .rounded(radius)
            .bg(rest)
            .child(div().absolute().inset_0().rounded(radius).bg(accent.opacity(lit)))
            .relative()
            .child(picture)
            .child(body.flex_1().min_w_0())
            .child(side)
            .when_some(go, |d, go| {
                d.cursor_pointer().on_click(move |_, _, cx| {
                    set_open(None, cx);
                    go(cx);
                })
            });
        h.track(el).into_any_element()
    })
    .into_any_element()
}

/// An app notice's picture: its icon on a tinted square, the size of a cover.
fn mark(glyph: &'static str, colour: Hsla) -> AnyElement {
    div()
        .size(px(PIC))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(theme::radius_md())
        .bg(colour.opacity(0.12))
        .child(icon(glyph).size(px(18.)).text_color(colour))
        .into_any_element()
}

/// A cover off the network, cropped square: a video's thumbnail is 16:9.
fn picture(src: gpui::ImageSource, cx: &App) -> AnyElement {
    let (bg, r) = (cx.theme().muted, theme::radius_md());
    img(src)
        .size(px(PIC))
        .aspect_ratio(1.)
        .flex_none()
        .rounded(r)
        .object_fit(gpui::ObjectFit::Cover)
        .with_fallback(move || div().size(px(PIC)).rounded(r).bg(bg).into_any_element())
        .into_any_element()
}

/// How long ago, short: "Now", "5m", "3h", "2d", then the date.
pub(super) fn ago(at: i64, now: i64, dates: &Dates) -> String {
    let secs = (now - at).max(0);
    let n = |d: i64| (secs / d).to_string();
    match secs {
        0..60 => t("notifications.now"),
        60..3_600 => tf("notifications.minutes", &[("count", &n(60))]),
        3_600..86_400 => tf("notifications.hours", &[("count", &n(3_600))]),
        86_400..604_800 => tf("notifications.days", &[("count", &n(86_400))]),
        _ => chrono::DateTime::from_timestamp(at, 0)
            .map(|d| dates.medium(d.with_timezone(&chrono::Local).date_naive()))
            .unwrap_or_default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(id: &str) -> BrowseItem {
        BrowseItem {
            kind: "album",
            id: id.into(),
            title: id.into(),
            subtitle: Some("Single • 2026".into()),
            thumbnail: None,
            duration: None,
            album_id: None,
            artist_runs: Vec::new(),
            play_count: None,
            is_video: false,
            is_upload: false,
            explicit: false,
            avatar: None,
        }
    }

    fn page(name: &str, recent: Option<&[&str]>) -> Known {
        Known {
            name: name.into(),
            recent: recent.map(|ids| ids.iter().map(|id| release(id)).collect()),
            ..Default::default()
        }
    }

    #[test]
    fn a_release_is_new_only_once_and_only_after_the_artist_was_met() {
        let subs = vec![("UCa".to_owned(), "A".to_owned()), ("UCb".to_owned(), "B".to_owned())];
        let (mut seen, mut items) = (HashMap::new(), Vec::new());
        let mut known = HashMap::new();
        known.insert("UCa".to_owned(), page("Artist A", Some(&["one"])));
        // UCb's page was kept before releases were: nothing learned of it yet.
        known.insert("UCb".to_owned(), page("", None));
        assert!(compare(&mut seen, &mut items, &subs, &known, 10));
        assert!(items.is_empty(), "the first read only learns");
        assert!(!seen.contains_key("UCb"));

        known.insert("UCa".to_owned(), page("Artist A", Some(&["two", "one"])));
        known.insert("UCb".to_owned(), page("", Some(&["old"])));
        assert!(compare(&mut seen, &mut items, &subs, &known, 20));
        let keys = |items: &[Item]| items.iter().map(|i| (i.key(), i.at())).collect::<Vec<_>>();
        assert_eq!(keys(&items), [("r:two".to_owned(), 20)]);
        assert!(matches!(&items[0], Item::Release { artist, .. } if artist == "Artist A"));

        // "one" falls off the page and comes back: not new again; nothing changed.
        known.insert("UCa".to_owned(), page("Artist A", Some(&["two"])));
        assert!(!compare(&mut seen, &mut items, &subs, &known, 30));
        known.insert("UCa".to_owned(), page("Artist A", Some(&["two", "one"])));
        assert!(!compare(&mut seen, &mut items, &subs, &known, 40));
        assert_eq!(keys(&items), [("r:two".to_owned(), 20)]);

        // Unsubscribed from B: forgotten.
        assert!(compare(&mut seen, &mut items, &subs[..1], &known, 50));
        assert!(!seen.contains_key("UCb"));
    }

    #[test]
    fn cleared_notices_stay_cleared() {
        let note = |id| Note {
            id,
            revision: 0,
            video_id: String::new(),
            title: String::new(),
            artist: String::new(),
            verdict: "approve".into(),
            fixed: false,
            reason: None,
            at: 0,
            unread: true,
        };
        let mut b = Bell {
            open: Some(HOME),
            items: vec![
                Item::Updated { version: "2.0.0".into(), at: 2 },
                Item::Release { artist: "A".into(), item: release("r1"), at: 1 },
            ],
            notes: Vec::new(),
            read_at: 0,
            update_seen: None,
            lit: vec!["a:2.1.0".into(), "u:2.0.0".into(), "n:7".into()],
            backup_seen: None,
            seen: HashMap::new(),
            views: HashMap::new(),
            hidden: Vec::new(),
            kept: Vec::new(),
            opened: None,
            going: Vec::new(),
            due: false,
            asking: false,
            demo: true,
        };
        b.take_notes(vec![note(7), note(8)]);
        b.dismiss("u:2.0.0");
        b.dismiss("n:7");
        assert_eq!(b.items.len(), 1);
        assert_eq!(b.notes.iter().map(|n| n.id).collect::<Vec<_>>(), [8]);
        assert_eq!(b.lit, ["a:2.1.0"]);
        // The service sends 7 again: it stays off the card.
        b.take_notes(vec![note(7), note(8)]);
        assert_eq!(b.notes.len(), 1);
        b.clear();
        assert!(b.items.is_empty() && b.notes.is_empty());
        assert_eq!(b.lit, ["a:2.1.0"]);
        // A note the service no longer lists is forgotten.
        b.take_notes(vec![note(8)]);
        assert_eq!(b.hidden, [8]);
    }
}
