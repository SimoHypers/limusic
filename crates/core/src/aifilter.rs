//! "Hide AI-generated music": the setting, the two community lists it downloads, and the
//! listener's own corrections. Off by default, and nothing is downloaded while it is off.
//!
//! The native app's feature only (its keys are `native_`): the classic app shares this engine's
//! startup, so nothing here runs until the native app calls [`apply`] and [`spawn`].
//!
//! The lists come from the Limusic lyrics server (`/v1/ai/channels.bin`, `/v1/ai/names.bin`, wire
//! format in its README), which rebuilds them daily from AiSList and SoundProof. The matching
//! lives in the innertube crate (`AiList`); this only stores, downloads and rebuilds the predicate.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use innertube::{AiFile, AiList};

use crate::blocked::BlockedArtist;
use crate::db::Db;
use crate::state::AppState;

pub const SETTING: &str = "native_ai_filter";
const MARKED: &str = "native_ai_marked";
const ALLOWED: &str = "native_ai_allowed";
const CHECKED: &str = "native_ai_checked_at";
/// Both lists grow by tens of entries a day; twice a day is fresh enough, and a 304 costs nothing.
const EVERY: i64 = 12 * 3600;
/// Sent to the UI after anything here changes: the setting, a download, a mark.
pub const CHANGED: &str = "ai-filter-changed";

#[derive(Clone, Copy)]
enum Kind {
    Channels = 1,
    Names = 2,
}

impl Kind {
    fn file(self) -> &'static str {
        match self {
            Kind::Channels => "channels.bin",
            Kind::Names => "names.bin",
        }
    }
}

pub fn enabled(db: &Db) -> bool {
    db.get_setting(SETTING).as_deref() == Some("true")
}

