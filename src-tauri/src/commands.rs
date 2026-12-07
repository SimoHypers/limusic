//! Tauri commands — the ONLY API the UI calls. context/11 UI contract. No YouTube shapes leak
//! past here; the UI never sees a stream URL.

use std::sync::Arc;

use innertube::{
    ActionError, AlbumPage, ArtistPage, BrowseItem, Comment, CommentAction, CommentReplies,
    CommentThread, CommentWrite, CommentsPage, HistoryGroup, HomePage, MoodSection,
    PlaylistContinuation, PlaylistPage, PlaylistSort, PlaylistSuggestions, Provenance, Rating,
    SearchResults, SearchSuggestions, SongItem, VoteState,
};
use tauri::{Emitter, Manager, State};

use crate::blocked::BlockedArtist;
use crate::state::{
    is_local_playlist, AppState, LOCAL_PLAYLIST_PREFIX, ON_REPEAT_ID, ON_REPEAT_LIMIT,
    ON_REPEAT_WINDOW_SECS,
};

type St<'a> = State<'a, Arc<AppState>>;

/// `record_history`: true only for a query the user submitted. A typeahead preview passes false and
/// goes out unauthenticated, so half-typed prefixes never reach the account's search history (#203).
#[tauri::command]
pub async fn search(
    state: St<'_>,
    query: String,
    record_history: bool,
) -> Result<Vec<SongItem>, String> {
    let client = state.clients.get(innertube::METADATA_CLIENT).ok_or("metadata client missing")?;
    let result =
        state.it.search_songs(client, &query, record_history).await.map_err(|e| e.to_string())?;
    Ok(result.items)
}

/// Search video uploads only: the Videos shelf and its "Show more" page (#209, #266). Never
/// records history, the page's other searches already did.
#[tauri::command]
pub async fn search_videos(state: St<'_>, query: String) -> Result<Vec<SongItem>, String> {
    let client = metadata_client(&state)?;
    let result = state.it.search_videos(client, &query).await.map_err(|e| e.to_string())?;
    Ok(result.items)
}

/// One song or video by id, for a pasted YouTube link (#441). `/next` is the one call that answers
/// with the id's own title, artists and art; the seed comes back as one of its rows.
#[tauri::command]
pub async fn song(state: St<'_>, video_id: String) -> Result<SongItem, String> {
    let client = metadata_client(&state)?;
    let next = state.it.next(client, Some(&video_id), None).await.map_err(|e| e.to_string())?;
    next.items.into_iter().find(|i| i.video_id == video_id).ok_or_else(|| "not_found".into())
}

/// Unfiltered search → categorized sections for the search page. `record_history` as in [`search`].
#[tauri::command]
pub async fn search_all(
    state: St<'_>,
    query: String,
    record_history: bool,
) -> Result<SearchResults, String> {
    let client = metadata_client(&state)?;
    state.it.search_all(client, &query, record_history).await.map_err(|e| e.to_string())
}

/// Typeahead completions + a few matching rows, signed in (see `InnerTube::search_suggestions`).
#[tauri::command]
pub async fn search_suggestions(state: St<'_>, query: String) -> Result<SearchSuggestions, String> {
    let client = metadata_client(&state)?;
    state.it.search_suggestions(client, &query).await.map_err(|e| e.to_string())
}

/// Filtered "Show more" search for one category (albums / artists / playlists).
#[tauri::command]
pub async fn search_cards(
    state: St<'_>,
    query: String,
    category: String,
) -> Result<Vec<BrowseItem>, String> {
    let client = metadata_client(&state)?;
    state.it.search_cards(client, &query, &category).await.map_err(|e| e.to_string())
}

/// Play a track (from a search result). The UI passes the full item so we can seed the queue
/// with its metadata without another round-trip.
#[tauri::command]
pub async fn play(state: St<'_>, item: SongItem) -> Result<(), String> {
    let state = state.inner().clone();
    state.play_song(item).await;
    Ok(())
}

#[tauri::command]
pub async fn play_index(state: St<'_>, index: usize, start: Option<f64>) -> Result<(), String> {
    let state = state.inner().clone();
    state.play_index_at(index, start).await;
    Ok(())
}

/// The player view's Song/Video switch: the playing track's other version, same position (#442).
#[tauri::command]
pub async fn switch_version(state: St<'_>) -> Result<(), String> {
    let state = state.inner().clone();
    state.switch_version().await;
    Ok(())
}

/// Remove an upcoming track from the queue (not the one playing). Guests are add-only — blocked
/// inside AppState.
#[tauri::command]
pub async fn remove_from_queue(state: St<'_>, index: usize) -> Result<(), String> {
    state.inner().clone().remove_from_queue(index).await;
    Ok(())
}

/// "Play next" from a ⋯ menu: one track or a whole album/playlist, inserted right after the
/// current song (behind any earlier manual adds). `from` is the album/playlist title, which heads
/// the block in the queue panel.
#[tauri::command]
pub async fn play_next(
    state: St<'_>,
    items: Vec<SongItem>,
    from: Option<String>,
) -> Result<(), String> {
    state.inner().clone().play_next(items, from).await;
    Ok(())
}

/// Drag-to-reorder in the queue panel: move the upcoming track at `from` to `to`. Out-of-range or
/// already-played indices are ignored.
#[tauri::command]
pub async fn move_in_queue(state: St<'_>, from: usize, to: usize) -> Result<(), String> {
    state.inner().clone().move_in_queue(from, to).await;
    Ok(())
}

/// "Add to queue": the tracks go at the back of the "Next in queue" block, so they play after
/// everything already queued by hand and ahead of the playing context (and its radio/filler).
/// `from` heads the block in the queue panel; `continuation` is the source page's next-page token —
/// the rest of a long playlist is walked in in the background.
#[tauri::command]
pub async fn add_to_queue(
    state: St<'_>,
    items: Vec<SongItem>,
    from: Option<String>,
    continuation: Option<String>,
) -> Result<(), String> {
    state.inner().clone().add_to_queue(items, from, continuation).await;
    Ok(())
}

/// Clear every upcoming manually-queued track (the queue panel's "Next in queue" section).
#[tauri::command]
pub async fn clear_queued(state: St<'_>) -> Result<(), String> {
    state.inner().clone().clear_queued().await;
    Ok(())
}

#[tauri::command]
pub async fn next_track(state: St<'_>) -> Result<(), String> {
    state.inner().clone().next_in_queue().await;
    Ok(())
}

#[tauri::command]
pub async fn prev_track(state: St<'_>) -> Result<(), String> {
    state.inner().clone().prev_in_queue().await;
    Ok(())
}

/// The queue panel's "Back to …": put back the queue a click replaced, at the track and position
/// it was left at. Previous does this too, but only from the top of a track; this one is the whole
/// point of the line, so it doesn't rewind first.
#[tauri::command]
pub async fn back_to_previous(state: St<'_>) -> Result<(), String> {
    state.inner().clone().restore_prev_context().await;
    Ok(())
}

#[tauri::command]
pub async fn toggle_shuffle(state: St<'_>) -> Result<(), String> {
    state.inner().clone().toggle_shuffle().await;
    Ok(())
}

/// Set shuffle on the playing queue without cycling: `mode` ∈ "off" | "on" | "dynamic". The page
/// shuffle menu's pick when the queue already plays that page.
#[tauri::command]
pub async fn set_shuffle(state: St<'_>, mode: String) -> Result<(), String> {
    let mode = crate::state::Shuffle::parse(&mode).ok_or("unknown shuffle mode")?;
    state.inner().clone().set_shuffle_mode(mode).await;
    Ok(())
}

/// `mode` ∈ "off" | "all" | "one".
#[tauri::command]
pub async fn set_repeat(state: St<'_>, mode: String) -> Result<(), String> {
    let mode = match mode.as_str() {
        "off" => crate::state::RepeatMode::Off,
        "all" => crate::state::RepeatMode::All,
        "one" => crate::state::RepeatMode::One,
        other => return Err(format!("unknown repeat mode: {other}")),
    };
    state.inner().clone().set_repeat(mode).await;
    Ok(())
}

#[tauri::command]
pub async fn toggle_pause(state: St<'_>) -> Result<(), String> {
    let state = state.inner().clone();
    state.resume_or_toggle().await;
    Ok(())
}

#[tauri::command]
pub async fn seek(state: St<'_>, position: f64) -> Result<(), String> {
    // Routed through AppState so a Listen Together host broadcasts the seek and a guest is blocked.
    state.user_seek(position).await
}

#[tauri::command]
pub async fn set_volume(state: St<'_>, volume: i64) -> Result<(), String> {
    state.player.set_volume(volume).map_err(|e| e.to_string())?;
    if volume > 0 {
        crate::hotkeys::LAST_NONZERO_VOLUME.store(volume, std::sync::atomic::Ordering::Relaxed);
    }
    // There is one volume and there can be two windows (the mini player). Without this the one
    // that didn't move the slider keeps showing the old level and lies about what you're hearing.
    let _ = state.app.emit("volume", volume);
    state.media_set_volume(volume);
    Ok(())
}

/// A fresh position and when it was read (`AppState::playback_clock`). Async, so the read of mpv
/// happens off the main thread.
#[tauri::command]
pub async fn playback_clock(state: St<'_>) -> Result<Option<serde_json::Value>, String> {
    Ok(state.playback_clock())
}

/// Session-only tempo (0.5–2.0), pitch (−12..=12 semitones), and reverb controls.
#[tauri::command]
pub async fn set_playback_params(
    state: St<'_>,
    speed: f64,
    semitones: i32,
    reverb: player::Reverb,
) -> Result<(), String> {
    state.set_playback_params(speed, semitones, reverb).await
}

/// Crossfade held off while the lyric editor is open or /review plays its song (#694). Session
/// only: the crossfade setting is untouched.
#[tauri::command]
pub async fn set_crossfade_hold(state: St<'_>, on: bool) -> Result<(), String> {
    state.set_crossfade_hold(on).await;
    Ok(())
}

/// Vocal reduction. Session-only on purpose, never persisted, resets on restart like tempo/pitch.
#[tauri::command]
pub async fn set_karaoke(
    state: St<'_>,
    models: State<'_, Arc<crate::karaoke_model::ModelManager>>,
    engine: State<'_, Arc<crate::karaoke::KaraokeEngine>>,
    enabled: bool,
) -> Result<(), String> {
    // TODO(model-select)
    let selected = engine.model();
    if enabled && !models.is_installed(selected) {
        let _ = state.app.emit(
            "karaoke-status",
            &serde_json::json!({
                "videoId": "",
                "state": "needs-model",
                "model": selected.key()
            }),
        );
        let _ = state.app.emit("karaoke", false);
        return Ok(());
    }
    if let Err(e) = state.set_karaoke_active(enabled).await {
        let _ = state.app.emit("karaoke", false);
        return Err(e);
    }
    let _ = state.app.emit("karaoke", enabled);
    Ok(())
}

#[tauri::command]
pub async fn get_queue(state: St<'_>) -> Result<serde_json::Value, String> {
    Ok(state.queue_snapshot().await)
}

/// Settings the UI is allowed to read *and write*. Session/auth material (`session_cookie`,
/// `selected_identity_json`, `data_sync_id`, `account_json`, `account_selection_pending`,
/// `visitor_data`) and internal blobs (`queue_json`, `queue_index`, `queue_position`) never cross
/// into the webview: they'd otherwise ship the login credential to the renderer on every open, and
/// the webview can't overwrite them either.
pub(crate) const UI_SETTINGS: [&str; 34] = [
    "volume",
    "proxy",
    "quality",
    "normalize_volume",
    "enable_history",
    "disabled_stream_clients",
    "discord_rpc",
    "discord_rpc_config",
    "close_to_tray",
    "track_notifications",
    "track_notifications_focused",
    "play_on_start",
    "autostart",
    "start_minimized",
    "autoplay",
    "hide_videos",
    "prevent_duplicates",
    "auto_pause_other_audio",
    "update_banner",
    "update_channel",
    "lyrics_providers",
    "lyrics_prefer_words",
    "music_videos",
    "videos_first",
    "ambient_light",
    "sticky_shuffle",
    "shuffle_whole_queue",
    "system_titlebar",
    "lastfm_primary_artist",
    "lastfm_primary_strict",
    "lastfm_config",
    "crossfade",
    "crossfade_secs",
    "locale",
];

/// Resolve the music video for `video_id` and hand back a `limusicvideo://` URL the player view
/// can put in a `<video src>`. `None` when YouTube has no usable video stream for it, which is the
/// ordinary answer for a song and leaves the artwork in place. The real googlevideo URL never
/// leaves Rust (context/11).
#[tauri::command]
pub async fn video_stream(
    state: St<'_>,
    video_id: String,
    max_height: i32,
) -> Result<Option<String>, String> {
    if crate::local::is_local_song(&video_id) {
        return Ok(None);
    }
    // Already resolved and still live: the loopback URL is a pure function of the videoId, so
    // there is nothing left to do. Re-resolving costs up to two `/player` round trips, and the
    // player view pays them on every reopen otherwise.
    if state.video_url(&video_id).is_some() {
        return Ok(crate::videoproxy::url_for(&video_id));
    }
    // The webview picks the height from its own box, so clamp it here rather than trusting it.
    let max_height = max_height.clamp(144, 1080);
    match state.orchestrator.resolve_video(&video_id, max_height, &state.disabled_clients()).await {
        Some(url) => {
            state.put_video_url(&video_id, url);
            Ok(crate::videoproxy::url_for(&video_id))
        }
        None => Ok(None),
    }
}

/// The glow around the music video, where mpv draws the picture (Linux): the newest small frame
/// other than `after` (nativevideo.rs has the layout), or nothing if none came within a quarter
/// second. Raw bytes, so the ~22 KB a frame skips JSON both ways.
#[tauri::command]
pub async fn ambient_frame(after: u32) -> tauri::ipc::Response {
    #[cfg(any(target_os = "linux", windows))]
    let frame = crate::nativevideo::next_frame(after).await.map(|f| f.to_vec());
    // Typed: on macOS a bare `None` leaves nothing to infer from, and the PR checks only build on
    // Linux, so this broke rc.3's Windows and macOS builds with every check green.
    #[cfg(not(any(target_os = "linux", windows)))]
    let frame: Option<Vec<u8>> = {
        let _ = after;
        None
    };
    tauri::ipc::Response::new(frame.unwrap_or_default())
}

/// Where the page's hole for the music video is (`[x, y, w, h]`, CSS pixels, viewport-relative),
/// or `None` when it has none. mpv draws the picture there, underneath the webview
/// (nativevideo.rs, nativevideo_windows.rs). `false` means no picture is up, and for a rect that
/// there never will be: the page falls back to the `<video>` element. `dpr` is the page's
/// `devicePixelRatio`, which Windows needs for the page zoom; Linux gets it from `vw`, the page's
/// `innerWidth`, against the webview's own width.
#[tauri::command]
pub async fn native_video_rect(
    app: tauri::AppHandle,
    state: St<'_>,
    rect: Option<[f64; 4]>,
    dpr: Option<f64>,
    vw: Option<f64>,
) -> Result<bool, String> {
    #[cfg(target_os = "linux")]
    {
        let _ = dpr;
        Ok(crate::nativevideo::set_rect(&app, state.inner().clone(), rect, vw).await)
    }
    #[cfg(windows)]
    let _ = vw;
    #[cfg(windows)]
    return Ok(
        crate::nativevideo::set_rect(&app, state.inner().clone(), rect, dpr.unwrap_or(1.0)).await
    );
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        let _ = (app, state, rect, dpr, vw);
        Ok(false)
    }
}

/// Forget a resolved music-video URL, so the next `video_stream` for this id resolves a fresh one.
/// The player view calls this when the `<video>` element fails to load, which is what an expired
/// or revoked googlevideo link looks like from the webview. It also sends that track's next resolve
/// to VISIONOS first, so a WEB_REMIX URL that failed is not rebuilt from the same reply.
#[tauri::command]
pub async fn forget_video_stream(state: St<'_>, video_id: String) -> Result<(), String> {
    state.forget_video_url(&video_id);
    state.orchestrator.mark_video_failed(&video_id);
    Ok(())
}

/// Who draws the window frame, as the SPA needs to know it (issue #65). Read-only, derived: the
/// stored `system_titlebar` preference on Linux/Windows, and always `overlay` on macOS, where the
/// traffic lights come from `tauri.macos.conf.json`'s `titleBarStyle: Overlay` and there is no
/// preference to make. Anything but `off` means the app hides its own window buttons, drops its
/// corner rounding and leaves resizing to the compositor.
fn native_chrome(db: &crate::db::Db) -> &'static str {
    if cfg!(target_os = "macos") {
        "overlay"
    } else if db.get_setting("system_titlebar").as_deref() == Some("true") {
        "on"
    } else {
        "off"
    }
}

/// GTK's `gtk-decoration-layout` (`menu:close`, `:minimize,maximize,close`), read once on the main
/// thread in `setup`. Linux only: the titlebar draws minimize and maximize only when it names
/// them, as GTK's own headerbars do (#481). Tiling compositors (Hyprland, sway, niri) ignore
/// minimize and often drop maximize, and their unconfigured layout is `menu:close`.
pub static BUTTON_LAYOUT: std::sync::OnceLock<String> = std::sync::OnceLock::new();

#[tauri::command]
pub async fn get_settings(state: St<'_>) -> Result<serde_json::Value, String> {
    let mut map: serde_json::Map<String, serde_json::Value> = state
        .db
        .all_settings()
        .into_iter()
        .filter(|(k, _)| UI_SETTINGS.contains(&k.as_str()))
        .map(|(k, v)| (k, serde_json::Value::String(v)))
        .collect();
    map.insert("native_chrome".into(), native_chrome(&state.db).into());
    // Windows 11 rounds an undecorated window with a shadow (our main window) by itself, so the
    // SPA's own rounding would leave transparent slivers inside DWM's curve (#504). Windows 10
    // rounds nothing, and square is its native corner anyway.
    map.insert("os_corners".into(), cfg!(target_os = "windows").to_string().into());
    map.insert("native_video".into(), crate::state::native_video().to_string().into());
    if let Some(layout) = BUTTON_LAYOUT.get() {
        map.insert("button_layout".into(), layout.clone().into());
    }
    Ok(serde_json::Value::Object(map))
}

