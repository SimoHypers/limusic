//! A playlist's sort (`ui/src/lib/sort.ts`): the choices, what YouTube can keep of one, and the
//! order this side computes for the ones it cannot do.
//!
//! YouTube sorts a playlist itself wherever it offers a sort menu, and remembers the choice, so
//! the page asks it for an ordered list instead of ordering one here. [`order`] is the fallback for
//! what YouTube cannot do (rank by our own play counts, reverse a stored order) and for lists it
//! offers no menu for at all.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::iter::Peekable;

use innertube::{PlaylistSort, SongItem};
use limusic_core::state::AppState;

use crate::i18n::t;

/// A sort the menu offers: one of YouTube's, or "Most played" from this device's history.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Key {
    Server(PlaylistSort),
    Plays,
}

pub(super) const DEFAULT: Key = Key::Server(PlaylistSort::Default);

/// The menu, in order. YouTube's "Top voted" is left out: a list can already be in it, so the key
/// round-trips, but nothing here can compute it for a list sorted on this side.
pub(super) const SORTS: [Key; 7] = [
    DEFAULT,
    Key::Server(PlaylistSort::Newest),
    Key::Server(PlaylistSort::Oldest),
    Key::Server(PlaylistSort::Title),
    Key::Server(PlaylistSort::Artist),
    Key::Server(PlaylistSort::Album),
    Key::Plays,
];

impl Key {
    /// What the menu and the button say.
    pub fn label(self) -> String {
        use PlaylistSort::*;
        t(match self {
            Key::Server(Default) => "sort.default",
            Key::Server(Newest) => "sort.newest",
            Key::Server(Oldest) => "sort.oldest",
            Key::Server(Title) => "sort.title",
            Key::Server(Artist) => "sort.artist",
            Key::Server(Album) => "sort.album",
            Key::Server(Top) => "sort.top",
            Key::Plays => "sort.plays",
        })
    }

    /// The name kept in the settings, the web's `SortKey` spelling.
    fn name(self) -> &'static str {
        use PlaylistSort::*;
        match self {
            Key::Server(Default) => "default",
            Key::Server(Newest) => "newest",
            Key::Server(Oldest) => "oldest",
            Key::Server(Title) => "title",
            Key::Server(Artist) => "artist",
            Key::Server(Album) => "album",
            Key::Server(Top) => "top",
            Key::Plays => "plays",
        }
    }

    pub(super) fn parse(name: &str) -> Option<Key> {
        let all = SORTS.into_iter().chain([Key::Server(PlaylistSort::Top)]);
        all.into_iter().find(|k| k.name() == name)
    }
}

/// The nearest order YouTube can store for this choice, or none ("Most played"). Direction exists
/// only on the date sorts, where reversing one is the other; a reversed Title, Artist or Album
/// stores the ascending one and keeps the reverse to itself (`persistedSort`).
pub(super) fn persisted(key: Key, desc: bool) -> Option<PlaylistSort> {
    match key {
        Key::Plays => None,
        Key::Server(PlaylistSort::Newest | PlaylistSort::Oldest) => {
            Some(if (key == Key::Server(PlaylistSort::Newest)) != desc {
                PlaylistSort::Newest
            } else {
                PlaylistSort::Oldest
            })
        }
        Key::Server(s) => Some(s),
    }
}

/// Whether YouTube's stored order is exactly this choice, direction included (`storedExactly`).
pub(super) fn stored_exactly(key: Key, desc: bool) -> bool {
    match key {
        Key::Plays => false,
        Key::Server(PlaylistSort::Newest | PlaylistSort::Oldest) => true,
        Key::Server(_) => !desc,
    }
}

/// What to ask YouTube for: "Most played" ranks the playlist's own order.
pub(super) fn fetch_sort(key: Key) -> PlaylistSort {
    match key {
        Key::Server(s) => s,
        Key::Plays => PlaylistSort::Default,
    }
}

