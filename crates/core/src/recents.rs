//! What plays started from: the albums and playlists behind Home's Jump back in and both sidebars'
//! Recently played. Kept in SQLite under `native_recents`, newest first (D61), so the app and its
//! pages read one list, and a playlist that stops existing leaves it in the same write that removes
//! the playlist (`Db::delete_local_playlist`, `Db::forget_playlist`): no row is left opening the
//! GONE page.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use innertube::BrowseItem;
use rusqlite::{Connection, OptionalExtension};

use crate::db::Db;
use crate::state::AppState;

/// Native's own key (D5): the Tauri app keeps its list in the webview's storage.
const KEY: &str = "native_recents";
/// How many are kept. Home and the sidebars show fewer; the rest are a sort away.
const MOST: usize = 20;

/// The albums and playlists plays last started from, newest first.
pub fn list(db: &Db) -> Vec<BrowseItem> {
    db.get_setting(KEY).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

fn parsed(stored: Option<&str>) -> Vec<BrowseItem> {
    stored.and_then(|s| serde_json::from_str(s).ok()).unwrap_or_default()
}

/// Notes that a play started from `item`, an album or a playlist. Reads and writes the list under
/// its one lock: a note that read before a delete could otherwise write the deleted card back.
pub fn note(db: &Db, item: &BrowseItem) {
    if !matches!(item.kind, "album" | "playlist") || item.id.is_empty() || db.private_session() {
        return;
    }
    let kept =
        db.update_setting(KEY, |stored| serde_json::to_string(&noted(parsed(stored), item)).ok());
    if let Err(e) = kept {
        tracing::warn!("recents: could not keep what played: {e}");
    }
}

/// A signed `pl_c` playlist cover (a podcast's): YouTube lets the link lapse within a day, and the
/// card kept since then draws nothing.
fn lapses(url: &str) -> bool {
    url.contains("/pl_c/")
}

/// Reads again the page of each card whose cover lapses, for a fresh link, once per launch. True
/// when a card got one. A podcast or two at most, one request each.
pub async fn refresh_lapsing(state: &Arc<AppState>) -> bool {
    static DONE: AtomicBool = AtomicBool::new(false);
    if DONE.swap(true, Ordering::Relaxed) {
        return false;
    }
    let mut changed = false;
    for item in list(&state.db) {
        if item.kind != "playlist" || !item.thumbnail.as_deref().is_some_and(lapses) {
            continue;
        }
        let Ok(page) = crate::pages::playlist(state, item.id.clone(), None, None).await else {
            continue;
        };
        // As the playlist page draws it: a cover picked on this machine first.
        let fresh = page.cover.or(page.thumbnail);
        if let Some(url) = fresh.filter(|u| Some(u) != item.thumbnail.as_ref()) {
            changed |= set_art(&state.db, &item.id, &url);
        }
    }
    changed
}

/// `id`'s card takes `url` for its cover; false when it is no longer listed.
fn set_art(db: &Db, id: &str, url: &str) -> bool {
    let mut set = false;
    let kept = db.update_setting(KEY, |stored| {
        let mut all = parsed(stored);
        all.iter_mut().find(|i| i.id == id)?.thumbnail = Some(url.to_owned());
        set = true;
        serde_json::to_string(&all).ok()
    });
    set && kept.is_ok()
}

/// `list` with `item` at its front, once, and the twenty newest kept.
fn noted(mut list: Vec<BrowseItem>, item: &BrowseItem) -> Vec<BrowseItem> {
    list.retain(|i| i.id != item.id);
    list.insert(0, BrowseItem { play_count: None, ..item.clone() });
    list.truncate(MOST);
    list
}

/// `id` no longer opens: the playlist was deleted from this machine or the account. Takes the
/// connection the delete already holds, so a local playlist's rows and its card land together.
pub(crate) fn forget_in(conn: &Connection, id: &str) -> rusqlite::Result<()> {
    forget_listed(conn, KEY, id)
}

/// [`forget_in`] for any list of cards kept under `key` (Home's Shortcuts too).
pub(crate) fn forget_listed(conn: &Connection, key: &str, id: &str) -> rusqlite::Result<()> {
    let stored: Option<String> = conn
        .query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| r.get(0))
        .optional()?;
    let mut all = parsed(stored.as_deref());
    let before = all.len();
    // A playlist opened from an import is `PL…`, the library deletes it as `VLPL…`.
    fn bare(id: &str) -> &str {
        id.strip_prefix("VL").unwrap_or(id)
    }
    all.retain(|i| bare(&i.id) != bare(id));
    if all.len() == before {
        return Ok(());
    }
    let json = serde_json::to_string(&all)
        .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(std::io::Error::other(e))))?;
    conn.execute(
        "INSERT INTO settings(key, value) VALUES(?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        [key, &json],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use innertube::BrowseItem;

    use super::{lapses, list, note, set_art};
    use crate::db::Db;
    use crate::state::LOCAL_PLAYLIST_PREFIX;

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
            play_count: None,
            is_video: false,
            is_upload: false,
            explicit: false,
            avatar: None,
        }
    }

    fn ids(items: &[BrowseItem]) -> Vec<String> {
        items.iter().map(|i| i.id.clone()).collect()
    }

    #[test]
    fn what_played_last_leads_jump_back_in_once_and_the_list_keeps_twenty() {
        let db = db();
        for n in 0..20 {
            note(&db, &card("album", &n.to_string()));
        }
        let all = list(&db);
        assert_eq!(all[0].id, "19");
        note(&db, &card("album", "5"));
        let all = list(&db);
        assert_eq!((all.len(), all[0].id.as_str(), all[1].id.as_str()), (20, "5", "19"));
        assert_eq!(all.iter().filter(|i| i.id == "5").count(), 1);
        note(&db, &card("album", "20"));
        let all = list(&db);
        assert_eq!((all.len(), all[0].id.as_str(), all[19].id.as_str()), (20, "20", "1"));
    }

    #[test]
    fn a_lapsing_cover_is_replaced_in_place() {
        let db = db();
        let podcast = "https://i.ytimg.com/pl_c/PLx/studio_square_thumbnail.jpg?sqp=a&rs=b";
        assert!(lapses(podcast));
        assert!(!lapses("https://yt3.googleusercontent.com/abc=w544-h544"));
        note(&db, &BrowseItem { thumbnail: Some(podcast.into()), ..card("playlist", "MPSPx") });
        note(&db, &card("album", "MPREb_keep"));
        assert!(set_art(&db, "MPSPx", "https://fresh"));
        let all = list(&db);
        assert_eq!(ids(&all), ["MPREb_keep", "MPSPx"], "the order stays");
        assert_eq!(all[1].thumbnail.as_deref(), Some("https://fresh"));
        assert!(!set_art(&db, "gone", "https://fresh"));
    }

    #[test]
    fn a_private_session_leaves_no_recent() {
        let db = db();
        note(&db, &card("album", "a"));
        db.set_setting(crate::db::PRIVATE_KEY, "true");
        note(&db, &card("album", "b"));
        assert_eq!(list(&db).len(), 1, "played while it was on");
        db.set_setting(crate::db::PRIVATE_KEY, "false");
        note(&db, &card("album", "b"));
        assert_eq!(list(&db).len(), 2);
    }

    #[test]
    fn only_albums_and_playlists_are_kept() {
        let db = db();
        note(&db, &card("song", "abc"));
        note(&db, &card("artist", "UC1"));
        assert!(list(&db).is_empty());
    }

    /// A local playlist played from, so it is in the recents, then deleted. The row must go with it
    /// or the sidebar keeps a card that opens the GONE page.
    #[test]
    fn a_deleted_local_playlist_leaves_the_recent_list() {
        let db = db();
        let id = db.create_local_playlist("Road trip", 10).unwrap();
        let browse_id = format!("{LOCAL_PLAYLIST_PREFIX}{id}");
        note(&db, &card("playlist", &browse_id));
        note(&db, &card("album", "MPREb_keep"));
        db.delete_local_playlist(id).unwrap();
        assert_eq!(ids(&list(&db)), ["MPREb_keep"], "the deleted playlist left the recents");
    }

    #[test]
    fn a_deleted_youtube_playlist_leaves_the_recent_list() {
        let db = db();
        note(&db, &card("playlist", "VLgone"));
        note(&db, &card("playlist", "VLkeep"));
        db.forget_playlist("VLgone");
        assert_eq!(ids(&list(&db)), ["VLkeep"]);
    }

    #[test]
    fn a_playlist_played_without_its_vl_prefix_still_leaves() {
        let db = db();
        note(&db, &card("playlist", "PLgone"));
        note(&db, &card("playlist", "VLkeep"));
        db.forget_playlist("VLPLgone");
        assert_eq!(ids(&list(&db)), ["VLkeep"]);
    }

    #[test]
    fn forgetting_what_is_not_there_keeps_the_list_as_it_was() {
        let db = db();
        note(&db, &card("playlist", "VLkeep"));
        db.forget_playlist("VLnever");
        assert_eq!(ids(&list(&db)), ["VLkeep"]);
    }
}
