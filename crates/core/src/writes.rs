//! The account writes both front-ends make: rating a track and adding it to a playlist, with the
//! guards every write shares. Moved out of the Tauri commands so the native app sends the same
//! requests the same way (context/21 D2).

use std::sync::Arc;

use innertube::Rating;

use crate::pages::metadata_client;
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
    state.it.rate(client, video_id, rating).await.map_err(|e| e.to_string())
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
