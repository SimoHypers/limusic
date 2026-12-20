//! Folders of the library: the listener's own grouping of their playlists, albums and artists,
//! folders inside folders too. YouTube has nothing like them, so they live on this machine only,
//! in SQLite under `native_folders` (D5), a card each so the sidebar draws them offline, and they
//! travel in backups. A card sits in one folder at most: putting it somewhere moves it. Deleting a
//! folder never deletes what is in it: its cards and folders move up to where it was.

use innertube::BrowseItem;
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::db::Db;

pub const KEY: &str = "native_folders";
/// A name is a label in a 240 px sidebar, not a description.
const NAME_MAX: usize = 80;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Folder {
    pub id: String,
    pub name: String,
    /// The folder it sits in; `None` at the top.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// Its cards, in the order they were put in.
    #[serde(default)]
    pub items: Vec<BrowseItem>,
}

/// What can go in a folder: a library's lists. Songs belong in playlists.
pub fn holds(kind: &str) -> bool {
    matches!(kind, "playlist" | "album" | "artist")
}

/// A playlist opened from an import is `PL…`, the library lists it as `VLPL…`.
pub fn bare(id: &str) -> &str {
    id.strip_prefix("VL").unwrap_or(id)
}

pub fn list(db: &Db) -> Vec<Folder> {
    parsed(db.get_setting(KEY).as_deref())
}

fn parsed(stored: Option<&str>) -> Vec<Folder> {
    stored.and_then(|s| serde_json::from_str(s).ok()).unwrap_or_default()
}

/// Changes the folders under the setting's one lock: `f` says whether it changed anything.
fn change(db: &Db, f: impl FnOnce(&mut Vec<Folder>) -> bool) {
    let kept = db.update_setting(KEY, |stored| {
        let mut all = parsed(stored);
        f(&mut all).then(|| serde_json::to_string(&all).ok()).flatten()
    });
    if let Err(e) = kept {
        tracing::warn!("folders: could not keep the change: {e}");
    }
}

fn clean(name: &str) -> Option<String> {
    let name: String = name.trim().chars().take(NAME_MAX).collect();
    (!name.is_empty()).then_some(name)
}

/// The folder holding the card `id`, if any.
pub fn holder<'a>(all: &'a [Folder], id: &str) -> Option<&'a Folder> {
    all.iter().find(|f| f.items.iter().any(|i| bare(&i.id) == bare(id)))
}

/// `id` is `of` or sits somewhere inside it.
pub fn within(all: &[Folder], id: &str, of: &str) -> bool {
    let mut at = Some(id);
    // Bounded by the number of folders: a cycle written by hand cannot loop forever.
    for _ in 0..=all.len() {
        match at {
            Some(a) if a == of => return true,
            Some(a) => at = all.iter().find(|f| f.id == a).and_then(|f| f.parent.as_deref()),
            None => return false,
        }
    }
    false
}

/// Makes a folder called `name` inside `parent` (at the top for `None`). Its id, or `None` for a
/// blank name or a parent that is gone.
pub fn create(db: &Db, name: &str, parent: Option<&str>) -> Option<String> {
    let name = clean(name)?;
    let mut made = None;
    change(db, |all| {
        if parent.is_some_and(|p| !all.iter().any(|f| f.id == p)) {
            return false;
        }
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let mut id = format!("folder-{stamp:x}");
        while all.iter().any(|f| f.id == id) {
            id.push('x');
        }
        all.push(Folder { id: id.clone(), name, parent: parent.map(str::to_owned), items: vec![] });
        made = Some(id);
        true
    });
    made
}

pub fn rename(db: &Db, id: &str, name: &str) {
    let Some(name) = clean(name) else { return };
    change(db, |all| match all.iter_mut().find(|f| f.id == id) {
        Some(f) if f.name != name => {
            f.name = name;
            true
        }
        _ => false,
    });
}

/// Deletes the folder `id`. What it held moves up to where it was: into its parent, or back among
/// the library's own lists at the top.
pub fn delete(db: &Db, id: &str) {
    change(db, |all| {
        let Some(at) = all.iter().position(|f| f.id == id) else { return false };
        let gone = all.remove(at);
        for f in all.iter_mut().filter(|f| f.parent.as_deref() == Some(id)) {
            f.parent = gone.parent.clone();
        }
        if let Some(up) = gone.parent.and_then(|p| all.iter_mut().find(|f| f.id == p)) {
            up.items.extend(gone.items);
        }
        true
    });
}

/// Puts `item` in the folder `into`, out of whichever held it; `None` takes it out of every folder.
pub fn put(db: &Db, item: &BrowseItem, into: Option<&str>) {
    if item.id.is_empty() || !holds(item.kind) {
        return;
    }
    change(db, |all| {
        if into.is_some_and(|i| !all.iter().any(|f| f.id == i)) {
            return false;
        }
        let mut changed = false;
        for f in all.iter_mut() {
            let before = f.items.len();
            f.items.retain(|i| bare(&i.id) != bare(&item.id));
            changed |= f.items.len() != before;
        }
        if let Some(f) = into.and_then(|i| all.iter_mut().find(|f| f.id == i)) {
            // A Heavy rotation card's count is not the album's: it would show in the folder forever.
            f.items.push(BrowseItem { play_count: None, ..item.clone() });
            changed = true;
        }
        changed
    });
}

