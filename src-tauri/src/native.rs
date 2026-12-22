//! The new Limusic, from this side (D119 in `native/DECISIONS.md`, on `feat/gpui-native`).
//!
//! It is this app's next update. The update check asks the `native` channel first and offers what is
//! there like any update, to the share of installs its manifest's `rollout` names. Update has this
//! app's own updater install it (the same signing key; its installer keys are the ones the plugin
//! tries first) and starts it: in this app's place on Linux (the AppImage) and macOS (the `.app`),
//! beside it on Windows. From then on every launch of this app is handed to the native one, until its
//! Back to the classic app deletes `native_front`. While the channel holds a beta, Settings > About
//! has a Try row for it too.
//!
//! The contract with the native app, which changes in both at once:
//! - `limusic-native --self-check` prints its version and exits. A missing library stops it at
//!   the loader instead (exit 127), so a download is run with it before it replaces anything.
//! - `native_front` = `native`: written here once the install has started, deleted by Back.
//!   `native_exe`: what starts the native copy, written by it at every launch. Neither is a
//!   preference, so neither is ever in a backup (`backup.rs` keeps an allow list).
//! - `LIMUSIC_SWITCH=<pid>`: the copy started on our way out waits for this pid to exit before it
//!   claims the single-instance name and the profile.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

pub const FRONT_KEY: &str = "native_front";
pub const EXE_KEY: &str = "native_exe";
/// This install's place in the rollout, 0 to 99, drawn once.
const SLOT_KEY: &str = "native_rollout_slot";
/// The last version Update got onto this machine, run or refused: the quiet check does not offer it
/// again to someone who came back from it, or whose system cannot run it. A newer one is offered.
const TRIED_KEY: &str = "native_tried";
const SWITCH: &str = "LIMUSIC_SWITCH";
/// The native app's update channel: a prerelease holding nothing but this file.
const MANIFEST: &str = "https://github.com/SimoHypers/limusic/releases/download/native/latest.json";

/// Why a launch was not handed over, for the log once it exists (`hand_over` runs before it).
pub static NOT_HANDED: OnceLock<String> = OnceLock::new();

/// This system's installer in the native channel, which carries no other key.
fn key() -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => Some("linux-x86_64-appimage"),
        ("windows", "x86_64") => Some("windows-x86_64-nsis"),
        ("macos", "aarch64") => Some("darwin-aarch64-app"),
        _ => None,
    }
}

/// The manifest, with a query GitHub ignores: its edge caches the redirect for up to an hour
/// (`check_beta_update`).
fn manifest_url() -> String {
    format!("{MANIFEST}?t={}", crate::db::now_secs())
}

/// What the update check and Settings > About offer.
#[derive(Debug, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Offer {
    version: String,
    /// The installer itself, for a build that cannot switch by itself and links to it instead.
    url: String,
    can_switch: bool,
    /// The quiet update check may offer it here. Pressing Check for updates does not wait for it.
    due: bool,
}

/// This install, as the rollout sees it.
struct Install {
    beta: bool,
    slot: u64,
    tried: Option<String>,
    can_switch: bool,
}

/// The manifest's `rollout` holds, per installer key, the percent of installs the update is offered
/// to: `{"rollout": {"windows-x86_64-nsis": 25}}`. None there means nobody yet. The beta channel does
/// not wait for it, and is the only one offered a beta.
fn offer(manifest: &serde_json::Value, key: &str, here: Install) -> Option<Offer> {
    let version = manifest["version"].as_str()?.trim_start_matches('v').to_owned();
    let url = manifest["platforms"][key]["url"].as_str()?.to_owned();
    let percent = manifest["rollout"][key].as_u64().unwrap_or(0);
    let due = here.tried.as_deref() != Some(&*version)
        && (here.beta || (!version.contains('-') && here.slot < percent));
    Some(Offer { version, url, can_switch: here.can_switch, due })
}

/// This install's slot, drawn the first time it is asked for.
fn slot(db: &crate::db::Db) -> u64 {
    use rand::Rng;
    let kept = db.get_setting(SLOT_KEY).and_then(|s| s.parse().ok()).filter(|s| *s < 100);
    kept.unwrap_or_else(|| {
        let drawn = rand::thread_rng().gen_range(0..100u64);
        db.set_setting(SLOT_KEY, &drawn.to_string());
        drawn
    })
}

