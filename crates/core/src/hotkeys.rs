//! Global hotkeys, the half both front-ends share: which actions there are, the bindings as the
//! Tauri app keeps them (`global_hotkeys` in the settings table, so either app finds the other's),
//! the `--hotkey <action>` a desktop-bound key launches, and the playlist toggle. Registering a key
//! with the system is each front-end's own business.
//!
//! The released Tauri app reads `global_hotkeys` into a map keyed by [`HotkeyAction`]: one action
//! name it does not know fails the whole read, and it falls back to its defaults. So this enum and
//! that key never grow; an action only one app has keeps its binding in that app's own key.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use innertube::{Rating, SongItem};
use serde::{Deserialize, Serialize};

use crate::db::Db;
use crate::pages::{db_err, local_key, GONE};
use crate::state::{is_local_playlist, AppState};
use crate::writes::{editable_playlist, playlist_row, rate as write_rating, LIKED_MUSIC_ID};

pub const SETTINGS_KEY: &str = "global_hotkeys";

/// How many pages of a YouTube playlist the toggle reads to find a song's row (the Tauri app's
/// `PLAYLIST_INDEX_MAX_PAGES`).
const MAX_PAGES: usize = 50;

/// The actions both apps bind, by the names `global_hotkeys` stores. Never add one: see the
/// module's note.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HotkeyAction {
    PlayPause,
    NextTrack,
    PrevTrack,
    VolumeUp,
    VolumeDown,
    MuteToggle,
    SeekForward,
    SeekBackward,
    ToggleShuffle,
    ToggleRepeat,
    TogglePlaylist,
    ShowApp,
}

impl HotkeyAction {
    pub const ALL: [HotkeyAction; 12] = [
        HotkeyAction::PlayPause,
        HotkeyAction::NextTrack,
        HotkeyAction::PrevTrack,
        HotkeyAction::VolumeUp,
        HotkeyAction::VolumeDown,
        HotkeyAction::MuteToggle,
        HotkeyAction::SeekForward,
        HotkeyAction::SeekBackward,
        HotkeyAction::ToggleShuffle,
        HotkeyAction::ToggleRepeat,
        HotkeyAction::TogglePlaylist,
        HotkeyAction::ShowApp,
    ];

    /// The stored name (`play_pause`), which is also `--hotkey`'s argument.
    pub fn name(self) -> &'static str {
        match self {
            HotkeyAction::PlayPause => "play_pause",
            HotkeyAction::NextTrack => "next_track",
            HotkeyAction::PrevTrack => "prev_track",
            HotkeyAction::VolumeUp => "volume_up",
            HotkeyAction::VolumeDown => "volume_down",
            HotkeyAction::MuteToggle => "mute_toggle",
            HotkeyAction::SeekForward => "seek_forward",
            HotkeyAction::SeekBackward => "seek_backward",
            HotkeyAction::ToggleShuffle => "toggle_shuffle",
            HotkeyAction::ToggleRepeat => "toggle_repeat",
            HotkeyAction::TogglePlaylist => "toggle_playlist",
            HotkeyAction::ShowApp => "show_app",
        }
    }
}

fn default_true() -> bool {
    true
}

/// Global hotkeys configuration saved in local settings.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HotkeysConfig {
    pub enabled: bool,
    pub bindings: HashMap<HotkeyAction, String>,
    #[serde(default)]
    pub target_playlist_id: Option<String>,
    #[serde(default)]
    pub target_playlist_name: Option<String>,
    #[serde(default = "default_true")]
    pub notify_playlist_toggle: bool,
}

