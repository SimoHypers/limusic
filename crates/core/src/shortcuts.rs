//! Home's Shortcuts: what the listener pinned there, in the order they arranged it. Kept in SQLite
//! under `native_shortcuts` (D5: the Tauri app keeps its grid in the webview's storage), a card
//! each, so the grid draws offline. A playlist that stops existing leaves it in the same write that
//! removes the playlist, as it leaves the recents (`Db::forget_playlist`).

use innertube::BrowseItem;
use rusqlite::Connection;

use crate::db::Db;

pub const KEY: &str = "native_shortcuts";
/// How many the grid holds (the web's `MAX_PICKS`). Past it an add is refused, never made room for:
/// every tile is one the listener chose, so none goes without them saying so.
pub const MOST: usize = 18;

/// What an add did.
#[derive(Debug, PartialEq, Eq)]
pub enum Added {
    Added,
    Already,
    Full,
}

/// The shortcuts, in the order the grid draws them.
pub fn list(db: &Db) -> Vec<BrowseItem> {
    parsed(db.get_setting(KEY).as_deref())
}

fn parsed(stored: Option<&str>) -> Vec<BrowseItem> {
    stored.and_then(|s| serde_json::from_str(s).ok()).unwrap_or_default()
}

/// Changes the list under its one lock: `f` says whether it changed anything worth writing.
fn change(db: &Db, f: impl FnOnce(&mut Vec<BrowseItem>) -> bool) {
    let kept = db.update_setting(KEY, |stored| {
        let mut list = parsed(stored);
        f(&mut list).then(|| serde_json::to_string(&list).ok()).flatten()
    });
    if let Err(e) = kept {
        tracing::warn!("shortcuts: could not keep the change: {e}");
    }
}

/// Pins `item` at the end of the grid.
pub fn add(db: &Db, item: &BrowseItem) -> Added {
    let mut out = Added::Already;
    if item.id.is_empty() || !matches!(item.kind, "song" | "album" | "playlist" | "artist") {
        return out;
    }
    change(db, |list| {
        out = added(list, item);
        out == Added::Added
    });
    out
}

fn added(list: &mut Vec<BrowseItem>, item: &BrowseItem) -> Added {
    if list.iter().any(|i| i.id == item.id) {
        return Added::Already;
    }
    if list.len() >= MOST {
        return Added::Full;
    }
    // A Heavy rotation card's count is not the album's: it would show on the tile forever.
    list.push(BrowseItem { play_count: None, ..item.clone() });
    Added::Added
}

pub fn remove(db: &Db, id: &str) {
    change(db, |list| {
        let before = list.len();
        list.retain(|i| i.id != id);
        list.len() != before
    });
}

/// Puts the grid in the order of `ids`, as a drag left it. A shortcut `ids` leaves out (pinned from
/// a menu meanwhile) keeps its place after them.
pub fn arrange(db: &Db, ids: &[String]) {
    change(db, |list| {
        let before: Vec<String> = list.iter().map(|i| i.id.clone()).collect();
        list.sort_by_key(|i| ids.iter().position(|id| *id == i.id).unwrap_or(usize::MAX));
        list.iter().map(|i| &i.id).ne(before.iter())
    });
}

/// `id` no longer opens: the playlist was deleted. Takes the delete's own connection.
pub(crate) fn forget_in(conn: &Connection, id: &str) -> rusqlite::Result<()> {
    crate::recents::forget_listed(conn, KEY, id)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use innertube::BrowseItem;

    use super::*;

    fn db() -> Db {
        Db::open(Path::new(":memory:")).unwrap()
    }

    fn card(kind: &'static str, id: &str) -> BrowseItem {
        BrowseItem {
            kind,
            id: id.into(),
            title: id.into(),
            subtitle: None,
            thumbnail: None,
            duration: None,
            album_id: None,
            artist_runs: Vec::new(),
            play_count: Some("9".into()),
            is_video: false,
            is_upload: false,
            explicit: false,
            avatar: None,
        }
    }

    fn ids(db: &Db) -> Vec<String> {
        list(db).into_iter().map(|i| i.id).collect()
    }

    #[test]
    fn a_shortcut_goes_on_the_end_once_and_a_full_grid_refuses_more() {
        let db = db();
        assert_eq!(add(&db, &card("album", "a")), Added::Added);
        assert_eq!(add(&db, &card("playlist", "b")), Added::Added);
        assert_eq!(add(&db, &card("album", "a")), Added::Already);
        assert_eq!(ids(&db), ["a", "b"]);
        assert_eq!(list(&db)[0].play_count, None);
        // Nothing to open: refused.
        assert_eq!(add(&db, &card("album", "")), Added::Already);
        for n in 2..MOST {
            add(&db, &card("song", &n.to_string()));
        }
        assert_eq!(add(&db, &card("song", "late")), Added::Full);
        assert_eq!(list(&db).len(), MOST);
        remove(&db, "a");
        assert_eq!(add(&db, &card("song", "late")), Added::Added);
        assert_eq!(ids(&db).last().map(String::as_str), Some("late"));
    }

    #[test]
    fn a_drag_orders_the_grid_and_a_deleted_playlist_leaves_it() {
        let db = db();
        for id in ["a", "b", "c", "VLPLx"] {
            add(&db, &card("playlist", id));
        }
        // "VLPLx" pinned meanwhile: it keeps its place after the dragged order.
        arrange(&db, &["c".into(), "a".into(), "b".into()]);
        assert_eq!(ids(&db), ["c", "a", "b", "VLPLx"]);
        db.forget_playlist("PLx");
        assert_eq!(ids(&db), ["c", "a", "b"]);
    }
}