/// The places of `items` in the order `key` puts them (`sortSongs`). `newest_first` says which end
/// of the incoming order is the newest addition: Liked Music arrives newest first, every other
/// playlist oldest first. `desc` reverses what the key ordered, and nothing else: ties keep the
/// playlist's order, a song with no album still sorts last. "Most played" puts the most played
/// first, so descending is the least played first.
pub(super) fn order(
    items: &[SongItem],
    key: Key,
    newest_first: bool,
    desc: bool,
    plays: &HashMap<String, i64>,
) -> Vec<usize> {
    let mut ix: Vec<usize> = (0..items.len()).collect();
    let dir = |o: Ordering| if desc { o.reverse() } else { o };
    match key {
        // "Top voted" off the server has nothing to rank by, so it reads as Default.
        Key::Server(PlaylistSort::Default | PlaylistSort::Top) => {
            if desc {
                ix.reverse();
            }
        }
        Key::Server(PlaylistSort::Newest | PlaylistSort::Oldest) => {
            if ((key == Key::Server(PlaylistSort::Newest)) != desc) != newest_first {
                ix.reverse();
            }
        }
        Key::Plays => {
            let n = |i: usize| plays.get(&items[i].video_id).copied().unwrap_or(0);
            ix.sort_by(|&a, &b| dir(n(b).cmp(&n(a))));
        }
        // A grouping: inside one album the playlist's own order stands, so an album added in one
        // go keeps its track order. Descending reverses the albums, not the tracks within one.
        Key::Server(PlaylistSort::Album) => {
            let album = |i: usize| items[i].album.as_deref().filter(|a| !a.is_empty());
            ix.sort_by(|&a, &b| match (album(a), album(b)) {
                (Some(x), Some(y)) => dir(collate(x, y)),
                (x, y) => x.is_none().cmp(&y.is_none()),
            });
        }
        // Title orders an artist's block; on a title sort the tiebreak is a no-op.
        Key::Server(s) => {
            let by = |i: usize| match s {
                PlaylistSort::Title => &items[i].title,
                _ => &items[i].artists,
            };
            ix.sort_by(|&a, &b| {
                dir(collate(by(a), by(b)).then_with(|| collate(&items[a].title, &items[b].title)))
            });
        }
    }
    ix
}

/// Names compared the way the web's `Intl.Collator(numeric, base)` does: case ignored, and a run
/// of digits by its value, so "Track 2" comes before "Track 10".
// shortcut: accents still count ("é" after "z"); fold them if a language's lists read wrong.
pub(super) fn collate(a: &str, b: &str) -> Ordering {
    fn digits(it: &mut Peekable<impl Iterator<Item = char>>) -> String {
        std::iter::from_fn(|| it.next_if(char::is_ascii_digit)).collect()
    }
    let mut a = a.chars().flat_map(char::to_lowercase).peekable();
    let mut b = b.chars().flat_map(char::to_lowercase).peekable();
    loop {
        match (a.peek().copied(), b.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, _) => return Ordering::Less,
            (_, None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let (p, q) = (digits(&mut a), digits(&mut b));
                let (p, q) = (p.trim_start_matches('0'), q.trim_start_matches('0'));
                let o = p.len().cmp(&q.len()).then_with(|| p.cmp(q));
                if o != Ordering::Equal {
                    return o;
                }
            }
            (Some(x), Some(y)) => {
                if x != y {
                    return x.cmp(&y);
                }
                a.next();
                b.next();
            }
        }
    }
}

/// The sorts kept on this device: only what YouTube will not hold ("Most played", a reversed
/// Title, Artist or Album, any sort on a list it stores none for). Everything else is read back
/// off the playlist itself, so a sort changed in YouTube Music turns up here too. Native's own key
/// (D5): the Tauri app keeps its map in the webview's storage.
pub(super) const STORE: &str = "native_playlist_sort";

/// The sort this device keeps for the playlist `id`, if any.
pub(super) fn saved(st: &AppState, id: &str) -> Option<(Key, bool)> {
    let all: serde_json::Value = serde_json::from_str(&st.db.get_setting(STORE)?).ok()?;
    let entry = all.get(id)?;
    let key = Key::parse(entry.get("sort")?.as_str()?)?;
    Some((key, entry.get("desc").and_then(|d| d.as_bool()).unwrap_or(false)))
}