impl Default for HotkeysConfig {
    // Mute, shuffle, repeat and playlist toggle start unbound: Windows sends AltGr as Ctrl+Alt,
    // so a Ctrl+Alt+letter default would take a character (Polish ś, German µ) from every app once
    // hotkeys are on.
    fn default() -> Self {
        let mut bindings = HashMap::new();
        bindings.insert(HotkeyAction::PlayPause, "Ctrl+Alt+Space".into());
        bindings.insert(HotkeyAction::NextTrack, "Ctrl+Alt+Right".into());
        bindings.insert(HotkeyAction::PrevTrack, "Ctrl+Alt+Left".into());
        bindings.insert(HotkeyAction::VolumeUp, "Ctrl+Alt+Up".into());
        bindings.insert(HotkeyAction::VolumeDown, "Ctrl+Alt+Down".into());
        bindings.insert(HotkeyAction::SeekForward, "Ctrl+Alt+PageUp".into());
        bindings.insert(HotkeyAction::SeekBackward, "Ctrl+Alt+PageDown".into());
        bindings.insert(HotkeyAction::ShowApp, "Ctrl+Alt+Home".into());
        Self {
            enabled: false,
            bindings,
            target_playlist_id: None,
            target_playlist_name: None,
            notify_playlist_toggle: true,
        }
    }
}

pub fn load_config(db: &Db) -> HotkeysConfig {
    if let Some(json) = db.get_setting(SETTINGS_KEY) {
        if let Ok(cfg) = serde_json::from_str::<HotkeysConfig>(&json) {
            return cfg;
        }
    }
    HotkeysConfig::default()
}

pub fn save_config(db: &Db, config: &HotkeysConfig) {
    if let Ok(json) = serde_json::to_string(config) {
        db.set_setting(SETTINGS_KEY, &json);
    }
}

/// The action in `<app> --hotkey <action>`, sent to the running instance. Wayland compositors
/// don't pass keys to an X11 grab unless one of the app's windows has focus, so a desktop can bind
/// the key to this command instead.
pub fn action_from_args(args: &[String]) -> Option<HotkeyAction> {
    let i = args.iter().position(|a| a == "--hotkey")?;
    serde_json::from_value(serde_json::Value::String(args.get(i + 1)?.clone())).ok()
}

/// The `--hotkey` argument itself, unparsed: a front-end with actions of its own reads those too.
pub fn hotkey_arg(args: &[String]) -> Option<&str> {
    let i = args.iter().position(|a| a == "--hotkey")?;
    args.get(i + 1).map(String::as_str)
}

/// What a playlist toggle did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Toggled {
    pub added: bool,
    /// The playlist's name ("Liked Music" for the likes; the front-end may translate that one).
    pub title: String,
    pub liked_music: bool,
}

/// Why a playlist toggle did nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToggleError {
    NoTarget,
    NothingPlaying,
    /// A file on this machine, for a playlist on YouTube.
    LocalFile,
    /// The playlist cannot be edited (`title` names it).
    NotEditable(String),
    /// The song was not found in the playlist to take it out (`title` names it).
    NotFound(String),
    Other(String),
}

impl ToggleError {
    /// The Tauri app's English wording, which its notification shows.
    pub fn english(&self) -> (String, String) {
        match self {
            ToggleError::NoTarget => (
                "No target playlist selected".into(),
                "Pick a playlist in Settings \u{203a} Global Hotkeys.".into(),
            ),
            ToggleError::NothingPlaying => {
                ("Nothing is playing".into(), "Start a song to add it to a playlist.".into())
            }
            ToggleError::LocalFile => (
                "Playlist update failed".into(),
                "Local files can only be added to local playlists.".into(),
            ),
            ToggleError::NotEditable(title) => {
                ("Playlist update failed".into(), format!("{title} can't be edited."))
            }
            ToggleError::NotFound(title) => (
                "Playlist update failed".into(),
                format!("Could not locate track in {title} to remove it."),
            ),
            ToggleError::Other(e) => ("Playlist update failed".into(), e.clone()),
        }
    }
}

pub fn track_label(song: &SongItem) -> String {
    if song.artists.is_empty() {
        song.title.clone()
    } else {
        format!("{} \u{2014} {}", song.title, song.artists)
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct PlaylistTogglePayload<'a> {
    playlist_id: &'a str,
    song: &'a SongItem,
    added: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    set_video_id: Option<&'a str>,
}

fn emit_playlist_toggle(
    state: &AppState,
    playlist_id: &str,
    song: &SongItem,
    added: bool,
    set_video_id: Option<&str>,
) {
    let payload = PlaylistTogglePayload { playlist_id, song, added, set_video_id };
    let _ = state.app.emit("quick-playlist-toggled", payload);
}

/// Recent `(playlist_id, video_id) -> setVideoId` handles returned by YouTube adds, so an immediate
/// second press to undo an accidental add removes the track in one request instead of paging.
fn recent_handles() -> &'static Mutex<HashMap<(String, String), String>> {
    static HANDLES: OnceLock<Mutex<HashMap<(String, String), String>>> = OnceLock::new();
    HANDLES.get_or_init(|| Mutex::new(HashMap::new()))
}