#[tauri::command]
pub async fn set_setting(
    app: tauri::AppHandle,
    state: St<'_>,
    key: String,
    value: String,
) -> Result<(), String> {
    if !UI_SETTINGS.contains(&key.as_str()) {
        return Err(format!("unknown setting: {key}"));
    }
    // The queue panel's switch is the playing device's: while the player bar controls a linked
    // phone, it flips the phone's Autoplay and leaves this desktop's as it is.
    if key == "autoplay" && state.showing_remote() {
        let on = value != "false";
        state.link.remote(listen_protocol::RemoteAction::SetAutoplay { on }, None);
        return Ok(());
    }
    // Registers/removes the login autostart entry on toggle; the OS persists it from there, and
    // startup repoints an existing entry at the running binary (lib.rs). Before the write, so a
    // failure leaves the setting as it was. A dev build would register itself, and at login its
    // window needs a vite server that isn't running.
    if key == "autostart" {
        if tauri::is_dev() {
            return Err(
                "autostart: a dev build can't register itself, use an installed build".into()
            );
        }
        use tauri_plugin_autostart::ManagerExt;
        let al = app.autolaunch();
        let res = if value == "true" {
            al.enable()
        } else if al.is_enabled().unwrap_or(false) {
            al.disable()
        } else {
            Ok(())
        };
        res.map_err(|e| format!("autostart: {e}"))?;
    }
    state.db.set_setting(&key, &value);
    // A music video track already playing gets its picture now rather than from the next track.
    if key == "music_videos" && value == "true" {
        state.inner().attach_current_video().await;
    }
    // And the rest of the queue moves to the version the settings now pick.
    if key == "music_videos" || key == "videos_first" {
        state.inner().apply_version_preference().await;
    }
    #[cfg(target_os = "linux")]
    if key == "ambient_light" {
        crate::set_webgl(&app, value == "true");
    }
    // Presence connects/clears the moment it's toggled — the user shouldn't have to skip a track
    // to see it take effect.
    if key == "discord_rpc" {
        state.set_discord_enabled(value == "true");
    }
    // Same reasoning for the card layout: the settings tab previews it live, so the real card has
    // to follow without waiting for the next track.
    if key == "discord_rpc_config" {
        state.set_discord_config(&value);
    }
    // Takes effect at once: if other media is already playing, the music pauses without waiting.
    if key == "auto_pause_other_audio" {
        state.inner().set_auto_pause_enabled(value == "true");
    }
    // The Scrobbling tab's settings, read whole each time: the two switches from #231 keep rows of
    // their own, and the scrobbler wants all of it in one message.
    if matches!(key.as_str(), "lastfm_config" | "lastfm_primary_artist" | "lastfm_primary_strict") {
        state.lastfm.set_config(crate::lastfm::ScrobbleConfig::load(&state.db));
    }
    // Retune the track that's playing. Unlike crossfade below, this one has to apply to what the
    // user is hearing right now: the switch exists so they can A/B the same loud section (#298).
    if key == "normalize_volume" {
        state.reapply_gain().await;
    }
    // The queue panel's switch sits right above the tracks it adds, so they come and go with it.
    // Spawned: turning it on can mean a radio fetch, and the switch shouldn't wait on the network.
    if key == "autoplay" {
        let (state, on) = (state.inner().clone(), value != "false");
        tauri::async_runtime::spawn(async move { state.autoplay_changed(on).await });
    }
    // Both halves are one player setting. Applies from the next track change: the transition the
    // user is already hearing keeps the length it started with.
    if key == "crossfade" || key == "crossfade_secs" {
        state.apply_crossfade().await;
    }
    // The language YouTube answers in (#274). The SPA writes it whenever the two disagree, which is
    // also how a fresh install's language gets here at all. It drops its own browse cache and
    // remounts the route afterwards, so what is already on screen follows without a restart.
    if key == "locale" {
        state.it.set_locale(&value);
    }
    // Applies to what's fetched from here on: the live queue keeps whatever is already in it.
    if key == "hide_videos" {
        state.it.set_hide_videos(value == "true");
    }
    // Cached lyrics outlive the order that produced them, so a reorder would otherwise reach only
    // songs never played. Songs whose source was picked by hand keep it.
    if key == "lyrics_providers" || key == "lyrics_prefer_words" {
        state.db.clear_lyrics_cache();
    }
    // Hand the frame back to the compositor (or take it again). macOS is not on this path: its
    // titlebar style is fixed at window creation, so the setting is hidden there.
    #[cfg(not(target_os = "macos"))]
    if key == "system_titlebar" {
        use tauri::Manager;
        if let Some(w) = app.get_webview_window("main") {
            w.set_decorations(value == "true").map_err(|e| format!("decorations: {e}"))?;
        }
    }
    Ok(())
}

#[tauri::command]
pub async fn get_global_hotkeys(
    hotkeys: State<'_, Arc<crate::hotkeys::HotkeysManager>>,
) -> Result<crate::hotkeys::HotkeysConfig, String> {
    Ok(hotkeys.get_config())
}

/// What a desktop key binding runs for `--hotkey`, on Wayland only.
#[derive(serde::Serialize)]
pub struct HotkeyCommand {
    /// The program to run: the AppImage file itself (its inner binary moves on every launch), else
    /// this executable. `limusic-app` alone is on PATH only for the deb and rpm.
    program: String,
    /// Hyprland has no keyboard settings page, so Settings shows the config line to add.
    hyprland: bool,
}

/// A Wayland session, where the X11 grab the hotkeys use only fires if the compositor passes keys
/// on to XWayland (KDE Plasma does, GNOME does not). The GDK backend doesn't matter, the session does.
#[tauri::command]
pub fn global_hotkeys_on_wayland() -> Option<HotkeyCommand> {
    if !cfg!(target_os = "linux") || std::env::var_os("WAYLAND_DISPLAY").is_none() {
        return None;
    }
    let program = std::env::var("APPIMAGE")
        .ok()
        .or_else(|| std::env::current_exe().ok().map(|p| p.display().to_string()))
        .unwrap_or_else(|| "limusic-app".into());
    // Pasted into a shell command line, so a path with a space needs its quotes.
    let program = if program.contains(' ') { format!("'{program}'") } else { program };
    let hyprland = std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some();
    Some(HotkeyCommand { program, hyprland })
}

#[tauri::command]
pub async fn set_global_hotkeys(
    app: tauri::AppHandle,
    state: St<'_>,
    hotkeys: State<'_, Arc<crate::hotkeys::HotkeysManager>>,
    config: crate::hotkeys::HotkeysConfig,
) -> Result<crate::hotkeys::HotkeyRegisterResult, String> {
    let result = hotkeys.apply_config(&app, config);
    // Saved even on partial failure: apply_config already made this the live config, and a
    // combo another app holds shouldn't cost the user every other binding on the next launch.
    crate::hotkeys::save_config(&state.db, &result.config);
    Ok(result)
}

#[tauri::command]
pub async fn reset_global_hotkeys(
    app: tauri::AppHandle,
    state: St<'_>,
    hotkeys: State<'_, Arc<crate::hotkeys::HotkeysManager>>,
) -> Result<crate::hotkeys::HotkeyRegisterResult, String> {
    // Resets the bindings only: the default has hotkeys off, and the button is on the enabled page.
    let prev = hotkeys.get_config();
    let default_config = crate::hotkeys::HotkeysConfig {
        enabled: prev.enabled,
        target_playlist_id: prev.target_playlist_id,
        target_playlist_name: prev.target_playlist_name,
        notify_playlist_toggle: prev.notify_playlist_toggle,
        ..Default::default()
    };
    let result = hotkeys.apply_config(&app, default_config);
    crate::hotkeys::save_config(&state.db, &result.config);
    Ok(result)
}

/// The streamable client keys the orchestrator tries, for the "disabled clients" setting. Names
/// come from the innertube crate so the UI stays free of YouTube-shaped identity strings.
#[tauri::command]
pub async fn get_stream_clients() -> Result<Vec<String>, String> {
    let mut v = vec![innertube::MAIN_CLIENT.to_string()];
    v.extend(innertube::STREAM_FALLBACK_ORDER.iter().map(|s| s.to_string()));
    Ok(v)
}

/// Let the webview fetch one font file the user picked in the Themes tab, so a `@font-face` can
/// point at it.
///
/// Same runtime-scope trick as local artwork (`local::allow_covers`): the static asset scope stays
/// empty, and only the exact file gets a URL. The extension check keeps the command from being a
/// general "give the page a URL for any path on this machine" — today only the main window holds a
/// capability to call commands at all, and this stays safe if that ever widens.
#[tauri::command]
pub async fn allow_font_file(app: tauri::AppHandle, path: String) -> Result<(), String> {
    use tauri::Manager;
    const FONT_EXTS: [&str; 4] = ["ttf", "otf", "woff", "woff2"];
    let p = std::path::Path::new(&path);
    let ext = p.extension().and_then(|e| e.to_str()).unwrap_or_default().to_ascii_lowercase();
    if !FONT_EXTS.contains(&ext.as_str()) {
        return Err(format!("not a font file: {path}"));
    }
    // Scope grants succeed for paths that don't exist, so check here: this failing is how the UI
    // learns a loaded font was deleted or moved, and drops it instead of listing a dead entry.
    if !p.is_file() {
        return Err(format!("font file not found: {path}"));
    }
    let scope = app.asset_protocol_scope();
    scope.allow_file(&path).map_err(|e| e.to_string())?;
    // The scope check canonicalizes what it is asked about, so a font reached through a symlinked
    // folder needs the real path allowed too (see local::allow_covers).
    if let Ok(real) = p.canonicalize() {
        let _ = scope.allow_file(real);
    }
    Ok(())
}

// --- app icon (#173) -------------------------------------------------------------------------

/// Set the app icon to a PNG the user picked, or clear it back to the bundled one with `None`.
/// The file is copied rather than referenced (see appicon.rs).
#[tauri::command]
pub async fn set_app_icon(app: tauri::AppHandle, path: Option<String>) -> Result<(), String> {
    let dest = crate::appicon::path(&app).ok_or("no app data directory")?;
    match path {
        Some(src) => {
            // `from_path` reads and decodes the whole file, so bound it first: a compressed
            // 16 MB of uniform 8192x8192 still unpacks into 256 MB before anything can reject it.
            // The signature and IHDR are the first 24 bytes of any PNG.
            let len =
                std::fs::metadata(&src).map_err(|e| format!("couldn't read that PNG: {e}"))?.len();
            if len > 16 * 1024 * 1024 {
                return Err("that file is too big; use a PNG under 16 MB".into());
            }
            let mut head = [0u8; 24];
            {
                use std::io::Read;
                std::fs::File::open(&src)
                    .and_then(|mut f| f.read_exact(&mut head))
                    .map_err(|e| format!("couldn't read that PNG: {e}"))?;
            }
            if head[..8] != *b"\x89PNG\r\n\x1a\n" {
                return Err("that file isn't a PNG".into());
            }
            let width = u32::from_be_bytes([head[16], head[17], head[18], head[19]]);
            let height = u32::from_be_bytes([head[20], head[21], head[22], head[23]]);
            // Nothing draws an icon above 256px, and every launch would pay to decode whatever
            // was picked: a 5000px photo is a 100 MB buffer for a 16px titlebar logo.
            if width > 1024 || height > 1024 {
                return Err(format!(
                    "that image is {width}x{height}; use one no larger than 1024x1024"
                ));
            }
            // Decoding it here is the validation, now bounded to 1024x1024. Storing a file the
            // icon loader can't read would fail silently at every launch instead, with the old
            // icon still showing.
            tauri::image::Image::from_path(&src)
                .map_err(|e| format!("couldn't read that PNG: {e}"))?;
            if let Some(dir) = dest.parent() {
                std::fs::create_dir_all(dir).map_err(|e| format!("couldn't save the icon: {e}"))?;
            }
            // Copy beside the destination and rename over it. `fs::copy` truncates the old file
            // before writing, so a failure part way through would leave a half-written PNG that
            // every later launch still treats as the custom icon.
            let tmp = dest.with_extension("png.tmp");
            std::fs::copy(&src, &tmp).and_then(|_| std::fs::rename(&tmp, &dest)).map_err(|e| {
                let _ = std::fs::remove_file(&tmp);
                format!("couldn't save the icon: {e}")
            })?;
        }
        None => match std::fs::remove_file(&dest) {
            Ok(()) => {}
            // Already gone is the state the caller asked for; anything else means the custom icon
            // is still on disk and `apply` below would just put it back.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("couldn't remove the icon: {e}")),
        },
    }
    crate::appicon::apply(&app);
    Ok(())
}

/// The custom icon's path, granted to the asset protocol so the in-app logo can render it. `None`
/// when the bundled icon is in use.
#[tauri::command]
pub async fn app_icon_path(app: tauri::AppHandle) -> Result<Option<String>, String> {
    use tauri::Manager;
    let Some(p) = crate::appicon::custom_path(&app) else { return Ok(None) };
    let scope = app.asset_protocol_scope();
    scope.allow_file(&p).map_err(|e| e.to_string())?;
    // Same symlink dance as the font grant: the scope check canonicalizes what it is asked about.
    if let Ok(real) = p.canonicalize() {
        let _ = scope.allow_file(real);
    }
    Ok(Some(p.to_string_lossy().into_owned()))
}

/// Wipe both cache tiers (URL cache + mpv on-disk audio cache). context/14.
#[tauri::command]
pub async fn clear_caches(state: St<'_>) -> Result<(), String> {
    state.clear_caches();
    Ok(())
}

/// Bytes on disk by what they are, for Settings > Data & storage (#705).
#[derive(Debug, Default, PartialEq, serde::Serialize)]
pub struct StorageUsage {
    /// The SQLite file: settings, history, saved lyrics, the local library.
    pub library: u64,
    /// mpv's on-disk demuxer cache.
    pub audio: u64,
    /// Karaoke instrumentals.
    pub karaoke: u64,
    /// Karaoke models and the ONNX Runtime.
    pub models: u64,
    /// The webview's own files: its HTTP cache (artwork), storage, service workers.
    pub web: u64,
    /// Logs, the player.js cache, local file artwork.
    pub other: u64,
}

/// Apparent size of a file, or of everything under a directory. Symlinks are not followed.
fn disk_size(path: &std::path::Path) -> u64 {
    let Ok(meta) = std::fs::symlink_metadata(path) else { return 0 };
    if !meta.is_dir() {
        return meta.len();
    }
    std::fs::read_dir(path).into_iter().flatten().flatten().map(|e| disk_size(&e.path())).sum()
}

/// Sorts the app data dir's top-level entries. Anything we don't name is the webview's: on Linux
/// WebKitGTK keeps its folders here, beside ours.
fn tally_data_dir(dir: &std::path::Path) -> StorageUsage {
    let mut u = StorageUsage::default();
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let slot = match name.to_string_lossy().as_ref() {
            "audio-cache" => &mut u.audio,
            "karaoke-cache" => &mut u.karaoke,
            "models" | "runtime" => &mut u.models,
            // Also a quarantined `limusic.corrupt-<stamp>.sqlite`.
            n if n.starts_with("limusic.") && n.contains("sqlite") => &mut u.library,
            n if n.starts_with("limusic.") => &mut u.other,
            "cipher_cache" | "covers" | "app-icon.png" => &mut u.other,
            _ => &mut u.web,
        };
        *slot += disk_size(&entry.path());
    }
    u
}

#[tauri::command]
pub async fn storage_usage(app: tauri::AppHandle) -> Result<StorageUsage, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let p = app.path();
        let data = p.app_data_dir().map_err(|e| e.to_string())?;
        let mut u = tally_data_dir(&data);
        // The webview's folders outside the data dir: WebView2's under local data on Windows,
        // WKWebView's cache and website data on macOS. Same dir as `data` elsewhere, skipped.
        #[allow(unused_mut)]
        let mut extra = vec![p.app_local_data_dir(), p.app_cache_dir()];
        #[cfg(target_os = "macos")]
        extra.push(p.home_dir().map(|h| h.join("Library/WebKit").join(&app.config().identifier)));
        let mut seen = vec![data];
        for dir in extra.into_iter().flatten() {
            if !seen.contains(&dir) {
                u.web += disk_size(&dir);
                seen.push(dir);
            }
        }
        Ok(u)
    })
    .await
    .map_err(|e| e.to_string())?
}

// --- auth (context/15) ---------------------------------------------------------------------

#[tauri::command]
pub async fn get_account(state: St<'_>) -> Result<serde_json::Value, String> {
    Ok(state.account_snapshot())
}

#[tauri::command]
pub async fn get_account_identities(state: St<'_>) -> Result<Vec<serde_json::Value>, String> {
    state.account_identities().await
}

#[tauri::command]
pub async fn switch_account(
    state: St<'_>,
    selection_key: String,
) -> Result<serde_json::Value, String> {
    state.switch_account(&selection_key).await
}

#[tauri::command]
pub async fn sign_out(state: St<'_>) -> Result<(), String> {
    let state = state.inner().clone();
    state.sign_out().await;
    Ok(())
}

// --- saved Google accounts (multi-account, context/15) ---------------------------------------

/// Saved Google accounts for the account menu. Display fields only — cookies, delegated ids and
/// visitorData never cross the Tauri boundary.
#[tauri::command]
pub async fn get_google_accounts(state: St<'_>) -> Result<Vec<serde_json::Value>, String> {
    Ok(state.google_accounts())
}

/// Activate a saved Google account without a Google re-login. Fails if the stored cookie no
/// longer authenticates, in which case the caller should re-sign-in with that account.
#[tauri::command]
pub async fn switch_google_account(state: St<'_>, id: String) -> Result<serde_json::Value, String> {
    state.switch_google_account(&id).await
}

/// Delete a saved account. Removing the active one signs out; the others stay listed.
#[tauri::command]
pub async fn remove_google_account(state: St<'_>, id: String) -> Result<(), String> {
    state.remove_google_account(&id).await;
    Ok(())
}

/// Open the in-app Google sign-in webview (context/15 Path A). Completes asynchronously; the UI
/// hears back via `auth-changed` (success) or `login-error`. With `add_account`, the webview
/// opens Google's AddSession screen so a second account can be added even when the webview
/// already holds a Google session.
#[tauri::command]
pub async fn login_webview(state: St<'_>, add_account: Option<bool>) -> Result<(), String> {
    let state = state.inner().clone();
    let app = state.app.clone();
    crate::session::open_login(app, state, add_account.unwrap_or(false));
    Ok(())
}

/// The current track, play state, position and duration in one shot. Events are the normal
/// channel; this is for a webview that started after them (the mini player, or the main window
/// on a cold start, where the queue is restored before the UI subscribes).
#[tauri::command]
pub async fn get_playback(state: St<'_>) -> Result<serde_json::Value, String> {
    Ok(state.playback_snapshot().await)
}

// --- mini player (mini.rs) ------------------------------------------------------------------

/// Swap the app for the floating widget: the main window hides to the tray behind it.
#[tauri::command]
pub async fn open_mini(app: tauri::AppHandle) -> Result<(), String> {
    // GTK wants window creation on the main thread, so hop and post the result back rather than
    // logging a failure the user would only see as a click that did nothing.
    let (tx, rx) = tokio::sync::oneshot::channel();
    let handle = app.clone();
    app.run_on_main_thread(move || {
        let _ = tx.send(crate::mini::open(&handle));
    })
    .map_err(|e| e.to_string())?;
    rx.await.map_err(|_| "the mini player never answered".to_string())?
}

/// Swap back. Same path as the tray, so the widget and the tray can't disagree about what
/// "show Limusic" means.
#[tauri::command]
pub async fn close_mini(app: tauri::AppHandle) -> Result<(), String> {
    crate::tray::show_main(&app);
    Ok(())
}

/// The widget's shrink/expand button (#301).
#[tauri::command]
pub async fn set_mini_compact(app: tauri::AppHandle, compact: bool) -> Result<(), String> {
    crate::mini::set_compact(&app, compact)
}

/// The arguments this process was launched with, handed over once (#348). See `LAUNCH_ARGS`.
#[tauri::command]
pub fn take_launch_args() -> Vec<String> {
    crate::LAUNCH_ARGS.lock().unwrap().take().unwrap_or_default()
}

/// The last time a window's web process died or hung and the page was reloaded (#807), handed
/// over once so the main window can say so. Always `None` off Linux.
#[tauri::command]
pub fn take_web_recovery(
    slot: State<'_, crate::webhealth::RecoverySlot>,
) -> Option<crate::webhealth::WebRecovery> {
    slot.take()
}

#[tauri::command]
pub async fn show_main(state: St<'_>, window: tauri::WebviewWindow) -> Result<bool, String> {
    crate::UI_MOUNTED.notify_one();
    if crate::should_start_minimized(&state.db) {
        return Ok(false);
    }
    window.show().map_err(|e| e.to_string())?;
    window.unminimize().map_err(|e| e.to_string())?;
    window.set_focus().map_err(|e| e.to_string())?;
    crate::tray::set_main_visible(window.app_handle(), true);
    Ok(true)
}

// --- browse / library (context/08) ---------------------------------------------------------

fn metadata_client(state: &Arc<AppState>) -> Result<&innertube::YouTubeClient, String> {
    state.clients.get(innertube::METADATA_CLIENT).ok_or_else(|| "metadata client missing".into())
}

#[tauri::command]
pub async fn get_home(state: St<'_>, params: Option<String>) -> Result<HomePage, String> {
    let client = metadata_client(&state)?;
    state.it.home(client, params.as_deref()).await.map_err(|e| e.to_string())
}

