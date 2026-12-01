//! The Recap's soundtrack (`Recap.svelte`): one song at a time on an mpv of its own. The queue, its
//! position, and everything a play counts (the stats, On Repeat, Last.fm, ListenBrainz, YouTube's
//! watch history) belong to the main player and never see it. The page pauses the main player
//! before the first preview and resumes it after the last, through the normal commands, so the
//! player bar and the OS media widget follow it as they would any pause.

use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use player::Player;
use tauri::State;

use crate::state::AppState;

pub struct Preview {
    /// Built on the first preview and dropped by [`preview_stop`]: an idle mpv is still an mpv.
    player: Mutex<Option<Player>>,
    /// The latest ask. A slow resolve for a slide already left must not load over a newer one.
    latest: AtomicU64,
    /// Its own level once the page's slider moved; until then the main player's (-1).
    volume: AtomicI64,
}

impl Default for Preview {
    fn default() -> Self {
        Self { player: Mutex::new(None), latest: AtomicU64::new(0), volume: AtomicI64::new(-1) }
    }
}

/// Play `video_id` from `at` seconds on the preview player, replacing whatever it played.
#[tauri::command]
pub async fn preview_play(
    state: State<'_, Arc<AppState>>,
    preview: State<'_, Preview>,
    video_id: String,
    is_upload: bool,
    duration_secs: i64,
    at: f64,
) -> Result<(), String> {
    let ask = preview.latest.fetch_add(1, Ordering::SeqCst) + 1;
    let data =
        state.resolve(&video_id, is_upload, duration_secs).await.map_err(|e| e.to_string())?;
    if preview.latest.load(Ordering::SeqCst) != ask {
        return Ok(());
    }
    let url = crate::state::mpv_stream_url(&data);
    let gain = state.track_gain(data.loudness_db);
    let mut slot = preview.player.lock().unwrap();
    // Again under the lock: a stop (or a newer ask) that landed during the resolve wins.
    if preview.latest.load(Ordering::SeqCst) != ask {
        return Ok(());
    }
    if slot.is_none() {
        let mut p = Player::new(&state.cache_dir.to_string_lossy()).map_err(|e| e.to_string())?;
        // Nobody listens to its events: its event thread ends at the first one it can't hand over.
        drop(p.take_events());
        if let Err(e) = p.set_http_proxy(crate::http::proxy()) {
            tracing::warn!("preview: mpv refused the proxy setting: {e}");
        }
        *slot = Some(p);
    }
    let p = slot.as_ref().expect("preview player just built");
    let volume = preview.volume.load(Ordering::Relaxed);
    let _ = p.set_volume(if volume >= 0 { volume } else { state.player.volume() });
    p.load(&url, &data.headers, gain, Some(at), data.live).map_err(|e| e.to_string())?;
    p.play().map_err(|e| e.to_string())
}

/// Silence the preview player and let it go. A resolve still in flight then loads nothing.
#[tauri::command]
pub fn preview_stop(preview: State<'_, Preview>) {
    preview.latest.fetch_add(1, Ordering::SeqCst);
    if let Some(p) = preview.player.lock().unwrap().take() {
        let _ = p.stop();
    }
}

/// The preview player's own level (0-100), kept for the next song too. The main player's level
/// is left alone.
#[tauri::command]
pub fn preview_volume(preview: State<'_, Preview>, volume: i64) {
    let volume = volume.clamp(0, 100);
    preview.volume.store(volume, Ordering::Relaxed);
    if let Some(p) = preview.player.lock().unwrap().as_ref() {
        let _ = p.set_volume(volume);
    }
}
