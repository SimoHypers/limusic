//! The pages both front-ends open: the library's playlists, a playlist, an album. Each is what
//! YouTube answers plus what lives only on this machine (On Repeat, playlists kept here, custom
//! covers, local albums), so the two apps show the same page for the same id.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use innertube::{AlbumPage, BrowseItem, PlaylistPage, PlaylistSort, SongItem};
use unicode_normalization::{char::is_combining_mark, UnicodeNormalization};

use crate::state::{
    is_local_playlist, AppState, LOCAL_PLAYLIST_PREFIX, ON_REPEAT_ID, ON_REPEAT_LIMIT,
    ON_REPEAT_WINDOW_SECS,
};

use crate::db::{now_secs, Db};

pub fn metadata_client(state: &Arc<AppState>) -> Result<&innertube::YouTubeClient, String> {
    state.clients.get(innertube::METADATA_CLIENT).ok_or_else(|| "metadata client missing".into())
}

/// The song `video_id` as this device last played it, if it ever did.
pub fn heard(state: &AppState, video_id: &str) -> Option<SongItem> {
    serde_json::from_str(&state.db.heard_song(video_id)?).ok()
}

/// YouTube's own row for the song `video_id`, for one known by id alone (a lyric in the Limusic
/// Lyrics list): one bare `next`, the small one the player sends for a track.
pub async fn song(state: &Arc<AppState>, video_id: &str) -> Option<SongItem> {
    let client = metadata_client(state).ok()?;
    let next = state.it.next(client, Some(video_id), None).await.ok()?;
    next.items.into_iter().find(|i| i.video_id == video_id)
}

/// An artist's songs not heard on this device yet (`stats::unheard`), for "Shuffle unheard" on their
/// page (discussion 881): out of their whole songs playlist, or out of the `shown` ones when the
/// page names none or it does not load.
pub async fn unheard_songs(
    state: &Arc<AppState>,
    playlist_id: Option<String>,
    shown: Vec<SongItem>,
) -> Vec<SongItem> {
    let mut songs = Vec::new();
    if let Some(id) = playlist_id {
        if let Ok(page) = playlist(state, id, None, None).await {
            songs = page.items;
            let mut more = page.continuation;
            // shortcut: 1,000 songs at 100 a request, all before the first one plays. Let the queue
            // fill in behind it (`AppState::fill_playlist`) if an artist with more is asked for.
            for _ in 1..10 {
                let (Some(token), Ok(client)) = (more.take(), metadata_client(state)) else {
                    break;
                };
                let Ok(page) = state.it.playlist_continuation(client, &token).await else { break };
                more = page.continuation.filter(|_| !page.items.is_empty());
                songs.extend(page.items);
            }
        }
    }
    let songs = if songs.is_empty() { shown } else { songs };
    crate::stats::unheard(songs, state.db.longest_plays())
}

/// The Library page's playlists: On Repeat, the playlists on this machine, then the account's.
pub async fn library(state: &Arc<AppState>) -> Result<Vec<BrowseItem>, String> {
    let client = metadata_client(state)?;
    // Signed out there is no YouTube library to ask for (the browse would come back as a sign-in
    // shell), but On Repeat is built from this machine's play history and is still real.
    let mut items = if state.it.is_logged_in() {
        state.it.library_playlists(client).await.map_err(|e| e.to_string())?
    } else {
        Vec::new()
    };
    // On Repeat leads the library once there's anything in it. Hidden while empty rather than
    // shown as a dead tile on a fresh install.
    let songs = on_repeat_songs(state);
    if !songs.is_empty() {
        items.insert(
            0,
            BrowseItem {
                kind: "playlist",
                id: ON_REPEAT_ID.into(),
                title: "On Repeat".into(),
                subtitle: Some(format!("{} songs", songs.len())),
                thumbnail: None, // the UI draws an icon cover for this one
                duration: None,
                album_id: None,
                artist_runs: Vec::new(),
                play_count: None,
                is_video: false,
                is_upload: false,
                explicit: false,
                avatar: None,
            },
        );
    }
    // The playlists on this machine next, signed in or not: they belong to no account.
    let at = usize::from(items.first().is_some_and(|i| i.id == ON_REPEAT_ID));
    let local: Vec<BrowseItem> =
        state.db.local_playlists().iter().map(|p| local_playlist_card(state, p)).collect();
    items.splice(at..at, local);
    // A card has nowhere to put two images, so a custom cover simply is the artwork here.
    for item in &mut items {
        if let Some(cover) = custom_cover(state, &item.id) {
            item.thumbnail = Some(cover);
        }
    }
    Ok(items)
}

