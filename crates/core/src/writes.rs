//! The account writes both front-ends make: rating a track, adding it to a playlist, and making,
//! editing and deleting a playlist, with the guards every write shares. Moved out of the Tauri
//! commands so the native app sends the same requests the same way (native/DECISIONS.md D2).

use std::sync::Arc;

use innertube::{LibraryToggle, Rating, SongItem};

use crate::pages::{
    collab_key, cover_key, db_err, import_source_key, local_key, metadata_client,
    shed_queue_context, GONE,
};
use crate::state::{
    is_local_playlist, AppState, LOCAL_PLAYLIST_PREFIX, ON_REPEAT_ID, PLAYLIST_INDEX_READONLY,
};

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

/// A card's "Save to library" or "Remove from library" on the account (`pushSaved` and
/// `removeFromLibrary` in player.svelte.ts). An album is saved by liking its audio playlist and an
/// artist by subscribing to its channel, and only their pages carry those ids (the browseId was a
/// 400 for every artist, #193). The pages also say where the account already stands, so `Ok(false)`
/// means nothing needed sending. A playlist's card has no such answer, so it is always sent.
pub async fn set_in_library(
    state: &Arc<AppState>,
    kind: &str,
    id: &str,
    save: bool,
) -> Result<bool, String> {
    let client = require_login(state)?;
    let it = &state.it;
    match kind {
        "album" => {
            let album = it.album(client, id).await.map_err(|e| e.to_string())?;
            if album.in_library == save {
                return Ok(false);
            }
            let playlist = album.playlist_id.ok_or("This album can't be saved.")?;
            it.like_playlist(client, &playlist, save).await.map_err(|e| e.to_string())?;
        }
        "artist" => {
            let artist = it.artist(client, id).await.map_err(|e| e.to_string())?;
            if artist.subscribed == save {
                return Ok(false);
            }
            it.subscribe(client, &artist.channel_id, save).await.map_err(|e| e.to_string())?;
        }
        "playlist" => it.like_playlist(client, id, save).await.map_err(|e| e.to_string())?,
        _ => return Err("This can't be saved to the library.".into()),
    }
    Ok(true)
}

/// Add a song to Library ▸ Songs or take it out: a feedback action, not a rating, so Liked Music is
/// left alone. `known` is the toggle off the song's own row (`SongItem.library`). A row without one
/// (a search is sent signed out, #680), or whose token went stale with it, has the song asked for
/// first: one bare `next`. Answers the song's toggle, and `false` when it was as asked already.
pub async fn save_song(
    state: &Arc<AppState>,
    video_id: &str,
    known: Option<LibraryToggle>,
    save: bool,
) -> Result<(LibraryToggle, bool), String> {
    let client = require_login(state)?;
    let token = |t: &LibraryToggle| if save { &t.add_token } else { &t.remove_token }.clone();
    if let Some((toggle, token)) = known.and_then(|t| token(&t).map(|token| (t, token))) {
        match state.it.feedback(client, &token).await {
            Ok(()) => return Ok((toggle, true)),
            Err(innertube::Error::Other(why)) => tracing::info!("library token: {why}"),
            Err(e) => return Err(e.to_string()),
        }
    }
    let next = state.it.next(client, Some(video_id), None).await.map_err(|e| e.to_string())?;
    let toggle = next.items.into_iter().find(|i| i.video_id == video_id).and_then(|i| i.library);
    let toggle = toggle.ok_or("This can't be saved to the library.")?;
    if toggle.in_library == save {
        return Ok((toggle, false));
    }
    let token = token(&toggle).ok_or("This can't be saved to the library.")?;
    state.it.feedback(client, &token).await.map_err(|e| e.to_string())?;
    Ok((toggle, true))
}

/// Like, dislike, or clear a track's rating. One call for all three: YouTube's states are
/// mutually exclusive, so a dislike un-likes in the same call and the UI never has to send two.
pub async fn rate(state: &Arc<AppState>, video_id: &str, rating: Rating) -> Result<(), String> {
    let client = require_login(state)?;
    rate_with(state, client, video_id, rating).await.map_err(|e| e.to_string())
}

