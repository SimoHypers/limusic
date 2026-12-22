//! What a front end asks of karaoke: turn it on or off, pick and fetch a model, read where it
//! stands. Both front ends call these (the Tauri app through its commands, the native app
//! directly), so the rules around the engine (a model must be installed before karaoke turns on,
//! the model in use cannot be deleted, a finished download wakes the worker) live once.

use std::sync::Arc;

pub use karaoke::device::DevicePref;
pub use karaoke::models::ModelId;
use serde::Serialize;

use crate::karaoke::KaraokeEngine;
use crate::karaoke_model::ModelStatus;
use crate::state::AppState;

/// The engine, or `"load_failed"` (an en.json `karaoke.unavailable.*` key) before boot made it.
pub fn engine(st: &AppState) -> Result<Arc<KaraokeEngine>, String> {
    st.karaoke.get().cloned().ok_or_else(|| "load_failed".to_string())
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineStatus {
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

/// Where karaoke stands. Availability reflects the last attempt to turn it on: nothing is probed
/// or loaded just to answer this. Reads the disk (the cache's size), so off the async runtime.
pub async fn status(st: &AppState) -> Result<EngineStatus, String> {
    let engine = engine(st)?;
    crate::rt::spawn_blocking(move || {
        let selected = engine.model();
        let model_installed = engine.models().is_installed(selected);
        let reason =
            if crate::http::has_proxy() { Some("proxy") } else { engine.unavailable_reason() };
        EngineStatus {
            enabled: engine.is_enabled(),
            model: selected.key(),
            model_installed,
            cache_bytes: engine.cache_bytes(),
            availability: availability(reason, model_installed),
            reason,
            processor: engine.processor(),
            device: engine.device().key(),
            gpu_supported: DevicePref::gpu_supported(),
            auto_supported: DevicePref::auto_supported(),
        }
    })
    .await
    .map_err(|e| e.to_string())
}

fn availability(reason: Option<&'static str>, model_installed: bool) -> &'static str {
    match (reason, model_installed) {
        (Some(_), _) => "unavailable",
        (None, false) => "needs-model",
        (None, true) => "ready",
    }
}

/// Whether `id` is downloaded, and how much fetching it would take.
pub async fn model_status(st: &AppState, id: ModelId) -> Result<ModelStatus, String> {
    let engine = engine(st)?;
    crate::rt::spawn_blocking(move || engine.models().status(id)).await.map_err(|e| e.to_string())
}

/// Vocal reduction on or off. Session-only on purpose, never persisted. Turning it on without the
/// selected model installed asks the front end for it (`karaoke-status` `needs-model`) and stays
/// off. Every outcome ends with a `karaoke` event saying whether it is on.
pub async fn set_enabled(st: &Arc<AppState>, on: bool) -> Result<(), String> {
    let engine = engine(st)?;
    let selected = engine.model();
    if on && !engine.models().is_installed(selected) {
        let _ = st.app.emit(
            "karaoke-status",
            &serde_json::json!({ "videoId": "", "state": "needs-model", "model": selected.key() }),
        );
        let _ = st.app.emit("karaoke", false);
        return Ok(());
    }
    if let Err(e) = st.set_karaoke_active(on).await {
        let _ = st.app.emit("karaoke", false);
        return Err(e);
    }
    let _ = st.app.emit("karaoke", on);
    Ok(())
}

/// Start fetching `id` (and the runtime, while it is missing) in the background. Progress, the
/// end and any error arrive as `karaoke-model` events. Once it lands, a waiting worker starts on
/// the songs it was asked for.
pub fn download(st: &Arc<AppState>, id: ModelId) -> Result<(), String> {
    let engine = engine(st)?;
    let st = st.clone();
    crate::rt::spawn(async move {
        if engine.models().download(&st.app, id).await.is_ok()
            && engine.is_enabled()
            && engine.model() == id
        {
            engine.wake();
            st.karaoke_repush_wants().await;
        }
    });
    Ok(())
}

/// Stop a running download. What arrived so far is kept for the next try.
pub fn cancel_download(st: &AppState) -> Result<(), String> {
    engine(st)?.models().cancel_download();
    Ok(())
}

/// Delete a downloaded model. Refused with `"in_use"` for the one karaoke is running on.
pub async fn delete(st: &AppState, id: ModelId) -> Result<(), String> {
    let engine = engine(st)?;
    if in_use(engine.is_enabled(), engine.model(), id) {
        return Err("in_use".to_string());
    }
    engine.unload_model_if_loaded(id).await;
    let models = engine.models().clone();
    crate::rt::spawn_blocking(move || models.delete(id))
        .await
        .map_err(|e| karaoke::sanitize_error(&e.to_string()))??;
    let _ =
        st.app.emit("karaoke-model", serde_json::json!({ "model": id.key(), "state": "deleted" }));
    Ok(())
}

/// The model karaoke runs on is the one that cannot go; any other can, on or off.
pub fn in_use(enabled: bool, selected: ModelId, id: ModelId) -> bool {
    enabled && selected == id
}

/// Pick the model tier, kept across launches. With karaoke on, the songs it holds are prepared
/// again with the new one.
pub async fn set_model(st: &Arc<AppState>, id: ModelId) -> Result<&'static str, String> {
    let engine = engine(st)?;
    crate::state::set_saved_karaoke_model(&st.db, id);
    let (model_key, enabled) = (id.key(), engine.is_enabled());
    tracing::trace!(target: "app_lib::karaoke", model_key, enabled, "karaoke model set");
    engine.set_model(id);
    if engine.is_enabled() {
        st.karaoke_repush_wants().await;
        st.karaoke_on_model_switch().await;
    }
    Ok(id.key())
}

/// Where the model runs. Refused when this machine has no such path.
pub fn set_device(st: &AppState, pref: DevicePref) -> Result<&'static str, String> {
    let engine = engine(st)?;
    if !pref.supported() {
        return Err(format!("{} not supported here", pref.key()));
    }
    crate::state::set_saved_karaoke_device(&st.db, pref);
    engine.set_device(pref);
    Ok(pref.key())
}

/// Prepare again the songs that failed. Nothing while karaoke is off or behind a proxy.
pub async fn retry_failed(st: &Arc<AppState>) {
    if engine(st).is_ok_and(|e| e.is_enabled()) && !crate::http::has_proxy() {
        st.karaoke_retry_failed().await;
    }
}

/// The cache limit in MB, as kept.
pub fn cache_limit_mb(st: &AppState) -> u64 {
    crate::state::saved_karaoke_cache_limit_mb(&st.db)
}

/// Set the cache limit; answers the limit kept after clamping. Eviction deletes files, so it runs
/// off the async runtime.
pub async fn set_cache_limit_mb(st: &AppState, mb: u64) -> Result<u64, String> {
    let engine = engine(st)?;
    let clamped = crate::state::set_saved_karaoke_cache_limit_mb(&st.db, mb);
    crate::rt::spawn_blocking(move || engine.set_cache_limit_mb(clamped))
        .await
        .map_err(|e| e.to_string())
}

/// Delete every prepared song.
pub async fn clear_cache(st: &AppState) -> Result<(), String> {
    let engine = engine(st)?;
    crate::rt::spawn_blocking(move || engine.clear_cache()).await.map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn availability_puts_a_reason_first() {
        assert_eq!(availability(Some("proxy"), true), "unavailable");
        assert_eq!(availability(None, false), "needs-model");
        assert_eq!(availability(None, true), "ready");
    }

    #[test]
    fn only_the_running_model_is_in_use() {
        let (light, best) =
            (ModelId::from_key("light").unwrap(), ModelId::from_key("best").unwrap());
        assert!(in_use(true, light, light));
        assert!(!in_use(true, light, best));
        assert!(!in_use(false, light, light));
    }
}