fn remember_handle(playlist_id: &str, video_id: &str, set_video_id: String) {
    if set_video_id.is_empty() {
        return;
    }
    let mut map = recent_handles().lock().unwrap_or_else(|e| e.into_inner());
    if map.len() >= 64 {
        map.clear();
    }
    map.insert((playlist_id.to_owned(), video_id.to_owned()), set_video_id);
}

fn take_handle(playlist_id: &str, video_id: &str) -> Option<String> {
    let mut map = recent_handles().lock().unwrap_or_else(|e| e.into_inner());
    map.remove(&(playlist_id.to_owned(), video_id.to_owned()))
}

fn find_row_handle(items: Vec<SongItem>, video_id: &str) -> Option<String> {
    items.into_iter().find(|s| s.video_id == video_id).and_then(|s| s.set_video_id)
}

// Serializes toggles, so a quick double press adds and then removes instead of racing.
static PLAYLIST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Add the song on screen to the config's target playlist, or take it out when it is there. The
/// song is returned beside the outcome, for the front-end's message.
pub async fn toggle_playlist(
    state: &Arc<AppState>,
    cfg: &HotkeysConfig,
) -> (Option<SongItem>, Result<Toggled, ToggleError>) {
    // The song on screen at the press: a second press can wait on the first one's request while
    // the track changes, and it should still undo the first.
    let shown = state.shown_item().await;
    let _guard = PLAYLIST_LOCK.lock().await;

    let playlist_id = cfg.target_playlist_id.as_deref().unwrap_or("").trim().to_owned();
    let playlist_name = cfg.target_playlist_name.as_deref().unwrap_or("").trim().to_owned();
    if playlist_id.is_empty() {
        return (shown, Err(ToggleError::NoTarget));
    }
    let Some(song) = shown else {
        return (None, Err(ToggleError::NothingPlaying));
    };
    let res = if is_local_playlist(&playlist_id) {
        toggle_local_playlist(state, &playlist_id, &song)
    } else if playlist_id == LIKED_MUSIC_ID {
        toggle_liked_music(state, &song).await
    } else {
        toggle_youtube_playlist(state, &playlist_id, &playlist_name, &song).await
    };
    if let Err(err) = &res {
        tracing::warn!(error = ?err, %playlist_id, "quick playlist toggle failed");
    }
    (Some(song), res)
}

fn toggle_local_playlist(
    state: &Arc<AppState>,
    playlist_id: &str,
    song: &SongItem,
) -> Result<Toggled, ToggleError> {
    let key = local_key(playlist_id).map_err(ToggleError::Other)?;
    let playlist = state.db.local_playlist(key).ok_or_else(|| ToggleError::Other(GONE.into()))?;
    let now = crate::db::now_secs();
    let toggled = |added| Toggled { added, title: playlist.title.clone(), liked_music: false };
    if let Some(row) = state.db.local_playlist_row_for_video(key, &song.video_id) {
        state
            .db
            .remove_local_playlist_tracks(key, &[row], now)
            .map_err(|e| ToggleError::Other(db_err(e)))?;
        let row_str = row.to_string();
        emit_playlist_toggle(state, playlist_id, song, false, Some(&row_str));
        Ok(toggled(false))
    } else {
        let row_song = playlist_row(song.clone());
        let json =
            serde_json::to_string(&row_song).map_err(|e| ToggleError::Other(e.to_string()))?;
        state
            .db
            .add_local_playlist_tracks(key, &[(row_song.video_id, json)], now)
            .map_err(|e| ToggleError::Other(db_err(e)))?;
        emit_playlist_toggle(state, playlist_id, song, true, None);
        Ok(toggled(true))
    }
}

