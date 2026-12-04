//! The account writes both front-ends make: rating a track and adding it to a playlist, with the
//! guards every write shares. Moved out of the Tauri commands so the native app sends the same
//! requests the same way (native/DECISIONS.md D2).

use std::sync::Arc;

use innertube::{Rating, SongItem};

use crate::pages::{db_err, local_key, metadata_client, shed_queue_context};
use crate::state::{is_local_playlist, AppState, ON_REPEAT_ID};

/// Liked Music. It is indexed like the rest, because a search row is the one place YouTube tells
/// us nothing: `search` responses carry no `likeStatus` at all (live-checked 2026-08-28), so
/// membership of this list is the only way a result can draw its heart filled. Not shown in the
/// "saved in" chip, though: the thumbs-up already says it (the UI filters it out there).
pub const LIKED_MUSIC_ID: &str = "VLLM";

/// What `add_to_playlist` rejects with when YouTube refuses the add because the playlist belongs
/// to someone else. A code, not a sentence: the UI words it in the user's language.
pub const NOT_EDITABLE: &str = "not_editable";

pub fn require_login(state: &Arc<AppState>) -> Result<&innertube::YouTubeClient, String> {
    if !state.it.is_logged_in() {
        return Err("Sign in first to use this.".into());
    }
    metadata_client(state)
}

/// Login, plus the guard every playlist edit needs. Two ids never reach `edit_playlist`: On Repeat
/// has no YouTube playlist behind it, and Liked Music is an auto-playlist YouTube edits through the
/// rating endpoint instead. Both answer 400 there.
pub fn editable_playlist<'a>(
    state: &'a Arc<AppState>,
    playlist_id: &str,
) -> Result<&'a innertube::YouTubeClient, String> {
    if playlist_id == ON_REPEAT_ID {
        return Err("On Repeat builds itself from what you play.".into());
    }
    if playlist_id == LIKED_MUSIC_ID {
        return Err("Liked Music follows your likes; like the song instead.".into());
    }
    // The commands that edit one dispatch before they get here. This is the net for any that
    // doesn't, so a playlist on this machine can never reach YouTube as an id it has never seen.
    if is_local_playlist(playlist_id) {
        return Err("This playlist is on this device, so that isn't available for it.".into());
    }
    require_login(state)
}

/// Like, dislike, or clear a track's rating. One call for all three: YouTube's states are
/// mutually exclusive, so a dislike un-likes in the same call and the UI never has to send two.
pub async fn rate(state: &Arc<AppState>, video_id: &str, rating: Rating) -> Result<(), String> {
    let client = require_login(state)?;
    // Before the write, not after: a `refresh_from_next` round trip already in flight was asked
    // before this rating existed, so its answer is stale from here on either way (issue #93).
    state.rate_epoch.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    state.it.rate(client, video_id, rating).await.map_err(|e| e.to_string())?;
    // The Liked Music index and the queue's copies move with it: the toggle-playlist hotkey reads
    // them to decide between like and unlike.
    if rating == Rating::Like {
        state.db.add_playlist_track(LIKED_MUSIC_ID, video_id);
    } else {
        state.db.remove_playlist_track(LIKED_MUSIC_ID, video_id);
    }
    state.set_queue_rating(video_id, rating).await;
    Ok(())
}

/// `false` means the playlist already had the track and YouTube added nothing — not an error, but
/// the UI must not draw an optimistic row for it (there is no real row to remove later).
/// With `allow_duplicates` set to `true`, `true` is returned for a duplicate that was added on purpose.
pub async fn add_to_playlist(
    state: &Arc<AppState>,
    playlist_id: &str,
    video_id: &str,
    allow_duplicates: bool,
) -> Result<bool, String> {
    let client = editable_playlist(state, playlist_id)?;
    let added =
        state.it.playlist_add(client, playlist_id, video_id, allow_duplicates).await.map_err(
            |e| match e {
                innertube::Error::PlaylistNotEditable => NOT_EDITABLE.to_owned(),
                e => e.to_string(),
            },
        )?;
    // Also on `false`: YouTube refusing a duplicate means the playlist holds the track, which is
    // exactly what the index should say. A stale index is how it got asked in the first place.
    state.db.add_playlist_track(playlist_id, video_id);
    Ok(added)
}

/// What a track keeps once it is in a playlist: the song, none of the context it was added from
/// (`shed_queue_context`), and no snapshot of account state that would go stale behind it. The
/// rating is read live (the override map, the saved-in index), and Library ▸ Songs tokens are
/// minted per row for one account while these playlists belong to none.
pub fn playlist_row(s: SongItem) -> SongItem {
    SongItem { rating: None, library: None, ..shed_queue_context(s) }
}

/// Add tracks to a playlist on this machine, answering per track whether it went in (`false`: it
/// was there already, refused the way YouTube refuses one). Whole `SongItem`s rather than the
/// videoIds `add_to_playlist` takes, because nothing will ever fill in a title or artwork later:
/// there is no YouTube playlist to re-read. Files on disk are welcome, unlike in a YouTube one.
pub fn add_to_local_playlist(
    state: &Arc<AppState>,
    playlist_id: &str,
    items: Vec<SongItem>,
) -> Result<Vec<bool>, String> {
    let key = local_key(playlist_id)?;
    let rows = items
        .into_iter()
        .map(|song| {
            let song = playlist_row(song);
            let json = serde_json::to_string(&song).map_err(|e| e.to_string())?;
            Ok((song.video_id, json))
        })
        .collect::<Result<Vec<_>, String>>()?;
    state.db.add_local_playlist_tracks(key, &rows, crate::db::now_secs()).map_err(db_err)
}
