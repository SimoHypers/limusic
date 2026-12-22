//! Settings ▸ General ▸ Launch on startup: the login entry (a `.desktop` file in the autostart
//! folder, a `Run` value, a LaunchAgent), through `auto-launch` as the Tauri app's plugin. Both apps
//! write the one entry, named `limusic` after the Tauri app's product name, so a shared profile is
//! never started twice at login; whichever app starts repoints it at itself (D117).
//!
//! The entry passes [`ARG`]: a launch that carries it came from login, and with Start minimized on
//! stays in the tray (`ui::open`).

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

use auto_launch::AutoLaunch;

/// What the login entry adds to the command, as in the Tauri app.
pub const ARG: &str = "--autostart";

/// The entry's name, the Tauri app's (`productName`): one entry for the two apps.
const NAME: &str = "limusic";

static AT_LOGIN: AtomicBool = AtomicBool::new(false);

/// Read once in `main`, from the arguments. Not on the copy an update starts (it replays the old
/// argv) and not after a restart (GPUI starts it with no arguments): only the login launch is one.
pub fn note_launch(args: &[String]) {
    let at_login = args.iter().any(|a| a == ARG) && !crate::update::relaunched();
    AT_LOGIN.store(at_login, Ordering::Relaxed);
}

/// Whether the system started this copy at login.
pub fn at_login() -> bool {
    AT_LOGIN.load(Ordering::Relaxed)
}

/// What the entry starts: the AppImage or a package's binary on Linux, the binary inside the install
/// folder or the `.app` elsewhere. `None` for a copy no installer put there: a cargo build would point the login at a
/// build folder, and the Tauri app refuses its dev build for the same reason.
///
/// Never `canonicalize` it: on Windows that gives `\\?\C:\…`, which ShellExecute does not open, and
/// that is what starts a `Run` value at login.
fn target() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    match crate::update::installed() {
        Some(appimage) if cfg!(target_os = "linux") => Some(appimage),
        Some(_) => Some(exe),
        None => (cfg!(target_os = "linux") && exe.starts_with("/usr")).then_some(exe),
    }
}

fn entry() -> Option<AutoLaunch> {
    let path = target()?;
    let mut b = auto_launch::AutoLaunchBuilder::new();
    b.set_app_name(NAME).set_app_path(&path.to_string_lossy()).set_args(&[ARG]);
    #[cfg(windows)]
    b.set_windows_enable_mode(auto_launch::WindowsEnableMode::CurrentUser);
    #[cfg(target_os = "macos")]
    b.set_macos_launch_mode(auto_launch::MacOSLaunchMode::LaunchAgent);
    b.build().map_err(|e| tracing::warn!("autostart: {e}")).ok()
}

/// Whether this copy can have a login entry (Settings greys the switch out otherwise).
pub fn available() -> bool {
    target().is_some()
}

/// Add or remove the login entry. Removing one that is not there is no error.
pub fn set(on: bool) -> Result<(), String> {
    let entry = entry().ok_or("not an installed copy")?;
    let res = if on {
        entry.enable()
    } else if entry.is_enabled().unwrap_or(false) {
        entry.disable()
    } else {
        Ok(())
    };
    res.map_err(|e| e.to_string())
}

/// Whether the system holds a login entry of ours, whatever the switch says.
#[cfg(windows)]
pub fn is_on() -> bool {
    entry().is_some_and(|e| e.is_enabled().unwrap_or(false))
}

/// At launch, off the main thread: an entry that exists is pointed at this copy (an AppImage that
/// moved, the Tauri app's binary when this one is in use now), and the switch is set to what the
/// system holds, so a login item removed in the system's own settings reads off. A switch that says
/// on with no entry is left alone otherwise: the user may have turned it off there on purpose.
pub fn sync(db: &limusic_core::db::Db) {
    let Some(entry) = entry() else { return };
    let on = entry.is_enabled().unwrap_or(false) && !hidden();
    if on {
        if let Err(e) = entry.enable() {
            tracing::warn!("autostart: could not repoint the login entry: {e}");
        }
    }
    db.set_setting("autostart", if on { "true" } else { "false" });
}

/// A Linux entry the desktop's own settings switched off keeps its file with `Hidden=true`, which
/// `is_enabled` does not read: it is off, and repointing it would rewrite it on.
/// shortcut: auto-launch keeps the entry in `~/.config/autostart` even when `XDG_CONFIG_HOME`
/// points elsewhere, as the Tauri app does; write the Linux entry here if that is ever reported.
fn hidden() -> bool {
    cfg!(target_os = "linux")
        && dirs::home_dir()
            .and_then(|h| std::fs::read_to_string(h.join(".config/autostart/limusic.desktop")).ok())
            .is_some_and(|f| f.lines().any(|l| l.trim() == "Hidden=true"))
}