/// A playlist or album page. `id` is the browseId (`VL…` / `MPRE…`); Liked Songs is `VLLM`, and
/// `LIMUSIC_ON_REPEAT` is the local auto-playlist rather than anything YouTube knows about.
///
/// `sort` asks YouTube for the tracks in a given order; `None` gets whatever order the account
/// already has the list in, which is what a fresh visit wants (it matches YouTube Music).
pub async fn playlist(
    state: &Arc<AppState>,
    id: String,
    sort: Option<PlaylistSort>,
    desc: Option<bool>,
) -> Result<PlaylistPage, String> {
    if id == ON_REPEAT_ID {
        let items = on_repeat_songs(state);
        return Ok(PlaylistPage {
            title: Some("On Repeat".into()),
            subtitle: Some(format!("{} songs you've played most this month", items.len())),
            thumbnail: None,
            description: None,
            privacy: None,
            cover: None,
            items,
            continuation: None,
            owned: false, // nothing to rename or delete; it rebuilds itself from what you play
            collaborative: false,
            contributor: false,
            sort_menu: None, // built from local history, so YouTube has no order to give
            suggestions: None,
            owner: None,
            owner_thumbnail: None,
        });
    }
    if is_local_playlist(&id) {
        return local_playlist_page(state, &id);
    }
    let client = metadata_client(state)?;
    let sort = sort.map(|s| (s, desc.unwrap_or(false)));
    let mut page = state.it.playlist(client, &id, sort).await.map_err(|e| e.to_string())?;
    // Alongside YouTube's own thumbnail, not over it: the dialog offers to drop the custom one.
    page.cover = custom_cover(state, &id);
    // YouTube's header only calls a playlist collaborative once someone has joined it, so one
    // opened from here reads closed until then. Read only: a private playlist can't take collaborators, so the
    // mark doesn't count there, and only the commands that change it ever write it.
    if !page.collaborative && page.privacy.as_deref() != Some("PRIVATE") {
        page.collaborative = state.db.get_setting(&collab_key(&id)).is_some();
    }
    Ok(page)
}

/// The On Repeat track list: most-played first, over the trailing window. Rows whose stored JSON
/// no longer parses (a `SongItem` shape change) are dropped rather than failing the whole page.
pub fn on_repeat_songs(state: &Arc<AppState>) -> Vec<SongItem> {
    let since = now_secs() - ON_REPEAT_WINDOW_SECS;
    state
        .db
        .top_plays(since, ON_REPEAT_LIMIT)
        .into_iter()
        .filter_map(|(json, _plays)| serde_json::from_str(&json).ok())
        .map(shed_queue_context)
        .collect()
}

