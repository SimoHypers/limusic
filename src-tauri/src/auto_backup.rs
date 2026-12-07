//! Scheduled, credential-free backups in the same format as a manual export.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use tauri::{Emitter, State};

use crate::backup::{self, Backup, Restored};
use crate::db::{now_secs, Db};
use crate::state::AppState;

const SCHEDULE_KEY: &str = "auto_backup_schedule";
const CHECK_INTERVAL: Duration = Duration::from_secs(30);
const RETRY_DELAY: Duration = Duration::from_secs(5 * 60);
const KINDS: [&str; 4] = ["settings", "playlists", "history", "connections"];

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Schedule {
    enabled: bool,
    folder: String,
    interval_hours: u32,
}

impl Schedule {
    fn validate(&self) -> Result<(), String> {
        if !(1..=8_760).contains(&self.interval_hours) {
            return Err("invalid_interval".into());
        }
        let folder = Path::new(&self.folder);
        if (self.enabled || !self.folder.is_empty()) && !folder.is_absolute() {
            return Err("invalid_folder".into());
        }
        Ok(())
    }
}

#[derive(Default, Deserialize, Serialize)]
struct SavedSchedule {
    schedule: Schedule,
    last_success: Option<i64>,
}

impl SavedSchedule {
    fn load(db: &Db) -> Result<Self, String> {
        let value: Option<String> = db
            .with_conn(|conn| {
                conn.query_row("SELECT value FROM settings WHERE key = ?1", [SCHEDULE_KEY], |row| {
                    row.get(0)
                })
                .optional()
            })
            .map_err(|e| e.to_string())?;
        match value {
            Some(value) => serde_json::from_str(&value).map_err(|e| e.to_string()),
            None => Ok(Self {
                schedule: Schedule { interval_hours: 24, ..Schedule::default() },
                last_success: None,
            }),
        }
    }

    fn save(&self, db: &Db) -> Result<(), String> {
        let value = serde_json::to_string(self).map_err(|e| e.to_string())?;
        db.in_transaction(|conn| {
            conn.execute(
                "INSERT INTO settings (key, value) VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                (SCHEDULE_KEY, value),
            )?;
            Ok(())
        })
        .map_err(|e| e.to_string())
    }

    fn is_due(&self, now: i64) -> bool {
        self.schedule.enabled
            && self.last_success.map_or(true, |last| {
                now < last
                    || now.saturating_sub(last) >= i64::from(self.schedule.interval_hours) * 3_600
            })
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    schedule: Schedule,
    last_success: Option<i64>,
    error: Option<String>,
}

#[derive(Default)]
struct Runtime {
    retry_after: Option<Instant>,
    error: Option<String>,
    restored: bool,
}

#[derive(Default)]
pub struct AutoBackup(Mutex<Runtime>);

impl AutoBackup {
    fn status(&self, db: &Db) -> Result<Status, String> {
        let runtime = self.0.lock().map_err(|e| e.to_string())?;
        let saved = SavedSchedule::load(db)?;
        Ok(Status {
            schedule: saved.schedule,
            last_success: saved.last_success,
            error: runtime.error.clone(),
        })
    }

    fn configure(&self, db: &Db, schedule: Schedule) -> Result<(), String> {
        schedule.validate()?;
        let mut runtime = self.0.lock().map_err(|e| e.to_string())?;
        let mut saved = SavedSchedule::load(db)?;
        if saved.schedule == schedule {
            return Ok(());
        }
        if saved.schedule.folder != schedule.folder || (!saved.schedule.enabled && schedule.enabled)
        {
            saved.last_success = None;
        }
        saved.schedule = schedule;
        saved.save(db)?;
        runtime.retry_after = None;
        runtime.error = None;
        Ok(())
    }

    fn run(&self, db: &Db, web: BTreeMap<String, String>) -> Result<(), String> {
        // A second tick must never start another export while this one is running.
        let mut runtime = match self.0.try_lock() {
            Ok(runtime) => runtime,
            Err(std::sync::TryLockError::WouldBlock) => return Ok(()),
            Err(error) => return Err(error.to_string()),
        };
        if runtime.restored || runtime.retry_after.is_some_and(|time| Instant::now() < time) {
            return Ok(());
        }
        let mut saved = SavedSchedule::load(db)?;
        if !saved.is_due(now_secs()) {
            return Ok(());
        }
        let result = (|| {
            saved.schedule.validate()?;
            let backup = backup::export(db, &KINDS.map(str::to_owned), web)?;
            let name = format!(
                "limusic-auto-backup-{}-{:016x}.json",
                backup.exported_at,
                rand::random::<u64>()
            );
            let path = Path::new(&saved.schedule.folder).join(name);
            backup::write_file(&path, &backup, false)?;
            saved.last_success = Some(now_secs());
            saved.save(db)
        })();
        match result {
            Ok(()) => {
                runtime.retry_after = None;
                runtime.error = None;
            }
            Err(error) => {
                tracing::warn!(%error, "automatic backup failed");
                runtime.retry_after = Some(Instant::now() + RETRY_DELAY);
                runtime.error = Some(error);
            }
        }
        Ok(())
    }

