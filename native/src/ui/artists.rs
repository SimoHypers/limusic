//! What Home shows of the artists played most (D68): each one's name, photograph, banner and newest
//! release, read off their page and kept between sessions, so Home asks YouTube for an artist at
//! most every few days instead of on every visit (D61 held the lineup back for exactly that).

use std::collections::HashMap;
use std::sync::Arc;

use chrono::Datelike as _;
use innertube::models::browse::ArtistPage;
use innertube::BrowseItem;
use limusic_core::state::AppState;

/// How long an artist's page is kept before Home asks for it again.
const KEEP: i64 = 3 * 86_400;
/// The most pages one visit asks for, one after another.
const ASK: usize = 12;

/// An artist's page, as much of it as Home draws.
#[derive(Clone, Default)]
pub struct Known {
    /// Their name as their page gives it; empty for a page that never parsed, which Home skips.
    pub name: String,
    /// The round photograph, which only some channels have.
    pub avatar: Option<String>,
    /// The banner over their page.
    pub banner: Option<String>,
    /// Their newest album or single (`newest`).
    pub latest: Option<BrowseItem>,
    /// Their releases dated this year or last (`recent`), which the bell compares between reads
    /// (`bell::releases`). `None` for a page kept before they were.
    pub recent: Option<Vec<BrowseItem>>,
    /// When the page was read, in unix seconds.
    pub at: i64,
}

impl Known {
    fn of(page: &ArtistPage, now: i64) -> Known {
        Known {
            name: page.name.clone().unwrap_or_default(),
            avatar: page.avatar.clone(),
            banner: page.thumbnail.clone(),
            latest: newest(page),
            recent: Some(recent(page, now)),
            at: now,
        }
    }
}

fn path() -> std::path::PathBuf {
    crate::data_dir().join("native-artists.json")
}

/// What is kept, by channel. A file that is missing or unreadable is nothing kept.
pub fn load() -> HashMap<String, Known> {
    let Some(serde_json::Value::Object(map)) =
        std::fs::read(path()).ok().and_then(|b| serde_json::from_slice(&b).ok())
    else {
        return HashMap::new();
    };
    let text = |v: &serde_json::Value, k: &str| v[k].as_str().map(str::to_owned);
    map.into_iter()
        .map(|(id, v)| {
            let known = Known {
                name: text(&v, "name").unwrap_or_default(),
                avatar: text(&v, "avatar"),
                banner: text(&v, "banner"),
                latest: serde_json::from_value(v["latest"].clone()).ok(),
                recent: serde_json::from_value(v["recent"].clone()).ok(),
                at: v["at"].as_i64().unwrap_or(0),
            };
            (id, known)
        })
        .collect()
}

/// Written whole and then moved into place, so a crash mid-write leaves the last good file.
fn save(map: &HashMap<String, Known>) {
    let json: serde_json::Map<String, serde_json::Value> = map
        .iter()
        .map(|(id, k)| {
            let v = serde_json::json!({
                "name": k.name,
                "avatar": k.avatar,
                "banner": k.banner,
                "latest": k.latest,
                "recent": k.recent,
                "at": k.at,
            });
            (id.clone(), v)
        })
        .collect();
    let tmp = path().with_extension("json.tmp");
    let written = serde_json::to_vec(&json)
        .map_err(std::io::Error::other)
        .and_then(|bytes| std::fs::write(&tmp, bytes))
        .and_then(|_| std::fs::rename(&tmp, path()));
    if let Err(e) = written {
        tracing::warn!("home: could not keep the artists' pages: {e}");
    }
}

/// Which of `ids` need their page read again at `now`: never read, or read over `KEEP` ago.
pub fn stale(known: &HashMap<String, Known>, ids: &[String], now: i64) -> Vec<String> {
    ids.iter().filter(|id| known.get(*id).is_none_or(|k| now - k.at >= KEEP)).cloned().collect()
}

/// Reads the pages of `ids` (the stale ones, `stale`), one after another and at most `ASK` of
/// them, keeps them, and gives back all that is kept. The first that fails ends the run: what is
/// left waits for the next visit rather than pressing on against a refusing YouTube.
pub async fn refresh(st: Arc<AppState>, ids: Vec<String>, now: i64) -> HashMap<String, Known> {
    // Home and the bell both read and rewrite the file: one at a time, or one loses the other's.
    static ONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _one = ONE.lock().await;
    let mut known = load();
    // The other run may have read some of them while this one waited.
    let ids = stale(&known, &ids, now);
    let Ok(client) = limusic_core::pages::metadata_client(&st) else { return known };
    for id in ids.into_iter().take(ASK) {
        match st.it.artist(client, &id).await {
            Ok(page) => {
                known.insert(id, Known::of(&page, now));
            }
            Err(e) => {
                tracing::warn!("home: an artist's page failed, the rest wait: {e}");
                break;
            }
        }
    }
    save(&known);
    known
}