/// Home's Live section (#424): broadcasts on air from official artist channels, most watched
/// first. YouTube curates no such list (its Live hub is gaming, news and sports, the Music hub
/// only recordings, and YouTube Music's search marks nothing as live), so this is a few music
/// searches with YouTube's Live filter. Only rows with the official-artist badge survive: the rest
/// were mostly re-uploads of the same few streams by unrelated channels. Cached for an hour, so
/// home costs at most three searches an hour however often it is opened.
#[tauri::command]
pub async fn get_live_now(state: St<'_>) -> Result<Vec<BrowseItem>, String> {
    use std::time::{Duration, Instant};
    static CACHE: std::sync::Mutex<Option<(Instant, Vec<BrowseItem>)>> =
        std::sync::Mutex::new(None);
    const TTL: Duration = Duration::from_secs(60 * 60);
    if let Some((at, items)) = CACHE.lock().unwrap().as_ref() {
        if at.elapsed() < TTL {
            return Ok(items.clone());
        }
    }
    let client = state.clients.get("WEB").ok_or("WEB client missing")?;
    let searches = LIVE_QUERIES.iter().map(|q| state.it.live_now(client, q));
    let results = futures_util::future::join_all(searches).await;
    if results.iter().all(Result::is_err) {
        let first = results.into_iter().find_map(Result::err);
        return Err(first.map(|e| e.to_string()).unwrap_or_default());
    }
    let items = pick_live(results.into_iter().flatten().flatten().collect());
    *CACHE.lock().unwrap() = Some((Instant::now(), items.clone()));
    Ok(items)
}

/// What `get_live_now` asks for. Broad on purpose: each brings a different handful of official
/// channels (labels' radio streams, Lofi Girl and its kin, the jazz café channels).
const LIVE_QUERIES: [&str; 3] = ["music radio", "lofi", "jazz"];
const LIVE_MAX: usize = 12;

/// Official channels only, one card per stream (the same broadcast turns up under two queries, and
/// a label runs one title on several of its channels), at most three per channel (Lofi Girl alone
/// has eight on air at once), most watched first.
fn pick_live(mut all: Vec<innertube::LiveVideo>) -> Vec<BrowseItem> {
    const PER_CHANNEL: usize = 3;
    all.retain(|l| l.official);
    all.sort_by_key(|l| std::cmp::Reverse(l.watching));
    let (mut ids, mut titles) =
        (std::collections::HashSet::new(), std::collections::HashSet::new());
    let mut per_channel = std::collections::HashMap::<Option<String>, usize>::new();
    all.into_iter()
        .filter(|l| ids.insert(l.item.id.clone()) && titles.insert(l.item.title.to_lowercase()))
        .filter(|l| {
            let n = per_channel.entry(l.item.subtitle.clone()).or_default();
            *n += 1;
            *n <= PER_CHANNEL
        })
        .map(|l| l.item)
        .take(LIVE_MAX)
        .collect()
}

#[tauri::command]
pub async fn get_home_more(state: St<'_>, token: String) -> Result<HomePage, String> {
    let client = metadata_client(&state)?;
    state.it.home_continuation(client, &token).await.map_err(|e| e.to_string())
}

/// Whether YouTube Music answers at all, for the UI's offline retries (#483): it asks this until
/// the answer is yes and only then reloads the page, so a dead connection doesn't flash skeletons
/// on every try. Any status counts, only getting no reply means the network is still down.
#[tauri::command]
pub async fn network_reachable() -> bool {
    crate::http::network_reachable().await
}

/// Why a comments command failed, as a stable word the UI words itself. Details go to the debug log.
#[derive(Debug, Clone, Copy, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CommentsError {
    /// The comments belong to a session that is gone (another account, signed out, or a token
    /// from before the last reload): reload them.
    AccountChanged,
    /// Another action on the same comment is still running.
    Busy,
    /// YouTube answered and did not accept it.
    Rejected,
    /// YouTube answered 404: the comment no longer exists.
    Gone,
    /// A post or reply that may have gone through (`Error::WriteUncertain`).
    Uncertain,
    /// Anything else: network, refusals, an unreadable answer, an action not on offer.
    Failed,
}

impl CommentsError {
    /// Classify an innertube error, logging it (its text holds no token or account data).
    fn of(e: &innertube::Error) -> Self {
        tracing::debug!(error = %e, "comments command failed");
        match e {
            innertube::Error::AccountChanged => CommentsError::AccountChanged,
            innertube::Error::ActionRejected => CommentsError::Rejected,
            innertube::Error::WriteUncertain => CommentsError::Uncertain,
            _ => CommentsError::Failed,
        }
    }

    /// [`Self::of`] for a request about one comment, where a 404 means it is gone. `kind` names
    /// the request in the log.
    fn of_comment(e: &innertube::Error, kind: &'static str) -> Self {
        if e.is_not_found() {
            tracing::debug!(kind, "comment request: the comment no longer exists (404)");
            CommentsError::Gone
        } else {
            tracing::debug!(kind, "comment request failed");
            Self::of(e)
        }
    }
}

impl From<String> for CommentsError {
    /// The helpers shared with the other commands report plain strings; here that is a failure.
    fn from(e: String) -> Self {
        tracing::debug!(error = %e, "comments command failed");
        CommentsError::Failed
    }
}

impl From<ActionError> for CommentsError {
    fn from(e: ActionError) -> Self {
        match e {
            ActionError::Unknown => CommentsError::AccountChanged,
            ActionError::Busy => CommentsError::Busy,
            ActionError::Unavailable => CommentsError::Failed,
        }
    }
}

/// First page of comments for a video (see `InnerTube::comments`). Starts a new session: every
/// token on the page is remembered with who it was issued to.
#[tauri::command]
pub async fn get_comments(state: St<'_>, video_id: String) -> Result<CommentsPage, CommentsError> {
    let client = metadata_client(&state)?;
    let epoch = {
        let mut session = state.comments.lock().unwrap();
        session.start(&video_id);
        session.epoch()
    };
    let before = state.it.comments_identity();
    let page = state.it.comments(client, &video_id).await.map_err(|e| CommentsError::of(&e))?;
    let provenance = if page.read_as_account {
        // If the account changed during the read, the page belongs to nobody signed in now.
        match (before, state.it.comments_identity()) {
            (Some(was), Some(is)) if was == is => Provenance::Account(is),
            _ => return Err(CommentsError::AccountChanged),
        }
    } else {
        Provenance::Anonymous
    };
    remember_read(&state, epoch, |s| s.remember_page(&provenance, &page))?;
    Ok(page)
}

/// Remember what a read returned, unless the session was cleared while it was in flight (another
/// track or an auth change): then the answer belongs to comments that are gone, and the UI reloads.
fn remember_read(
    state: &AppState,
    epoch: u64,
    remember: impl FnOnce(&mut innertube::CommentsSession),
) -> Result<(), CommentsError> {
    let mut session = state.comments.lock().unwrap();
    if session.epoch() != epoch {
        tracing::debug!("comments read: the session was cleared during it");
        return Err(CommentsError::AccountChanged);
    }
    remember(&mut session);
    Ok(())
}

/// How a token goes back: the way it was issued, and an account's only while that account is active.
fn comments_token_origin(
    state: &Arc<AppState>,
    token: &str,
) -> Result<(Provenance, bool), CommentsError> {
    let origin = state.comments.lock().unwrap().provenance(token);
    match origin {
        None => Err(CommentsError::AccountChanged),
        Some(Provenance::Anonymous) => Ok((Provenance::Anonymous, false)),
        Some(Provenance::Account(who)) => {
            if state.it.comments_identity().as_deref() == Some(who.as_str()) {
                Ok((Provenance::Account(who), true))
            } else {
                Err(CommentsError::AccountChanged)
            }
        }
    }
}

/// Next page of comments, or the same comments in another order: pagination tokens and the
/// header's sort tokens both load through here.
#[tauri::command]
pub async fn get_comments_more(
    state: St<'_>,
    token: String,
) -> Result<CommentsPage, CommentsError> {
    let client = metadata_client(&state)?;
    let epoch = state.comments.lock().unwrap().epoch();
    let (provenance, as_account) = comments_token_origin(&state, &token)?;
    let page = state
        .it
        .comments_continuation(client, &token, as_account)
        .await
        .map_err(|e| CommentsError::of(&e))?;
    remember_read(&state, epoch, |s| s.remember_page(&provenance, &page))?;
    Ok(page)
}

/// A page of one thread's replies, with the token for the next page when there is one.
#[tauri::command]
pub async fn get_comment_replies(
    state: St<'_>,
    token: String,
) -> Result<CommentReplies, CommentsError> {
    let client = metadata_client(&state)?;
    let epoch = state.comments.lock().unwrap().epoch();
    let (provenance, as_account) = comments_token_origin(&state, &token)?;
    let replies = state
        .it
        .comment_replies(client, &token, as_account)
        .await
        .map_err(|e| CommentsError::of(&e))?;
    remember_read(&state, epoch, |s| s.remember_replies(&provenance, &replies))?;
    Ok(replies)
}

/// A comment after an accepted action. No counts: the UI swaps the two it already has.
#[derive(serde::Serialize)]
pub struct CommentActionOutcome {
    pub vote: VoteState,
    /// What the comment offers next, which may be nothing.
    pub actions: Vec<CommentAction>,
}

/// Like, unlike, dislike or undislike one comment. The token is looked up here under the active
/// account, and only if the comment offers that action.
#[tauri::command]
pub async fn comment_action(
    state: St<'_>,
    comment_id: String,
    action: CommentAction,
) -> Result<CommentActionOutcome, CommentsError> {
    // Nobody signed in (any more) is the same as a changed account: reload the comments.
    let client = require_login(&state).map_err(|_| CommentsError::AccountChanged)?;
    let identity = state.it.comments_identity().ok_or(CommentsError::AccountChanged)?;
    let ticket = state.comments.lock().unwrap().begin_action(&identity, &comment_id, action)?;
    let sent = state.it.comment_action(client, ticket.token(), action.name()).await;
    // Under the identity it was sent as, whoever is active now.
    let accepted = sent.is_ok().then_some(ticket.resulting_vote);
    let after = state.comments.lock().unwrap().finish_action(&identity, &comment_id, accepted);
    if sent.as_ref().err().is_some_and(innertube::Error::is_not_found) {
        // The comment is gone: nothing may be sent for it again.
        state.comments.lock().unwrap().forget(&identity, &comment_id);
    }
    sent.map_err(|e| CommentsError::of_comment(&e, action.name()))?;
    Ok(CommentActionOutcome {
        vote: ticket.resulting_vote,
        actions: after.map(|(_, actions)| actions).unwrap_or_default(),
    })
}

// --- writing comments: replay the command the active account's read issued (see
// `innertube::WriteCommand`); the UI sends only the comment id and the text. ---------------

/// The text of a comment about to be sent: trimmed, and not empty.
fn comment_text(text: &str) -> Result<&str, CommentsError> {
    let text = text.trim();
    if text.is_empty() {
        Err(CommentsError::Failed)
    } else {
        Ok(text)
    }
}

/// Reply, edit or delete one comment. The answer is returned for a reply to be looked at.
async fn write_on_comment(
    state: &Arc<AppState>,
    comment_id: &str,
    write: CommentWrite,
    text: Option<&str>,
) -> Result<(serde_json::Value, String), CommentsError> {
    // Nobody signed in (any more) is the same as a changed account: reload the comments.
    let client = require_login(state).map_err(|_| CommentsError::AccountChanged)?;
    let identity = state.it.comments_identity().ok_or(CommentsError::AccountChanged)?;
    let ticket = state.comments.lock().unwrap().begin_write(&identity, comment_id, write)?;
    let replayable = write != CommentWrite::Reply;
    let sent = state.it.comment_write(client, ticket.command(), text, replayable).await;
    // Under the identity it was sent as. A delete that went through, and a 404, forget the comment.
    let gone = sent.as_ref().err().is_some_and(innertube::Error::is_not_found);
    state.comments.lock().unwrap().finish_write(
        &identity,
        comment_id,
        gone || (sent.is_ok() && write == CommentWrite::Delete),
    );
    let answer = sent.map_err(|e| CommentsError::of_comment(&e, ticket.command().log_kind()))?;
    Ok((answer, identity))
}

/// The comment a post or reply put on the page, if its answer carried it: remembered under the
/// identity that wrote it, so it can be acted on at once.
fn remember_written(
    state: &AppState,
    kind: &'static str,
    identity: String,
    answer: &serde_json::Value,
) -> Option<CommentThread> {
    let thread = innertube::parse_written_comment(answer);
    if let Some(thread) = &thread {
        state.comments.lock().unwrap().remember_thread(&Provenance::Account(identity), thread);
    }
    tracing::debug!(kind, found = thread.is_some(), "comment write: the comment in the answer");
    thread
}

/// Post a top-level comment on `video_id`, the track whose comments the UI shows. Refused, with
/// nothing sent, if the composer was read for another track. Returns the comment when the answer
/// carried it.
#[tauri::command]
pub async fn comment_create(
    state: St<'_>,
    video_id: String,
    text: String,
) -> Result<Option<CommentThread>, CommentsError> {
    let text = comment_text(&text)?;
    let client = require_login(&state).map_err(|_| CommentsError::AccountChanged)?;
    let identity = state.it.comments_identity().ok_or(CommentsError::AccountChanged)?;
    let ticket = state.comments.lock().unwrap().begin_create(&identity, &video_id)?;
    let sent = state.it.comment_write(client, ticket.command(), Some(text), false).await;
    state.comments.lock().unwrap().finish_create(&identity);
    let answer = sent.map_err(|e| CommentsError::of(&e))?;
    Ok(remember_written(&state, "create", identity, &answer))
}

/// Reply to a comment. Returns the reply when the answer carried it.
#[tauri::command]
pub async fn comment_reply(
    state: St<'_>,
    comment_id: String,
    text: String,
) -> Result<Option<Comment>, CommentsError> {
    let text = comment_text(&text)?;
    let (answer, identity) =
        write_on_comment(&state, &comment_id, CommentWrite::Reply, Some(text)).await?;
    Ok(remember_written(&state, "reply", identity, &answer).map(|t| t.comment))
}

/// Replace the text of one of the viewer's own comments.
#[tauri::command]
pub async fn comment_edit(
    state: St<'_>,
    comment_id: String,
    text: String,
) -> Result<(), CommentsError> {
    write_on_comment(&state, &comment_id, CommentWrite::Edit, Some(comment_text(&text)?)).await?;
    Ok(())
}

/// Delete one of the viewer's own comments.
#[tauri::command]
pub async fn comment_delete(state: St<'_>, comment_id: String) -> Result<(), CommentsError> {
    write_on_comment(&state, &comment_id, CommentWrite::Delete, None).await?;
    Ok(())
}

#[tauri::command]
pub async fn get_library(state: St<'_>) -> Result<Vec<BrowseItem>, String> {
    let client = metadata_client(&state)?;
    // Signed out there is no YouTube library to ask for (the browse would come back as a sign-in
    // shell), but On Repeat is built from this machine's play history and is still real.
    let mut items = if state.it.is_logged_in() {
        state.it.library_playlists(client).await.map_err(|e| e.to_string())?
    } else {
        Vec::new()
    };
    // On Repeat leads the library once there's anything in it. Hidden while empty rather than
    // shown as a dead tile on a fresh install.
    let songs = on_repeat_songs(&state);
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
            },
        );
    }
    // The playlists on this machine next, signed in or not: they belong to no account.
    let at = usize::from(items.first().is_some_and(|i| i.id == ON_REPEAT_ID));
    let local: Vec<BrowseItem> =
        state.db.local_playlists().iter().map(|p| local_playlist_card(&state, p)).collect();
    items.splice(at..at, local);
    // A card has nowhere to put two images, so a custom cover simply is the artwork here.
    for item in &mut items {
        if let Some(cover) = custom_cover(&state, &item.id) {
            item.thumbnail = Some(cover);
        }
    }
    Ok(items)
}

/// Empty rather than an error when signed out: the Library page merges the user's local saves into
/// these grids, so "nothing of yours on YouTube" is an answer, not a failure.
#[tauri::command]
pub async fn get_library_albums(state: St<'_>) -> Result<Vec<BrowseItem>, String> {
    if !state.it.is_logged_in() {
        return Ok(Vec::new());
    }
    let client = metadata_client(&state)?;
    state.it.library_albums(client).await.map_err(|e| e.to_string())
}

/// The user's own uploaded albums (Library ▸ Uploads ▸ Albums).
#[tauri::command]
pub async fn get_upload_albums(state: St<'_>) -> Result<Vec<BrowseItem>, String> {
    if !state.it.is_logged_in() {
        return Ok(Vec::new());
    }
    let client = metadata_client(&state)?;
    state.it.upload_albums(client).await.map_err(|e| e.to_string())
}

/// The account's YouTube Music play history, grouped by day. Empty when signed out, same as the
/// library grids: history lives on the account, and there is nothing to fail about not having one.
#[tauri::command]
pub async fn get_history(state: St<'_>) -> Result<Vec<HistoryGroup>, String> {
    if !state.it.is_logged_in() {
        return Ok(Vec::new());
    }
    let client = metadata_client(&state)?;
    state.it.history(client).await.map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn get_library_artists(state: St<'_>) -> Result<Vec<BrowseItem>, String> {
    if !state.it.is_logged_in() {
        return Ok(Vec::new());
    }
    let client = metadata_client(&state)?;
    state.it.library_artists(client).await.map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn get_library_subscriptions(state: St<'_>) -> Result<Vec<BrowseItem>, String> {
    if !state.it.is_logged_in() {
        return Ok(Vec::new());
    }
    let client = metadata_client(&state)?;
    state.it.library_subscriptions(client).await.map_err(|e| e.to_string())
}

/// A playlist or album page. `id` is the browseId (`VL…` / `MPRE…`); Liked Songs is `VLLM`, and
/// `LIMUSIC_ON_REPEAT` is the local auto-playlist rather than anything YouTube knows about.
///
/// `sort` asks YouTube for the tracks in a given order; `None` gets whatever order the account
/// already has the list in, which is what a fresh visit wants (it matches YouTube Music).
#[tauri::command]
pub async fn get_playlist(
    state: St<'_>,
    id: String,
    sort: Option<PlaylistSort>,
    desc: Option<bool>,
) -> Result<PlaylistPage, String> {
    if id == ON_REPEAT_ID {
        let items = on_repeat_songs(&state);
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
        });
    }
    if is_local_playlist(&id) {
        return local_playlist_page(&state, &id);
    }
    let client = metadata_client(&state)?;
    let sort = sort.map(|s| (s, desc.unwrap_or(false)));
    let mut page = state.it.playlist(client, &id, sort).await.map_err(|e| e.to_string())?;
    // Alongside YouTube's own thumbnail, not over it: the dialog offers to drop the custom one.
    page.cover = custom_cover(&state, &id);
    // YouTube's header only calls a playlist collaborative once someone has joined it, so one
    // opened from here reads closed until then. Read only: a private playlist can't take collaborators, so the
    // mark doesn't count there, and only the commands that change it ever write it.
    if !page.collaborative && page.privacy.as_deref() != Some("PRIVATE") {
        page.collaborative = state.db.get_setting(&collab_key(&id)).is_some();
    }
    Ok(page)
}

/// Store a sort order on a playlist, so YouTube Music and every other client show it the same way.
///
/// Only for a playlist whose `sortMenu.editable` said the options are writes. Everywhere else the
/// order is view-only and this would 400.
#[tauri::command]
pub async fn set_playlist_sort(
    state: St<'_>,
    playlist_id: String,
    sort: PlaylistSort,
) -> Result<(), String> {
    let client = editable_playlist(&state, &playlist_id)?;
    state.it.playlist_set_sort(client, &playlist_id, sort).await.map_err(|e| e.to_string())
}