    pub fn restore(&self, db: &Db, backup: &Backup, kinds: &[String]) -> Result<Restored, String> {
        let mut runtime = self.0.lock().map_err(|e| e.to_string())?;
        let restored = backup::restore(db, backup, kinds)?;
        // The UI applies restored localStorage after this command returns and then relaunches.
        runtime.restored = true;
        Ok(restored)
    }
}

/// The main webview supplies its current localStorage preferences on each tick, including in the
/// tray. A newly mounted webview also checks immediately so an overdue run can catch up on launch.
pub fn start(app: tauri::AppHandle) {
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(CHECK_INTERVAL).await;
            let _ = app.emit_to("main", "auto-backup-tick", ());
        }
    });
}

type App<'a> = State<'a, Arc<AppState>>;
type Automatic<'a> = State<'a, Arc<AutoBackup>>;

#[tauri::command]
pub async fn auto_backup_status(
    state: App<'_>,
    automatic: Automatic<'_>,
) -> Result<Status, String> {
    let db = state.db.clone();
    let automatic = automatic.inner().clone();
    tauri::async_runtime::spawn_blocking(move || automatic.status(&db))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn set_auto_backup(
    state: App<'_>,
    automatic: Automatic<'_>,
    schedule: Schedule,
) -> Result<(), String> {
    let db = state.db.clone();
    let automatic = automatic.inner().clone();
    tauri::async_runtime::spawn_blocking(move || automatic.configure(&db, schedule))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn run_auto_backup(
    state: App<'_>,
    automatic: Automatic<'_>,
    web: BTreeMap<String, String>,
) -> Result<(), String> {
    let db = state.db.clone();
    let automatic = automatic.inner().clone();
    tauri::async_runtime::spawn_blocking(move || automatic.run(&db, web))
        .await
        .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_exports_stay_due_and_a_restart_can_retry() {
        let parent = tempfile::tempdir().unwrap();
        let folder = parent.path().join("missing");
        let db_path = parent.path().join("data.sqlite");
        let db = Db::open(&db_path).unwrap();
        let automatic = AutoBackup::default();
        automatic
            .configure(
                &db,
                Schedule { enabled: true, folder: folder.to_str().unwrap().into(), interval_hours: 1 },
            )
            .unwrap();
        db.set_setting("session_cookie", "private");
        automatic.run(&db, BTreeMap::new()).unwrap();
        let status = automatic.status(&db).unwrap();
        assert!(status.error.is_some());
        assert_eq!(status.last_success, None);

        drop(db);
        let db = Db::open(&db_path).unwrap();
        std::fs::create_dir(&folder).unwrap();
        let automatic = AutoBackup::default();
        let web = BTreeMap::from([("primary-theme".into(), "dark".into())]);
        automatic.run(&db, web.clone()).unwrap();
        automatic.run(&db, web.clone()).unwrap();
        let status = automatic.status(&db).unwrap();
        assert!(status.last_success.is_some());
        assert!(status.error.is_none());
        let files = std::fs::read_dir(&folder).unwrap().collect::<Result<Vec<_>, _>>().unwrap();
        assert_eq!(files.len(), 1);
        let text = std::fs::read_to_string(files[0].path()).unwrap();
        assert!(!text.contains("private"));
        let backup = backup::parse(&text).unwrap();
        assert!(backup.credentials.is_none());
        assert_eq!(backup.settings.unwrap().web, web);
    }

    #[test]
    fn due_time_survives_shutdown_and_handles_wall_clock_rollback() {
        let saved = SavedSchedule {
            schedule: Schedule { enabled: true, interval_hours: 1, ..Schedule::default() },
            last_success: Some(50_000),
        };
        assert!(!saved.is_due(53_599));
        assert!(saved.is_due(53_600));
        assert!(saved.is_due(49_999));
    }
}
