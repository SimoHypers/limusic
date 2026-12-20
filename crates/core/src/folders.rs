//! Folders of the library: the listener's own grouping of their playlists, albums, artists and
//! songs (videos too), folders inside folders too. YouTube has nothing like them, so they live on
//! this machine only, in SQLite under `native_folders` (D5), a card each so the sidebar draws them
//! offline, and they travel in backups. A card sits in one folder at most: putting it somewhere
//! moves it. Deleting a folder never deletes what is in it: its cards and folders move up to where
//! it was. A folder may wear a picture the listener chose, copied into the covers folder; without
//! one the app draws its folder glyph.

use std::path::Path;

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
    /// The picture the listener chose: a file of ours in the covers folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover: Option<String>,
}

/// Why a picture was not taken.
#[derive(Debug, PartialEq)]
pub enum CoverError {
    /// Not a JPEG, PNG or WebP.
    Kind,
    /// Over [`COVER_MAX`].
    Size,
    /// The folder is gone, or the file could not be read or written.
    Failed(String),
}

/// shortcut: a flat size cap instead of a resize, as playlists have; the app decodes a cover at
/// the size it draws, so only the copy on disk is big. Resize on import if 8 MB bothers anyone.
pub const COVER_MAX: u64 = 8 * 1024 * 1024;

/// What can go in a folder: a library's lists, and songs and videos.
pub fn holds(kind: &str) -> bool {
    matches!(kind, "playlist" | "album" | "artist" | "song")
}

/// A playlist opened from an import is `PL…`, the library lists it as `VLPL…`.
pub fn bare(id: &str) -> &str {
    id.strip_prefix("VL").unwrap_or(id)
}

pub fn list(db: &Db) -> Vec<Folder> {
    let mut all = parsed(db.get_setting(KEY).as_deref());
    // A backup restored on another machine, or a covers folder emptied by hand, names a file that
    // is not there: the folder draws its glyph instead of a broken picture.
    for f in &mut all {
        f.cover = f.cover.take().filter(|p| Path::new(p).is_file());
    }
    all
}

fn parsed(stored: Option<&str>) -> Vec<Folder> {
    stored.and_then(|s| serde_json::from_str(s).ok()).unwrap_or_default()
}

/// Changes the folders under the setting's one lock: `f` says whether it changed anything.
/// `false` when the write failed: nothing the change promised (a file to drop) may happen then.
fn change(db: &Db, f: impl FnOnce(&mut Vec<Folder>) -> bool) -> bool {
    let kept = db.update_setting(KEY, |stored| {
        let mut all = parsed(stored);
        f(&mut all).then(|| serde_json::to_string(&all).ok()).flatten()
    });
    if let Err(e) = &kept {
        tracing::warn!("folders: could not keep the change: {e}");
    }
    kept.is_ok()
}

