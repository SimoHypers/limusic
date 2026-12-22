//! The Tauri commands over the engine's automatic backups (`limusic_core::auto_backup`).

use std::collections::BTreeMap;
use std::sync::Arc;

use limusic_core::auto_backup::{AutoBackup, Schedule, Status, STATUS_EVENT};
use tauri::{Emitter, State};

use crate::state::AppState;

type App<'a> = State<'a, Arc<AppState>>;
type Automatic<'a> = State<'a, Arc<AutoBackup>>;

#[tauri::command]
pub fn auto_backup_status(automatic: Automatic<'_>) -> Status {
    automatic.status()
}

#[tauri::command]
pub async fn set_auto_backup(
    app: tauri::AppHandle,
    state: App<'_>,
    automatic: Automatic<'_>,
    schedule: Schedule,
) -> Result<(), String> {
    let db = state.db.clone();
    let automatic = automatic.inner().clone();
    tauri::async_runtime::spawn_blocking(move || automatic.configure(&db, schedule))
        .await
        .map_err(|e| e.to_string())??;
    let _ = app.emit_to("main", STATUS_EVENT, ());
    Ok(())
}

#[tauri::command]
pub async fn sync_auto_backup_web_prefs(
    state: App<'_>,
    automatic: Automatic<'_>,
    web: BTreeMap<String, String>,
    restored: bool,
) -> Result<(), String> {
    let db = state.db.clone();
    let automatic = automatic.inner().clone();
    tauri::async_runtime::spawn_blocking(move || automatic.sync_web(&db, web, restored))
        .await
        .map_err(|e| e.to_string())?
}