async fn rate_with(
    state: &Arc<AppState>,
    client: &innertube::YouTubeClient,
    video_id: &str,
    rating: Rating,
) -> Result<(), innertube::Error> {
    // Before the write, not after: a `refresh_from_next` round trip already in flight was asked
    // before this rating existed, so its answer is stale from here on either way (issue #93).
    state.rate_epoch.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    state.it.rate(client, video_id, rating).await?;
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

/// The most songs [`unlike_many`] takes at once.
pub const UNLIKE_MAX: usize = 50;

/// What [`unlike_many`] answers when someone else was signed in, or nobody, before it was done.
pub const SWITCHED: &str = "switched";

/// Take the like back off several songs (Remove over ticked rows of Liked Music, which YouTube
/// edits only through ratings: one request a song). They go through the import's gate, a few
/// seconds apart and none while YouTube is pushing back, so clearing out a list never looks like a
/// bot at work. Stops at the first refusal: answers the songs still liked, and why.
pub async fn unlike_many(
    state: &Arc<AppState>,
    mut video_ids: Vec<String>,
) -> (Vec<String>, Option<String>) {
    let client = match require_login(state) {
        Ok(client) => client,
        Err(e) => return (video_ids, Some(e)),
    };
    // The songs wait minutes for their turn, and a switch meanwhile would unlike them on the other
    // account.
    let who = || {
        let cookie = state.it.cookie();
        (state.it.data_sync_id(), cookie.as_deref().and_then(crate::db::account_key))
    };
    let account = who();
    // The caller keeps to the cap; anything past it stays liked rather than going out.
    let mut left = video_ids.split_off(video_ids.len().min(UNLIKE_MAX));
    for (i, id) in video_ids.iter().enumerate() {
        let sent = match crate::import::paced_write(state).await {
            Ok(()) if who() != account => Err(SWITCHED.to_owned()),
            Ok(()) => rate_with(state, client, id, Rating::Indifferent)
                .await
                .map_err(|e| crate::import::refused(state, e)),
            Err(e) => Err(e),
        };
        if let Err(e) = sent {
            left.splice(0..0, video_ids[i..].iter().cloned());
            return (left, Some(e));
        }
    }
    (left, None)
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

/// Take one row out of a playlist, by its `set_video_id` (a duplicate is its own row). A playlist
/// on this machine numbers its rows itself, so there the `set_video_id` is that number.
pub async fn remove_from_playlist(
    state: &Arc<AppState>,
    playlist_id: &str,
    video_id: &str,
    set_video_id: &str,
) -> Result<(), String> {
    if is_local_playlist(playlist_id) {
        let row = set_video_id.parse().map_err(|_| GONE.to_string())?;
        return remove_local_rows(state, playlist_id, &[row]);
    }
    let client = editable_playlist(state, playlist_id)?;
    state
        .it
        .playlist_remove(client, playlist_id, video_id, set_video_id)
        .await
        .map_err(|e| e.to_string())?;
    state.db.remove_playlist_track(playlist_id, video_id);
    Ok(())
}

/// Take several rows out of one playlist in a single request (the bulk bar's Remove), each a
/// `(video_id, set_video_id)`.
///
/// All or nothing: YouTube applies the whole action list or rejects it, so the UI can revert its
/// optimistic removal on an error without working out which rows made it.
pub async fn remove_many_from_playlist(
    state: &Arc<AppState>,
    playlist_id: &str,
    tracks: &[(String, String)],
) -> Result<(), String> {
    if is_local_playlist(playlist_id) {
        let rows = tracks
            .iter()
            .map(|(_, row)| row.parse().map_err(|_| GONE.to_string()))
            .collect::<Result<Vec<i64>, _>>()?;
        return remove_local_rows(state, playlist_id, &rows);
    }
    let client = editable_playlist(state, playlist_id)?;
    state.it.playlist_remove_many(client, playlist_id, tracks).await.map_err(|e| e.to_string())?;
    for (video_id, _) in tracks {
        state.db.remove_playlist_track(playlist_id, video_id);
    }
    Ok(())
}

/// Move rows within a playlist, in order: each `(set_video_id, the set_video_id it goes in front
/// of)`, none for the end. One request, all or nothing, so a caller that showed the moves already
/// can put every row back on an error.
pub async fn move_in_playlist(
    state: &Arc<AppState>,
    playlist_id: &str,
    moves: &[(String, Option<String>)],
) -> Result<(), String> {
    if is_local_playlist(playlist_id) {
        let row = |s: &String| s.parse::<i64>().map_err(|_| GONE.to_string());
        let rows = moves
            .iter()
            .map(|(r, before)| Ok((row(r)?, before.as_ref().map(row).transpose()?)))
            .collect::<Result<Vec<_>, String>>()?;
        let key = local_key(playlist_id)?;
        return state
            .db
            .move_local_playlist_tracks(key, &rows, crate::db::now_secs())
            .map_err(db_err);
    }
    let client = editable_playlist(state, playlist_id)?;
    state.it.playlist_move_many(client, playlist_id, moves).await.map_err(|e| e.to_string())
}

/// Rows out of a playlist on this machine, by their row numbers.
pub fn remove_local_rows(
    state: &Arc<AppState>,
    playlist_id: &str,
    rows: &[i64],
) -> Result<(), String> {
    let key = local_key(playlist_id)?;
    state.db.remove_local_playlist_tracks(key, rows, crate::db::now_secs()).map_err(db_err)
}

/// What a track keeps once it is in a playlist: the song, none of the context it was added from
/// (`shed_queue_context`), and no snapshot of account state that would go stale behind it. The
/// rating is read live (the override map, the saved-in index), and Library ▸ Songs tokens are
/// minted per row for one account while these playlists belong to none.
pub fn playlist_row(s: SongItem) -> SongItem {
    SongItem { rating: None, library: None, ..shed_queue_context(s) }
}

/// Fill missing `duration` offline: local songs (`LOCAL:<path>`) read from `local_tracks` or
/// file tags via `lofty`; YouTube songs borrow from `listen_songs`. Tracks with a non-empty
/// duration are left untouched.
fn fill_durations_from_db(db: &crate::db::Db, items: &mut [SongItem]) {
    for song in items.iter_mut() {
        if song.duration.as_deref().is_some_and(|d| !d.is_empty()) {
            continue;
        }
        let found = if crate::local::is_local_song(&song.video_id) {
            crate::local::song_duration(db, &song.video_id)
                .or_else(|| crate::local::file_duration(&song.video_id))
        } else {
            db.heard_song(&song.video_id)
                .and_then(|j| serde_json::from_str::<SongItem>(&j).ok())
                .and_then(|h| h.duration)
                .filter(|d| !d.is_empty())
        };
        if let Some(d) = found {
            song.duration = Some(d);
        }
    }
}

/// Fetch one YouTube track's duration via a bare `next` request.
async fn fetch_track_duration(
    state: &Arc<AppState>,
    video_id: &str,
) -> Result<Option<String>, innertube::Error> {
    let Some(client) = state.clients.get(innertube::METADATA_CLIENT) else {
        return Ok(None);
    };
    let next = state.it.next(client, Some(video_id), None).await?;
    Ok(next
        .items
        .into_iter()
        .find(|i| i.video_id == video_id)
        .and_then(|row| row.duration)
        .filter(|d| !d.is_empty()))
}

/// The most lengths one add asks YouTube for. A longer list keeps its gaps, and shows no total,
/// until the rest have been played.
const BACKFILL_MAX: usize = 50;

/// Fill missing YouTube durations in the background after the rows are already saved so adding a
/// song never waits on YouTube. One request a song, so they go through the import's gate: spaced
/// out, at most [`BACKFILL_MAX`], and none while YouTube is pushing back. Stops on the first error.
fn spawn_duration_backfill(state: Arc<AppState>, mut video_ids: Vec<String>) {
    video_ids.truncate(BACKFILL_MAX);
    if video_ids.is_empty() || state.clients.get(innertube::METADATA_CLIENT).is_none() {
        return;
    }
    crate::rt::spawn(async move {
        for video_id in video_ids {
            let got = match crate::import::paced_write(&state).await {
                Ok(()) => fetch_track_duration(&state, &video_id)
                    .await
                    .map_err(|e| crate::import::refused(&state, e)),
                Err(e) => Err(e),
            };
            match got {
                Ok(Some(d)) => state.db.set_local_track_duration(&video_id, &d),
                Ok(None) => {}
                Err(error) => {
                    tracing::warn!(%video_id, %error, "playlist lengths: stopped asking YouTube");
                    break;
                }
            }
        }
    });
}

/// Add tracks to a playlist on this machine, answering per track whether it went in (`false`: it
/// was there already, refused the way YouTube refuses one). Whole `SongItem`s rather than the
/// videoIds `add_to_playlist` takes, because nothing will ever fill in a title or artwork later:
/// there is no YouTube playlist to re-read. Files on disk are welcome, unlike in a YouTube one.
pub fn add_to_local_playlist(
    state: &Arc<AppState>,
    playlist_id: &str,
    mut items: Vec<SongItem>,
) -> Result<Vec<bool>, String> {
    let key = local_key(playlist_id)?;
    fill_durations_from_db(&state.db, &mut items);
    let rows = items
        .into_iter()
        .map(|song| {
            let song = playlist_row(song);
            let missing = song.duration.as_deref().is_none_or(str::is_empty)
                && !crate::local::is_local_song(&song.video_id);
            let json = serde_json::to_string(&song).map_err(|e| e.to_string())?;
            Ok((song.video_id, json, missing))
        })
        .collect::<Result<Vec<_>, String>>()?;
    let db_rows: Vec<(String, String)> =
        rows.iter().map(|(id, json, _)| (id.clone(), json.clone())).collect();
    let went =
        state.db.add_local_playlist_tracks(key, &db_rows, crate::db::now_secs()).map_err(db_err)?;
    let mut seen = std::collections::HashSet::new();
    let missing: Vec<String> = rows
        .into_iter()
        .zip(went.iter().copied())
        .filter_map(|((id, _, needs_len), added)| {
            (added && needs_len && seen.insert(id.clone())).then_some(id)
        })
        .collect();
    spawn_duration_backfill(state.clone(), missing);
    Ok(went)
}

/// What the collaboration calls reject with, codes like [`NOT_EDITABLE`]: YouTube wouldn't open the
/// playlist; it wouldn't and the playlist is left unlisted (the trip back to private failed too);
/// the invite link no longer works.
pub const COLLAB_REFUSED: &str = "collab_refused";
pub const COLLAB_LEFT_UNLISTED: &str = "collab_left_unlisted";
pub const INVITE_INVALID: &str = "invite_invalid";

/// `local`: keep it on this machine instead of the account (issue #251), which is the only kind
/// there is while signed out. Answers the new playlist's id, a `LOCALPLAYLIST:` browseId for that.
pub async fn create_playlist(
    state: &Arc<AppState>,
    title: &str,
    local: bool,
) -> Result<String, String> {
    if local {
        let title = title.trim();
        if title.is_empty() {
            return Err("Give the playlist a name.".into());
        }
        let id = state.db.create_local_playlist(title, crate::db::now_secs()).map_err(db_err)?;
        return Ok(format!("{LOCAL_PLAYLIST_PREFIX}{id}"));
    }
    let client = require_login(state)?;
    state.it.create_playlist(client, title).await.map_err(|e| e.to_string())
}

/// Open a playlist you own to collaborators, or close it again. Opening answers a fresh invite
/// link; closing answers `None`.
///
/// `make_unlisted`: the playlist is private, which takes no collaborators, so it goes unlisted
/// first, and back to private if collaboration still doesn't open.
pub async fn set_playlist_collaboration(
    state: &Arc<AppState>,
    playlist_id: &str,
    enabled: bool,
    make_unlisted: bool,
) -> Result<Option<String>, String> {
    let client = editable_playlist(state, playlist_id)?;
    if !enabled {
        state
            .it
            .playlist_disable_collaboration(client, playlist_id)
            .await
            .map_err(|e| e.to_string())?;
        state.db.delete_setting(&collab_key(playlist_id));
        return Ok(None);
    }
    if make_unlisted {
        state
            .it
            .playlist_edit_details(client, playlist_id, None, None, Some("UNLISTED"))
            .await
            .map_err(|e| e.to_string())?;
    }
    match state.it.playlist_enable_collaboration(client, playlist_id, make_unlisted).await {
        Ok(link) => {
            state.db.set_setting(&collab_key(playlist_id), "1");
            Ok(Some(link))
        }
        Err(e) => {
            if make_unlisted {
                let private = Some("PRIVATE");
                if let Err(err) =
                    state.it.playlist_edit_details(client, playlist_id, None, None, private).await
                {
                    tracing::warn!(error = %err, "playlist left unlisted after collaboration failed");
                    return Err(COLLAB_LEFT_UNLISTED.to_owned());
                }
            }
            Err(match e {
                innertube::Error::CollaborationRefused => COLLAB_REFUSED.to_owned(),
                e => e.to_string(),
            })
        }
    }
}

/// Another invite link for a playlist already open to collaborators. Never closes it, so a reply
/// without a link leaves everyone who joined where they are.
pub async fn playlist_invite_link(
    state: &Arc<AppState>,
    playlist_id: &str,
) -> Result<String, String> {
    let client = editable_playlist(state, playlist_id)?;
    state.it.playlist_invite_link(client, playlist_id).await.map_err(|e| match e {
        innertube::Error::CollaborationRefused => COLLAB_REFUSED.to_owned(),
        e => e.to_string(),
    })
}

/// Join a collaborative playlist with the `jct` token from its invite link. `false`: YouTube
/// refused it in the way it refuses a collaborator already in (see
/// `InnerTube::playlist_join_collaboration`), which the caller checks.
pub async fn join_playlist(
    state: &Arc<AppState>,
    playlist_id: &str,
    token: &str,
) -> Result<bool, String> {
    let client = editable_playlist(state, playlist_id)?;
    let joined = state.it.playlist_join_collaboration(client, playlist_id, token).await;
    let joined = joined.map_err(|e| match e {
        innertube::Error::InviteInvalid => INVITE_INVALID.to_owned(),
        e => e.to_string(),
    })?;
    // Saved before as someone else's, the last crawl filed it as one the picker leaves out (#651).
    // It takes songs from this account now, so off that list rather than wait on a crawl.
    let filed = state.db.get_setting(PLAYLIST_INDEX_READONLY);
    if let Some(filed) = filed.filter(|_| joined) {
        let bare = |id: &str| id.strip_prefix("VL").unwrap_or(id).to_owned();
        let mut ids: Vec<String> = serde_json::from_str(&filed).unwrap_or_default();
        ids.retain(|id| bare(id) != bare(playlist_id));
        let ids = serde_json::to_string(&ids).unwrap_or_default();
        state.db.set_setting(PLAYLIST_INDEX_READONLY, &ids);
    }
    Ok(joined)
}

/// Edit a playlist you own, from the "Edit playlist" dialog: name, description, visibility.
///
/// Each field is `None` when the user left it alone, and only what changed is sent: an edit of
/// the name must not blank a description we failed to read back off the page. `privacy` is
/// YouTube's own word: `PUBLIC`, `UNLISTED` or `PRIVATE`.
pub async fn edit_playlist_details(
    state: &Arc<AppState>,
    playlist_id: &str,
    name: Option<&str>,
    description: Option<&str>,
    privacy: Option<&str>,
) -> Result<(), String> {
    // Nobody else can see a playlist on this machine, so there is no visibility to set.
    if is_local_playlist(playlist_id) {
        let name = name.map(str::trim);
        if name == Some("") {
            return Err("Give the playlist a name.".into());
        }
        let key = local_key(playlist_id)?;
        return state
            .db
            .edit_local_playlist(key, name, description, crate::db::now_secs())
            .map_err(db_err);
    }
    if privacy.is_some_and(|p| !matches!(p, "PUBLIC" | "UNLISTED" | "PRIVATE")) {
        return Err(format!("Unknown playlist privacy {privacy:?}."));
    }
    let client = editable_playlist(state, playlist_id)?;
    state
        .it
        .playlist_edit_details(client, playlist_id, name, description, privacy)
        .await
        .map_err(|e| e.to_string())?;
    // A private playlist takes no collaborators.
    if privacy == Some("PRIVATE") {
        state.db.delete_setting(&collab_key(playlist_id));
    }
    Ok(())
}

/// Delete a playlist you own, with what this machine kept about it: its artwork (a copy made for
/// it), the membership index, the collaboration mark, and the Spotify link it updated from.
pub async fn delete_playlist(state: &Arc<AppState>, playlist_id: &str) -> Result<(), String> {
    if is_local_playlist(playlist_id) {
        state.db.delete_local_playlist(local_key(playlist_id)?).map_err(db_err)?;
        if let Some(cover) = state.db.get_setting(&cover_key(playlist_id)) {
            let _ = std::fs::remove_file(cover);
            state.db.delete_setting(&cover_key(playlist_id));
        }
        state.db.delete_setting(&import_source_key(playlist_id));
        return Ok(());
    }
    let client = editable_playlist(state, playlist_id)?;
    state.it.delete_playlist(client, playlist_id).await.map_err(|e| e.to_string())?;
    state.db.forget_playlist(playlist_id);
    state.db.delete_setting(&collab_key(playlist_id));
    state.db.delete_setting(&import_source_key(playlist_id));
    Ok(())
}

/// Custom playlist artwork, in both places it lives.
///
/// Setting one is local-first: the picked image is copied in beside the local-music covers and
/// answered straight back, then pushed to YouTube Music in the background (`sync_cover`), because
/// the upload is three round trips and nobody should watch a spinner for their own file.
///
/// Dropping one waits, and that is deliberate. Once a cover has been up there, YouTube's own
/// thumbnail *is* that cover, so a local-first removal would fall back to the very image being
/// removed and only reach the rebuilt collage a beat later: two swaps, the first of them pointless.
/// The clear is a single small call, so it answers with the thumbnail YouTube rebuilt and the UI
/// changes once.
pub async fn set_playlist_cover(
    state: &Arc<AppState>,
    playlist_id: &str,
    path: Option<&str>,
) -> Result<CoverResult, String> {
    let key = cover_key(&playlist_id);
    let stored = state.db.get_setting(&key);
    let Some(src) = path else {
        // YouTube first, so the local copy is still on screen while it answers. Its refusal is
        // never fatal though: dropping the cover from this machine is what the user clicked, and
        // an account that was not allowed to set one up there has nothing to clear anyway.
        let thumbnail = match clear_cover_on_youtube(&state, &playlist_id).await {
            Ok(t) => {
                state.db.delete_setting(&synced_key(&playlist_id));
                t
            }
            Err(e) => {
                tracing::warn!(playlist_id, error = %e, "custom cover not cleared on YouTube Music");
                // Only worth saying when a cover of ours actually reached the account: otherwise
                // there was nothing up there to keep, and the warning would be a lie.
                if state.db.get_setting(&synced_key(&playlist_id)).is_some() {
                    let _ = state.app.emit(
                        "cover-error",
                        serde_json::json!({
                            "message": "Removed here, but YouTube Music kept its copy.",
                        }),
                    );
                }
                None
            }
        };
        state.db.delete_setting(&key);
        if let Some(old) = stored {
            let _ = std::fs::remove_file(old);
        }
        return Ok(CoverResult { cover: None, thumbnail });
    };
    store_cover(&state, &playlist_id, std::path::Path::new(&src))
}

/// Copy an image in as a playlist's artwork, answer the local copy, and send it on to YouTube
/// Music in the background. The picker's half of [`set_playlist_cover`], and how a Spotify import
/// carries the playlist's own cover over (#375).
pub fn store_cover(
    state: &Arc<AppState>,
    playlist_id: &str,
    src: &std::path::Path,
) -> Result<CoverResult, String> {
    // What YouTube's uploader will take. WebP is not on the list: it answers 415 for one, and a
    // cover that only works on this machine is worse than one the picker never offered.
    const IMAGE_EXTS: [&str; 3] = ["jpg", "jpeg", "png"];

    let key = cover_key(playlist_id);
    let stored = state.db.get_setting(&key);
    let ext = src.extension().and_then(|e| e.to_str()).unwrap_or_default().to_ascii_lowercase();
    if !IMAGE_EXTS.contains(&ext.as_str()) {
        return Err("Pick a JPEG or PNG image: YouTube Music won't take anything else.".into());
    }
    // ponytail: a flat size cap instead of downscaling. It keeps a 40px sidebar thumb from
    // decoding a camera raw in the webview and the upload from swallowing one; reach for the
    // `image` crate and a real resize only if 8 MB turns out to bother anyone.
    const MAX_BYTES: u64 = 8 * 1024 * 1024;
    if src.metadata().map(|m| m.len()).unwrap_or(0) > MAX_BYTES {
        return Err("That image is over 8 MB. Pick a smaller one.".into());
    }
    let dir = state.covers_dir().join("playlists");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    // Timestamped, so replacing a cover can't be served out of the webview's cache under the name
    // it already has. The id is filtered to filename characters rather than trusted: it arrives
    // from the UI, and a `..` in it would write outside this directory.
    let stem: String = playlist_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    let dest = dir.join(format!("{stem}-{}.{ext}", crate::db::now_secs()));
    std::fs::copy(src, &dest).map_err(|e| e.to_string())?;
    // Only now is the cover it replaces safe to unlink. Dropping it any earlier means a picked
    // file this command goes on to refuse (wrong format, too big, unreadable) takes the artwork
    // already on screen down with it, and the toast talks about the new file while the old one is
    // the thing that just disappeared.
    // Not when it is the file just written: two covers in one second share a name.
    if let Some(old) = stored.filter(|old| std::path::Path::new(old) != dest) {
        let _ = std::fs::remove_file(old);
    }
    let dest = dest.to_string_lossy().to_string();
    // The covers directory is allowed recursively at startup, but the first cover on a fresh
    // install is written after that ran, so name this file explicitly too.
    state.app.allow_file(std::path::Path::new(&dest));
    state.db.set_setting(&key, &dest);
    sync_cover(state, playlist_id, dest.clone());
    Ok(CoverResult { cover: Some(dest), thumbnail: None })
}

/// What the UI needs to draw after a cover changed: where the local copy is, and (on a removal)
/// the thumbnail YouTube rebuilt in its place.
#[derive(serde::Serialize)]
pub struct CoverResult {
    pub cover: Option<String>,
    pub thumbnail: Option<String>,
}

/// Send the cover on to YouTube Music behind the picker's back: the local copy is already on
/// screen, and the upload is a three-call round trip nobody should wait through.
///
/// A failure is a toast, not a rollback: the artwork is still right here, and it is still this
/// playlist's cover on this machine. Signed out (or On Repeat, which YouTube has never heard of),
/// there is nothing to sync and local is all there ever was.
fn sync_cover(state: &Arc<AppState>, playlist_id: &str, path: String) {
    if playlist_id == ON_REPEAT_ID || is_local_playlist(playlist_id) || !state.it.is_logged_in() {
        return;
    }
    let state = Arc::clone(state);
    let playlist_id = playlist_id.to_owned();
    crate::rt::spawn(async move {
        let Some(client) = state.clients.get(innertube::METADATA_CLIENT) else {
            return;
        };
        // Read here, not on the command's thread: the file was just written and the caller has its
        // answer already.
        let result = match std::fs::read(&path) {
            Ok(image) => state.it.playlist_set_cover(client, &playlist_id, image).await,
            Err(e) => Err(innertube::Error::Other(e.to_string())),
        };
        match result {
            // Remembered so a later removal knows whether YouTube has anything of ours to drop.
            Ok(()) => state.db.set_setting(&synced_key(&playlist_id), "1"),
            Err(e) => {
                tracing::warn!(playlist_id, error = %e, "playlist cover didn't reach YouTube Music");
                let message = match e {
                    // The one refusal with a known cause and no fix inside this app. Say it once,
                    // plainly, and leave the cover where it already is: on this machine.
                    innertube::Error::CoverRefused => format!("Artwork saved on this device. {e}"),
                    e => format!("Artwork saved here, but the upload to YouTube Music failed: {e}"),
                };
                let _ = state.app.emit("cover-error", serde_json::json!({ "message": message }));
            }
        }
    });
}

/// Drop the custom thumbnail from the account, answering the one YouTube rebuilt from the tracks.
/// Nothing to do (and nothing to answer with) when there is no account behind the playlist.
async fn clear_cover_on_youtube(
    state: &Arc<AppState>,
    playlist_id: &str,
) -> Result<Option<String>, String> {
    if playlist_id == ON_REPEAT_ID || is_local_playlist(playlist_id) || !state.it.is_logged_in() {
        return Ok(None);
    }
    let client = metadata_client(state)?;
    state.it.playlist_clear_cover(client, playlist_id).await.map_err(|e| e.to_string())
}

/// Set once a cover of ours has actually landed on the account, so a removal knows whether there
/// is anything up there to warn about failing to clear.
fn synced_key(playlist_id: &str) -> String {
    format!("{}:synced", cover_key(playlist_id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fill_durations_from_db_handles_offline_cases() {
        let db = crate::db::Db::open(std::path::Path::new(":memory:")).unwrap();
        let heard_json = serde_json::to_string(&SongItem {
            video_id: "yt1".into(),
            duration: Some("3:30".into()),
            ..Default::default()
        })
        .unwrap();
        db.record_listen("yt1", &heard_json, 100, 210);
        let local_id = format!("{}song.mp3", crate::local::SONG_PREFIX);
        let local_track = crate::db::LocalTrack {
            path: "song.mp3".into(),
            title: "Song".into(),
            artist: "Artist".into(),
            album: "Album".into(),
            album_key: "album".into(),
            album_artist: None,
            track_no: 1,
            duration_secs: 125,
            cover: None,
            mtime: 1,
            disc_no: 1,
        };
        db.put_local_tracks(&[local_track]);
        let missing_local = format!("{}missing.mp3", crate::local::SONG_PREFIX);

        let mut items = vec![
            SongItem { video_id: "yt1".into(), duration: None, ..Default::default() },
            SongItem { video_id: "yt1".into(), duration: Some("".into()), ..Default::default() },
            SongItem {
                video_id: "yt1".into(),
                duration: Some("4:00".into()),
                ..Default::default()
            },
            SongItem { video_id: local_id, duration: None, ..Default::default() },
            SongItem { video_id: missing_local, duration: None, ..Default::default() },
            SongItem { video_id: "unknown".into(), duration: None, ..Default::default() },
        ];
        fill_durations_from_db(&db, &mut items);

        assert_eq!(items[0].duration.as_deref(), Some("3:30"));
        assert_eq!(items[1].duration.as_deref(), Some("3:30"));
        assert_eq!(items[2].duration.as_deref(), Some("4:00"));
        assert_eq!(items[3].duration.as_deref(), Some("2:05"), "local song reads local_tracks");
        assert_eq!(items[4].duration, None, "unscanned missing local file stays None");
        assert_eq!(items[5].duration, None);
    }

    #[test]
    fn set_local_track_duration_fills_only_missing_rows() {
        let db = crate::db::Db::open(std::path::Path::new(":memory:")).unwrap();
        let pid = db.create_local_playlist("Mix", 1).unwrap();
        let missing = serde_json::to_string(&SongItem {
            video_id: "v1".into(),
            duration: None,
            ..Default::default()
        })
        .unwrap();
        let existing = serde_json::to_string(&SongItem {
            video_id: "v2".into(),
            duration: Some("4:00".into()),
            ..Default::default()
        })
        .unwrap();
        db.add_local_playlist_tracks(pid, &[("v1".into(), missing), ("v2".into(), existing)], 1)
            .unwrap();

        db.set_local_track_duration("v1", "3:12");
        db.set_local_track_duration("v2", "9:99");

        let rows = db.local_playlist_tracks(pid);
        let s1: SongItem = serde_json::from_str(&rows[0].1).unwrap();
        let s2: SongItem = serde_json::from_str(&rows[1].1).unwrap();
        assert_eq!(s1.duration.as_deref(), Some("3:12"));
        assert_eq!(s2.duration.as_deref(), Some("4:00"));
    }
}
