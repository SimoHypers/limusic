//! Scheduled, credential-free backups in the same format as a manual export.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tauri::{Emitter, State};
use tokio::sync::Notify;

use crate::backup::{self, Backup, Restored, AUTO_WEB_PREFS_KEY};
use crate::db::{now_secs, Db};
use crate::state::AppState;

const SCHEDULE_KEY: &str = "auto_backup_schedule";
const CHECK_INTERVAL: Duration = Duration::from_secs(30);
const RETRY_DELAY: Duration = Duration::from_secs(5 * 60);
pub const RETAINED_BACKUPS: usize = 10;
const STATUS_EVENT: &str = "auto-backup-status";

type Web = BTreeMap<String, String>;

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

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct SavedSchedule {
    schedule: Schedule,
    #[serde(alias = "last_success")]
    last_success: Option<i64>,
    // Older builds used unscoped names. Only prune files with this installation's ID.
    owner: Option<u64>,
}

impl Default for SavedSchedule {
    fn default() -> Self {
        Self {
            schedule: Schedule { interval_hours: 24, ..Schedule::default() },
            last_success: None,
            owner: None,
        }
    }
}

impl SavedSchedule {
    fn load(db: &Db) -> Result<Self, String> {
        match db.try_get_setting(SCHEDULE_KEY).map_err(|e| e.to_string())? {
            Some(value) => serde_json::from_str(&value).map_err(|e| e.to_string()),
            None => Ok(Self::default()),
        }
    }

    fn save(&self, db: &Db) -> Result<(), String> {
        let value = serde_json::to_string(self).map_err(|e| e.to_string())?;
        db.try_set_setting(SCHEDULE_KEY, &value).map_err(|e| e.to_string())
    }

    fn is_due(&self, now: i64) -> bool {
        // Interval changes use the previous successful run as their anchor.
        self.schedule.enabled
            && self.last_success.is_none_or(|last| {
                now < last
                    || now.saturating_sub(last) >= i64::from(self.schedule.interval_hours) * 3_600
            })
    }
}

#[derive(PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    schedule: Schedule,
    last_success: Option<i64>,
    error: Option<String>,
    paused_for_restore: bool,
    retained_backups: usize,
}

#[derive(Default)]
struct Runtime {
    saved: SavedSchedule,
    retry_after: Option<Instant>,
    error: Option<String>,
    inspect_folder: bool,
    pending_success: bool,
}

#[derive(Default)]
struct WebPrefs {
    snapshot: Option<Web>,
    restoring: bool,
}

#[derive(Default)]
pub struct AutoBackup {
    // All file operations, schedule edits, and restores are serialized. Status reads only the
    // short-lived runtime lock and can finish while an export is writing to a slow drive.
    operation: Mutex<()>,
    runtime: Mutex<Runtime>,
    web: Mutex<WebPrefs>,
    wake: Notify,
}

impl AutoBackup {
    pub fn new(db: &Db) -> Self {
        let mut runtime = Runtime { inspect_folder: true, ..Runtime::default() };
        match SavedSchedule::load(db) {
            Ok(saved) => runtime.saved = saved,
            Err(error) => {
                tracing::warn!(%error, "could not load automatic backup schedule");
                runtime.error = Some(error);
            }
        }
        let snapshot = match db.try_get_setting(AUTO_WEB_PREFS_KEY) {
            Ok(Some(value)) => match serde_json::from_str(&value) {
                Ok(snapshot) => Some(snapshot),
                Err(error) => {
                    tracing::warn!(%error, "could not decode backup web preferences");
                    None
                }
            },
            Ok(None) => None,
            Err(error) => {
                tracing::warn!(%error, "could not load backup web preferences");
                None
            }
        };
        Self {
            runtime: Mutex::new(runtime),
            web: Mutex::new(WebPrefs { snapshot, restoring: false }),
            ..Self::default()
        }
    }