/// Whether Update can do the whole job: this updater installs here (the AppImage, Windows, macOS)
/// and this is not a dev build. A package's binary or a dev build gets the download instead.
fn can_switch(app: &tauri::AppHandle) -> bool {
    !tauri::is_dev() && crate::commands::can_self_update(app.clone())
}

/// The native app this system can take, or none when the channel has no build for it.
#[tauri::command]
pub async fn native_offer(
    app: tauri::AppHandle,
    state: tauri::State<'_, std::sync::Arc<crate::state::AppState>>,
) -> Result<Option<Offer>, String> {
    let Some(key) = key() else { return Ok(None) };
    let manifest: serde_json::Value = crate::http::client()
        .get(manifest_url())
        .header("User-Agent", concat!("Limusic/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(15))
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|e| e.to_string())?
        .json()
        .await
        .map_err(|e| e.to_string())?;
    let db = &state.db;
    let here = Install {
        beta: db.get_setting("update_channel").as_deref() == Some("beta"),
        slot: slot(db),
        tried: db.get_setting(TRIED_KEY),
        can_switch: can_switch(&app),
    };
    Ok(offer(&manifest, key, here))
}

/// Why Update stopped. `self_check`: the download does not run on this system (`detail` is the
/// loader's line), and nothing was replaced.
#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Failure {
    self_check: bool,
    detail: String,
}

impl<E: std::fmt::Display> From<E> for Failure {
    fn from(e: E) -> Self {
        Failure { self_check: false, detail: e.to_string() }
    }
}

/// Update to it: download the native build (progress as `native-progress`, in percent), check it runs
/// here, install it through the updater and start it, then quit. On Windows the plugin quits for
/// us once the native setup is running, and the setup starts the app when it is done.
#[tauri::command]
pub async fn try_native(
    app: tauri::AppHandle,
    state: tauri::State<'_, std::sync::Arc<crate::state::AppState>>,
) -> Result<(), Failure> {
    use tauri::Emitter;
    use tauri_plugin_updater::UpdaterExt;
    let key = key().ok_or("the new Limusic has no build for this system")?;
    if !can_switch(&app) {
        return Err("this install cannot switch by itself".into());
    }
    // A copy that is still installed (on Windows Back leaves it in place) is started as it is:
    // downloading it again would only reinstall it over itself. Its own updater keeps it current.
    if let Some(exe) = installed(state.db.get_setting(EXE_KEY)) {
        if start_switched(&exe).is_ok() {
            state.db.set_setting(FRONT_KEY, "native");
            app.exit(0);
            return Ok(());
        }
    }
    let builder = app.updater_builder();
    // Windows: the plugin ends this process once the setup runs, after this hook: the row goes in
    // only once the setup is unpacked and starting. A setup that then fails leaves `native_exe`
    // unset, and `hand_over` starts this app as usual.
    #[cfg(windows)]
    let builder = builder.on_before_exit({
        let st = state.inner().clone();
        move || st.db.set_setting(FRONT_KEY, "native")
    });
    let update = builder
        .endpoints(vec![tauri::Url::parse(&manifest_url())?])?
        .target(key)
        // Whatever the channel names: it only moves forward, and it is ahead of this app anyway.
        .version_comparator(|_, _| true)
        // The native setup with no wizard. The plugin's own /UPDATE has it start the app when done.
        .installer_arg("/S")
        .build()?
        .check()
        .await?
        .ok_or("the new Limusic's channel offered nothing")?;
    let (mut got, mut shown) = (0u64, None);
    let bytes = update
        .download(
            |chunk, total| {
                got += chunk as u64;
                if let Some(total) = total {
                    let percent = (got * 100 / total.max(1)).min(100);
                    if shown != Some(percent) {
                        shown = Some(percent);
                        let _ = app.emit("native-progress", percent);
                    }
                }
            },
            || {},
        )
        .await?;
    state.db.set_setting(TRIED_KEY, update.version.trim_start_matches('v'));
    // 100 also when the size was unknown: the UI reads it as "installing".
    let _ = app.emit("native-progress", 100);

    #[cfg(target_os = "linux")]
    let bytes = {
        use tauri::Manager;
        let appimage = PathBuf::from(app.env().appimage.ok_or("this is not an AppImage")?);
        let (checked, bytes) =
            tauri::async_runtime::spawn_blocking(move || (self_check(&appimage, &bytes), bytes))
                .await?;
        checked.map_err(|detail| Failure { self_check: true, detail })?;
        bytes
    };
    finish(&app, &state.db, &update, &bytes)
}