/// What this machine knows as the listener's own, for Ctrl+K (#834): the watched folders, and as its
/// songs every one heard here (most played first), then those in the playlists kept here, then the
/// files. All from SQLite, nothing is asked of YouTube. A liked song never played here is not among
/// them: only its id is.
pub fn known_here(db: &Db) -> crate::local::LocalLibrary {
    let mut lib = crate::local::stored(db);
    let files: HashMap<String, SongItem> =
        lib.songs.iter().map(|s| (s.video_id.clone(), s.clone())).collect();
    let blocked = crate::blocked::block_list(db);
    let mut heard = db.song_heard();
    heard.sort_by_key(|(_, plays, last)| Reverse((*plays, *last)));
    let kept = db.local_playlists();
    let kept = kept.iter().flat_map(|p| db.local_playlist_tracks(p.id));
    let mut seen = HashSet::new();
    lib.songs = heard
        .into_iter()
        .map(|(json, ..)| json)
        .chain(kept.map(|(_, json, _)| json))
        .filter_map(|json| serde_json::from_str::<SongItem>(&json).ok())
        // A file as its tags read now; gone when it is deleted or out of the watched folders.
        .filter_map(|s| match crate::local::is_local_song(&s.video_id) {
            true => files.get(&s.video_id).cloned(),
            false => Some(s),
        })
        .filter(|s| !blocked.blocks_song(s))
        .map(shed_queue_context)
        .chain(std::mem::take(&mut lib.songs))
        .filter(|s| seen.insert(s.video_id.clone()))
        .collect();
    lib
}

/// A play record is the whole `SongItem` as it sat in the queue, so it carries that slot's queue
/// metadata: `queued`/`queued_by` when the track was "added to queue" (in a Listen Together session,
/// stamped with who added it), `autoplay` when radio appended it, `suggested` when dynamic shuffle
/// lined it up, `set_video_id` from whatever playlist it was played from. None of that describes the song, so On Repeat sheds it: otherwise
/// the row wears a session member's name forever, and playing On Repeat drops it into "Next in
/// queue" instead of the playlist. Strips on read so rows already stored this way are fixed too.
pub fn shed_queue_context(s: SongItem) -> SongItem {
    SongItem {
        queued: false,
        queued_end: false,
        queued_from: None,
        queued_by: None,
        autoplay: false,
        suggested: false,
        set_video_id: None,
        added_by: None,
        added_by_avatars: Vec::new(),
        added_at: None,
        ..s
    }
}

/// An album page. `id` is the album browseId (`MPRE…`), or a local album or artist.
pub async fn album(state: &Arc<AppState>, id: String) -> Result<AlbumPage, String> {
    // A local album is built from SQLite, so it opens the same page while offline (local.rs).
    if let Some(key) = id.strip_prefix(crate::local::ALBUM_PREFIX) {
        return Ok(crate::local::album_page(&state.db, key));
    }
    // A local artist rides this route too: same page shape, and none of the artist route's
    // YouTube furniture applies to files on disk (see `local::artist_page`).
    if let Some(name) = id.strip_prefix(crate::local::ARTIST_PREFIX) {
        return Ok(crate::local::artist_page(&state.db, name));
    }
    let client = metadata_client(state)?;
    let mut page = state.it.album(client, &id).await.map_err(|e| e.to_string())?;
    // No header and no tracks: YouTube took the album down, which it does when it re-releases one
    // under a new id (#797). The old tracks still play and still link here.
    if page.title.is_none() && page.items.is_empty() {
        if let Some(moved) = relocate_album(state, client, &id).await {
            page = moved;
        }
    }
    // `album()` hands back the album audio for rows YouTube linked to a music video. With music
    // videos on, those rows play the video, as on YouTube Music, with the song a switch away (#442),
    // unless `videos_first` is off: some videos carry intros and extra scenes the song doesn't (#464).
    let video = crate::state::wants_video(&state.db);
    for item in &mut page.items {
        crate::state::prefer_version(item, video);
    }
    Ok(page)
}

/// Where a taken-down album went, as `settings` remembers it: old browseId → new.
const ALBUM_MOVED_PREFIX: &str = "album_moved:";