    fn status(&self) -> Status {
        let restoring = self.web.lock().unwrap().restoring;
        let runtime = self.runtime.lock().unwrap();
        Status {
            schedule: runtime.saved.schedule.clone(),
            last_success: runtime.saved.last_success,
            error: runtime.error.clone(),
            paused_for_restore: restoring,
            retained_backups: RETAINED_BACKUPS,
        }
    }

    fn configure(&self, db: &Db, schedule: Schedule) -> Result<(), String> {
        schedule.validate()?;
        let _operation = self.operation.lock().unwrap();
        let mut saved = self.runtime.lock().unwrap().saved.clone();
        let mut changed = saved.schedule != schedule;
        if schedule.enabled && saved.owner.is_none() {
            saved.owner = Some(rand::random());
            changed = true;
        }
        if changed || self.runtime.lock().unwrap().error.is_some() {
            if saved.schedule.folder != schedule.folder
                || (!saved.schedule.enabled && schedule.enabled)
            {
                saved.last_success = None;
            }
            saved.schedule = schedule;
            saved.save(db)?;
            *self.runtime.lock().unwrap() =
                Runtime { saved, inspect_folder: true, ..Runtime::default() };
        }
        self.wake.notify_one();
        Ok(())
    }

    fn sync_web(&self, db: &Db, snapshot: Web, restored: bool) -> Result<(), String> {
        let mut web = self.web.lock().unwrap();
        if web.restoring && !restored {
            return Ok(());
        }
        if web.snapshot.as_ref() == Some(&snapshot) {
            return Ok(());
        }
        let value = serde_json::to_string(&snapshot).map_err(|e| e.to_string())?;
        db.try_set_setting(AUTO_WEB_PREFS_KEY, &value).map_err(|e| e.to_string())?;
        let wake = web.snapshot.is_none() || web.restoring;
        web.snapshot = Some(snapshot);
        web.restoring = false;
        if wake {
            self.wake.notify_one();
        }
        Ok(())
    }

    fn run(&self, db: &Db) {
        let _operation = self.operation.lock().unwrap();
        let (mut saved, inspect_folder, mut pending_success) = {
            let runtime = self.runtime.lock().unwrap();
            if !runtime.saved.schedule.enabled
                || runtime.retry_after.is_some_and(|time| Instant::now() < time)
            {
                return;
            }
            (runtime.saved.clone(), runtime.inspect_folder, runtime.pending_success)
        };
        let due = saved.is_due(now_secs());
        if !due && !inspect_folder {
            return;
        }
        let web = self.web.lock().unwrap().snapshot.clone();
        if due && web.is_none() {
            return;
        }
        let result = self.run_in_folder(db, &mut saved, &mut pending_success, web.filter(|_| due));
        let mut runtime = self.runtime.lock().unwrap();
        runtime.saved = saved;
        runtime.pending_success = pending_success;
        runtime.inspect_folder = result.is_err();
        runtime.retry_after = result.as_ref().err().map(|_| Instant::now() + RETRY_DELAY);
        runtime.error = result.err();
        if let Some(error) = &runtime.error {
            tracing::warn!(%error, "automatic backup needs attention");
        }
    }

    fn run_in_folder(
        &self,
        db: &Db,
        saved: &mut SavedSchedule,
        pending_success: &mut bool,
        web: Option<Web>,
    ) -> Result<(), String> {
        saved.schedule.validate()?;
        if *pending_success {
            saved.save(db)?;
            *pending_success = false;
        }
        if saved.owner.is_none() {
            // Persist identity before writing any file, including on upgrade from the PR's
            // original schedule format.
            saved.owner = Some(rand::random());
            if let Err(error) = saved.save(db) {
                saved.owner = None;
                return Err(error);
            }
        }
        let prefix = format!("limusic-auto-backup-{:016x}-", saved.owner.unwrap());
        let folder = Path::new(&saved.schedule.folder);
        let mut files = BackupFiles::read(folder, &prefix).map_err(|e| e.to_string())?;
        // Recover an interrupted or failed prune first. This also bounds growth if the oldest
        // file has become undeletable: keep the current copies and retry without adding more.
        files.prune().map_err(|e| format!("Could not remove old backups: {e}"))?;
        if let Some(web) = web {
            let kinds = backup::KINDS.into_iter().filter(|kind| *kind != "credentials");
            let kinds = kinds.map(str::to_owned).collect::<Vec<_>>();
            let backup = backup::export(db, &kinds, web)?;
            let sequence = files.next_sequence()?;
            let path =
                folder.join(format!("{prefix}{sequence:020}-{:016x}.json", rand::random::<u64>()));
            backup::write_file(&path, &backup, false)?;
            files.0.push((sequence, path));

            // Retry recording this success if SQLite rejects the write. Keep the new anchor in
            // memory so a failing settings write does not create another copy every five minutes.
            saved.last_success = Some(now_secs());
            *pending_success = true;
            saved.save(db)?;
            *pending_success = false;
            files.prune().map_err(|e| format!("Could not remove old backups: {e}"))?;
        }
        Ok(())
    }