/// videoId → how many times it was ever played. Feeds the "Your plays" track column and the
/// playlist page's "Most played" sort, which share it so the sort and the numbers beside it agree;
/// a track the map doesn't mention has never been played.
#[tauri::command]
pub fn play_counts(state: St<'_>) -> std::collections::HashMap<String, i64> {
    state.db.play_counts(0).into_iter().collect()
}

/// The stats page (#396): everything heard since `since` (unix secs, 0 for all time), up to `until`
/// or now. The page picks the window, because the calendar it is drawn against is the webview's.
/// The Recap passes `until`, since in January it looks back at a year that has ended, and asks for
/// more top songs (`top`, at most 100) to save as a playlist.
#[tauri::command]
pub fn listening_stats(
    state: St<'_>,
    since: i64,
    until: Option<i64>,
    top: Option<usize>,
) -> crate::stats::Stats {
    let now = until.map_or(now_secs(), |u| u.clamp(0, now_secs()));
    let since = since.clamp(0, now);
    let raw = state.db.listening(since, now);
    let all_time = !matches!(raw.first_at, Some(first) if since > first);
    let top = top.unwrap_or(crate::stats::TOP_SONGS).min(100);
    let mut stats = crate::stats::shape(raw, all_time, top);
    for t in &mut stats.top_songs {
        t.song = shed_queue_context(std::mem::take(&mut t.song));
    }
    if let Some(f) = &mut stats.first_song {
        f.song = shed_queue_context(std::mem::take(&mut f.song));
    }
    stats
}

/// The Recap's listening clock: the three songs played most in `[since, until)` at a local hour
/// from `from` up to `to` (round past midnight when `from` is the larger).
#[tauri::command]
pub fn recap_hour_songs(
    state: St<'_>,
    since: i64,
    until: i64,
    from: i64,
    to: i64,
) -> Vec<crate::stats::TopSong> {
    let rows = state.db.hour_songs(since, until.min(now_secs()), from, to);
    let mut songs = crate::stats::hour_songs(rows, 3);
    for t in &mut songs {
        t.song = shed_queue_context(std::mem::take(&mut t.song));
    }
    songs
}

/// The Recap's day-by-day grid for its song of the year: plays of `video_id` per local day in
/// `[since, until)`.
#[tauri::command]
pub fn recap_song_days(
    state: St<'_>,
    video_id: String,
    since: i64,
    until: i64,
) -> Vec<(String, i64)> {
    state.db.song_days(&video_id, since, until.min(now_secs()))
}

/// Home's Familiar Artists and the community shelf's seed (#497): the `limit` most played artists
/// of all time, on the stats page's counts.
#[tauri::command]
pub fn top_artists(state: St<'_>, limit: usize) -> Vec<crate::stats::TopArtist> {
    crate::stats::top_artists(state.db.listened_songs(0, now_secs()), limit)
}

/// "Clear listening history" on the stats page. On Repeat empties too: it is built from the same
/// plays.
#[tauri::command]
pub fn clear_listening_history(state: St<'_>) {
    state.db.clear_listens();
}

/// The On Repeat track list: most-played first, over the trailing window. Rows whose stored JSON
/// no longer parses (a `SongItem` shape change) are dropped rather than failing the whole page.
fn on_repeat_songs(state: &Arc<AppState>) -> Vec<SongItem> {
    let since = now_secs() - ON_REPEAT_WINDOW_SECS;
    state
        .db
        .top_plays(since, ON_REPEAT_LIMIT)
        .into_iter()
        .filter_map(|(json, _plays)| serde_json::from_str(&json).ok())
        .map(shed_queue_context)
        .collect()
}