/// The release that replaced album `id`, which YouTube took down (#797). Nothing about the album is
/// left on YouTube, so the songs heard off it name it: a search for its title and artist finds the
/// re-release. Their plays move onto its tracks, or the stats would count every song twice and the
/// album twice, the old half stuck on a page that opens empty. The answer is kept for a playlist
/// row that still links the old id once its plays are gone. `None` when nothing was heard off it
/// or no release matches: the empty page stays.
async fn relocate_album(
    state: &AppState,
    client: &innertube::YouTubeClient,
    id: &str,
) -> Option<AlbumPage> {
    let heard: Vec<SongItem> =
        state.db.album_listens(id).iter().filter_map(|j| serde_json::from_str(j).ok()).collect();
    let key = format!("{ALBUM_MOVED_PREFIX}{id}");
    let to = match state.db.get_setting(&key) {
        Some(to) => to,
        None => {
            let first = heard.first()?;
            let q = format!("{} {}", first.album.as_deref()?, first.artists);
            let cards = state.it.search_cards(client, q.trim(), "albums").await.ok()?.items;
            replacement(id, &heard, &cards)?.id.clone()
        }
    };
    let mut page = state.it.album(client, &to).await.ok().filter(|p| !p.items.is_empty())?;
    tracing::info!(from = id, to = %to, "album taken down; opening its re-release");
    state.db.set_setting(&key, &to);
    state.db.move_listens(&pair_tracks(&heard, &page.items));
    page.moved_to = Some(to);
    Some(page)
}

/// The search card that is `heard`'s album re-released: the same title, credited to an artist those
/// songs credit, and explicit if they were, since a clean version has the same title and tracks.
fn replacement<'a>(
    id: &str,
    heard: &[SongItem],
    cards: &'a [BrowseItem],
) -> Option<&'a BrowseItem> {
    let title = norm(heard.first()?.album.as_deref()?);
    let ids: Vec<&str> = heard.iter().filter_map(|s| s.artist_id.as_deref()).collect();
    let names: Vec<String> = heard
        .iter()
        .filter_map(|s| s.artists.split([',', '&']).next().map(norm))
        .filter(|n| !n.is_empty())
        .collect();
    let by = |c: &BrowseItem| {
        let line = format!(" {} ", norm(c.subtitle.as_deref().unwrap_or_default()));
        c.artist_runs.iter().any(|r| r.id.as_deref().is_some_and(|i| ids.contains(&i)))
            || names.iter().any(|n| line.contains(&format!(" {n} ")))
    };
    let same: Vec<&BrowseItem> =
        cards.iter().filter(|c| c.id != id && norm(&c.title) == title && by(c)).collect();
    let explicit = heard.iter().any(|s| s.explicit);
    same.iter().find(|c| c.explicit == explicit).or(same.first()).copied()
}

/// The plays to move, as [`Db::move_listens`] takes them: each song heard off the old album onto the
/// new album's track of the same title, each track taken once. A music video is left alone (it isn't
/// part of a release, so it keeps its id), and so is a song the re-release dropped.
///
/// [`Db::move_listens`]: crate::db::Db::move_listens
fn pair_tracks(heard: &[SongItem], tracks: &[SongItem]) -> Vec<(String, String, String)> {
    let mut free: Vec<&SongItem> = tracks.iter().collect();
    heard
        .iter()
        .filter(|s| !s.is_video)
        .filter_map(|s| {
            let t = free.remove(free.iter().position(|t| norm(&t.title) == norm(&s.title))?);
            if t.video_id == s.video_id {
                return None;
            }
            Some((s.video_id.clone(), t.video_id.clone(), serde_json::to_string(t).ok()?))
        })
        .collect()
}

pub fn cover_key(playlist_id: &str) -> String {
    // Browse ids arrive `VL`-prefixed and playlist ids don't; one playlist, one key either way.
    format!("playlist_cover:{}", playlist_id.strip_prefix("VL").unwrap_or(playlist_id))
}