    pub fn restore(&self, db: &Db, backup: &Backup, kinds: &[String]) -> Result<Restored, String> {
        let _operation = self.operation.lock().unwrap();
        let mut web = self.web.lock().unwrap();
        let restored = backup::restore(db, backup, kinds)?;
        if restored.web.is_some() {
            // Only Settings restores replace the web preferences. Wait for the main window to
            // apply them, or for the next launch to supply a new snapshot from localStorage.
            *web = WebPrefs { snapshot: None, restoring: true };
            self.wake.notify_one();
        }
        Ok(restored)
    }
}

struct BackupFiles(Vec<(u64, PathBuf)>);

impl BackupFiles {
    fn read(folder: &Path, prefix: &str) -> io::Result<Self> {
        let mut files = Vec::new();
        for entry in fs::read_dir(folder)? {
            let entry = entry?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            let Some((sequence, suffix)) = name
                .strip_prefix(prefix)
                .and_then(|name| name.strip_suffix(".json"))
                .and_then(|name| name.split_once('-'))
            else {
                continue;
            };
            if sequence.len() == 20
                && sequence.bytes().all(|b| b.is_ascii_digit())
                && suffix.len() == 16
                && suffix.bytes().all(|b| b.is_ascii_hexdigit())
                && entry.file_type()?.is_file()
            {
                if let Ok(sequence) = sequence.parse::<u64>() {
                    files.push((sequence, entry.path()));
                }
            }
        }
        files.sort_unstable();
        Ok(Self(files))
    }

    fn next_sequence(&self) -> Result<u64, String> {
        let previous = self.0.last().map_or(0, |(sequence, _)| *sequence);
        previous.checked_add(1).ok_or_else(|| "Backup sequence is exhausted".into())
    }

    fn prune(&mut self) -> io::Result<()> {
        let excess = self.0.len().saturating_sub(RETAINED_BACKUPS);
        for (_, path) in self.0.iter().take(excess) {
            match fs::remove_file(path) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }
        self.0.drain(..excess);
        Ok(())
    }
}