/// Installs the checked build, marks the native app as the front and starts it.
fn finish(
    app: &tauri::AppHandle,
    db: &crate::db::Db,
    update: &tauri_plugin_updater::Update,
    bytes: &[u8],
) -> Result<(), Failure> {
    // Windows: `install` ends this process (the row went in from `on_before_exit`).
    #[cfg(windows)]
    {
        let _ = (app, db);
        update.install(bytes)?;
        Ok(())
    }
    #[cfg(not(windows))]
    {
        // The .app the install swaps, named while it is still ours.
        let target = own_launch_path().ok_or("no path for this app")?;
        update.install(bytes)?;
        db.set_setting(FRONT_KEY, "native");
        start_switched(&target).map_err(|e| {
            format!("the new Limusic is installed but did not start ({e}): open Limusic again")
        })?;
        app.exit(0);
        Ok(())
    }
}

/// Runs the downloaded AppImage with `--self-check`, written beside ours: the same filesystem,
/// and a place this user can run programs from, which /tmp may not be. Err holds what to show.
#[cfg(target_os = "linux")]
fn self_check(appimage: &Path, bytes: &[u8]) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let probe = appimage.with_file_name(".limusic-native-check.AppImage");
    let result = (|| {
        std::fs::write(&probe, bytes).map_err(|e| format!("{}: {e}", probe.display()))?;
        std::fs::set_permissions(&probe, std::fs::Permissions::from_mode(0o755))
            .map_err(|e| e.to_string())?;
        let mut child = command(&probe)
            .arg("--self-check")
            // AppImageLauncher's binfmt handler would otherwise ask to integrate the probe in a
            // dialog nobody expects, and the check times out behind it.
            .env("APPIMAGELAUNCHER_DISABLE", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| e.to_string())?;
        let status = wait(&mut child, Duration::from_secs(15));
        if status.is_none() {
            let _ = child.kill();
        }
        let out = child.wait_with_output().map_err(|e| e.to_string())?;
        match status {
            // Its version line too: a build from before the self-check would not print it, and
            // could exit 0 just by handing the launch to this running app.
            Some(s) if s.success() && out.stdout.starts_with(b"limusic-native ") => Ok(()),
            Some(s) if s.success() => Err("this build is too old to switch to".into()),
            Some(s) => Err(loader_message(&String::from_utf8_lossy(&out.stderr))
                .unwrap_or_else(|| s.to_string())),
            None => Err("it did not answer within 15 seconds".into()),
        }
    })();
    let _ = std::fs::remove_file(&probe);
    result
}

/// The line worth showing from a start that failed: the loader's missing library, else the last.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn loader_message(stderr: &str) -> Option<String> {
    let mut lines = stderr.lines().map(str::trim).filter(|l| !l.is_empty());
    let last = lines.clone().next_back();
    lines.find(|l| l.contains("error while loading shared libraries")).or(last).map(str::to_owned)
}

/// `child`'s exit status, or None when it is still running after `limit`.
fn wait(child: &mut std::process::Child, limit: Duration) -> Option<std::process::ExitStatus> {
    let end = Instant::now() + limit;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status),
            Ok(None) if Instant::now() < end => std::thread::sleep(Duration::from_millis(50)),
            _ => return None,
        }
    }
}

/// A program started from here, without what this AppImage's runtime set up for us: AppRun puts
/// the bundled libraries first on LD_LIBRARY_PATH and points GTK, GIO and GStreamer into the mount,
/// which the native app must not load and which goes away when we exit; and the runtime's
/// keep-alive pipe, inherited, would keep that mount up for as long as the child runs. Outside an
/// AppImage there is nothing to take out.
fn command(program: &Path) -> Command {
    let mut cmd = Command::new(program);
    cmd.env_remove(SWITCH).env_remove(crate::RESTARTED_ENV);
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::process::CommandExt;
        if let Some(dir) = std::env::var_os("APPDIR") {
            for (key, value) in std::env::vars_os() {
                match outside(&value, &dir) {
                    Some(kept) if kept.is_empty() => cmd.env_remove(key),
                    Some(kept) => cmd.env(key, kept),
                    None => &mut cmd,
                };
            }
        }
        for var in ["APPDIR", "APPIMAGE", "ARGV0", "OWD"] {
            cmd.env_remove(var);
        }
        // Every fd past stderr closes at exec (the runtime's pipe has no close-on-exec).
        unsafe {
            cmd.pre_exec(|| {
                libc::close_range(3, libc::c_uint::MAX, libc::CLOSE_RANGE_CLOEXEC as libc::c_int);
                Ok(())
            });
        }
    }
    cmd
}