/// A play record is the whole `SongItem` as it sat in the queue, so it carries that slot's queue
/// metadata: `queued`/`queued_by` when the track was "added to queue" (in a Listen Together session,
/// stamped with who added it), `autoplay` when radio appended it, `suggested` when dynamic shuffle
/// lined it up, `set_video_id` from whatever playlist it was played from. None of that describes the song, so On Repeat sheds it: otherwise
/// the row wears a session member's name forever, and playing On Repeat drops it into "Next in
/// queue" instead of the playlist. Strips on read so rows already stored this way are fixed too.
fn shed_queue_context(s: SongItem) -> SongItem {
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

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// `total` is the playlist's track count, passed by a walk that wants the whole list: it fetches
/// the pages after this one too, several at a time (`InnerTube::playlist_pages`, #536).
#[tauri::command]
pub async fn get_playlist_more(
    state: St<'_>,
    token: String,
    total: Option<usize>,
) -> Result<PlaylistContinuation, String> {
    let client = metadata_client(&state)?;
    match total {
        Some(total) => state.it.playlist_pages(client, &token, total).await,
        None => state.it.playlist_continuation(client, &token).await,
    }
    .map_err(|e| e.to_string())
}

/// A batch of suggestions for a playlist you own (#395). `token` is the page's `suggestions`, the
/// previous batch's `refresh`, or nothing (see `InnerTube::playlist_suggestions`).
#[tauri::command]
pub async fn get_playlist_suggestions(
    state: St<'_>,
    playlist_id: String,
    token: Option<String>,
) -> Result<PlaylistSuggestions, String> {
    let client = metadata_client(&state)?;
    state
        .it
        .playlist_suggestions(client, &playlist_id, token.as_deref())
        .await
        .map_err(|e| e.to_string())
}

/// An album page. `id` is the album browseId (`MPRE…`).
#[tauri::command]
pub async fn get_album(state: St<'_>, id: String) -> Result<AlbumPage, String> {
    // A local album is built from SQLite, so it opens the same page while offline (local.rs).
    if let Some(key) = id.strip_prefix(crate::local::ALBUM_PREFIX) {
        return Ok(crate::local::album_page(&state.db, key));
    }
    // A local artist rides this route too: same page shape, and none of the artist route's
    // YouTube furniture applies to files on disk (see `local::artist_page`).
    if let Some(name) = id.strip_prefix(crate::local::ARTIST_PREFIX) {
        return Ok(crate::local::artist_page(&state.db, name));
    }
    let client = metadata_client(&state)?;
    let mut page = state.it.album(client, &id).await.map_err(|e| e.to_string())?;
    // No header and no tracks: YouTube took the album down, which it does when it re-releases one
    // under a new id (#797). The old tracks still play and still link here.
    if page.title.is_none() && page.items.is_empty() {
        if let Some(moved) = relocate_album(&state, client, &id).await {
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
            let cards = state.it.search_cards(client, q.trim(), "albums").await.ok()?;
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
    use crate::import::norm;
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
    use crate::import::norm;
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

/// An artist page. `id` is the channel browseId (`UC…`).
#[tauri::command]
pub async fn get_artist(state: St<'_>, id: String) -> Result<ArtistPage, String> {
    let client = metadata_client(&state)?;
    state.it.artist(client, &id).await.map_err(|e| e.to_string())
}

/// The artist page's "Appears on" shelf (#456). `songs_id` is the page's `topSongsId`. Its own
/// call so the page paints without waiting on the second browse it costs.
#[tauri::command]
pub async fn get_artist_appears_on(
    state: St<'_>,
    id: String,
    songs_id: String,
) -> Result<Vec<BrowseItem>, String> {
    let client = metadata_client(&state)?;
    state.it.artist_appears_on(client, &id, &songs_id).await.map_err(|e| e.to_string())
}

/// Moods & Genres, the tiles the search page opens on.
#[tauri::command]
pub async fn get_moods(state: St<'_>) -> Result<Vec<MoodSection>, String> {
    let client = metadata_client(&state)?;
    state.it.moods(client).await.map_err(|e| e.to_string())
}

/// A cover for each Moods & Genres tile, which YouTube draws as a coloured button with no art: the
/// first playlist in that tile's category. Six categories at a time. A tile whose category fails
/// or comes back empty is left out, and the page draws it without art. The page keeps what comes
/// back, so this runs once per tile, not once per visit.
#[tauri::command]
pub async fn get_mood_art(
    state: St<'_>,
    params: Vec<String>,
) -> Result<std::collections::HashMap<String, String>, String> {
    use futures_util::StreamExt;
    let client = metadata_client(&state)?;
    let it = &state.it;
    Ok(futures_util::stream::iter(params)
        .map(|p| async move {
            let items = it.browse_grid(client, MOODS_CATEGORY_ID, Some(&p)).await.ok()?;
            Some((p, items.into_iter().find_map(|i| i.thumbnail)?))
        })
        .buffer_unordered(6)
        .filter_map(|art| async move { art })
        .collect()
        .await)
}

/// The browseId every Moods & Genres tile opens with its own `params`.
const MOODS_CATEGORY_ID: &str = "FEmusic_moods_and_genres_category";

/// A card grid reached from a carousel's "More" button (e.g. an artist's full albums list).
#[tauri::command]
pub async fn get_browse_grid(
    state: St<'_>,
    id: String,
    params: Option<String>,
) -> Result<Vec<BrowseItem>, String> {
    let client = metadata_client(&state)?;
    state.it.browse_grid(client, &id, params.as_deref()).await.map_err(|e| e.to_string())
}

/// Play a playlist/album: the given items become the queue (no radio). `start` is the clicked
/// track index; `None`/omitted means "just play it" (random opener when shuffle is on).
/// `source_id` (the page's playlist/album playlist id) makes autoplay continue with that
/// context's radio when the queue runs out. `source_name` (the page title) feeds the queue
/// panel's "Next from" header; `shuffle: true` (page Shuffle buttons) turns shuffle on for
/// this queue — pass the items in their real order, the backend shuffles. `continuation` is the
/// page's next-page token when it has one: pass the tracks that are loaded and the backend walks
/// the rest into the queue in the background, so playback starts on page 1. `dynamic` is the page
/// shuffle menu's pick: `true` starts dynamic shuffle (shuffle implied), `false` plain shuffle even
/// when a sticky dynamic shuffle would carry over; omitted leaves it to the sticky rule.
#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn play_playlist(
    state: St<'_>,
    items: Vec<SongItem>,
    start: Option<usize>,
    source_id: Option<String>,
    source_name: Option<String>,
    shuffle: Option<bool>,
    continuation: Option<String>,
    dynamic: Option<bool>,
) -> Result<(), String> {
    let state = state.inner().clone();
    state
        .play_tracks(
            items,
            start,
            source_id,
            source_name,
            shuffle.unwrap_or(false),
            continuation,
            dynamic,
        )
        .await;
    Ok(())
}

/// Start a radio seeded on a song, artist, album or playlist (context/08). `kind` is
/// `song` | `artist` | `album` | `playlist`; `id` is the videoId (song) or browseId/playlistId
/// (everything else) — the backend resolves it to a radio playlist. `name` titles the queue.
///
/// Starting a song radio on the track that's already playing keeps it playing and replaces only
/// what comes after it; every other case replaces the queue.
#[tauri::command]
pub async fn start_radio(
    state: St<'_>,
    kind: String,
    id: String,
    name: Option<String>,
    start: Option<f64>,
) -> Result<(), String> {
    let state = state.inner().clone();
    state.start_radio(&kind, &id, name, start).await
}

// --- write actions (context/01 ✎, context/15) ----------------------------------------------

fn require_login(state: &Arc<AppState>) -> Result<&innertube::YouTubeClient, String> {
    if !state.it.is_logged_in() {
        return Err("Sign in first to use this.".into());
    }
    metadata_client(state)
}

/// Like, dislike, or clear a track's rating. One command for all three: YouTube's states are
/// mutually exclusive, so a dislike un-likes in the same call and the UI never has to send two.
#[tauri::command]
pub async fn rate(state: St<'_>, video_id: String, rating: Rating) -> Result<(), String> {
    write_rating(&state, &video_id, rating).await
}

/// The rating write and what moves with it here: the Liked Music index and the queue's copies,
/// which the toggle-playlist hotkey reads to decide between like and unlike.
pub(crate) async fn write_rating(
    state: &Arc<AppState>,
    video_id: &str,
    rating: Rating,
) -> Result<(), String> {
    let client = require_login(state)?;
    // Before the write, not after: a `refresh_from_next` round trip already in flight was asked
    // before this rating existed, so its answer is stale from here on either way (issue #93).
    state.rate_epoch.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    state.it.rate(client, video_id, rating).await.map_err(|e| e.to_string())?;
    if rating == Rating::Like {
        state.db.add_playlist_track(LIKED_MUSIC_ID, video_id);
    } else {
        state.db.remove_playlist_track(LIKED_MUSIC_ID, video_id);
    }
    state.set_queue_rating(video_id, rating).await;
    Ok(())
}

/// Add a song to the library (Library ▸ Songs), or take it out. `token` comes from the row's own
/// menu (`SongItem.library`), which is the only handle YouTube gives on this: it is a feedback
/// action, not a rating, so it leaves Liked Music alone.
#[tauri::command]
pub async fn set_song_saved(state: St<'_>, token: String) -> Result<(), String> {
    let client = require_login(&state)?;
    state.it.feedback(client, &token).await.map_err(|e| e.to_string())
}

/// Save an album to the library, or remove it. `playlist_id` is the album's `OLAK5uy_…`
/// (`AlbumPage.playlistId`).
#[tauri::command]
pub async fn set_album_saved(
    state: St<'_>,
    playlist_id: String,
    saved: bool,
) -> Result<(), String> {
    let client = require_login(&state)?;
    state.it.like_playlist(client, &playlist_id, saved).await.map_err(|e| e.to_string())
}

/// Login, plus the guard every playlist edit needs. Two ids never reach `edit_playlist`: On Repeat
/// has no YouTube playlist behind it, and Liked Music is an auto-playlist YouTube edits through the
/// rating endpoint instead. Both answer 400 there.
pub(crate) fn editable_playlist<'a>(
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

/// Liked Music. It is indexed like the rest, because a search row is the one place YouTube tells
/// us nothing: `search` responses carry no `likeStatus` at all (live-checked 2026-08-28), so
/// membership of this list is the only way a result can draw its heart filled. Not shown in the
/// "saved in" chip, though: the thumbs-up already says it (the UI filters it out there).
pub(crate) const LIKED_MUSIC_ID: &str = "VLLM";
/// When the index was last crawled, as unix seconds. `_v2`: the key changed when Liked Music joined
/// the index, so an install with a fresh stamp re-crawled once instead of showing hearts empty for
/// another six hours.
pub(crate) const PLAYLIST_INDEX_STAMP: &str = "playlist_index_synced_at_v2";
/// The library playlists the last crawl found this account can't edit (saved from someone else),
/// as a JSON array of ids. The add-to-playlist picker leaves them out (#651).
pub(crate) const PLAYLIST_INDEX_READONLY: &str = "playlist_index_readonly";
/// What `add_to_playlist` rejects with when YouTube refuses the add because the playlist belongs
/// to someone else. A code, not a sentence: the UI words it in the user's language.
const NOT_EDITABLE: &str = "not_editable";
/// What the collaboration commands reject with, codes like [`NOT_EDITABLE`]: YouTube wouldn't
/// open the playlist; it wouldn't and the playlist is left unlisted (the trip back to private
/// failed too); the invite link no longer works.
const COLLAB_REFUSED: &str = "collab_refused";
const COLLAB_LEFT_UNLISTED: &str = "collab_left_unlisted";
const INVITE_INVALID: &str = "invite_invalid";
/// How long the membership index is trusted before a re-crawl. Adds and removes made in this app
/// patch it as they happen, so this window only ever covers edits made somewhere else.
const PLAYLIST_INDEX_TTL_SECS: i64 = 6 * 3600;
/// Continuation pages per playlist. YouTube hands back 100 tracks a page, so this covers 5000 of
/// them. ponytail: a hard stop, not paging state. A playlist past it marks its first 5000 tracks
/// and no more, which beats one pathological list turning a sync into hundreds of requests.
pub(crate) const PLAYLIST_INDEX_MAX_PAGES: usize = 50;

/// videoId → the ids of your playlists holding it, straight from SQLite with no network at all,
/// so a track list can draw the "saved" mark on its first paint. Empty until the first sync.
#[tauri::command]
pub fn playlist_index(state: St<'_>) -> std::collections::HashMap<String, Vec<String>> {
    state.db.playlist_memberships()
}

/// Rebuild that index by walking the playlists you own, then answer with it.
///
/// Nothing else knows playlist membership: the library browse gives cards, a playlist browse gives
/// one list's tracks, and InnerTube's per-video add-to-playlist dialog would be a request per row.
/// So the crawl is the price, and it is paid at most once every `PLAYLIST_INDEX_TTL_SECS`, on a
/// launch or a sign-in. Playlists you merely saved are skipped: they are someone else's, so "you
/// saved this song to it" would be a lie, and their long mixes would double the walk.
#[tauri::command]
pub async fn sync_playlist_index(
    state: St<'_>,
) -> Result<std::collections::HashMap<String, Vec<String>>, String> {
    if !state.it.is_logged_in() {
        // What is left is the playlists on this machine, which no account owns.
        state.db.clear_playlist_index();
        return Ok(state.db.playlist_memberships());
    }
    let fresh_until = state
        .db
        .get_setting(PLAYLIST_INDEX_STAMP)
        // A stamp from before the read-only list existed doesn't cover it: crawl once more.
        .filter(|_| state.db.get_setting(PLAYLIST_INDEX_READONLY).is_some())
        .and_then(|at| at.parse::<i64>().ok())
        .map(|at| at + PLAYLIST_INDEX_TTL_SECS);
    if fresh_until.is_some_and(|until| now_secs() < until) {
        return Ok(state.db.playlist_memberships());
    }
    let client = metadata_client(&state)?;
    let library = state.it.library_playlists(client).await.map_err(|e| e.to_string())?;
    // A degraded response that parses as an empty library would otherwise wipe every mark and
    // then call the wipe fresh for six hours. Nothing to index is nothing to trust: keep what is
    // stored and try again on the next launch.
    if library.is_empty() {
        return Ok(state.db.playlist_memberships());
    }
    let mut indexed: Vec<String> = Vec::new();
    let mut readonly: Vec<String> = Vec::new();
    for item in library {
        if item.id == ON_REPEAT_ID {
            continue;
        }
        // One playlist failing (a deleted id, a hiccup) must not abandon the rest of the crawl,
        // and must not drop what is already indexed for it either: leaving it out of `indexed`
        // would have `retain_playlists` forget the tracks we do know about.
        let Ok(page) = state.it.playlist(client, &item.id, None).await else {
            indexed.push(item.id);
            continue;
        };
        // A collaborative playlist you were invited to reads `owned: false` (YouTube drops the
        // editable header on it) but is one you add to and remove from, so the membership index
        // has to cover it too. One you only saved is collaborative as well, but not yours to add
        // to (#546): `contributor` tells them apart. Liked Music is exempt: YouTube sends it
        // without the editable header, so it reads `owned: false` even though it is yours.
        if item.id != LIKED_MUSIC_ID && !page.owned && !page.contributor {
            readonly.push(item.id);
            continue;
        }
        let mut video_ids: Vec<String> = page.items.into_iter().map(|song| song.video_id).collect();
        let mut token = page.continuation;
        for _ in 0..PLAYLIST_INDEX_MAX_PAGES {
            let Some(next) = token.take() else { break };
            let Ok(more) = state.it.playlist_continuation(client, &next).await else { break };
            video_ids.extend(more.items.into_iter().map(|song| song.video_id));
            token = more.continuation;
        }
        state.db.set_playlist_tracks(&item.id, &video_ids);
        indexed.push(item.id);
    }
    state.db.retain_playlists(&indexed);
    state.db.set_setting(
        PLAYLIST_INDEX_READONLY,
        &serde_json::to_string(&readonly).unwrap_or_default(),
    );
    state.db.set_setting(PLAYLIST_INDEX_STAMP, &now_secs().to_string());
    Ok(state.db.playlist_memberships())
}

/// The library playlists the last index crawl found this account can't edit. Empty until the first
/// crawl, and for a playlist saved since: that one is refused at the add instead.
#[tauri::command]
pub fn readonly_playlists(state: St<'_>) -> Vec<String> {
    state
        .db
        .get_setting(PLAYLIST_INDEX_READONLY)
        .and_then(|ids| serde_json::from_str(&ids).ok())
        .unwrap_or_default()
}

/// `false` means the playlist already had the track and YouTube added nothing — not an error, but
/// the UI must not draw an optimistic row for it (there is no real row to remove later).
/// With `allow_duplicates` set to `true`, `true` is returned for a duplicate that was added on purpose.
#[tauri::command]
pub async fn add_to_playlist(
    state: St<'_>,
    playlist_id: String,
    video_id: String,
    allow_duplicates: Option<bool>,
) -> Result<bool, String> {
    let client = editable_playlist(&state, &playlist_id)?;
    let added = state
        .it
        .playlist_add(client, &playlist_id, &video_id, allow_duplicates.unwrap_or(false))
        .await
        .map_err(|e| match e {
            innertube::Error::PlaylistNotEditable => NOT_EDITABLE.to_owned(),
            e => e.to_string(),
        })?;
    // Also on `false`: YouTube refusing a duplicate means the playlist holds the track, which is
    // exactly what the index should say. A stale index is how it got asked in the first place.
    state.db.add_playlist_track(&playlist_id, &video_id);
    Ok(added)
}

#[tauri::command]
pub async fn remove_from_playlist(
    state: St<'_>,
    playlist_id: String,
    video_id: String,
    set_video_id: String,
) -> Result<(), String> {
    if is_local_playlist(&playlist_id) {
        let row = set_video_id.parse().map_err(|_| GONE.to_string())?;
        return remove_local_rows(&state, &playlist_id, &[row]);
    }
    let client = editable_playlist(&state, &playlist_id)?;
    state
        .it
        .playlist_remove(client, &playlist_id, &video_id, &set_video_id)
        .await
        .map_err(|e| e.to_string())?;
    state.db.remove_playlist_track(&playlist_id, &video_id);
    Ok(())
}

/// Remove several tracks from one playlist in a single request (the bulk bar's Remove).
///
/// All or nothing: YouTube applies the whole action list or rejects it, so the UI can revert its
/// optimistic removal on an error without working out which rows made it.
#[tauri::command]
pub async fn remove_many_from_playlist(
    state: St<'_>,
    playlist_id: String,
    tracks: Vec<(String, String)>,
) -> Result<(), String> {
    if is_local_playlist(&playlist_id) {
        let rows = tracks
            .iter()
            .map(|(_, row)| row.parse().map_err(|_| GONE.to_string()))
            .collect::<Result<Vec<i64>, _>>()?;
        return remove_local_rows(&state, &playlist_id, &rows);
    }
    let client = editable_playlist(&state, &playlist_id)?;
    state
        .it
        .playlist_remove_many(client, &playlist_id, &tracks)
        .await
        .map_err(|e| e.to_string())?;
    for (video_id, _) in &tracks {
        state.db.remove_playlist_track(&playlist_id, video_id);
    }
    Ok(())
}

/// Move a track within a playlist. `before_set_video_id` None = move to the end;
/// local playlists use row ids, while YouTube ones use `setVideoId`.
#[tauri::command]
pub async fn move_in_playlist(
    state: St<'_>,
    playlist_id: String,
    set_video_id: String,
    before_set_video_id: Option<String>,
) -> Result<(), String> {
    if is_local_playlist(&playlist_id) {
        let row = set_video_id.parse().map_err(|_| GONE.to_string())?;
        let before = match before_set_video_id {
            Some(b) => Some(b.parse().map_err(|_| GONE.to_string())?),
            None => None,
        };
        let key = local_key(&playlist_id)?;
        return state
            .db
            .move_local_playlist_track(key, row, before, crate::db::now_secs())
            .map_err(db_err);
    }
    let client = editable_playlist(&state, &playlist_id)?;
    state
        .it
        .playlist_move(client, &playlist_id, &set_video_id, before_set_video_id.as_deref())
        .await
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// `local`: keep it on this machine instead of the account (issue #251), which is the only kind
/// there is while signed out. Answers the new playlist's id, a `LOCALPLAYLIST:` browseId for that.
#[tauri::command]
pub async fn create_playlist(
    state: St<'_>,
    title: String,
    local: Option<bool>,
) -> Result<String, String> {
    if local.unwrap_or(false) {
        let title = title.trim();
        if title.is_empty() {
            return Err("Give the playlist a name.".into());
        }
        let id = state.db.create_local_playlist(title, crate::db::now_secs()).map_err(db_err)?;
        return Ok(format!("{LOCAL_PLAYLIST_PREFIX}{id}"));
    }
    let client = require_login(&state)?;
    state.it.create_playlist(client, &title).await.map_err(|e| e.to_string())
}

/// Open a playlist you own to collaborators, or close it again. Opening answers a fresh invite
/// link; closing answers `None`.
///
/// `make_unlisted`: the playlist is private, which takes no collaborators, so it goes unlisted
/// first, and back to private if collaboration still doesn't open.
#[tauri::command]
pub async fn set_playlist_collaboration(
    state: St<'_>,
    playlist_id: String,
    enabled: bool,
    make_unlisted: Option<bool>,
) -> Result<Option<String>, String> {
    let client = editable_playlist(&state, &playlist_id)?;
    if !enabled {
        state
            .it
            .playlist_disable_collaboration(client, &playlist_id)
            .await
            .map_err(|e| e.to_string())?;
        state.db.delete_setting(&collab_key(&playlist_id));
        return Ok(None);
    }
    let unlisted = make_unlisted.unwrap_or(false);
    if unlisted {
        state
            .it
            .playlist_edit_details(client, &playlist_id, None, None, Some("UNLISTED"))
            .await
            .map_err(|e| e.to_string())?;
    }
    match state.it.playlist_enable_collaboration(client, &playlist_id, unlisted).await {
        Ok(link) => {
            state.db.set_setting(&collab_key(&playlist_id), "1");
            Ok(Some(link))
        }
        Err(e) => {
            if unlisted {
                let private = Some("PRIVATE");
                if let Err(err) =
                    state.it.playlist_edit_details(client, &playlist_id, None, None, private).await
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
#[tauri::command]
pub async fn playlist_invite_link(state: St<'_>, playlist_id: String) -> Result<String, String> {
    let client = editable_playlist(&state, &playlist_id)?;
    state.it.playlist_invite_link(client, &playlist_id).await.map_err(|e| match e {
        innertube::Error::CollaborationRefused => COLLAB_REFUSED.to_owned(),
        e => e.to_string(),
    })
}

/// Join a collaborative playlist with the `jct` token from its invite link. `false`: YouTube
/// refused it in the way it refuses a collaborator already in (see
/// `InnerTube::playlist_join_collaboration`), which the UI checks against the library.
#[tauri::command]
pub async fn join_playlist_collaboration(
    state: St<'_>,
    playlist_id: String,
    token: String,
) -> Result<bool, String> {
    let client = editable_playlist(&state, &playlist_id)?;
    let joined = match state.it.playlist_join_collaboration(client, &playlist_id, &token).await {
        Ok(joined) => joined,
        Err(innertube::Error::InviteInvalid) => return Err(INVITE_INVALID.to_owned()),
        Err(e) => return Err(e.to_string()),
    };
    if !joined {
        return Ok(false);
    }
    // Saved before as someone else's, the last crawl filed it as one the picker leaves out (#651).
    // It takes songs from this account now, so take it off that list rather than wait on a crawl.
    let bare = playlist_id.strip_prefix("VL").unwrap_or(&playlist_id);
    let readonly: Option<Vec<String>> = state
        .db
        .get_setting(PLAYLIST_INDEX_READONLY)
        .and_then(|raw| serde_json::from_str(&raw).ok());
    if let Some(mut readonly) = readonly {
        let before = readonly.len();
        readonly.retain(|id| id.strip_prefix("VL").unwrap_or(id) != bare);
        if readonly.len() != before {
            state.db.set_setting(
                PLAYLIST_INDEX_READONLY,
                &serde_json::to_string(&readonly).unwrap_or_default(),
            );
        }
    }
    Ok(true)
}

/// Edit a playlist you own, from the "Edit playlist" dialog: name, description, visibility.
///
/// Each field is `None` when the user left it alone, and only what changed is sent: an edit of
/// the name must not blank a description we failed to read back off the page. `privacy` is
/// YouTube's own word: `PUBLIC`, `UNLISTED` or `PRIVATE`.
#[tauri::command]
pub async fn edit_playlist_details(
    state: St<'_>,
    playlist_id: String,
    name: Option<String>,
    description: Option<String>,
    privacy: Option<String>,
) -> Result<(), String> {
    // Nobody else can see a playlist on this machine, so there is no visibility to set.
    if is_local_playlist(&playlist_id) {
        let name = name.as_deref().map(str::trim);
        if name == Some("") {
            return Err("Give the playlist a name.".into());
        }
        let key = local_key(&playlist_id)?;
        return state
            .db
            .edit_local_playlist(key, name, description.as_deref(), crate::db::now_secs())
            .map_err(db_err);
    }
    if privacy.as_deref().is_some_and(|p| !matches!(p, "PUBLIC" | "UNLISTED" | "PRIVATE")) {
        return Err(format!("Unknown playlist privacy {privacy:?}."));
    }
    let client = editable_playlist(&state, &playlist_id)?;
    state
        .it
        .playlist_edit_details(
            client,
            &playlist_id,
            name.as_deref(),
            description.as_deref(),
            privacy.as_deref(),
        )
        .await
        .map_err(|e| e.to_string())?;
    // A private playlist takes no collaborators.
    if privacy.as_deref() == Some("PRIVATE") {
        state.db.delete_setting(&collab_key(&playlist_id));
    }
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
#[tauri::command]
pub async fn set_playlist_cover(
    app: tauri::AppHandle,
    state: St<'_>,
    playlist_id: String,
    path: Option<String>,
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
    store_cover(&app, &state, &playlist_id, std::path::Path::new(&src))
}

/// Copy an image in as a playlist's artwork, answer the local copy, and send it on to YouTube
/// Music in the background. The picker's half of [`set_playlist_cover`], and how a Spotify import
/// carries the playlist's own cover over (#375).
pub(crate) fn store_cover(
    app: &tauri::AppHandle,
    state: &Arc<AppState>,
    playlist_id: &str,
    src: &std::path::Path,
) -> Result<CoverResult, String> {
    use tauri::Manager;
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
    let dir = crate::local::covers_dir(app).join("playlists");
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
    if let Some(old) = stored {
        let _ = std::fs::remove_file(old);
    }
    let dest = dest.to_string_lossy().to_string();
    // The covers directory is allowed recursively at startup, but the first cover on a fresh
    // install is written after that ran, so name this file explicitly too.
    let _ = app.asset_protocol_scope().allow_file(&dest);
    state.db.set_setting(&key, &dest);
    sync_cover(state, playlist_id, dest.clone());
    Ok(CoverResult { cover: Some(dest), thumbnail: None })
}

/// What the UI needs to draw after a cover changed: where the local copy is, and (on a removal)
/// the thumbnail YouTube rebuilt in its place.
#[derive(serde::Serialize)]
pub struct CoverResult {
    cover: Option<String>,
    thumbnail: Option<String>,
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
    tauri::async_runtime::spawn(async move {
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

fn cover_key(playlist_id: &str) -> String {
    // Browse ids arrive `VL`-prefixed and playlist ids don't; one playlist, one key either way.
    format!("playlist_cover:{}", playlist_id.strip_prefix("VL").unwrap_or(playlist_id))
}

/// Set while a playlist was opened to collaborators from here. See `get_playlist`.
fn collab_key(playlist_id: &str) -> String {
    format!("playlist_collab:{}", playlist_id.strip_prefix("VL").unwrap_or(playlist_id))
}

/// Set once a cover of ours has actually landed on the account, so a removal knows whether there
/// is anything up there to warn about failing to clear.
fn synced_key(playlist_id: &str) -> String {
    format!("{}:synced", cover_key(playlist_id))
}

/// The custom artwork stored for a playlist, if the file is still there. The user owns that
/// directory and can empty it, and a dead path renders as a broken image.
fn custom_cover(state: &Arc<AppState>, playlist_id: &str) -> Option<String> {
    let path = state.db.get_setting(&cover_key(playlist_id))?;
    std::path::Path::new(&path).is_file().then_some(path)
}

#[tauri::command]
pub async fn delete_playlist(state: St<'_>, playlist_id: String) -> Result<(), String> {
    if is_local_playlist(&playlist_id) {
        state.db.delete_local_playlist(local_key(&playlist_id)?).map_err(db_err)?;
        // Its artwork was a copy made for it, so it goes too.
        if let Some(cover) = state.db.get_setting(&cover_key(&playlist_id)) {
            let _ = std::fs::remove_file(cover);
            state.db.delete_setting(&cover_key(&playlist_id));
        }
        crate::import::forget_source(&state, &playlist_id);
        return Ok(());
    }
    let client = editable_playlist(&state, &playlist_id)?;
    state.it.delete_playlist(client, &playlist_id).await.map_err(|e| e.to_string())?;
    state.db.forget_playlist(&playlist_id);
    state.db.delete_setting(&collab_key(&playlist_id));
    crate::import::forget_source(&state, &playlist_id);
    Ok(())
}

// --- playlists on this machine (issue #251) --------------------------------------------------
// A `LOCALPLAYLIST:<n>` id reaches the same commands a YouTube playlist does (get, add, remove,
// edit, cover, delete), and each one answers it from SQLite before any of the YouTube path runs.
// That is what lets every playlist surface in the UI take both kinds without branching.

pub(crate) const GONE: &str = "This playlist is no longer on this device.";

/// `LOCALPLAYLIST:<n>` → n. An id with the prefix and no number is still not YouTube's, so it is
/// an error rather than a fall-through to a browse YouTube would 400.
pub(crate) fn local_key(id: &str) -> Result<i64, String> {
    id.strip_prefix(LOCAL_PLAYLIST_PREFIX).and_then(|n| n.parse().ok()).ok_or_else(|| GONE.into())
}

pub(crate) fn db_err(e: rusqlite::Error) -> String {
    match e {
        rusqlite::Error::QueryReturnedNoRows => GONE.into(),
        e => e.to_string(),
    }
}

/// The library card. The subtitle is English on purpose: Rust never learns the UI language, so
/// `api.ts` rewords it on the way in, the same as On Repeat's.
fn local_playlist_card(state: &Arc<AppState>, p: &crate::db::LocalPlaylist) -> BrowseItem {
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
    }
}

fn local_playlist_page(state: &Arc<AppState>, id: &str) -> Result<PlaylistPage, String> {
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
    })
}

/// What a track keeps once it is in a playlist: the song, none of the context it was added from
/// (`shed_queue_context`), and no snapshot of account state that would go stale behind it. The
/// rating is read live (the override map, the saved-in index), and Library ▸ Songs tokens are
/// minted per row for one account while these playlists belong to none.
pub(crate) fn playlist_row(s: SongItem) -> SongItem {
    SongItem { rating: None, library: None, ..shed_queue_context(s) }
}

fn remove_local_rows(state: &Arc<AppState>, playlist_id: &str, rows: &[i64]) -> Result<(), String> {
    let key = local_key(playlist_id)?;
    state.db.remove_local_playlist_tracks(key, rows, crate::db::now_secs()).map_err(db_err)
}

/// Just the playlists on this machine, as library cards. The UI re-reads these after every edit
/// (the count and the artwork follow the tracks), and falls back on them when the account's
/// library can't be fetched, since these need no network.
#[tauri::command]
pub async fn local_playlists(state: St<'_>) -> Result<Vec<BrowseItem>, String> {
    Ok(state.db.local_playlists().iter().map(|p| local_playlist_card(&state, p)).collect())
}

/// Add tracks to a playlist on this machine, answering per track whether it went in (`false`: it
/// was there already, refused the way YouTube refuses one). Whole `SongItem`s rather than the
/// videoIds `add_to_playlist` takes, because nothing will ever fill in a title or artwork later:
/// there is no YouTube playlist to re-read. Files on disk are welcome, unlike in a YouTube one.
#[tauri::command]
pub async fn add_to_local_playlist(
    state: St<'_>,
    playlist_id: String,
    items: Vec<SongItem>,
) -> Result<Vec<bool>, String> {
    let key = local_key(&playlist_id)?;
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

#[tauri::command]
pub async fn subscribe(state: St<'_>, channel_id: String, subscribed: bool) -> Result<(), String> {
    let client = require_login(&state)?;
    state.it.subscribe(client, &channel_id, subscribed).await.map_err(|e| e.to_string())
}

// --- blocked artists (blocked.rs, plan 046) ----------------------------------------------------

/// The blocked-artist list, for the settings pane.
#[tauri::command]
pub async fn get_blocked_artists(state: St<'_>) -> Result<Vec<BlockedArtist>, String> {
    Ok(crate::blocked::list(&state.db))
}

/// Block an artist: persist, re-arm the fetch filter, and drop them out of the live queue. Returns
/// the new list. `id` is the channel browseId when the caller has one (a track row often does not).
#[tauri::command]
pub async fn block_artist(
    state: St<'_>,
    id: Option<String>,
    name: String,
) -> Result<Vec<BlockedArtist>, String> {
    let name = name.trim().to_string();
    if name.is_empty() {
        return Err("an artist needs a name to be blocked".into());
    }
    let state = state.inner().clone();
    let list =
        crate::blocked::block(&state.db, BlockedArtist { id: id.filter(|i| !i.is_empty()), name });
    let predicate = crate::blocked::block_list(&state.db);
    state.it.set_blocked(predicate.clone());
    // The fetch filter only covers what is fetched from here on, so the queue already on screen
    // has to be cleaned out separately or the block reads as having done nothing.
    state.purge_blocked(&predicate).await;
    Ok(list)
}

#[tauri::command]
pub async fn unblock_artist(state: St<'_>, key: String) -> Result<Vec<BlockedArtist>, String> {
    let list = crate::blocked::unblock(&state.db, &key);
    state.it.set_blocked(crate::blocked::block_list(&state.db));
    Ok(list)
}

// --- Spotify import (spotify.rs, import.rs, #375) ----------------------------------------------
//
// Errors from these are short codes (`private`, `busy`, `rate_limited`, ...) that the UI words in
// the user's language; anything else is a network error passed through as text.

/// Read a pasted Spotify link, or a file picked from disk (the data export zip, one of its JSON
/// files, or a CSV). Answers what it holds; the tracks stay here until `import_start`.
#[tauri::command]
pub async fn import_read(
    link: Option<String>,
    path: Option<String>,
) -> Result<crate::import::Preview, String> {
    if let Some(link) = link {
        return crate::import::read_link(&link).await;
    }
    let path = path.ok_or("nothing_read")?;
    let bytes = std::fs::read(&path).map_err(|e| e.to_string())?;
    crate::import::read_file(&bytes, &path)
}

/// A file dropped on the window. A webview drop has the bytes but no path, so they come over as
/// the raw request body, with the name in `x-file-name` (percent-encoded: headers are ASCII).
#[tauri::command]
pub async fn import_read_file(
    request: tauri::ipc::Request<'_>,
) -> Result<crate::import::Preview, String> {
    let tauri::ipc::InvokeBody::Raw(bytes) = request.body() else {
        return Err("unreadable".into());
    };
    let name = request
        .headers()
        .get("x-file-name")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| urlencoding::decode(v).ok())
        .map(|v| v.into_owned())
        .unwrap_or_default();
    crate::import::read_file(bytes, &name)
}

/// Start matching the lists picked out of the last read (their indices in its preview).
#[tauri::command]
pub async fn import_start(
    state: St<'_>,
    lists: Vec<usize>,
) -> Result<crate::import::Snapshot, String> {
    crate::import::start(&state, lists)
}

#[tauri::command]
pub async fn import_status() -> Result<Option<crate::import::Snapshot>, String> {
    Ok(crate::import::status())
}

/// The rows of one tier, for the review step.
#[tauri::command]
pub async fn import_rows(
    tier: crate::import::Tier,
) -> Result<Vec<crate::import::ReviewRow>, String> {
    Ok(crate::import::rows(tier))
}

/// The user's pick for one row; `None` leaves the track out.
#[tauri::command]
pub async fn import_pick(
    state: St<'_>,
    key: String,
    song: Option<SongItem>,
) -> Result<crate::import::Snapshot, String> {
    crate::import::pick(&state, &key, song)
}

#[tauri::command]
pub async fn import_create(
    state: St<'_>,
    options: crate::import::CreateOptions,
) -> Result<(), String> {
    crate::import::create(&state, options)
}

/// Stop a running import, or put away a finished one.
#[tauri::command]
pub async fn import_cancel(state: St<'_>) -> Result<(), String> {
    crate::import::cancel(&state);
    Ok(())
}

/// The Spotify link a playlist was imported from, when it was imported from one, and whether it
/// updates by itself.
#[tauri::command]
pub async fn import_source(
    state: St<'_>,
    playlist_id: String,
) -> Result<Option<crate::import::SourceInfo>, String> {
    Ok(crate::import::source_info(&state, &playlist_id))
}

/// Keep a playlist imported from a link up to date with Spotify on its own, or stop.
#[tauri::command]
pub async fn import_set_auto(state: St<'_>, playlist_id: String, on: bool) -> Result<(), String> {
    crate::import::set_auto(&state, &playlist_id, on)
}

/// "Update from Spotify": re-read the playlist's link and apply what changed.
#[tauri::command]
pub async fn import_update(
    state: St<'_>,
    playlist_id: String,
) -> Result<crate::import::Snapshot, String> {
    crate::import::update(&state, playlist_id).await
}

/// What a Spotify track, album or artist link is on YouTube Music.
#[tauri::command]
pub async fn import_resolve(
    state: St<'_>,
    link: String,
) -> Result<crate::import::Resolved, String> {
    crate::import::resolve(&state, &link).await
}

// --- local music (local.rs) ------------------------------------------------------------------

/// Rescan the watched folders and return the library. The scan is the deletion check too: its
/// `removed` list is every id that was on screen but is gone from disk, so the UI can drop those
/// tiles without waiting for anyone to click a dead one.
#[tauri::command]
pub async fn get_local_library(state: St<'_>) -> Result<crate::local::LocalLibrary, String> {
    scan_local(&state).await
}

#[tauri::command]
pub async fn add_local_folder(
    state: St<'_>,
    path: String,
) -> Result<crate::local::LocalLibrary, String> {
    crate::local::add_folder(&state.db, path);
    scan_local(&state).await
}

/// Stop watching a folder. Its tracks disappear from the library on the rescan that follows (they
/// come back untouched if the folder is added again — nothing on disk is modified).
#[tauri::command]
pub async fn remove_local_folder(
    state: St<'_>,
    path: String,
) -> Result<crate::local::LocalLibrary, String> {
    crate::local::remove_folder(&state.db, &path);
    scan_local(&state).await
}

/// Disk IO + tag parsing off the async runtime's worker threads.
async fn scan_local(state: &Arc<AppState>) -> Result<crate::local::LocalLibrary, String> {
    let app = state.app.clone();
    let state = state.clone();
    let covers = crate::local::covers_dir(&state.app);
    let lib = tauri::async_runtime::spawn_blocking(move || crate::local::scan(&state.db, &covers))
        .await
        .map_err(|e| e.to_string())?;
    // Artwork reaches the page over the asset protocol, which starts out allowing nothing.
    crate::local::allow_covers(&app, &lib.songs);
    Ok(lib)
}

// --- Device link (crate::devicelink) -------------------------------------------------------

#[tauri::command]
pub async fn link_state(state: St<'_>) -> Result<serde_json::Value, String> {
    Ok(state.link.snapshot())
}

/// "Link a phone" / "New code": make the link if there is none and ask the server for a code.
#[tauri::command]
pub async fn link_start_pairing(state: St<'_>) -> Result<(), String> {
    state.link.start_pairing();
    Ok(())
}

#[tauri::command]
pub async fn link_cancel_pairing(state: St<'_>) -> Result<(), String> {
    state.link.cancel_pairing();
    Ok(())
}

#[tauri::command]
pub async fn link_unlink(state: St<'_>, device_id: String) -> Result<(), String> {
    state.link.unlink(&device_id);
    Ok(())
}

#[tauri::command]
pub async fn link_forget(state: St<'_>) -> Result<(), String> {
    state.link.forget();
    Ok(())
}

#[tauri::command]
pub async fn link_continue_here(state: St<'_>) -> Result<(), String> {
    state.inner().clone().link_continue_here().await;
    Ok(())
}

/// The device picker: play on a linked device, or on this desktop when `device_id` is empty.
#[tauri::command]
pub async fn link_play_on(state: St<'_>, device_id: String) -> Result<(), String> {
    state.inner().clone().link_play_on(device_id).await;
    Ok(())
}

// --- Listen Together (context/19) ----------------------------------------------------------

/// Current client-side LT state (status, role, room, participants, pending joins, suggestions).
#[tauri::command]
pub async fn lt_get_state(state: St<'_>) -> Result<serde_json::Value, String> {
    Ok(state.lt.snapshot().await)
}

/// Set + persist the sync server URL (e.g. the Tailscale Funnel `wss://…` address).
#[tauri::command]
pub async fn lt_set_server_url(state: St<'_>, url: String) -> Result<(), String> {
    let url = url.trim().to_string();
    state.db.set_setting("lt_server_url", &url);
    state.lt.set_server_url(url).await;
    Ok(())
}

/// Host: let people in without asking. Persisted, so it holds for every room this user hosts.
#[tauri::command]
pub async fn lt_set_auto_admit(state: St<'_>, on: bool) -> Result<(), String> {
    state.db.set_setting("lt_auto_admit", if on { "1" } else { "0" });
    state.lt.set_auto_admit(on).await;
    Ok(())
}

/// Host: let guests play, pause, skip, seek and edit the queue (#603). Persisted like auto-admit.
#[tauri::command]
pub async fn lt_set_allow_guests(state: St<'_>, on: bool) -> Result<(), String> {
    state.db.set_setting("lt_guest_control", if on { "1" } else { "0" });
    state.lt.set_allow_guests(on).await;
    Ok(())
}

#[tauri::command]
pub async fn lt_create_room(state: St<'_>, username: String) -> Result<(), String> {
    state.lt.create_room(username).await;
    Ok(())
}

#[tauri::command]
pub async fn lt_join_room(state: St<'_>, code: String, username: String) -> Result<(), String> {
    state.lt.join_room(code, username).await;
    Ok(())
}

#[tauri::command]
pub async fn lt_leave(state: St<'_>) -> Result<(), String> {
    state.lt.leave().await;
    Ok(())
}

#[tauri::command]
pub async fn lt_approve_join(state: St<'_>, user_id: String) -> Result<(), String> {
    state.lt.approve_join(user_id).await;
    Ok(())
}

#[tauri::command]
pub async fn lt_reject_join(state: St<'_>, user_id: String) -> Result<(), String> {
    state.lt.reject_join(user_id).await;
    Ok(())
}

#[tauri::command]
pub async fn lt_kick(state: St<'_>, user_id: String) -> Result<(), String> {
    state.lt.kick(user_id).await;
    Ok(())
}

#[tauri::command]
pub async fn lt_transfer_host(state: St<'_>, user_id: String) -> Result<(), String> {
    state.lt.transfer_host(user_id).await;
    Ok(())
}

/// Guest: send a track to the session queue (auto-approved by the host client, which stamps
/// who added it).
#[tauri::command]
pub async fn lt_suggest(state: St<'_>, item: SongItem) -> Result<(), String> {
    state.lt.suggest(crate::state::song_to_track(&item)).await;
    Ok(())
}

/// Host: approve a suggestion — add it to the real queue and notify the suggester. (Unused since
/// guest adds auto-approve, kept for a future "require approval" setting.)
#[tauri::command]
pub async fn lt_approve_suggestion(state: St<'_>, id: String) -> Result<(), String> {
    if let Some(track) = state.lt.approve_suggestion(id).await {
        state.inner().clone().lt_enqueue_track(track).await;
    }
    Ok(())
}

#[tauri::command]
pub async fn lt_reject_suggestion(state: St<'_>, id: String) -> Result<(), String> {
    state.lt.reject_suggestion(id).await;
    Ok(())
}

/// Guest: force a re-sync with the room (drift correction).
#[tauri::command]
pub async fn lt_request_sync(state: St<'_>) -> Result<(), String> {
    state.lt.request_sync().await;
    Ok(())
}

// --- lyrics ---------------------------------------------------------------------------------

/// Lyrics for a track (cached). The UI passes the metadata it already has from `now-playing`;
/// `duration` is mpv's length in seconds. `None` = no lyrics found anywhere. `source` asks one
/// provider alone, uncached: the source picker's preview.
#[tauri::command]
#[allow(clippy::too_many_arguments)] // the UI's call, flat: `LyricsTrack` + source
pub async fn get_lyrics(
    state: St<'_>,
    video_id: String,
    title: String,
    artists: String,
    album: Option<String>,
    duration: Option<f64>,
    searched: Option<bool>,
    source: Option<String>,
) -> Result<Option<crate::lyrics::Lyrics>, String> {
    let searched = searched.unwrap_or(false);
    let req = crate::lyrics::LyricsRequest { video_id, title, artists, album, duration, searched };
    crate::lyrics::get_lyrics(state.inner(), req, source).await
}

/// Keep one provider's lyrics for this song (`source`), or hand it back to the provider order
/// (`None`). Returns what the song shows now.
#[tauri::command]
#[allow(clippy::too_many_arguments)] // the UI's call, flat: `LyricsTrack` + source
pub async fn choose_lyrics_source(
    state: St<'_>,
    video_id: String,
    title: String,
    artists: String,
    album: Option<String>,
    duration: Option<f64>,
    searched: Option<bool>,
    source: Option<String>,
) -> Result<Option<crate::lyrics::Lyrics>, String> {
    let searched = searched.unwrap_or(false);
    let req = crate::lyrics::LyricsRequest { video_id, title, artists, album, duration, searched };
    Ok(crate::lyrics::choose_source(state.inner(), req, source).await)
}

#[tauri::command]
pub async fn set_lyrics_offset(
    state: St<'_>,
    video_id: String,
    offset_ms: i64,
) -> Result<(), String> {
    crate::lyrics::set_offset(state.inner(), &video_id, offset_ms).await;
    Ok(())
}

/// Every lyrics provider in the user's order, for Settings and the source picker.
#[tauri::command]
pub fn lyrics_providers(state: St<'_>) -> Vec<crate::lyrics::ProviderInfo> {
    crate::lyrics::providers(state.inner())
}

/// Where the lyric editor starts for a song: the lyrics the app has for it, as the provider sent
/// them (no romanization filled in, since what the editor holds is what gets submitted).
#[tauri::command]
pub async fn lyrics_editor_start(
    state: St<'_>,
    video_id: String,
    title: String,
    artists: String,
    album: Option<String>,
    duration: Option<f64>,
) -> Result<crate::lyrics::EditorStart, String> {
    let req =
        crate::lyrics::LyricsRequest { video_id, title, artists, album, duration, searched: false };
    Ok(crate::lyrics::editor_start(state.inner(), req).await)
}

/// One provider's lyrics for the lyric editor to start from, as it sent them. Rejects when the
/// provider couldn't be reached.
#[tauri::command]
pub async fn lyrics_editor_source(
    state: St<'_>,
    video_id: String,
    title: String,
    artists: String,
    album: Option<String>,
    duration: Option<f64>,
    source: String,
) -> Result<Option<crate::lyrics::Lyrics>, String> {
    let req =
        crate::lyrics::LyricsRequest { video_id, title, artists, album, duration, searched: false };
    crate::lyrics::editor_source(state.inner(), req, &source).await
}

/// The lyric editor's romanization hint (#676): each word's reading, per line as the editor split
/// it, `None` where a word needs none. Shown under the word, never submitted.
#[tauri::command]
pub async fn lyrics_word_readings(lines: Vec<Vec<String>>) -> Vec<Vec<Option<String>>> {
    crate::romanize::word_readings(&lines)
}

/// The lyric editor's preview through `romanize::fill`, as the player shows every lyric.
#[tauri::command]
pub fn lyrics_romanize(mut lyrics: crate::lyrics::Lyrics) -> crate::lyrics::Lyrics {
    crate::romanize::fill(&mut lyrics);
    lyrics
}

/// What Limusic Lyrics offers: `anonymous` gates contributing, `providers` are the identities that
/// can be linked.
#[tauri::command]
pub async fn limusic_providers() -> crate::limusic::Providers {
    crate::limusic::providers().await
}

/// The stored session: `{signed_in, handle, anonymous}`. Doesn't ask the service.
#[tauri::command]
pub fn limusic_status(state: St<'_>) -> serde_json::Value {
    crate::limusic::status(state.inner())
}

/// Opens the browser for `provider` and returns the code to compare with its confirm page. The
/// outcome arrives as the `limusic-account` event.
#[tauri::command]
pub async fn limusic_sign_in(state: St<'_>, provider: String) -> Result<String, String> {
    crate::limusic::sign_in(state.inner().clone(), provider).await
}

#[tauri::command]
pub fn limusic_cancel() {
    crate::limusic::cancel();
}

#[tauri::command]
pub fn limusic_sign_out(state: St<'_>) {
    crate::limusic::sign_out(state.inner());
}

/// The signed-in account, fresh from the service. `None` when signed out.
#[tauri::command]
pub async fn limusic_me(state: St<'_>) -> Result<Option<crate::limusic::Account>, String> {
    crate::limusic::me(state.inner()).await
}

/// Rejects with the service's code: `taken`, `invalid`, `rate_limited`, `unauthorized`, ...
#[tauri::command]
pub async fn limusic_rename(
    state: St<'_>,
    handle: String,
) -> Result<crate::limusic::Account, String> {
    crate::limusic::rename(state.inner(), handle).await
}

/// The song's live revision on the service now (`None`: no live lyric), for keeping a draft on top
/// of a newer version.
#[tauri::command]
pub async fn limusic_live_revision(state: St<'_>, video_id: String) -> Result<Option<i64>, String> {
    crate::limusic::live_revision(&crate::lyrics::filed_id(&state, &video_id)).await
}

/// The votes on the lyric Limusic has live for the song, this account's own, and whether the lyric
/// is its own work. `None` when there is no live lyric.
#[tauri::command]
pub async fn limusic_lyric_state(
    state: St<'_>,
    video_id: String,
) -> Result<Option<crate::limusic::LyricState>, String> {
    let video_id = crate::lyrics::filed_id(&state, &video_id);
    crate::limusic::lyric_state(state.inner(), &video_id).await
}

/// Vote on the live lyric: 1, -1, or 0 to take it back. The first one makes an anonymous account.
#[tauri::command]
pub async fn limusic_vote(
    state: St<'_>,
    video_id: String,
    value: i64,
) -> Result<crate::limusic::Votes, String> {
    let video_id = crate::lyrics::filed_id(&state, &video_id);
    crate::limusic::vote(state.inner(), &video_id, value).await
}

/// Report the live lyric: `wrong_song`, `timing`, `text` or `abuse`, with an optional note.
#[tauri::command]
pub async fn limusic_report(
    state: St<'_>,
    video_id: String,
    reason: String,
    note: Option<String>,
) -> Result<(), String> {
    let video_id = crate::lyrics::filed_id(&state, &video_id);
    crate::limusic::report(state.inner(), &video_id, &reason, note).await
}

/// A page of the review queue (reviewers only), oldest first.
#[tauri::command]
pub async fn limusic_review_queue(
    state: St<'_>,
    after: Option<i64>,
) -> Result<crate::limusic::Queue, String> {
    crate::limusic::review_queue(state.inner(), after).await
}

/// Mark the revision this reviewer has open (`None` lets go). `Some` is another reviewer who has it.
#[tauri::command]
pub async fn limusic_review_claim(
    state: St<'_>,
    revision: Option<i64>,
) -> Result<Option<crate::limusic::Claim>, String> {
    crate::limusic::review_claim(state.inner(), revision).await
}

/// One revision with its lines, for a reviewer or its author (the editor reopens a rejected one).
#[tauri::command]
pub async fn limusic_review_revision(
    state: St<'_>,
    revision: i64,
) -> Result<crate::limusic::Revision, String> {
    crate::limusic::review_revision(state.inner(), revision).await
}

/// The song's live community lyric, for comparing an edit with what it replaces. Asks the
/// service only, never a lyrics provider.
#[tauri::command]
pub async fn limusic_live_lyrics(video_id: String) -> Option<crate::lyrics::Lyrics> {
    crate::limusic::live_lyrics(&video_id).await
}

/// `verdict` is `approve` or `reject`. Resolves with the service's status for the revision.
/// `lines` with an approval is the reviewer's fix (Fix before approving), and `singers` its names.
#[tauri::command]
pub async fn limusic_review(
    state: St<'_>,
    revision: i64,
    video_id: String,
    verdict: String,
    reason: Option<String>,
    lines: Option<Vec<crate::lyrics::LyricLine>>,
    singers: Option<std::collections::BTreeMap<String, String>>,
) -> Result<String, String> {
    let s = state.inner();
    crate::limusic::review_verdict(s, revision, &video_id, &verdict, reason, lines, singers).await
}

/// Why a reviewer rejected my latest version of the song, for the editor. `None` when there is
/// nothing to say.
#[tauri::command]
pub async fn limusic_my_rejection(
    state: St<'_>,
    video_id: String,
) -> Result<Option<crate::limusic::Rejection>, String> {
    let video_id = crate::lyrics::filed_id(&state, &video_id);
    Ok(crate::limusic::my_rejection(state.inner(), &video_id).await)
}

/// Reviewers' notes on my lyrics, newest first.
#[tauri::command]
pub async fn limusic_notes(state: St<'_>) -> Result<Vec<crate::limusic::Note>, String> {
    crate::limusic::notes(state.inner()).await
}

/// The notes up to `last` are read.
#[tauri::command]
pub async fn limusic_notes_seen(state: St<'_>, last: i64) -> Result<(), String> {
    crate::limusic::notes_seen(state.inner(), last).await
}

/// The lyrics team (admins and leads): staff and contributors, or the handles holding `q`.
#[tauri::command]
pub async fn limusic_admin_accounts(
    state: St<'_>,
    q: String,
) -> Result<Vec<crate::limusic::Member>, String> {
    crate::limusic::admin_accounts(state.inner(), &q).await
}

/// Set a role, ban or unban (admins; a lead only moves people between user and reviewer).
#[tauri::command]
pub async fn limusic_admin_update(
    state: St<'_>,
    handle: String,
    role: Option<String>,
    banned: Option<bool>,
) -> Result<crate::limusic::Member, String> {
    crate::limusic::admin_update(state.inner(), &handle, role, banned).await
}

/// Put an earlier revision back, or `null` for no lyric. Resolves with the live revision.
#[tauri::command]
pub async fn limusic_revert(
    state: St<'_>,
    video_id: String,
    to_revision: Option<i64>,
    reason: Option<String>,
) -> Result<Option<i64>, String> {
    crate::limusic::revert(state.inner(), &video_id, to_revision, reason).await
}

#[tauri::command]
pub async fn limusic_submit(
    state: St<'_>,
    submission: crate::limusic::Submission,
) -> Result<crate::limusic::Submitted, String> {
    Ok(crate::limusic::submit(state.inner(), submission).await)
}

/// A pasted or imported lyric file (TTML, eLRC, LRC, the JSON shapes) as lines. Empty for plain
/// text, which the editor splits into lines itself.
#[tauri::command]
pub async fn lyrics_parse(text: String) -> Result<Vec<crate::lyrics::LyricLine>, String> {
    crate::lyrics::parse_file(&text)
}

/// Word-synced lines as an Enhanced LRC file, wherever the user picks in a save dialog. `false`
/// when the dialog was cancelled and nothing was written. The lyrics footer offers it on the
/// user's own Limusic lyric only (`LyricsFileButton.svelte`).
#[tauri::command]
pub async fn save_synced_lyrics(
    app: tauri::AppHandle,
    window: tauri::Window,
    title: String,
    artists: String,
    lines: Vec<crate::lyrics::LyricLine>,
) -> Result<bool, String> {
    use tauri_plugin_dialog::DialogExt;

    let text = crate::lyrics::to_elrc(&lines);
    // On the window, as the plugin's own `save()` does: on Windows a dialog with no owner can
    // open behind the app.
    let dialog = app
        .dialog()
        .file()
        .set_parent(&window)
        .add_filter("Enhanced LRC", &["lrc"])
        .set_file_name(crate::lyrics::lrc_file_name(&title, &artists));
    let Some(file) = dialog.blocking_save_file() else { return Ok(false) };
    let path = file.into_path().map_err(|e| e.to_string())?;
    std::fs::write(path, text).map_err(|e| e.to_string())?;
    Ok(true)
}

// --- Backup and restore (backup.rs) ----------------------------------------------------------

/// Write the sections the person ticked to the file they pick. `web` is the webview's own
/// preferences, which only the SPA can read, and `filter` its name for the dialog, which is the
/// SPA's to translate.
#[tauri::command]
pub async fn backup_export(
    app: tauri::AppHandle,
    window: tauri::Window,
    state: St<'_>,
    kinds: Vec<String>,
    web: String,
    name: String,
    filter: String,
) -> Result<bool, String> {
    use tauri_plugin_dialog::DialogExt;

    let web: std::collections::BTreeMap<String, String> =
        serde_json::from_str(&web).map_err(|_| "unreadable".to_owned())?;
    let backup = crate::backup::export(&state.db, &kinds, web)?;
    let text = serde_json::to_string_pretty(&backup).map_err(|e| e.to_string())?;
    // On the window, like `save_synced_lyrics`: on Windows a dialog with no owner opens behind.
    let dialog =
        app.dialog().file().set_parent(&window).add_filter(&filter, &["json"]).set_file_name(&name);
    let Some(file) = dialog.blocking_save_file() else {
        return Ok(false);
    };
    let path = file.into_path().map_err(|e| e.to_string())?;
    std::fs::write(path, text).map_err(|e| e.to_string())?;
    Ok(true)
}

/// What the export picker offers: every section with the count it would carry right now.
#[tauri::command]
pub async fn backup_live(state: St<'_>, web: String) -> Result<crate::backup::Manifest, String> {
    let web: std::collections::BTreeMap<String, String> =
        serde_json::from_str(&web).map_err(|_| "unreadable".to_owned())?;
    crate::backup::manifest(&state.db, web)
}

/// What a chosen file holds, and nothing else: no write happens until `backup_restore`.
#[tauri::command]
pub async fn backup_manifest(path: String) -> Result<crate::backup::Manifest, String> {
    let text = std::fs::read_to_string(&path).map_err(|_| "unreadable".to_owned())?;
    crate::backup::read_manifest(&text)
}

/// Put the ticked sections back, and answer the webview preferences to write when Settings was one
/// of them. Most of what a restore lands is read once, at startup: the cookie and identity, the
/// scrobbler's key, the Discord card, the scrobble rules, the Shortcuts, autostart, the Listen
/// Together options and the proxy. The dialog starts Limusic again afterwards, so all of them read
/// the restored rows instead of this session trying to re-read each one in place.
#[tauri::command]
pub async fn backup_restore(
    state: St<'_>,
    path: String,
    kinds: Vec<String>,
) -> Result<crate::backup::Restored, String> {
    let text = std::fs::read_to_string(&path).map_err(|_| "unreadable".to_owned())?;
    let backup = crate::backup::parse(&text)?;
    crate::backup::restore(&state.db, &backup, &kinds)
}

/// The Recap's share card: a PNG the page drew, sent as the raw request body. Only a PNG: this
/// writes wherever the user points the dialog, so it never writes anything else.
fn recap_png(request: &tauri::ipc::Request<'_>) -> Result<Vec<u8>, String> {
    match request.body() {
        tauri::ipc::InvokeBody::Raw(bytes) if bytes.starts_with(b"\x89PNG\r\n\x1a\n") => {
            Ok(bytes.clone())
        }
        _ => Err("not a png".into()),
    }
}

/// Save the Recap's share card wherever the user picks, named by `x-file-name`. `false` when the
/// dialog was cancelled. The dialog opens here, as for `save_synced_lyrics`, so the page never
/// hands over a path to write to.
#[tauri::command]
pub async fn save_recap_card(
    app: tauri::AppHandle,
    window: tauri::Window,
    request: tauri::ipc::Request<'_>,
) -> Result<bool, String> {
    use tauri_plugin_dialog::DialogExt;

    let png = recap_png(&request)?;
    let name = request
        .headers()
        .get("x-file-name")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| urlencoding::decode(v).ok())
        .map_or_else(|| "limusic-recap.png".to_owned(), |v| v.into_owned());
    let dialog =
        app.dialog().file().set_parent(&window).add_filter("PNG", &["png"]).set_file_name(name);
    let Some(file) = dialog.blocking_save_file() else { return Ok(false) };
    let path = file.into_path().map_err(|e| e.to_string())?;
    std::fs::write(path, png).map_err(|e| e.to_string())?;
    Ok(true)
}

/// The Recap's share card onto the clipboard as an image, for pasting into a chat.
#[tauri::command]
pub async fn copy_recap_card(
    app: tauri::AppHandle,
    request: tauri::ipc::Request<'_>,
) -> Result<(), String> {
    use tauri_plugin_clipboard_manager::ClipboardExt;

    let png = recap_png(&request)?;
    let image = tauri::image::Image::from_bytes(&png).map_err(|e| e.to_string())?;
    app.clipboard().write_image(&image).map_err(|e| e.to_string())
}

// --- Changelog ------------------------------------------------------------------------------

#[derive(Clone, serde::Serialize)]
pub struct ReleaseNote {
    version: String,
    /// `YYYY-MM-DD`, or empty for an unpublished tag.
    date: String,
    /// The release description, verbatim markdown. The About tab renders it.
    body: String,
}

/// What's new, read straight from the GitHub releases API so the release description is the only
/// place the changelog is written. Cached for the process: the list only changes when a release
/// is cut, and unauthenticated GitHub allows 60 requests an hour.
#[tauri::command]
pub async fn release_notes() -> Result<Vec<ReleaseNote>, String> {
    static CACHE: std::sync::OnceLock<Vec<ReleaseNote>> = std::sync::OnceLock::new();
    if let Some(cached) = CACHE.get() {
        return Ok(cached.clone());
    }
    #[derive(serde::Deserialize)]
    struct GhRelease {
        tag_name: String,
        published_at: Option<String>,
        body: Option<String>,
        draft: bool,
        prerelease: bool,
    }
    let releases: Vec<GhRelease> = crate::http::client()
        .get("https://api.github.com/repos/SimoHypers/limusic/releases?per_page=20")
        .header("User-Agent", concat!("Limusic/", env!("CARGO_PKG_VERSION")))
        .header("Accept", "application/vnd.github+json")
        .timeout(std::time::Duration::from_secs(15))
        .send()
        .await
        .map_err(|e| e.to_string())?
        .error_for_status()
        .map_err(|e| e.to_string())?
        .json()
        .await
        .map_err(|e| e.to_string())?;
    let notes: Vec<ReleaseNote> = releases
        .into_iter()
        .filter(|r| !r.draft && !r.prerelease)
        .map(|r| ReleaseNote {
            version: r.tag_name.trim_start_matches('v').to_string(),
            date: r
                .published_at
                .and_then(|d| d.split('T').next().map(str::to_string))
                .unwrap_or_default(),
            body: r.body.unwrap_or_default(),
        })
        .collect();
    Ok(CACHE.get_or_init(|| notes).clone())
}

/// Whether this build can install an update itself, or only point the user at the download.
///
/// Tauri's Linux updater knows one trick: rewrite an AppImage in place. It takes the path from
/// `Env::appimage` and, when that is unset, falls back to `current_exe()` and writes the downloaded
/// AppImage bytes over whatever it finds there. On the `.rpm` and on distro packages (the AUR's
/// `limusic-bin`) that is a package-manager-owned `/usr/bin/limusic-app`: it fails on permissions
/// rather than doing damage, but offering the button at all is a lie. Those users update through
/// their package manager, so the UI shows them a download link instead.
///
/// Reads the same `Env::appimage` the updater plugin decides on, so the two cannot disagree.
#[tauri::command]
pub fn can_self_update(app: tauri::AppHandle) -> bool {
    #[cfg(target_os = "linux")]
    {
        use tauri::Manager;
        app.env().appimage.is_some()
    }
    // Windows runs the NSIS installer and macOS swaps the .app bundle; both work however the app
    // was installed.
    #[cfg(not(target_os = "linux"))]
    {
        let _ = app;
        true
    }
}

/// The beta channel's manifest. `beta` is a permanent prerelease holding nothing but this file, and
/// the release workflows move it to the newest release candidate, or to the newest release once that
/// is ahead, so the URL never changes.
const BETA_MANIFEST: &str =
    "https://github.com/SimoHypers/limusic/releases/download/beta/latest.json";

/// What the updater plugin's own `check` command returns, so the UI can wrap it in the plugin's
/// `Update` class and install it the usual way.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BetaUpdate {
    rid: tauri::ResourceId,
    current_version: String,
    version: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    body: Option<String>,
    raw_json: serde_json::Value,
}

/// The updater plugin's `check()`, pointed at the beta manifest. The plugin takes its endpoint from
/// tauri.conf.json and its JS `check` has no way to pass another, so this mirrors its `check`
/// command (tauri-plugin-updater 2.10.1, `commands.rs`) with the endpoint swapped. The `Update` goes
/// into the same resource table, which is what lets the plugin's `downloadAndInstall` find it.
///
/// Any different version counts, same as `allowDowngrades` on stable: the pointer only moves forward
/// by itself, so a lower version there is a beta rollback somebody made on purpose.
#[tauri::command]
pub async fn check_beta_update(webview: tauri::Webview) -> Result<Option<BetaUpdate>, String> {
    use tauri::Manager;
    use tauri_plugin_updater::UpdaterExt;
    // GitHub's edge caches the download redirect for up to an hour (it carries a one-hour signed
    // link), so for that long after the pointer moves the bare URL can still name the old manifest
    // and a beta install is told it is up to date. A query GitHub ignores makes each check its own
    // cache entry: 1.4.0-rc.5's swap served rc.4 for ~35 minutes without it.
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let url = tauri::Url::parse(&format!("{BETA_MANIFEST}?t={now}")).map_err(|e| e.to_string())?;
    let update = webview
        .updater_builder()
        .endpoints(vec![url])
        .map_err(|e| e.to_string())?
        .version_comparator(|current, remote| remote.version != current)
        .build()
        .map_err(|e| e.to_string())?
        .check()
        .await
        .map_err(|e| e.to_string())?;
    Ok(update.map(|u| BetaUpdate {
        current_version: u.current_version.clone(),
        version: u.version.clone(),
        body: u.body.clone(),
        raw_json: u.raw_json.clone(),
        rid: webview.resources_table().add(u),
    }))
}

/// Open a link from the UI in the real browser. An `<a href>` inside the webview would navigate
/// the app itself off the SPA, with no way back.
#[tauri::command]
pub async fn open_external(url: String) -> Result<(), String> {
    crate::lastfm::open_browser(&url)
}

/// Real quit from the UI (Ctrl+Q / Cmd+Q). Positions are saved by the Exit handler in lib.rs.
#[tauri::command]
pub fn quit_app(app: tauri::AppHandle) {
    app.exit(0);
}

// --- Diagnostics ----------------------------------------------------------------------------

/// The bug-report blob for Settings ▸ About: environment header plus the redacted tail of
/// `limusic.log`. See `crate::diagnostics`.
#[tauri::command]
pub fn diagnostics(app: tauri::AppHandle, state: St<'_>) -> String {
    crate::diagnostics::report(&app, &state.db)
}

/// The environment block on its own, for prefilling the bug form's `system` field. GitHub's query
/// parameters only reach `input` and `textarea` fields, so this is how the app tells us what it is
/// running on without the user typing it.
#[tauri::command]
pub fn diagnostics_summary(app: tauri::AppHandle, state: St<'_>) -> String {
    crate::diagnostics::summary(&app, &state.db)
}

/// The same text written to a path the user picked in a save dialog, for attaching to an issue
/// when it is too long to paste comfortably.
#[tauri::command]
pub fn save_diagnostics(app: tauri::AppHandle, state: St<'_>, path: String) -> Result<(), String> {
    std::fs::write(&path, crate::diagnostics::report(&app, &state.db)).map_err(|e| e.to_string())
}

/// The webview's own errors, into the same log file as everything else. Without this a blank
/// screen or a rejected `invoke` leaves no trace at all in the log a user hands over.
#[tauri::command]
pub fn log_ui(level: String, message: String) {
    // Bounded: a throwing `$effect` re-fires every frame, and the file has no size cap.
    let message: String = message.chars().take(2000).collect();
    match level.as_str() {
        "info" => tracing::info!(target: "ui", "{message}"),
        "warn" => tracing::warn!(target: "ui", "{message}"),
        _ => tracing::error!(target: "ui", "{message}"),
    }
}

// --- Last.fm scrobbling ---------------------------------------------------------------------

/// Start the browser auth flow. Returns once the authorize page is open; the outcome (session
/// stored, or an error) arrives via the `lastfm-state` event.
#[tauri::command]
pub async fn lastfm_connect(state: St<'_>) -> Result<(), String> {
    crate::lastfm::connect(state.inner().clone()).await
}

#[tauri::command]
pub async fn lastfm_disconnect(state: St<'_>) -> Result<(), String> {
    crate::lastfm::disconnect(&state);
    Ok(())
}

/// `{ connected, username }` from the persisted session — seeds the titlebar button on mount.
#[tauri::command]
pub async fn lastfm_status(state: St<'_>) -> Result<serde_json::Value, String> {
    Ok(crate::lastfm::status(&state))
}

/// Avatar and counts for the Scrobbling tab's account card. One Last.fm call per tab open.
#[tauri::command]
pub async fn lastfm_profile(state: St<'_>) -> Result<Option<crate::lastfm::Profile>, String> {
    Ok(crate::lastfm::profile(&state).await)
}

/// What `track` would scrobble as under `config` (the Scrobbling tab's unsaved state, as JSON).
/// The tab's preview, computed by the same function the scrobbler sends from, so a pattern the
/// Rust regex engine reads differently from JavaScript's can't make the preview lie.
#[tauri::command]
pub async fn lastfm_preview(
    config: String,
    track: crate::lastfm::Track,
) -> crate::lastfm::Resolved {
    crate::lastfm::resolve(&track, &crate::lastfm::ScrobbleConfig::parse(&config))
}

// --- ListenBrainz scrobbling ------------------------------------------------------------------

// Same scrobbling settings as Last.fm (the shared `lastfm_config` blob); only the account
// differs: a user token pasted from ListenBrainz settings, validated before it is stored.

/// Validate `token` against ListenBrainz and store it. Returns the error rather than emitting
/// it: a pasted token is validated synchronously, unlike Last.fm's browser round-trip.
#[tauri::command]
pub async fn listenbrainz_connect(
    state: St<'_>,
    token: String,
    url: Option<String>,
) -> Result<(), String> {
    crate::listenbrainz::connect(state.inner().clone(), token, url.unwrap_or_default()).await
}

#[tauri::command]
pub async fn listenbrainz_disconnect(state: St<'_>) -> Result<(), String> {
    crate::listenbrainz::disconnect(&state);
    Ok(())
}

/// `{ connected, username }` from the persisted token — seeds the Scrobbling tab on mount.
#[tauri::command]
pub async fn listenbrainz_status(state: St<'_>) -> Result<serde_json::Value, String> {
    Ok(crate::listenbrainz::status(&state))
}

/// Listen count for the Scrobbling tab's account card. One ListenBrainz call per tab open.
#[tauri::command]
pub async fn listenbrainz_profile(
    state: St<'_>,
) -> Result<Option<crate::listenbrainz::Profile>, String> {
    Ok(crate::listenbrainz::profile(&state).await)
}

/// Theater mode's fullscreen toggle (#139).
///
/// `setFullscreen` on its own is not enough on Windows. tao decides the client area in
/// WM_NCCALCSIZE: while the window is maximized it clamps the client to the monitor's *work*
/// area, so the "fullscreen" window sits under the taskbar with a frame-thick border around it,
/// and while the window is undecorated-with-shadow it insets the client by the frame thickness.
/// Both are decided before the fullscreen flag is.
///
/// Un-maximizing first got around that, and was wrong (#606): the window shrank to its restored
/// size on the way in, tao saved that as the size to leave fullscreen to, so closing theater
/// showed the small window over the desktop before it maximized again, and the window-state
/// plugin, which records the size of every un-maximized window, took the monitor size for the
/// restored one. So a maximized window stays maximized and only moves, the way Chromium does
/// fullscreen, and `theater_client` overrides tao's WM_NCCALCSIZE while theater is up. On the
/// main thread, where the window messages run inline and the order is guaranteed.
///
/// A window that was fullscreen already when theater opened (macOS's green button, a window
/// manager's shortcut) is left alone both ways, so closing theater doesn't drop the user out of a
/// fullscreen they chose (#485).
#[tauri::command]
pub fn theater_fullscreen(window: tauri::WebviewWindow, on: bool) -> Result<(), String> {
    use std::sync::atomic::{AtomicBool, Ordering};

    static WAS_FULLSCREEN: AtomicBool = AtomicBool::new(false);
    if on {
        let already = window.is_fullscreen().unwrap_or(false);
        WAS_FULLSCREEN.store(already, Ordering::Relaxed);
        if already {
            return Ok(());
        }
    } else if WAS_FULLSCREEN.swap(false, Ordering::Relaxed) {
        return Ok(());
    }

    #[cfg(not(target_os = "windows"))]
    {
        window.set_fullscreen(on).map_err(|e| e.to_string())
    }
    #[cfg(target_os = "windows")]
    {
        use std::sync::Mutex;
        use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
        use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
        use windows::Win32::UI::WindowsAndMessaging::{
            GetWindowRect, IsZoomed, SetWindowPos, SWP_FRAMECHANGED, SWP_NOMOVE, SWP_NOSIZE,
            SWP_NOZORDER, WM_NCCALCSIZE,
        };

        const SUBCLASS_ID: usize = 0x7e_a7_e5;

        /// The whole window is client area while theater is up. WM_NCCALCSIZE hands over the new
        /// window rect in `rgrc[0]`, and returning 0 without touching it makes all of it client.
        /// Installed after tao's subclass, so it runs first and tao's clamp never sees the message.
        unsafe extern "system" fn theater_client(
            hwnd: HWND,
            msg: u32,
            wparam: WPARAM,
            lparam: LPARAM,
            _id: usize,
            _data: usize,
        ) -> LRESULT {
            if msg == WM_NCCALCSIZE && wparam.0 != 0 {
                return LRESULT(0);
            }
            unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
        }

        /// The maximized window's rect, to move it back to: it is still maximized, so nothing
        /// else puts it back on the work area.
        static MAXIMIZED: Mutex<Option<RECT>> = Mutex::new(None);

        let w = window.clone();
        window
            .run_on_main_thread(move || {
                let Ok(hwnd) = w.hwnd() else { return };
                if on {
                    let mut r = RECT::default();
                    let zoomed =
                        unsafe { IsZoomed(hwnd).as_bool() && GetWindowRect(hwnd, &mut r).is_ok() };
                    *MAXIMIZED.lock().unwrap() = zoomed.then_some(r);
                    unsafe {
                        let _ = SetWindowSubclass(hwnd, Some(theater_client), SUBCLASS_ID, 0);
                    }
                    let _ = w.set_fullscreen(true);
                    if let Ok(Some(m)) = w.current_monitor() {
                        let (p, s) = (m.position(), m.size());
                        unsafe {
                            let _ = SetWindowPos(
                                hwnd,
                                None,
                                p.x,
                                p.y,
                                s.width as i32,
                                s.height as i32,
                                SWP_FRAMECHANGED | SWP_NOZORDER,
                            );
                        }
                    }
                } else {
                    let _ = w.set_fullscreen(false);
                    unsafe {
                        let _ = RemoveWindowSubclass(hwnd, Some(theater_client), SUBCLASS_ID);
                    }
                    // The frame change hands WM_NCCALCSIZE back to tao, with its clamp.
                    let (r, flags) = match MAXIMIZED.lock().unwrap().take() {
                        Some(r) => (r, SWP_FRAMECHANGED | SWP_NOZORDER),
                        None => (
                            RECT::default(),
                            SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER,
                        ),
                    };
                    unsafe {
                        let _ = SetWindowPos(
                            hwnd,
                            None,
                            r.left,
                            r.top,
                            r.right - r.left,
                            r.bottom - r.top,
                            flags,
                        );
                    }
                }
            })
            .map_err(|e| e.to_string())
    }
}

// The karaoke commands below are async so they stay off the main thread, and anything that
// touches the disk runs in `spawn_blocking`. The ones whose return type is not a `Result` take an
// owned `AppHandle` instead of `State<'_>`, which an async command may only borrow when it returns
// a `Result`: that keeps every return type, and so the UI, unchanged.

/// Get the status of the karaoke separation model.
#[tauri::command]
pub async fn karaoke_model_status(
    app: tauri::AppHandle,
    model: Option<String>,
) -> Result<crate::karaoke_model::ModelStatus, String> {
    let manager = app.state::<Arc<crate::karaoke_model::ModelManager>>().inner().clone();
    let id = match model {
        Some(ref key) => {
            karaoke::models::ModelId::from_key(key).ok_or_else(|| "unknown model".to_string())?
        }
        None => karaoke::models::ModelId::DEFAULT,
    };
    tauri::async_runtime::spawn_blocking(move || manager.status(id))
        .await
        .map_err(|e| e.to_string())
}

/// Download the karaoke separation model asynchronously.
#[tauri::command]
pub async fn karaoke_model_download(
    state: State<'_, Arc<AppState>>,
    engine: State<'_, Arc<crate::karaoke::KaraokeEngine>>,
    app: tauri::AppHandle,
    manager: State<'_, Arc<crate::karaoke_model::ModelManager>>,
    model: String,
) -> Result<(), String> {
    let id =
        karaoke::models::ModelId::from_key(&model).ok_or_else(|| "unknown model".to_string())?;
    let mgr = manager.inner().clone();
    let engine = engine.inner().clone();
    let state = state.inner().clone();
    tauri::async_runtime::spawn(async move {
        if mgr.download(&app, id).await.is_ok() {
            if engine.is_enabled() && engine.model() == id {
                engine.wake();
                state.karaoke_repush_wants().await;
            }
        }
    });
    Ok(())
}

/// Cancel an ongoing karaoke model download.
#[tauri::command]
pub async fn karaoke_model_cancel(
    manager: State<'_, Arc<crate::karaoke_model::ModelManager>>,
) -> Result<(), String> {
    manager.cancel_download();
    Ok(())
}

/// Delete an installed karaoke model.
#[tauri::command]
pub async fn karaoke_model_delete(
    engine: State<'_, Arc<crate::karaoke::KaraokeEngine>>,
    manager: State<'_, Arc<crate::karaoke_model::ModelManager>>,
    app: tauri::AppHandle,
    model: String,
) -> Result<(), String> {
    let id =
        karaoke::models::ModelId::from_key(&model).ok_or_else(|| "unknown model".to_string())?;
    let engine = engine.inner().clone();
    let manager = manager.inner().clone();

    if engine.is_enabled() && engine.model() == id {
        return Err("in_use".to_string());
    }

    engine.unload_model_if_loaded(id).await;

    tauri::async_runtime::spawn_blocking(move || manager.delete(id))
        .await
        .map_err(|e| karaoke::sanitize_error(&e.to_string()))??;

    let _ = app.emit("karaoke-model", serde_json::json!({ "model": model, "state": "deleted" }));
    Ok(())
}

#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KaraokeEngineStatus {
    pub enabled: bool,
    pub model: &'static str,
    pub model_installed: bool,
    pub cache_bytes: u64,
    /// `"ready"`, `"needs-model"` or `"unavailable"`.
    pub availability: &'static str,
    /// With `"unavailable"`: the en.json `karaoke.unavailable.*` key.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<&'static str>,
    /// `"gpu"` or `"cpu"`, once the model has loaded this session.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub processor: Option<&'static str>,
    pub device: &'static str,
    pub gpu_supported: bool,
    pub auto_supported: bool,
}

/// Get the status of the background karaoke engine. Availability reflects the last attempt to
/// turn karaoke on: nothing is probed or loaded just to answer this.
#[tauri::command]
pub async fn karaoke_engine_status(
    engine: State<'_, Arc<crate::karaoke::KaraokeEngine>>,
    models: State<'_, Arc<crate::karaoke_model::ModelManager>>,
) -> Result<KaraokeEngineStatus, String> {
    let (engine, models) = (engine.inner().clone(), models.inner().clone());
    tauri::async_runtime::spawn_blocking(move || {
        let selected = engine.model();
        let model_installed = models.is_installed(selected);
        let reason =
            if crate::http::has_proxy() { Some("proxy") } else { engine.unavailable_reason() };
        let availability = match (reason, model_installed) {
            (Some(_), _) => "unavailable",
            (None, false) => "needs-model",
            (None, true) => "ready",
        };
        KaraokeEngineStatus {
            enabled: engine.is_enabled(),
            model: selected.key(),
            model_installed,
            cache_bytes: engine.cache_bytes(),
            availability,
            reason,
            processor: engine.processor(),
            device: engine.device().key(),
            gpu_supported: karaoke::device::DevicePref::gpu_supported(),
            auto_supported: karaoke::device::DevicePref::auto_supported(),
        }
    })
    .await
    .map_err(|e| e.to_string())
}

/// Get the selected karaoke model key.
#[tauri::command]
pub async fn karaoke_model_get(
    engine: State<'_, Arc<crate::karaoke::KaraokeEngine>>,
) -> Result<String, String> {
    Ok(engine.model().key().to_string())
}

/// Set the selected karaoke model key.
#[tauri::command]
pub async fn karaoke_model_set(
    state: State<'_, Arc<AppState>>,
    engine: State<'_, Arc<crate::karaoke::KaraokeEngine>>,
    model: String,
) -> Result<String, String> {
    let id =
        karaoke::models::ModelId::from_key(&model).ok_or_else(|| "unknown model".to_string())?;
    crate::state::set_saved_karaoke_model(&state.db, id);
    let engine = engine.inner().clone();
    let model_key = id.key();
    let enabled = engine.is_enabled();
    tracing::trace!(target: "app_lib::karaoke", model_key, enabled, "karaoke model set");
    engine.set_model(id);
    if engine.is_enabled() {
        state.inner().clone().karaoke_repush_wants().await;
        state.inner().clone().karaoke_on_model_switch().await;
    }
    Ok(id.key().to_string())
}

/// Get the selected karaoke device preference key.
#[tauri::command]
pub async fn karaoke_device_get(
    engine: State<'_, Arc<crate::karaoke::KaraokeEngine>>,
) -> Result<String, String> {
    Ok(engine.device().key().to_string())
}

/// Set the selected karaoke device preference key.
#[tauri::command]
pub async fn karaoke_device_set(
    state: State<'_, Arc<AppState>>,
    engine: State<'_, Arc<crate::karaoke::KaraokeEngine>>,
    device: String,
) -> Result<String, String> {
    let pref = karaoke::device::DevicePref::from_key(&device)
        .ok_or_else(|| "unknown device".to_string())?;
    if !pref.supported() {
        return Err(format!("{} not supported here", pref.key()));
    }
    crate::state::set_saved_karaoke_device(&state.db, pref);
    engine.inner().set_device(pref);
    Ok(pref.key().to_string())
}

/// Clear the karaoke instrumental cache.
#[tauri::command]
pub async fn karaoke_clear_cache(
    engine: State<'_, Arc<crate::karaoke::KaraokeEngine>>,
) -> Result<(), String> {
    let engine = engine.inner().clone();
    tauri::async_runtime::spawn_blocking(move || engine.clear_cache())
        .await
        .map_err(|e| e.to_string())
}

/// Retry failed karaoke preparations.
#[tauri::command]
pub async fn karaoke_retry_failed(
    state: St<'_>,
    engine: State<'_, Arc<crate::karaoke::KaraokeEngine>>,
) -> Result<(), String> {
    if !engine.is_enabled() || crate::http::has_proxy() {
        return Ok(());
    }
    state.inner().clone().karaoke_retry_failed().await;
    Ok(())
}

/// Get the karaoke cache limit in megabytes.
#[tauri::command]
pub async fn karaoke_cache_limit_mb(app: tauri::AppHandle) -> u64 {
    crate::state::saved_karaoke_cache_limit_mb(&app.state::<Arc<AppState>>().db)
}

/// Set the karaoke cache limit in megabytes. Eviction deletes files, so it runs off-thread.
#[tauri::command]
pub async fn karaoke_set_cache_limit_mb(
    state: State<'_, Arc<AppState>>,
    engine: State<'_, Arc<crate::karaoke::KaraokeEngine>>,
    mb: u64,
) -> Result<u64, String> {
    let clamped = crate::state::set_saved_karaoke_cache_limit_mb(&state.db, mb);
    let engine = engine.inner().clone();
    tauri::async_runtime::spawn_blocking(move || engine.set_cache_limit_mb(clamped))
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn get_matugen_theme(app: tauri::AppHandle) -> Result<Option<String>, String> {
    crate::matugen::read(&app)
}

#[tauri::command]
pub fn start_matugen_watcher(app: tauri::AppHandle) -> Result<(), String> {
    crate::matugen::start(app)
}

#[tauri::command]
pub fn stop_matugen_watcher() {
    crate::matugen::stop();
}

/// Busy percent of one GPU, from the kernel's DRM counter the lite-mode auto-arm poll watches.
/// amdgpu and i915 both keep `gpu_busy_percent`; NVIDIA answers only through NVML, so those
/// machines get an empty list — auto-arm stands down there rather than guess. The UI sees
/// `[{ device, busyPercent }]`, sorted by device (§5).
#[derive(Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GpuBusy {
    device: String,
    busy_percent: u8,
}

/// The poll's force-seam: `LIMUSIC_FORCE_GPU_BUSY` set to a valid u8 makes every `cardN` entry
/// answer that value whatever sysfs says ("95" forces busy, "0" forces idle) — its own counter is
/// not even read — so auto-arm can be acceptance-tested without loading a GPU (and the unit tests
/// need no GPU either). Parsed here, away from both the environment and the read, so the tests
/// cover the override without mutating the process env — which is global and would race the other
/// tests of this binary.
#[cfg(target_os = "linux")]
fn forced_busy(raw: Option<&str>) -> Option<u8> {
    raw?.trim().parse().ok()
}

/// The cards under `base`. The real call passes `/sys/class/drm`; the tests pass a fake tree — that
/// seam is why this is a function of a path. Std-only on purpose: a poll every 15 s earns one
/// `read_dir` and one four-byte read per card, nothing more, and no /proc — this is DRM counter
/// territory, and /proc has nothing to add.
///
/// Without an override, anything unreadable or unparseable drops out (a driver that answers "N/A",
/// a counter that vanished between the listing and the read). With one, every `cardN` entry reports
/// the forced value whether its own counter is readable or not: the seam stands in for a GPU that
/// cannot be loaded in a test, so requiring the counter it replaces would defeat it. An unopenable
/// base is simply an empty list: the UI reads `[]` as "nothing to watch", so no error can reach it
/// and there is no failure mode here. Connector directories (`card0-HDMI-A-1`) are filtered by
/// shape — their `device` symlink points at the very same counter, which would report twice. Sorted
/// because `read_dir` yields filesystem order while the poll compares one sample to the next.
#[cfg(target_os = "linux")]
fn read_gpu_busy(base: &std::path::Path, forced: Option<u8>) -> Vec<GpuBusy> {
    let Ok(entries) = std::fs::read_dir(base) else {
        return Vec::new();
    };
    let mut cards = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(core) = name.strip_prefix("card") else { continue };
        if core.is_empty() || !core.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let busy_percent = match forced {
            Some(percent) => percent,
            None => {
                let Ok(text) =
                    std::fs::read_to_string(base.join(&name).join("device/gpu_busy_percent"))
                else {
                    continue;
                };
                let Ok(sysfs) = text.trim().parse::<u8>() else { continue };
                sysfs
            }
        };
        cards.push(GpuBusy { device: name, busy_percent });
    }
    cards.sort_by(|a, b| a.device.cmp(&b.device));
    cards
}

/// Per-GPU busy percentages for the lite-mode auto-arm (`ui/src/lib/lite-auto.svelte.ts`).
/// Always answers — `[]` means "no counter to watch" — because a poll the UI has to error-handle
/// is a poll the UI learns to ignore. Linux-only: the counter is a DRM thing, and where it has no
/// equivalent the auto-arm simply never arms.
#[tauri::command]
pub async fn gpu_busy_percents() -> Vec<GpuBusy> {
    #[cfg(target_os = "linux")]
    {
        let force = std::env::var("LIMUSIC_FORCE_GPU_BUSY").ok();
        read_gpu_busy(std::path::Path::new("/sys/class/drm"), forced_busy(force.as_deref()))
    }
    #[cfg(not(target_os = "linux"))]
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn storage_tally_sorts_the_data_dir() {
        let dir = std::env::temp_dir().join(format!("limusic-storage-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let put = |rel: &str, n: usize| {
            let p = dir.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, vec![0u8; n]).unwrap();
        };
        put("limusic.sqlite", 100);
        put("limusic.sqlite-wal", 10);
        put("limusic.corrupt-1.sqlite", 1);
        put("limusic.log", 5);
        put("audio-cache/a", 20);
        put("karaoke-cache/x/y.flac", 300);
        put("models/m.onnx", 40);
        put("runtime/onnx/lib.so", 2);
        put("cipher_cache/p.js", 7);
        put("WebKitCache/Version 16/r", 50);
        put("localstorage/s", 3);
        let u = tally_data_dir(&dir);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(
            u,
            StorageUsage { library: 111, audio: 20, karaoke: 300, models: 42, web: 53, other: 12 }
        );
    }

    /// Official channels only, one card per stream, most watched first (#424).
    #[test]
    fn live_keeps_official_streams_once_each_by_viewers() {
        let live = |id: &str, title: &str, watching, official| innertube::LiveVideo {
            item: BrowseItem {
                kind: "song",
                id: id.into(),
                title: title.into(),
                subtitle: None,
                thumbnail: None,
                duration: None,
                album_id: None,
                artist_runs: vec![],
                play_count: None,
                is_video: false,
                is_upload: false,
                explicit: false,
            },
            watching,
            official,
        };
        let picked = pick_live(vec![
            live("a", "Lofi Radio", 100, true),
            live("b", "Re-upload", 999, false),
            live("c", "lofi radio", 50, true), // the same title on another channel
            live("a", "Lofi Radio", 100, true), // the same stream from a second query
            live("d", "Jazz Cafe", 200, true),
        ]);
        let ids: Vec<_> = picked.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids, ["d", "a"]);

        // Three per channel at most, the most watched three.
        let one = |id: &str, watching| {
            let mut l = live(id, id, watching, true);
            l.item.subtitle = Some("Lofi Girl".into());
            l
        };
        let picked = pick_live((1..=5).map(|n| one(&n.to_string(), n)).collect());
        let ids: Vec<_> = picked.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids, ["5", "4", "3"]);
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

    /// A tree shaped like `/sys/class/drm` under a per-test temp dir (the house pattern:
    /// `temp_dir()` + pid, no dev-dep). `None` contents means the card has no counter file.
    #[cfg(target_os = "linux")]
    fn fake_sysfs(name: &str, cards: &[(&str, Option<&str>)]) -> std::path::PathBuf {
        let base =
            std::env::temp_dir().join(format!("limusic-gpubusy-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base); // leftovers from a crashed earlier run
        std::fs::create_dir_all(&base).unwrap();
        // The real dir holds non-card entries too: a plain file, and a connector dir whose
        // device/ symlink answers with the very same counter if the shape filter ever missed it.
        std::fs::write(base.join("version"), "6.12.0\n").unwrap();
        std::fs::create_dir_all(base.join("card0-HDMI-A-1/device")).unwrap();
        std::fs::write(base.join("card0-HDMI-A-1/device/gpu_busy_percent"), "77").unwrap();
        for (card, contents) in cards {
            let dir = base.join(card).join("device");
            std::fs::create_dir_all(&dir).unwrap();
            if let Some(text) = contents {
                std::fs::write(dir.join("gpu_busy_percent"), text).unwrap();
            }
        }
        base
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn gpu_busy_reads_parses_and_skips() {
        let base = fake_sysfs(
            "read",
            &[
                ("card1", Some("44")),    // a plain reading
                ("card0", Some(" 0 \n")), // padded zero parses: idle is a value, not a miss
                ("card2", Some("N/A")),   // a driver with no real counter → skipped
                ("card3", None),          // no counter file → skipped
            ],
        );
        let got = read_gpu_busy(&base, None);
        std::fs::remove_dir_all(&base).unwrap();
        assert_eq!(
            got,
            vec![
                GpuBusy { device: "card0".into(), busy_percent: 0 },
                GpuBusy { device: "card1".into(), busy_percent: 44 },
            ],
            "sorted by device; unparseable, missing and connector-dir entries skipped"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn gpu_busy_unopenable_base_is_empty_not_a_panic() {
        // No /sys here (or a fake tree removed mid-test): the answer is [], never a panic.
        assert!(read_gpu_busy(std::path::Path::new("/limusic-not-a-sysfs"), None).is_empty());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn gpu_busy_force_seam_overrides_every_card() {
        let base = fake_sysfs(
            "force",
            &[
                ("card0", Some("5")),
                ("card1", Some("100")),
                ("card2", Some("N/A")), // unparseable: the override never reads the counter
                ("card3", None),        // missing: likewise
            ],
        );
        let forced = read_gpu_busy(&base, forced_busy(Some("95")));
        std::fs::remove_dir_all(&base).unwrap();
        assert_eq!(
            forced,
            vec![
                GpuBusy { device: "card0".into(), busy_percent: 95 },
                GpuBusy { device: "card1".into(), busy_percent: 95 },
                GpuBusy { device: "card2".into(), busy_percent: 95 },
                GpuBusy { device: "card3".into(), busy_percent: 95 },
            ],
            "LIMUSIC_FORCE_GPU_BUSY answers for every cardN entry, readable counter or not"
        );
        // The env string itself: only a valid u8 is an override — junk leaves sysfs in charge.
        assert_eq!(forced_busy(Some("0")), Some(0), "forces idle");
        assert_eq!(forced_busy(Some(" 95 ")), Some(95), "whitespace from a shell export");
        assert_eq!(forced_busy(Some("300")), None, "not a u8");
        assert_eq!(forced_busy(Some("busy")), None);
        assert_eq!(forced_busy(None), None, "unset env is not an override");
    }
}