/// Moves the folder `id` into `into` (`None`: to the top). Refused, `false`, into itself or into a
/// folder inside it.
pub fn nest(db: &Db, id: &str, into: Option<&str>) -> bool {
    let mut ok = false;
    change(db, |all| {
        if into.is_some_and(|i| within(all, i, id) || !all.iter().any(|f| f.id == i)) {
            return false;
        }
        let Some(f) = all.iter_mut().find(|f| f.id == id) else { return false };
        ok = true;
        let parent = into.map(str::to_owned);
        if f.parent == parent {
            return false;
        }
        f.parent = parent;
        true
    });
    ok
}

/// `id` no longer opens: the playlist was deleted. Takes the delete's own connection.
pub(crate) fn forget_in(conn: &Connection, id: &str) -> rusqlite::Result<()> {
    let stored: Option<String> = conn
        .query_row("SELECT value FROM settings WHERE key = ?1", [KEY], |r| r.get(0))
        .optional()?;
    let mut all = parsed(stored.as_deref());
    let before: usize = all.iter().map(|f| f.items.len()).sum();
    for f in all.iter_mut() {
        f.items.retain(|i| bare(&i.id) != bare(id));
    }
    if all.iter().map(|f| f.items.len()).sum::<usize>() == before {
        return Ok(());
    }
    let json = serde_json::to_string(&all)
        .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(std::io::Error::other(e))))?;
    conn.execute(
        "INSERT INTO settings(key, value) VALUES(?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        [KEY, &json],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::path::Path;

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

    fn items(db: &Db, id: &str) -> Vec<String> {
        let all = list(db);
        let f = all.iter().find(|f| f.id == id).unwrap();
        f.items.iter().map(|i| i.id.clone()).collect()
    }

    #[test]
    fn a_card_lives_in_one_folder_and_moves_between_them() {
        let db = db();
        assert_eq!(create(&db, "   ", None), None);
        let a = create(&db, " Chill ", None).unwrap();
        let b = create(&db, "Gym", None).unwrap();
        assert_ne!(a, b);
        assert_eq!(list(&db)[0].name, "Chill");
        put(&db, &card("playlist", "VLPL1"), Some(&a));
        put(&db, &card("album", "MPRE1"), Some(&a));
        // Songs are refused, and so is a folder that does not exist.
        put(&db, &card("song", "v1"), Some(&a));
        put(&db, &card("artist", "UC1"), Some("nope"));
        assert_eq!(items(&db, &a), ["VLPL1", "MPRE1"]);
        assert_eq!(list(&db)[0].items[0].play_count, None);
        // The same playlist by its bare id moves it.
        put(&db, &card("playlist", "PL1"), Some(&b));
        assert_eq!(items(&db, &a), ["MPRE1"]);
        assert_eq!(items(&db, &b), ["PL1"]);
        assert_eq!(holder(&list(&db), "VLPL1").map(|f| f.id.clone()), Some(b.clone()));
        put(&db, &card("album", "MPRE1"), None);
        assert!(items(&db, &a).is_empty());
        rename(&db, &a, "Calm");
        rename(&db, &a, "");
        assert_eq!(list(&db)[0].name, "Calm");
    }

    #[test]
    fn folders_nest_without_cycles_and_a_delete_moves_its_contents_up() {
        let db = db();
        let top = create(&db, "Top", None).unwrap();
        let mid = create(&db, "Mid", Some(&top)).unwrap();
        let low = create(&db, "Low", Some(&mid)).unwrap();
        assert_eq!(create(&db, "Orphan", Some("gone")), None);
        assert!(!nest(&db, &top, Some(&low)));
        assert!(!nest(&db, &mid, Some(&mid)));
        assert!(within(&list(&db), &low, &top));
        put(&db, &card("playlist", "VLPL1"), Some(&mid));
        delete(&db, &mid);
        let all = list(&db);
        assert_eq!(all.iter().find(|f| f.id == low).unwrap().parent, Some(top.clone()));
        assert_eq!(items(&db, &top), ["VLPL1"]);
        // At the top, a deleted folder's cards go back to the library's lists.
        delete(&db, &top);
        assert!(holder(&list(&db), "VLPL1").is_none());
        assert_eq!(list(&db).len(), 1);
        assert!(nest(&db, &low, None));
        assert_eq!(list(&db)[0].parent, None);
    }

    #[test]
    fn a_deleted_playlist_leaves_its_folder() {
        let db = db();
        let f = create(&db, "Mix", None).unwrap();
        put(&db, &card("playlist", "VLPLx"), Some(&f));
        put(&db, &card("album", "MPRE1"), Some(&f));
        db.forget_playlist("PLx");
        assert_eq!(items(&db, &f), ["MPRE1"]);
    }
}