/// One artist, for the Search page's top result: as Home keeps them, else read now. Not kept: the
/// bell tells a new release from what is kept, and a search is not an artist played.
pub async fn one(st: &AppState, id: &str, now: i64) -> Option<Known> {
    if let Some(k) = load().remove(id).filter(|k| now - k.at < KEEP) {
        return Some(k);
    }
    let client = st.clients.get(innertube::METADATA_CLIENT)?;
    st.it.artist(client, id).await.ok().map(|page| Known::of(&page, now))
}

/// An artist's newest album or single: the latest year any of their pages' release cards names,
/// the first such card on a tie (YouTube lists each shelf newest first).
pub(super) fn newest(page: &ArtistPage) -> Option<BrowseItem> {
    page.sections
        .iter()
        .flat_map(|c| &c.items)
        .filter(|i| i.kind == "album")
        .filter_map(|i| Some((year(i)?, i)))
        .min_by_key(|(y, _)| std::cmp::Reverse(*y))
        .map(|(_, i)| i.clone())
}

/// An artist's releases dated this year or last, each once: what a new one is told apart from.
fn recent(page: &ArtistPage, now: i64) -> Vec<BrowseItem> {
    let this_year = chrono::DateTime::from_timestamp(now, 0).map_or(0, |d| d.year());
    let mut out: Vec<BrowseItem> = Vec::new();
    for item in page.sections.iter().flat_map(|c| &c.items).filter(|i| i.kind == "album") {
        if year(item).is_some_and(|y| y >= this_year - 1) && !out.iter().any(|o| o.id == item.id) {
            out.push(item.clone());
        }
    }
    out
}

/// The year a release card's subtitle names ("Single • 2025", "2019").
pub fn year(item: &BrowseItem) -> Option<i32> {
    item.subtitle
        .as_deref()?
        .split(|c: char| !c.is_ascii_digit())
        .filter(|w| w.len() == 4)
        .filter_map(|w| w.parse().ok())
        .find(|y| (1900..2200).contains(y))
}

#[cfg(test)]
mod tests {
    use super::*;
    use innertube::models::browse::ArtistCarousel;

    fn card(id: &str, sub: &str) -> BrowseItem {
        BrowseItem {
            kind: "album",
            id: id.into(),
            title: id.into(),
            subtitle: Some(sub.into()),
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
    fn the_newest_release_is_the_latest_year_and_the_first_on_a_tie() {
        let shelf = |items| ArtistCarousel {
            title: String::new(),
            items,
            more_browse_id: None,
            more_params: None,
        };
        let page = ArtistPage {
            name: None,
            thumbnail: None,
            avatar: None,
            description: None,
            subscribers: None,
            monthly_listeners: None,
            views: None,
            channel_id: String::new(),
            subscribed: false,
            radio_playlist_id: None,
            top_songs: Vec::new(),
            top_songs_id: None,
            sections: vec![
                shelf(vec![card("old", "Album • 2019"), card("none", "Album")]),
                shelf(vec![card("new", "Single • 2025"), card("also", "2025")]),
            ],
        };
        assert_eq!(newest(&page).map(|i| i.id), Some("new".to_owned()));
        // Read in 2026 (2026-01-01 UTC): 2025 and 2026 are recent, 2019 and an undated card not.
        let ids: Vec<String> = recent(&page, 1_767_225_600).into_iter().map(|i| i.id).collect();
        assert_eq!(ids, ["new", "also"]);
        assert_eq!(year(&card("x", "EP • 1999 • 4 songs")), Some(1999));
        assert_eq!(year(&card("x", "12345 views")), None);
    }

    #[test]
    fn a_page_is_read_again_after_three_days() {
        let mut known = HashMap::new();
        known.insert("UCa".to_owned(), Known { at: 1_000, ..Default::default() });
        known.insert("UCb".to_owned(), Known { at: 1_000 - KEEP, ..Default::default() });
        let ids = ["UCa", "UCb", "UCc"].map(String::from);
        assert_eq!(stale(&known, &ids, 1_000), ["UCb", "UCc"]);
    }
}