/// Set while a playlist was opened to collaborators from here. See `get_playlist`.
pub fn collab_key(playlist_id: &str) -> String {
    format!("playlist_collab:{}", playlist_id.strip_prefix("VL").unwrap_or(playlist_id))
}

/// The Spotify link a playlist was imported from and updates from (the Tauri app's `import.rs`).
/// Here because deleting a playlist must drop it from either front-end.
pub const IMPORT_SOURCE_PREFIX: &str = "spotify_source:";

pub fn import_source_key(playlist_id: &str) -> String {
    format!("{IMPORT_SOURCE_PREFIX}{}", playlist_id.strip_prefix("VL").unwrap_or(playlist_id))
}

/// The custom artwork stored for a playlist, if the file is still there. The user owns that
/// directory and can empty it, and a dead path renders as a broken image.
pub fn custom_cover(state: &Arc<AppState>, playlist_id: &str) -> Option<String> {
    let path = state.db.get_setting(&cover_key(playlist_id))?;
    std::path::Path::new(&path).is_file().then_some(path)
}

pub const GONE: &str = "This playlist is no longer on this device.";

/// `LOCALPLAYLIST:<n>` → n. An id with the prefix and no number is still not YouTube's, so it is
/// an error rather than a fall-through to a browse YouTube would 400.
pub fn local_key(id: &str) -> Result<i64, String> {
    id.strip_prefix(LOCAL_PLAYLIST_PREFIX).and_then(|n| n.parse().ok()).ok_or_else(|| GONE.into())
}

pub fn db_err(e: rusqlite::Error) -> String {
    match e {
        rusqlite::Error::QueryReturnedNoRows => GONE.into(),
        e => e.to_string(),
    }
}