/// `path` is a picture this module copied in (`<dir>/folders/<name>`), so it may be deleted. A
/// restored backup can name any file as a folder's cover: that one is never touched.
fn ours(dir: &Path, path: &str) -> bool {
    let p = Path::new(path);
    p.file_name().is_some() && p.parent() == Some(dir.join("folders").as_path())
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
    let kept = change(db, |all| {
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
        let parent = parent.map(str::to_owned);
        all.push(Folder { id: id.clone(), name, parent, items: vec![], cover: None });
        made = Some(id);
        true
    });
    made.filter(|_| kept)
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
/// the library's own lists at the top. Its picture's copy in `dir` goes with it.
pub fn delete(db: &Db, dir: &Path, id: &str) {
    let mut picture = None;
    let kept = change(db, |all| {
        let Some(at) = all.iter().position(|f| f.id == id) else { return false };
        let gone = all.remove(at);
        picture = gone.cover.clone();
        for f in all.iter_mut().filter(|f| f.parent.as_deref() == Some(id)) {
            f.parent = gone.parent.clone();
        }
        if let Some(up) = gone.parent.and_then(|p| all.iter_mut().find(|f| f.id == p)) {
            up.items.extend(gone.items);
        }
        true
    });
    if let Some(p) = picture.filter(|p| kept && ours(dir, p)) {
        let _ = std::fs::remove_file(p);
    }
}

/// Copies `src` in as the folder `id`'s picture, or takes it away (`None`), and answers where the
/// copy is. It is only ever drawn on this machine, so WebP is fine where YouTube's uploader is not.
pub fn set_cover(
    db: &Db,
    dir: &Path,
    id: &str,
    src: Option<&Path>,
) -> Result<Option<String>, CoverError> {
    let fail = |e: std::io::Error| CoverError::Failed(e.to_string());
    let dest = match src {
        None => None,
        Some(src) => {
            let ext =
                src.extension().and_then(|e| e.to_str()).unwrap_or_default().to_ascii_lowercase();
            if !["jpg", "jpeg", "png", "webp"].contains(&ext.as_str()) {
                return Err(CoverError::Kind);
            }
            if src.metadata().map_err(fail)?.len() > COVER_MAX {
                return Err(CoverError::Size);
            }
            let dir = dir.join("folders");
            std::fs::create_dir_all(&dir).map_err(fail)?;
            // The id comes from a setting anyone can edit: only filename characters make the name.
            let stem: String =
                id.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').collect();
            // Stamped to the nanosecond, so a new picture never reads as the old one from the
            // image cache, however quickly it replaces it.
            let stamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos());
            let dest = dir.join(format!("{stem}-{stamp:x}.{ext}"));
            std::fs::copy(src, &dest).map_err(fail)?;
            Some(dest.to_string_lossy().into_owned())
        }
    };
    let (mut found, mut old) = (false, None);
    let kept = change(db, |all| {
        let Some(f) = all.iter_mut().find(|f| f.id == id) else { return false };
        found = true;
        old = std::mem::replace(&mut f.cover, dest.clone());
        old != f.cover
    });
    // Unlinked only now: the old picture stays on screen until the new one is kept. Not kept,
    // the new copy goes and the old one stays where the setting still points.
    let ok = found && kept;
    let spent = if ok { old.filter(|o| Some(o) != dest.as_ref()) } else { dest.clone() };
    if let Some(p) = spent.filter(|p| ours(dir, p)) {
        let _ = std::fs::remove_file(p);
    }
    match (found, kept) {
        (true, true) => Ok(dest),
        (false, _) => Err(CoverError::Failed("folder not found".into())),
        (true, false) => Err(CoverError::Failed("could not save the change".into())),
    }
}

/// Puts `item` in the folder `into`, out of whichever held it; `None` takes it out of every folder.
pub fn put(db: &Db, item: &BrowseItem, into: Option<&str>) {
    put_many(db, std::slice::from_ref(item), into);
}

/// [`put`] for many cards in one write, in their order: the Add to folder picker.
pub fn put_many(db: &Db, items: &[BrowseItem], into: Option<&str>) {
    let items: Vec<&BrowseItem> =
        items.iter().filter(|i| !i.id.is_empty() && holds(i.kind)).collect();
    if items.is_empty() {
        return;
    }
    change(db, |all| {
        if into.is_some_and(|i| !all.iter().any(|f| f.id == i)) {
            return false;
        }
        let mut changed = false;
        // Out of every other folder; one already in `into` keeps its place there.
        for f in all.iter_mut().filter(|f| Some(f.id.as_str()) != into) {
            let before = f.items.len();
            f.items.retain(|i| !items.iter().any(|item| bare(&i.id) == bare(&item.id)));
            changed |= f.items.len() != before;
        }
        if let Some(f) = into.and_then(|i| all.iter_mut().find(|f| f.id == i)) {
            for item in &items {
                if f.items.iter().any(|i| bare(&i.id) == bare(&item.id)) {
                    continue;
                }
                // A Heavy rotation card's count is not the album's: it would show in the folder
                // forever.
                f.items.push(BrowseItem { play_count: None, ..(*item).clone() });
                changed = true;
            }
        }
        changed
    });
}