pub fn start(app: tauri::AppHandle, automatic: Arc<AutoBackup>, db: Arc<Db>) {
    tauri::async_runtime::spawn(async move {
        let mut previous = None::<Status>;
        loop {
            let worker = automatic.clone();
            let db = db.clone();
            match tauri::async_runtime::spawn_blocking(move || worker.run(&db)).await {
                Ok(()) => {
                    let status = automatic.status();
                    if previous.as_ref() != Some(&status) {
                        let previous_error =
                            previous.as_ref().and_then(|status| status.error.as_ref());
                        if let Some(error) = status.error.as_ref().filter(|error| {
                            status.schedule.enabled && Some(*error) != previous_error
                        }) {
                            let _ = app.emit_to("main", "auto-backup-failed", error);
                        }
                        let _ = app.emit_to("main", STATUS_EVENT, ());
                        previous = Some(status);
                    }
                }
                Err(error) => tracing::error!(%error, "automatic backup worker failed"),
            }
            tokio::select! {
                () = automatic.wake.notified() => {}
                () = tokio::time::sleep(CHECK_INTERVAL) => {}
            }
        }
    });
}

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
    web: Web,
    restored: bool,
) -> Result<(), String> {
    let db = state.db.clone();
    let automatic = automatic.inner().clone();
    tauri::async_runtime::spawn_blocking(move || automatic.sync_web(&db, web, restored))
        .await
        .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn schedule(folder: &Path) -> Schedule {
        Schedule { enabled: true, folder: folder.to_str().unwrap().into(), interval_hours: 1 }
    }

    fn web() -> Web {
        BTreeMap::from([("primary-theme".into(), "dark".into())])
    }

    #[test]
    fn failed_exports_retry_on_restart_with_cached_web_preferences() {
        let parent = tempfile::tempdir().unwrap();
        let folder = parent.path().join("missing");
        let db_path = parent.path().join("data.sqlite");
        let db = Db::open(&db_path).unwrap();
        let automatic = AutoBackup::new(&db);
        automatic.configure(&db, schedule(&folder)).unwrap();
        automatic.sync_web(&db, web(), false).unwrap();
        db.set_setting("session_cookie", "private");

        automatic.run(&db);
        let status = automatic.status();
        assert!(status.error.is_some());
        assert_eq!(status.last_success, None);

        drop(db);
        let db = Db::open(&db_path).unwrap();
        fs::create_dir(&folder).unwrap();
        let automatic = AutoBackup::new(&db);
        // No webview command is needed to run after reopening.
        automatic.run(&db);
        automatic.run(&db);
        let status = automatic.status();
        assert!(status.last_success.is_some());
        assert!(status.error.is_none());
        let files = fs::read_dir(&folder).unwrap().collect::<Result<Vec<_>, _>>().unwrap();
        assert_eq!(files.len(), 1);
        let text = fs::read_to_string(files[0].path()).unwrap();
        assert!(!text.contains("private"));
        let backup = backup::parse(&text).unwrap();
        assert!(backup.credentials.is_none());
        assert_eq!(backup.settings.unwrap().web, web());
    }

    #[test]
    fn a_failed_success_timestamp_write_retries_without_publishing_a_duplicate() {
        let folder = tempfile::tempdir().unwrap();
        let db = Db::open(Path::new(":memory:")).unwrap();
        let automatic = AutoBackup::new(&db);
        automatic.configure(&db, schedule(folder.path())).unwrap();
        automatic.sync_web(&db, web(), false).unwrap();
        db.in_transaction(|conn| {
            conn.execute_batch(
                "CREATE TRIGGER reject_schedule BEFORE UPDATE ON settings
                 WHEN NEW.key = 'auto_backup_schedule'
                 BEGIN SELECT RAISE(FAIL, 'test write failure'); END;",
            )
        })
        .unwrap();

        automatic.run(&db);
        assert!(automatic.status().error.is_some());
        assert!(automatic.status().last_success.is_some());
        assert!(SavedSchedule::load(&db).unwrap().last_success.is_none());
        db.in_transaction(|conn| conn.execute_batch("DROP TRIGGER reject_schedule")).unwrap();
        automatic.runtime.lock().unwrap().retry_after = None;
        automatic.run(&db);

        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 1);
        assert_eq!(SavedSchedule::load(&db).unwrap().last_success, automatic.status().last_success);
        assert!(automatic.status().error.is_none());
    }

    #[test]
    fn changing_the_interval_keeps_the_anchor_and_changing_the_folder_resets_it() {
        let first = tempfile::tempdir().unwrap();
        let second = tempfile::tempdir().unwrap();
        let db = Db::open(Path::new(":memory:")).unwrap();
        let automatic = AutoBackup::new(&db);
        automatic.configure(&db, schedule(first.path())).unwrap();
        automatic.sync_web(&db, web(), false).unwrap();
        automatic.run(&db);
        let success = automatic.status().last_success;
        assert!(success.is_some());

        automatic.configure(&db, Schedule { interval_hours: 2, ..schedule(first.path()) }).unwrap();
        assert_eq!(automatic.status().last_success, success);
        automatic.configure(&db, schedule(second.path())).unwrap();
        assert_eq!(automatic.status().last_success, None);
        automatic.run(&db);
        assert!(automatic.status().last_success.is_some());
        assert_eq!(fs::read_dir(first.path()).unwrap().count(), 1);
        assert_eq!(fs::read_dir(second.path()).unwrap().count(), 1);
    }

    #[test]
    fn only_a_settings_restore_pauses_until_new_web_preferences_are_cached() {
        let folder = tempfile::tempdir().unwrap();
        let db = Db::open(Path::new(":memory:")).unwrap();
        let automatic = AutoBackup::new(&db);
        automatic.configure(&db, schedule(folder.path())).unwrap();
        automatic.sync_web(&db, web(), false).unwrap();
        let imported =
            backup::export(&db, &["settings".into(), "history".into()], Web::new()).unwrap();
        automatic.restore(&db, &imported, &["history".into()]).unwrap();
        assert!(!automatic.status().paused_for_restore);
        automatic.restore(&db, &imported, &["settings".into()]).unwrap();

        automatic.sync_web(&db, web(), false).unwrap();
        automatic.run(&db);
        assert!(automatic.status().paused_for_restore);
        assert_eq!(db.try_get_setting(AUTO_WEB_PREFS_KEY).unwrap(), None);
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 0);

        automatic.sync_web(&db, Web::new(), true).unwrap();
        automatic.run(&db);
        assert!(!automatic.status().paused_for_restore);
        assert!(automatic.status().last_success.is_some());
    }

    #[test]
    fn retention_recovers_after_interruption_and_prunes_only_this_installations_files() {
        let folder = tempfile::tempdir().unwrap();
        let db = Db::open(Path::new(":memory:")).unwrap();
        let automatic = AutoBackup::new(&db);
        automatic.configure(&db, schedule(folder.path())).unwrap();
        automatic.sync_web(&db, web(), false).unwrap();
        let owner = SavedSchedule::load(&db).unwrap().owner.unwrap();
        let prefix = format!("limusic-auto-backup-{owner:016x}-");
        let owned =
            |sequence| folder.path().join(format!("{prefix}{sequence:020}-0000000000000000.json"));
        for sequence in 1..=RETAINED_BACKUPS as u64 + 1 {
            fs::write(owned(sequence), b"previous backup").unwrap();
        }
        let unrelated = [
            "manual-export.json".to_owned(),
            format!(
                "limusic-auto-backup-{:016x}-00000000000000000001-0000000000000000.json",
                !owner
            ),
            "limusic-auto-backup-1700000000-0000000000000000.json".to_owned(),
            format!("{prefix}00000000000000000000-0000000000000000.partial"),
        ];
        for name in &unrelated {
            fs::write(folder.path().join(name), b"untouched").unwrap();
        }
        fs::create_dir(owned(0)).unwrap();

        automatic.run(&db);
        let files = BackupFiles::read(folder.path(), &prefix).unwrap();
        assert_eq!(files.0.len(), RETAINED_BACKUPS);
        assert!(!owned(1).exists());
        assert!(!owned(2).exists());
        assert!(owned(3).exists());
        assert!(owned(0).is_dir());
        for name in unrelated {
            assert_eq!(fs::read(folder.path().join(name)).unwrap(), b"untouched");
        }
        let text = fs::read_to_string(&files.0.last().unwrap().1).unwrap();
        assert_eq!(backup::parse(&text).unwrap().settings.unwrap().web, web());
    }

    #[test]
    fn older_schedule_json_loads_and_serializes_with_consistent_casing() {
        let saved: SavedSchedule = serde_json::from_str(
            r#"{"schedule":{"enabled":true,"folder":"","intervalHours":1},"last_success":50000}"#,
        )
        .unwrap();
        assert!(!saved.is_due(53_599));
        assert!(saved.is_due(53_600));
        assert!(saved.is_due(49_999));
        assert!(saved.owner.is_none());
        let json = serde_json::to_value(saved).unwrap();
        assert_eq!(json["lastSuccess"], 50_000);
        assert!(json.get("last_success").is_none());
    }
}
