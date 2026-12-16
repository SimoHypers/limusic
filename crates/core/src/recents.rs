//! What plays started from: the albums and playlists behind Home's Jump back in and both sidebars'
//! Recently played. Kept in SQLite under `native_recents`, newest first (D61), so the app and its
//! pages read one list.

use innertube::BrowseItem;

use crate::db::Db;

/// Native's own key (D5): the Tauri app keeps its list in the webview's storage.
const KEY: &str = "native_recents";
/// How many are kept. Home and the sidebars show fewer; the rest are a sort away.
const MOST: usize = 20;

/// The albums and playlists plays last started from, newest first.
pub fn list(db: &Db) -> Vec<BrowseItem> {
    db.get_setting(KEY).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

/// Notes that a play started from `item`, an album or a playlist.
pub fn note(db: &Db, item: &BrowseItem) {
    if !matches!(item.kind, "album" | "playlist") || item.id.is_empty() {
        return;
    }
    match serde_json::to_string(&noted(list(db), item)) {
        Ok(json) => db.set_setting(KEY, &json),
        Err(e) => tracing::warn!("recents: could not keep what played: {e}"),
    }
}

/// `list` with `item` at its front, once, and the twenty newest kept.
fn noted(mut list: Vec<BrowseItem>, item: &BrowseItem) -> Vec<BrowseItem> {
    list.retain(|i| i.id != item.id);
    list.insert(0, BrowseItem { play_count: None, ..item.clone() });
    list.truncate(MOST);
    list
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use innertube::BrowseItem;

    use super::{list, note};
    use crate::db::Db;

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
    fn only_albums_and_playlists_are_kept() {
        let db = db();
        note(&db, &card("song", "abc"));
        note(&db, &card("artist", "UC1"));
        assert!(list(&db).is_empty());
    }
}