/// Moves the folder `id` into `into` (`None`: to the top). Refused, `false`, into itself or into a
/// folder inside it.
pub fn nest(db: &Db, id: &str, into: Option<&str>) -> bool {
    let mut ok = false;
    let kept = change(db, |all| {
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
    ok && kept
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
        put(&db, &card("song", "v1"), Some(&a));
        // A folder that does not exist is refused, and so is what a folder cannot hold.
        put(&db, &card("artist", "UC1"), Some("nope"));
        put(&db, &card("episode", "e1"), Some(&a));
        assert_eq!(items(&db, &a), ["VLPL1", "MPRE1", "v1"]);
        assert_eq!(list(&db)[0].items[0].play_count, None);
        // The same playlist by its bare id moves it.
        put(&db, &card("playlist", "PL1"), Some(&b));
        assert_eq!(items(&db, &a), ["MPRE1", "v1"]);
        assert_eq!(items(&db, &b), ["PL1"]);
        assert_eq!(holder(&list(&db), "VLPL1").map(|f| f.id.clone()), Some(b.clone()));
        put(&db, &card("album", "MPRE1"), None);
        put(&db, &card("song", "v1"), None);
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
        delete(&db, Path::new("covers"), &mid);
        let all = list(&db);
        assert_eq!(all.iter().find(|f| f.id == low).unwrap().parent, Some(top.clone()));
        assert_eq!(items(&db, &top), ["VLPL1"]);
        // At the top, a deleted folder's cards go back to the library's lists.
        delete(&db, Path::new("covers"), &top);
        assert!(holder(&list(&db), "VLPL1").is_none());
        assert_eq!(list(&db).len(), 1);
        assert!(nest(&db, &low, None));
        assert_eq!(list(&db)[0].parent, None);
    }

    #[test]
    fn many_cards_go_in_at_once_and_a_picture_is_kept_then_dropped() {
        let db = db();
        let a = create(&db, "A", None).unwrap();
        let b = create(&db, "B", None).unwrap();
        put(&db, &card("album", "MPRE1"), Some(&a));
        let cards = [
            card("album", "MPRE1"),
            card("playlist", "PL2"),
            card("song", "v"),
            card("artist", "UC3"),
        ];
        put_many(&db, &cards, Some(&b));
        put_many(&db, &[card("playlist", "VLPL2")], Some(&b));
        assert!(items(&db, &a).is_empty());
        assert_eq!(items(&db, &b), ["MPRE1", "PL2", "v", "UC3"]);

        let dir = std::env::temp_dir().join(format!("limusic-folders-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (png, txt) = (dir.join("in.PNG"), dir.join("in.txt"));
        std::fs::write(&png, b"not really a png").unwrap();
        std::fs::write(&txt, b"x").unwrap();
        assert_eq!(set_cover(&db, &dir, &a, Some(&txt)), Err(CoverError::Kind));
        assert!(matches!(set_cover(&db, &dir, "gone", Some(&png)), Err(CoverError::Failed(_))));
        let kept = set_cover(&db, &dir, &a, Some(&png)).unwrap().unwrap();
        assert!(kept.ends_with(".png") && Path::new(&kept).is_file());
        assert_eq!(list(&db)[0].cover.as_deref(), Some(kept.as_str()));
        // A picture the machine no longer has reads as none.
        std::fs::remove_file(&kept).unwrap();
        assert_eq!(list(&db)[0].cover, None);
        let again = set_cover(&db, &dir, &a, Some(&png)).unwrap().unwrap();
        assert_eq!(set_cover(&db, &dir, &a, None), Ok(None));
        assert!(!Path::new(&again).exists());
        let last = set_cover(&db, &dir, &a, Some(&png)).unwrap().unwrap();
        // Replaced at once, the new copy has a name of its own and the old one goes.
        let newer = set_cover(&db, &dir, &a, Some(&png)).unwrap().unwrap();
        assert_ne!(newer, last);
        assert!(!Path::new(&last).exists());
        delete(&db, &dir, &a);
        assert!(!Path::new(&newer).exists());
        // A cover a restored backup points anywhere else is never deleted with its folder.
        let mut all = list(&db);
        all[0].cover = Some(png.to_string_lossy().into_owned());
        let _ = db.set_setting(KEY, &serde_json::to_string(&all).unwrap());
        delete(&db, &dir, &b);
        assert!(png.is_file());
        let _ = std::fs::remove_dir_all(&dir);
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