fn entries(db: &Db, key: &str) -> Vec<BlockedArtist> {
    db.get_setting(key).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

fn save(db: &Db, key: &str, list: &[BlockedArtist]) {
    db.set_setting(key, &serde_json::to_string(list).unwrap_or_else(|_| "[]".into()));
}

/// Artists the listener marked as AI.
pub fn marked(db: &Db) -> Vec<BlockedArtist> {
    entries(db, MARKED)
}

/// Artists the listener said are not AI, whatever the lists say.
pub fn allowed(db: &Db) -> Vec<BlockedArtist> {
    entries(db, ALLOWED)
}

fn same(a: &BlockedArtist, b: &BlockedArtist) -> bool {
    match (&a.id, &b.id) {
        (Some(x), Some(y)) => x == y,
        _ => innertube::ailist::norm_name(&a.name) == innertube::ailist::norm_name(&b.name),
    }
}

/// Put `entry` on one list and take it off the other: an artist is either marked or allowed.
fn put(db: &Db, on: &str, off: &str, entry: BlockedArtist) {
    let mut other = entries(db, off);
    other.retain(|e| !same(e, &entry));
    save(db, off, &other);
    let mut list = entries(db, on);
    if !list.iter().any(|e| same(e, &entry)) {
        list.push(entry);
    }
    save(db, on, &list);
}

pub fn mark(db: &Db, entry: BlockedArtist) {
    put(db, MARKED, ALLOWED, entry);
}

pub fn allow(db: &Db, entry: BlockedArtist) {
    put(db, ALLOWED, MARKED, entry);
}

/// Take an artist off both lists, by [`BlockedArtist::key`]: back to whatever the lists say.
pub fn forget(db: &Db, key: &str) {
    for list in [MARKED, ALLOWED] {
        let mut l = entries(db, list);
        l.retain(|e| e.key() != key);
        save(db, list, &l);
    }
}

fn read(dir: &Path, kind: Kind) -> AiFile {
    std::fs::read(dir.join(kind.file()))
        .ok()
        .and_then(|b| AiFile::decode(kind as u8, &b))
        .unwrap_or_default()
}

/// The predicate for the current settings: empty when the filter is off.
pub fn build(db: &Db, dir: &Path) -> AiList {
    if !enabled(db) {
        return AiList::default();
    }
    let pairs = |v: Vec<BlockedArtist>| v.into_iter().map(|e| (e.id, e.name));
    AiList::new(
        read(dir, Kind::Channels),
        read(dir, Kind::Names),
        pairs(marked(db)),
        pairs(allowed(db)),
    )
}

/// The server's ETag is FNV-1a 64 of the body, so the copy on disk is its own validator.
fn etag(body: &[u8]) -> String {
    let h = body
        .iter()
        .fold(0xcbf2_9ce4_8422_2325u64, |h, &c| (h ^ c as u64).wrapping_mul(0x100_0000_01b3));
    format!("\"{h:016x}\"")
}

/// Fetch one list unless the copy on disk is current. `Ok(true)` when a new file was written.
async fn fetch(dir: &Path, kind: Kind) -> Result<bool, String> {
    let path = dir.join(kind.file());
    let have = std::fs::read(&path).ok();
    let url = format!("{}/v1/ai/{}", crate::lyrics::limusic_root(), kind.file());
    let mut req = crate::http::client()
        .get(&url)
        .header(reqwest::header::USER_AGENT, concat!("Limusic/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(60));
    if let Some(b) = have.as_deref().filter(|b| AiFile::decode(kind as u8, b).is_some()) {
        req = req.header(reqwest::header::IF_NONE_MATCH, etag(b));
    }
    let resp = req.send().await.map_err(|e| e.to_string())?;
    match resp.status().as_u16() {
        304 => Ok(false),
        200 => {
            let body = resp.bytes().await.map_err(|e| e.to_string())?;
            // Never replace a good copy with something that does not read.
            AiFile::decode(kind as u8, &body).ok_or("the list did not decode")?;
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
            let tmp = path.with_extension("tmp");
            std::fs::write(&tmp, &body)
                .and_then(|_| std::fs::rename(&tmp, &path))
                .map_err(|e| e.to_string())?;
            Ok(true)
        }
        s => Err(format!("HTTP {s}")),
    }
}

/// Bring both lists up to date when they are due (or `force`), then rebuild the predicate.
/// Nothing happens while the filter is off.
pub async fn refresh(st: &AppState, force: bool) {
    if !enabled(&st.db) {
        return;
    }
    let now = crate::db::now_secs();
    let last = st.db.get_setting(CHECKED).and_then(|s| s.parse::<i64>().ok()).unwrap_or(0);
    let dir = st.ai_lists_dir();
    let missing = [Kind::Channels, Kind::Names].iter().any(|k| !dir.join(k.file()).exists());
    if !force && !missing && now - last < EVERY {
        return;
    }
    let mut changed = false;
    let mut ok = true;
    for kind in [Kind::Channels, Kind::Names] {
        // Turned off meanwhile: nothing more is asked for.
        if !enabled(&st.db) {
            return;
        }
        match fetch(&dir, kind).await {
            Ok(c) => changed |= c,
            Err(e) => {
                ok = false;
                tracing::warn!(list = kind.file(), "AI filter list not updated: {e}");
            }
        }
    }
    if ok {
        st.db.set_setting(CHECKED, &now.to_string());
    }
    if changed {
        apply(st);
    }
}

/// Rebuild the predicate from what is stored and tell the UI.
pub fn apply(st: &AppState) {
    st.it.set_ai(build(&st.db, &st.ai_lists_dir()));
    let _ = st.app.emit(CHANGED, ());
}

/// Turn the filter on or off. On downloads the lists right away when there are none yet.
pub async fn set_enabled(st: &Arc<AppState>, on: bool) {
    st.db.set_setting(SETTING, if on { "true" } else { "false" });
    apply(st);
    if on {
        refresh(st, false).await;
    }
}

/// The background check: shortly after startup, then every hour (a no-op until [`EVERY`] passed).
pub fn spawn(state: Arc<AppState>) {
    crate::rt::spawn(async move {
        tokio::time::sleep(Duration::from_secs(30)).await;
        loop {
            refresh(&state, false).await;
            tokio::time::sleep(Duration::from_secs(3600)).await;
        }
    });
}

/// Where the two lists live: the app data dir, not the audio cache ("Clear caches" would throw
/// away a list that is only fetched twice a day).
pub fn dir(data_dir: &Path) -> PathBuf {
    data_dir.join("ai-lists")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db() -> Db {
        Db::open(Path::new(":memory:")).unwrap()
    }

    fn artist(id: Option<&str>, name: &str) -> BlockedArtist {
        BlockedArtist { id: id.map(str::to_owned), name: name.into() }
    }

    #[test]
    fn off_by_default_and_off_builds_an_empty_filter() {
        let db = db();
        assert!(!enabled(&db));
        mark(&db, artist(Some("UCx"), "X"));
        assert!(build(&db, Path::new("/nonexistent")).is_empty());
    }

    #[test]
    fn marking_and_allowing_move_an_artist_between_the_lists() {
        let db = db();
        mark(&db, artist(Some("UCx"), "X"));
        allow(&db, artist(Some("UCx"), "X renamed"));
        assert!(marked(&db).is_empty());
        assert_eq!(allowed(&db).len(), 1);
        mark(&db, artist(None, "Name Only"));
        mark(&db, artist(None, "name  only"));
        assert_eq!(marked(&db).len(), 1, "the same name twice is one entry");
        forget(&db, "UCx");
        assert!(allowed(&db).is_empty());
    }

    #[test]
    fn on_with_only_a_mark_hides_that_artist() {
        let db = db();
        db.set_setting(SETTING, "true");
        mark(&db, artist(Some("UCx"), "X"));
        let ai = build(&db, Path::new("/nonexistent"));
        assert_eq!(ai.artist(Some("UCx"), "X"), innertube::Ai::Hide);
    }

    #[test]
    fn etag_is_the_servers_fnv_of_the_body() {
        assert_eq!(etag(b"a"), "\"af63dc4c8601ec8c\"");
    }
}