/// `value`'s `:`-separated entries that are not under `dir`, or None when none of them is (the
/// variable is left as it is).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn outside(value: &std::ffi::OsStr, dir: &std::ffi::OsStr) -> Option<std::ffi::OsString> {
    let (value, dir) = (value.to_string_lossy(), dir.to_string_lossy());
    let inside = |e: &str| e == dir || e.strip_prefix(&*dir).is_some_and(|r| r.starts_with('/'));
    if !value.split(':').any(inside) {
        return None;
    }
    Some(
        value
            .split(':')
            .filter(|e| !e.is_empty() && !inside(e))
            .collect::<Vec<_>>()
            .join(":")
            .into(),
    )
}

/// What starts this copy, as the native app names its own in `native_exe`: the AppImage, the
/// `.app`, or the exe.
fn own_launch_path() -> Option<PathBuf> {
    #[cfg(target_os = "linux")]
    if let Some(appimage) = std::env::var_os("APPIMAGE") {
        return Some(appimage.into());
    }
    let exe = std::env::current_exe().ok()?;
    #[cfg(target_os = "macos")]
    return tauri_plugin_updater::extract_path_from_executable(&exe).ok();
    #[cfg(not(target_os = "macos"))]
    Some(exe)
}

/// The native copy `native_exe` names, when it still exists apart from this one. Only a build
/// that knows the switch writes the row, so it waits for us as `start_switched` asks. On Linux
/// and macOS Back puts this app at that path, which then names us and is not reused.
fn installed(exe: Option<String>) -> Option<PathBuf> {
    let exe = PathBuf::from(exe?).canonicalize().ok()?;
    let ours = own_launch_path().and_then(|p| p.canonicalize().ok());
    (ours.as_ref() != Some(&exe)).then_some(exe)
}

/// Starts the native copy at `target`. It waits for this process to exit.
fn start_switched(target: &Path) -> std::io::Result<()> {
    let pid = std::process::id().to_string();
    #[cfg(target_os = "macos")]
    {
        // Launch Services may still hold the old bundle's executable name after the swap.
        let _ = Command::new(
            "/System/Library/Frameworks/CoreServices.framework/Frameworks/\
             LaunchServices.framework/Support/lsregister",
        )
        .arg("-f")
        .arg(target)
        .status();
        let status = Command::new("open")
            .args(["-n", "-a"])
            .arg(target)
            .arg("--env")
            .arg(format!("{SWITCH}={pid}"))
            .status()?;
        if status.success() {
            Ok(())
        } else {
            Err(std::io::Error::other(format!("open: {status}")))
        }
    }
    #[cfg(not(target_os = "macos"))]
    command(target).env(SWITCH, pid).stdin(Stdio::null()).spawn().map(drop)
}

/// At startup, before the window and the single-instance guard, in release builds: once the user
/// moved to the new Limusic, an old taskbar pin, menu entry or package launcher still starts this
/// app, which passes the launch on. The native copy gets our arguments, and 3 s to fail: still
/// running, or done with 0 (it handed the launch to a running copy), and this process exits; an
/// error that quick (a missing library, a broken install) and this app starts as usual.
pub fn hand_over() {
    // A dev or debug build never hands over: it is the app being worked on.
    if cfg!(debug_assertions) {
        return;
    }
    let Some((front, exe)) = rows() else { return };
    if front != "native" {
        return;
    }
    let not_handed = |why: String| {
        let _ = NOT_HANDED.set(why);
    };
    let Some(exe) = exe.map(PathBuf::from).filter(|p| p.exists()) else {
        return not_handed("the new Limusic was not found".into());
    };
    let canonical = |p: &Path| p.canonicalize().ok();
    if own_launch_path().and_then(|p| canonical(&p)) == canonical(&exe) {
        return not_handed(format!("{} is this app again", exe.display()));
    }
    // macOS: the bundle's binary, not `open`, which answers as soon as Launch Services took the
    // request: a native app dying at its start (a missing dylib) would still close this one.
    #[cfg(target_os = "macos")]
    let Some(program) = bundle_binary(&exe) else {
        return not_handed(format!("{} names no binary", exe.display()));
    };
    #[cfg(not(target_os = "macos"))]
    let program = exe.clone();
    let mut cmd = command(&program);
    cmd.args(std::env::args_os().skip(1)).stdin(Stdio::null());
    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(e) => return not_handed(format!("{}: {e}", exe.display())),
    };
    match wait(&mut child, Duration::from_secs(3)) {
        Some(status) if !status.success() => {
            not_handed(format!("{} exited with {status}", exe.display()))
        }
        _ => std::process::exit(0),
    }
}