async fn toggle_liked_music(
    state: &Arc<AppState>,
    song: &SongItem,
) -> Result<Toggled, ToggleError> {
    if crate::local::is_local_song(&song.video_id) {
        return Err(ToggleError::LocalFile);
    }
    let liked = match song.rating {
        Some(Rating::Like) => true,
        Some(_) => false,
        None => state.db.has_playlist_track(LIKED_MUSIC_ID, &song.video_id),
    };
    let next = if liked { Rating::Indifferent } else { Rating::Like };
    write_rating(state, &song.video_id, next).await.map_err(ToggleError::Other)?;
    let added = next == Rating::Like;
    let _ =
        state.app.emit("rating", serde_json::json!({ "videoId": song.video_id, "rating": next }));
    emit_playlist_toggle(state, LIKED_MUSIC_ID, song, added, None);
    Ok(Toggled { added, title: "Liked Music".into(), liked_music: true })
}

async fn toggle_youtube_playlist(
    state: &Arc<AppState>,
    playlist_id: &str,
    playlist_name: &str,
    song: &SongItem,
) -> Result<Toggled, ToggleError> {
    let vid = &song.video_id;
    if crate::local::is_local_song(vid) {
        return Err(ToggleError::LocalFile);
    }
    let client = editable_playlist(state, playlist_id).map_err(ToggleError::Other)?;
    let title = if playlist_name.is_empty() { "Playlist" } else { playlist_name };
    let toggled = |added| Toggled { added, title: title.to_owned(), liked_music: false };
    // The index says whether it is there (a removal from the playlist page updates it too); a
    // handle remembered from our own add only saves paging the playlist to find the row.
    let cached_handle = take_handle(playlist_id, vid);
    let in_playlist = state.db.has_playlist_track(playlist_id, vid);

    if in_playlist {
        let removed = remove_youtube_track(state, client, playlist_id, vid, cached_handle).await?;
        if let Some(svi) = removed {
            state.db.remove_playlist_track(playlist_id, vid);
            emit_playlist_toggle(state, playlist_id, song, false, Some(&svi));
            return Ok(toggled(false));
        }
        // Stale index: the track is no longer on YouTube, so fall through and add it.
        state.db.remove_playlist_track(playlist_id, vid);
    }

    match state.it.playlist_add_handle(client, playlist_id, vid).await {
        Ok(Some(handle)) => {
            remember_handle(playlist_id, vid, handle);
            state.db.add_playlist_track(playlist_id, vid);
            emit_playlist_toggle(state, playlist_id, song, true, None);
            Ok(toggled(true))
        }
        Ok(None) => {
            // Stale index: YouTube refused a duplicate because the track is already there, so
            // toggle it off instead of silently doing nothing.
            let removed = remove_youtube_track(state, client, playlist_id, vid, None).await?;
            let Some(svi) = removed else {
                state.db.add_playlist_track(playlist_id, vid);
                return Err(ToggleError::NotFound(title.to_owned()));
            };
            state.db.remove_playlist_track(playlist_id, vid);
            emit_playlist_toggle(state, playlist_id, song, false, Some(&svi));
            Ok(toggled(false))
        }
        Err(innertube::Error::PlaylistNotEditable) => {
            Err(ToggleError::NotEditable(title.to_owned()))
        }
        Err(e) => Err(ToggleError::Other(e.to_string())),
    }
}

async fn remove_youtube_track(
    state: &Arc<AppState>,
    client: &innertube::YouTubeClient,
    playlist_id: &str,
    video_id: &str,
    cached_handle: Option<String>,
) -> Result<Option<String>, ToggleError> {
    let mut cached_err = None;
    if let Some(svi) = cached_handle {
        match state.it.playlist_remove(client, playlist_id, video_id, &svi).await {
            Ok(_) => return Ok(Some(svi)),
            Err(e) => cached_err = Some(e.to_string()),
        }
    }
    let Some(svi) = find_set_video_id(state, client, playlist_id, video_id).await? else {
        // Gone after a removal that errored may mean the removal landed: report the error rather
        // than let the caller read "not there" as a stale index and add the track back.
        return cached_err.map_or(Ok(None), |e| Err(ToggleError::Other(e)));
    };
    state
        .it
        .playlist_remove(client, playlist_id, video_id, &svi)
        .await
        .map_err(|e| ToggleError::Other(e.to_string()))?;
    Ok(Some(svi))
}