/// Keep the playlist's sort on this device, or forget it when YouTube keeps it exactly.
pub(super) fn remember(st: &AppState, id: &str, key: Key, desc: bool, kept_by_youtube: bool) {
    let mut all = st
        .db
        .get_setting(STORE)
        .and_then(|s: String| serde_json::from_str::<serde_json::Value>(&s).ok())
        .filter(|v| v.is_object())
        .unwrap_or_else(|| serde_json::json!({}));
    let Some(map) = all.as_object_mut() else { return };
    if kept_by_youtube {
        if map.remove(id).is_none() {
            return;
        }
    } else {
        map.insert(id.to_owned(), serde_json::json!({ "sort": key.name(), "desc": desc }));
    }
    st.db.set_setting(STORE, &all.to_string());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(id: &str, title: &str, artists: &str, album: Option<&str>) -> SongItem {
        SongItem {
            video_id: id.into(),
            title: title.into(),
            artists: artists.into(),
            album: album.map(Into::into),
            ..Default::default()
        }
    }

    fn list() -> Vec<SongItem> {
        vec![
            song("a", "track 10", "Zed", Some("Beta")),
            song("b", "Track 2", "amy", None),
            song("c", "apple", "Zed", Some("alpha")),
            song("d", "Banana", "Amy", Some("Beta")),
        ]
    }

    #[test]
    fn title_and_artist_ignore_case_and_read_numbers() {
        let none = HashMap::new();
        let title = Key::Server(PlaylistSort::Title);
        assert_eq!(order(&list(), title, false, false, &none), [2, 3, 1, 0]);
        assert_eq!(order(&list(), title, false, true, &none), [0, 1, 3, 2]);
        // An artist's block in title order.
        let artist = Key::Server(PlaylistSort::Artist);
        assert_eq!(order(&list(), artist, false, false, &none), [3, 1, 2, 0]);
    }

    #[test]
    fn album_groups_keep_their_order_and_no_album_stays_last() {
        let none = HashMap::new();
        let album = Key::Server(PlaylistSort::Album);
        assert_eq!(order(&list(), album, false, false, &none), [2, 0, 3, 1]);
        assert_eq!(order(&list(), album, false, true, &none), [0, 3, 2, 1]);
    }

    #[test]
    fn dates_follow_which_end_is_newest() {
        let none = HashMap::new();
        let newest = Key::Server(PlaylistSort::Newest);
        assert_eq!(order(&list(), newest, false, false, &none), [3, 2, 1, 0]);
        assert_eq!(order(&list(), newest, true, false, &none), [0, 1, 2, 3]);
        assert_eq!(order(&list(), newest, false, true, &none), [0, 1, 2, 3]);
        assert_eq!(order(&list(), DEFAULT, false, true, &none), [3, 2, 1, 0]);
    }

    #[test]
    fn most_played_first_and_ties_keep_the_list_order() {
        let plays = HashMap::from([("c".to_string(), 5), ("a".to_string(), 2)]);
        assert_eq!(order(&list(), Key::Plays, false, false, &plays), [2, 0, 1, 3]);
        assert_eq!(order(&list(), Key::Plays, false, true, &plays), [1, 3, 0, 2]);
    }

    #[test]
    fn what_youtube_can_keep() {
        let (newest, title) = (Key::Server(PlaylistSort::Newest), Key::Server(PlaylistSort::Title));
        assert_eq!(persisted(newest, true), Some(PlaylistSort::Oldest));
        assert_eq!(persisted(title, true), Some(PlaylistSort::Title));
        assert_eq!(persisted(Key::Plays, false), None);
        assert!(stored_exactly(newest, true));
        assert!(!stored_exactly(title, true));
        assert!(!stored_exactly(Key::Plays, false));
        assert_eq!(Key::parse("plays"), Some(Key::Plays));
        assert_eq!(Key::parse("top"), Some(Key::Server(PlaylistSort::Top)));
    }

    #[test]
    fn numbers_by_value_case_ignored() {
        assert_eq!(collate("Track 2", "track 10"), Ordering::Less);
        assert_eq!(collate("ABC", "abc"), Ordering::Equal);
        assert_eq!(collate("a01", "a1"), Ordering::Equal);
        assert_eq!(collate("ab", "abc"), Ordering::Less);
    }
}