/// The binary a `.app` runs, as its XML Info.plist names it (both apps' bundles carry one).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn bundle_binary(app: &Path) -> Option<PathBuf> {
    let plist = std::fs::read_to_string(app.join("Contents/Info.plist")).ok()?;
    let after = plist.split_once("<key>CFBundleExecutable</key>")?.1;
    let name = after.split_once("<string>")?.1.split_once("</string>")?.0.trim();
    (!name.is_empty()).then(|| app.join("Contents/MacOS").join(name))
}

/// `native_front` and `native_exe`, read straight from the profile: the app has not opened it yet.
fn rows() -> Option<(String, Option<String>)> {
    // Tauri's app_data_dir for our identifier, as the native app finds the same profile.
    let path = dirs::data_dir()?.join("com.limusic.desktop").join("limusic.sqlite");
    let flags =
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let conn = rusqlite::Connection::open_with_flags(path, flags).ok()?;
    let get = |key: &str| {
        conn.query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| r.get(0)).ok()
    };
    Some((get(FRONT_KEY)?, get(EXE_KEY)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn install(beta: bool, slot: u64, tried: Option<&str>) -> Install {
        Install { beta, slot, tried: tried.map(str::to_owned), can_switch: true }
    }

    #[test]
    fn the_offer_is_this_systems_installer() {
        let m = serde_json::json!({
            "version": "v2.0.0-beta.1",
            "platforms": {
                "linux-x86_64-appimage": { "url": "https://x/n.AppImage", "signature": "s" },
            }
        });
        assert_eq!(
            offer(&m, "linux-x86_64-appimage", install(true, 0, None)),
            Some(Offer {
                version: "2.0.0-beta.1".into(),
                url: "https://x/n.AppImage".into(),
                can_switch: true,
                due: true
            })
        );
        assert_eq!(
            offer(&m, "windows-x86_64-nsis", install(true, 0, None)),
            None,
            "no build, no offer"
        );
    }

    #[test]
    fn the_quiet_offer_follows_the_rollout() {
        let manifest = |version: &str, rollout: serde_json::Value| {
            serde_json::json!({
                "version": version,
                "rollout": rollout,
                "platforms": { "windows-x86_64-nsis": { "url": "u" } },
            })
        };
        let due = |m: &serde_json::Value, here| offer(m, "windows-x86_64-nsis", here).unwrap().due;
        let quarter = manifest("2.0.0", serde_json::json!({ "windows-x86_64-nsis": 25 }));
        assert!(due(&quarter, install(false, 24, None)));
        assert!(!due(&quarter, install(false, 25, None)));
        assert!(due(&quarter, install(true, 99, None)), "the beta channel does not wait");
        assert!(!due(&quarter, install(true, 0, Some("2.0.0"))), "came back from it, or refused");
        assert!(due(&quarter, install(false, 0, Some("2.0.0-beta.4"))), "a newer one is offered");
        let all = manifest("2.0.0", serde_json::json!({ "windows-x86_64-nsis": 100 }));
        assert!(due(&all, install(false, 99, None)));
        // No dial, another system's dial, or a dial that is no number: nobody.
        for rollout in [
            serde_json::Value::Null,
            serde_json::json!({ "darwin-aarch64-app": 100 }),
            serde_json::json!({ "windows-x86_64-nsis": "100" }),
        ] {
            assert!(!due(&manifest("2.0.0", rollout), install(false, 0, None)));
        }
        let beta = manifest("2.0.0-beta.4", serde_json::json!({ "windows-x86_64-nsis": 100 }));
        assert!(!due(&beta, install(false, 0, None)), "a beta is for the beta channel");
        assert!(due(&beta, install(true, 99, None)));
    }

    #[test]
    fn an_install_keeps_its_slot() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::Db::open(&dir.path().join("t.sqlite")).unwrap();
        let first = slot(&db);
        assert!(first < 100);
        assert_eq!(slot(&db), first);
        db.set_setting(SLOT_KEY, "7");
        assert_eq!(slot(&db), 7);
    }

    #[test]
    fn the_loader_line_is_what_a_failed_check_shows() {
        let stderr = "\nsome warning\n/tmp/.mount_x/usr/bin/limusic-native: error while loading \
                      shared libraries: libmpv.so.2: cannot open shared object file\n";
        assert!(loader_message(stderr)
            .unwrap()
            .ends_with("libmpv.so.2: cannot open shared object file"));
        assert_eq!(loader_message("a\nlast words\n\n").as_deref(), Some("last words"));
        assert_eq!(loader_message(" \n"), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_download_that_cannot_start_is_refused_and_removed() {
        let dir = tempfile::tempdir().unwrap();
        let ours = dir.path().join("limusic.AppImage");
        let broken = b"#!/bin/sh\necho 'limusic-native: error while loading shared libraries: \
            libmpv.so.2: cannot open shared object file' >&2\nexit 127\n";
        assert!(self_check(&ours, broken).unwrap_err().contains("libmpv.so.2"));
        let fine = b"#!/bin/sh\n[ \"$1$APPIMAGELAUNCHER_DISABLE\" = --self-check1 ] && echo limusic-native 2.0.0\n";
        assert_eq!(self_check(&ours, fine), Ok(()));
        assert!(self_check(&ours, b"#!/bin/sh\nexit 0\n").is_err(), "no version line");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0, "the probe is gone");
    }

    #[test]
    fn an_installed_copy_is_reused_unless_it_is_gone_or_this_app() {
        let dir = tempfile::tempdir().unwrap();
        let beta = dir.path().join("limusic-native.exe");
        std::fs::write(&beta, b"").unwrap();
        let path = |p: &Path| Some(p.to_string_lossy().into_owned());
        assert_eq!(installed(path(&beta)), beta.canonicalize().ok());
        assert_eq!(installed(path(&dir.path().join("uninstalled.exe"))), None);
        assert_eq!(installed(None), None, "never switched");
        let ours = std::env::current_exe().unwrap();
        assert_eq!(installed(path(&ours)), None, "Back put this app at its path");
    }

    #[test]
    fn a_bundle_names_its_binary() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("limusic.app");
        std::fs::create_dir_all(app.join("Contents")).unwrap();
        let plist =
            "<dict>\n\t<key>CFBundleExecutable</key>\n\t<string>limusic-native</string>\n</dict>";
        std::fs::write(app.join("Contents/Info.plist"), plist).unwrap();
        assert_eq!(bundle_binary(&app), Some(app.join("Contents/MacOS/limusic-native")));
        std::fs::write(app.join("Contents/Info.plist"), "<key>CFBundleName</key>").unwrap();
        assert_eq!(bundle_binary(&app), None);
        assert_eq!(bundle_binary(&dir.path().join("gone.app")), None);
    }

    #[test]
    fn our_mount_leaves_the_environment() {
        let dir = std::ffi::OsStr::new("/tmp/.mount_limusiAb");
        let strip =
            |v: &str| outside(std::ffi::OsStr::new(v), dir).map(|s| s.into_string().unwrap());
        assert_eq!(
            strip("/tmp/.mount_limusiAb/usr/lib:/opt/mine/lib").as_deref(),
            Some("/opt/mine/lib")
        );
        assert_eq!(strip("/tmp/.mount_limusiAb//usr/lib/gtk-3.0").as_deref(), Some(""), "removed");
        assert_eq!(strip("/tmp/.mount_limusiAb").as_deref(), Some(""));
        assert_eq!(strip("/usr/share:/usr/local/share"), None, "left alone");
        assert_eq!(strip("/tmp/.mount_limusiAbc/usr/lib"), None, "another AppImage's mount");
    }
}