async fn find_set_video_id(
    state: &Arc<AppState>,
    client: &innertube::YouTubeClient,
    playlist_id: &str,
    video_id: &str,
) -> Result<Option<String>, ToggleError> {
    let other = |e: innertube::Error| ToggleError::Other(e.to_string());
    let page = state.it.playlist(client, playlist_id, None).await.map_err(other)?;
    if let Some(svi) = find_row_handle(page.items, video_id) {
        return Ok(Some(svi));
    }
    let mut token = page.continuation;
    for _ in 0..MAX_PAGES {
        let Some(next) = token.take() else { break };
        let more = state.it.playlist_continuation(client, &next).await.map_err(other)?;
        if let Some(svi) = find_row_handle(more.items, video_id) {
            return Ok(Some(svi));
        }
        token = more.continuation;
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_round_trips_through_settings_json() {
        let json =
            r#"{"enabled":true,"bindings":{"play_pause":"Ctrl+Alt+Space","show_app":"F12"}}"#;
        let cfg: HotkeysConfig = serde_json::from_str(json).unwrap();
        assert_eq!(cfg.bindings[&HotkeyAction::ShowApp], "F12");
        assert_eq!(cfg.target_playlist_id, None);
        assert_eq!(cfg.target_playlist_name, None);
        assert!(cfg.notify_playlist_toggle);
        let back: HotkeysConfig =
            serde_json::from_str(&serde_json::to_string(&cfg).unwrap()).unwrap();
        assert_eq!(back.bindings, cfg.bindings);
    }

    #[test]
    fn toggle_playlist_starts_unbound_and_round_trips_target() {
        let mut cfg = HotkeysConfig::default();
        assert!(!cfg.bindings.contains_key(&HotkeyAction::TogglePlaylist));
        assert!(cfg.notify_playlist_toggle);
        cfg.bindings.insert(HotkeyAction::TogglePlaylist, "Ctrl+Shift+P".into());
        cfg.target_playlist_id = Some("VLPL123".into());
        cfg.target_playlist_name = Some("Favorites".into());
        cfg.notify_playlist_toggle = false;
        let back: HotkeysConfig =
            serde_json::from_str(&serde_json::to_string(&cfg).unwrap()).unwrap();
        assert_eq!(back.bindings[&HotkeyAction::TogglePlaylist], "Ctrl+Shift+P");
        assert_eq!(back.target_playlist_id.as_deref(), Some("VLPL123"));
        assert_eq!(back.target_playlist_name.as_deref(), Some("Favorites"));
        assert!(!back.notify_playlist_toggle);
    }

    #[test]
    fn hotkey_flag_names_an_action() {
        let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            action_from_args(&args(&["limusic-app", "--hotkey", "toggle_playlist"])),
            Some(HotkeyAction::TogglePlaylist)
        );
        assert_eq!(action_from_args(&args(&["limusic-app", "--hotkey", "nope"])), None);
        assert_eq!(hotkey_arg(&args(&["limusic-app", "--hotkey", "nope"])), Some("nope"));
        assert_eq!(action_from_args(&args(&["limusic-app", "--hotkey"])), None);
        assert_eq!(action_from_args(&args(&["limusic-app", "https://music.youtube.com"])), None);
    }

    #[test]
    fn names_are_the_stored_ones() {
        for a in HotkeyAction::ALL {
            assert_eq!(serde_json::to_value(a).unwrap(), a.name());
        }
    }

    #[test]
    fn track_label_and_row_handle_helpers() {
        let song = SongItem {
            video_id: "vid1".into(),
            title: "Song".into(),
            artists: "Artist".into(),
            set_video_id: Some("svi1".into()),
            ..Default::default()
        };
        assert_eq!(track_label(&song), "Song \u{2014} Artist");
        assert_eq!(track_label(&SongItem { title: "Solo".into(), ..Default::default() }), "Solo");
        assert_eq!(find_row_handle(vec![song], "vid1").as_deref(), Some("svi1"));
    }
}