/// The library card. The subtitle is English on purpose: Rust never learns the UI language, so
/// `api.ts` rewords it on the way in, the same as On Repeat's.
pub fn local_playlist_card(state: &Arc<AppState>, p: &crate::db::LocalPlaylist) -> BrowseItem {
    let id = format!("{LOCAL_PLAYLIST_PREFIX}{}", p.id);
    // A cover the user picked, else the first track's art, which is what YouTube shows for a
    // playlist too short for its four-track collage.
    let thumbnail = custom_cover(state, &id).or_else(|| {
        let first = p.first_song.as_deref()?;
        serde_json::from_str::<SongItem>(first).ok()?.thumbnail
    });
    BrowseItem {
        kind: "playlist",
        id,
        title: p.title.clone(),
        subtitle: Some(format!("{} songs", p.count)),
        thumbnail,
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

pub fn local_playlist_page(state: &Arc<AppState>, id: &str) -> Result<PlaylistPage, String> {
    let key = local_key(id)?;
    let p = state.db.local_playlist(key).ok_or(GONE)?;
    // The row id rides as the `set_video_id`, the handle every removal path already sends back.
    // A row whose JSON no longer parses (a `SongItem` shape change) is skipped, not fatal.
    let items: Vec<SongItem> = state
        .db
        .local_playlist_tracks(key)
        .into_iter()
        .filter_map(|(row, json, added_at)| {
            let song: SongItem = serde_json::from_str(&json).ok()?;
            let song = with_heard_duration(&state.db, song);
            Some(SongItem { set_video_id: Some(row.to_string()), added_at: Some(added_at), ..song })
        })
        .collect();
    Ok(PlaylistPage {
        title: Some(p.title),
        subtitle: Some(format!("{} songs", items.len())), // the page words its own count
        thumbnail: items.first().and_then(|s| s.thumbnail.clone()),
        description: (!p.description.is_empty()).then_some(p.description),
        privacy: None,
        cover: custom_cover(state, id),
        items,
        continuation: None, // it is all here: nothing to page through
        owned: true,
        collaborative: false,
        contributor: false,
        sort_menu: None, // no server to keep an order, so every sort is done on the page
        suggestions: None, // YouTube suggests only for its own playlists
        owner: None,
        owner_thumbnail: None,
    })
}

/// Fill a missing track duration from `local_tracks` or `listen_songs` when opening a saved local
/// playlist. Only the database: a page must not open every audio file it lists.
fn with_heard_duration(db: &Db, mut song: SongItem) -> SongItem {
    if song.duration.as_deref().is_none_or(str::is_empty) {
        song.duration = if crate::local::is_local_song(&song.video_id) {
            crate::local::song_duration(db, &song.video_id)
        } else {
            db.heard_song(&song.video_id)
                .and_then(|j| serde_json::from_str::<SongItem>(&j).ok())
                .and_then(|h| h.duration)
                .filter(|d| !d.is_empty())
        };
    }
    song
}

/// Lowercase, accents off, apostrophes gone ("don't" is "dont"), `&` as "and", anything else that
/// isn't a letter or digit as a space. Letters of every script survive.
pub fn norm(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.nfkd() {
        match c {
            _ if is_combining_mark(c) => {}
            '\'' | '\u{2019}' | '`' => {}
            '&' => out.push_str(" and "),
            _ if c.is_alphanumeric() => out.extend(c.to_lowercase()),
            _ => out.push(' '),
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #834: heard songs by plays, then the ones only in a playlist here, then files; each once.
    #[test]
    fn known_songs_lead_with_the_most_played() {
        let db = Db::open(std::path::Path::new(":memory:")).unwrap();
        let json = |id: &str| {
            let song = SongItem { video_id: id.into(), title: id.into(), ..Default::default() };
            serde_json::to_string(&song).unwrap()
        };
        let gone = "LOCAL:/music/gone.mp3";
        let here = "LOCAL:/music/here.mp3";
        for (id, at) in [("twice", 100), ("twice", 200), ("once", 1), (here, 0), (gone, 300)] {
            db.record_listen(id, &json(id), at, 30);
        }
        let list = db.create_local_playlist("Mine", 1).unwrap();
        let rows = ["once", "kept"].map(|id| (id.to_owned(), json(id)));
        db.add_local_playlist_tracks(list, &rows, 1).unwrap();
        db.put_local_tracks(&[crate::db::LocalTrack {
            path: "/music/here.mp3".into(),
            title: "Here".into(),
            artist: "Someone".into(),
            album: "Album".into(),
            album_key: "k".into(),
            album_artist: None,
            track_no: 1,
            disc_no: 0,
            duration_secs: 60,
            cover: None,
            mtime: 1,
        }]);
        let known = known_here(&db);
        let ids: Vec<&str> = known.songs.iter().map(|s| s.video_id.as_str()).collect();
        assert_eq!(ids, ["twice", "once", here, "kept"]);
        assert_eq!(known.songs[2].title, "Here", "its tags, not what it was played as");
        assert_eq!((known.albums.len(), known.artists.len()), (1, 1));
    }

    #[test]
    fn on_repeat_rows_shed_the_queue_slot_they_were_played_from() {
        let played = SongItem {
            video_id: "abc".into(),
            title: "Grace".into(),
            queued: true,
            queued_by: Some("simohypers".into()),
            autoplay: true,
            set_video_id: Some("SVI".into()),
            ..Default::default()
        };
        let row = shed_queue_context(played.clone());
        assert_eq!(
            row,
            SongItem { video_id: "abc".into(), title: "Grace".into(), ..Default::default() }
        );
        assert_eq!(row.title, played.title, "the song itself survives");
    }

    fn heard(id: &str, title: &str) -> SongItem {
        SongItem {
            video_id: id.into(),
            title: title.into(),
            artists: "underscores".into(),
            artist_id: Some("UCunderscores".into()),
            album: Some("fishmonger".into()),
            album_id: Some("MPREb_old".into()),
            explicit: true,
            ..Default::default()
        }
    }

    fn album_card(
        id: &str,
        title: &str,
        by: &str,
        by_id: Option<&str>,
        explicit: bool,
    ) -> BrowseItem {
        BrowseItem {
            kind: "album",
            id: id.into(),
            title: title.into(),
            subtitle: Some(format!("Album • {by} • 2021")),
            thumbnail: None,
            duration: None,
            album_id: None,
            artist_runs: vec![innertube::models::metadata::ArtistRun {
                text: by.into(),
                id: by_id.map(Into::into),
            }],
            play_count: None,
            is_video: false,
            is_upload: false,
            explicit,
            avatar: None,
        }
    }

    /// #797: the re-release has the album's title and artist, and is as explicit as it was.
    #[test]
    fn a_taken_down_album_is_found_by_its_title_and_artist() {
        let songs = [heard("a", "The fish song")];
        let pick =
            |cards: &[BrowseItem]| replacement("MPREb_old", &songs, cards).map(|c| c.id.clone());
        let cards = [
            album_card("MPREb_old", "fishmonger", "underscores", Some("UCunderscores"), true),
            album_card(
                "MPREb_bsides",
                "fishmonger (b-sides and demos)",
                "underscoresfan79",
                None,
                false,
            ),
            album_card("MPREb_clean", "Fishmonger", "underscores", Some("UCunderscores"), false),
            album_card("MPREb_new", "fishmonger", "underscores", None, true),
        ];
        assert_eq!(pick(&cards).as_deref(), Some("MPREb_new"), "explicit, matched by name");
        assert_eq!(pick(&cards[..3]).as_deref(), Some("MPREb_clean"), "clean when that's all");
        assert_eq!(pick(&cards[..2]), None, "not itself, nor another title");
        let tribute = [album_card("MPREb_t", "fishmonger", "Someone Else", Some("UCx"), true)];
        assert_eq!(pick(&tribute), None, "another artist's album of the same name");
    }

    #[test]
    fn plays_move_onto_the_track_of_the_same_title_once() {
        let new = |id: &str, title: &str| SongItem {
            album_id: Some("MPREb_new".into()),
            ..heard(id, title)
        };
        let tracks = [new("n1", "The fish song"), new("n2", "70%"), new("same", "Bozo bozo bozo")];
        let mv = SongItem { is_video: true, ..heard("mv", "The fish song") };
        let moves = pair_tracks(
            &[
                mv,
                heard("o1", "the FISH song"),
                heard("o2", "70%"),
                heard("o3", "70%"),
                heard("same", "Bozo bozo bozo"),
                heard("o4", "Dropped from the re-release"),
            ],
            &tracks,
        );
        let ids: Vec<_> = moves.iter().map(|(a, b, _)| (a.as_str(), b.as_str())).collect();
        assert_eq!(ids, [("o1", "n1"), ("o2", "n2")]);
        let json: SongItem = serde_json::from_str(&moves[0].2).unwrap();
        assert_eq!(json, tracks[0], "the new track is what the history shows from now on");
    }

    #[test]
    fn a_playlist_track_without_duration_borrows_the_heard_one() {
        let db = Db::open(std::path::Path::new(":memory:")).unwrap();
        let heard_json = serde_json::to_string(&SongItem {
            video_id: "v1".into(),
            duration: Some("3:30".into()),
            ..Default::default()
        })
        .unwrap();
        db.record_listen("v1", &heard_json, 100, 210);

        let missing = SongItem { video_id: "v1".into(), duration: None, ..Default::default() };
        assert_eq!(with_heard_duration(&db, missing).duration.as_deref(), Some("3:30"));

        let keep =
            SongItem { video_id: "v1".into(), duration: Some("4:00".into()), ..Default::default() };
        assert_eq!(with_heard_duration(&db, keep).duration.as_deref(), Some("4:00"));

        let unknown = SongItem { video_id: "v2".into(), duration: None, ..Default::default() };
        assert_eq!(with_heard_duration(&db, unknown).duration, None);
    }
}
