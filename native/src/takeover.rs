//! Windows: the classic (Tauri) app goes away once this one has proved it runs. The setup installs
//! beside it, in a folder of its own, so without this people keep two Limusics.
//!
//! Not the setup's job: a copy that cannot start must leave the classic app working. It goes on the
//! second start whose window stayed up ([`after_start`]). Its profile is this app's too and stays.
//!
//! In order: every shortcut to the classic exe is made ours, then its uninstaller runs with
//! `/UPDATE`, which keeps shortcuts and the login entry (it deletes both without it). Stopped half
//! way, everything the user clicks already opens this app, and the next start finishes.
//!
//! Left alone: an install for all users, which asks for admin, and an `.msi`, which has no entry
//! under this name. Their launches come to us through the hand-over (D119).

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use windows::core::{Interface, HSTRING, PCWSTR};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, IPersistFile, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
    STGM_READ,
};
use windows::Win32::UI::Shell::{IShellLinkW, ShellLink, SLGP_RAWPATH};

/// How long the window has to stay up for a start to count.
const UP_FOR: Duration = Duration::from_secs(20);
/// The uninstaller moves itself to the temp folder and returns at once; its entry goes last.
const UNINSTALL_LIMIT: Duration = Duration::from_secs(60);

/// Called with the window up. The first good start is only noted, a later one takes over: when the
/// classic app already hands its launches to this one, or when this build is a stable release. A
/// beta installed by hand beside a classic app still in use leaves it alone.
pub fn after_start(state: std::sync::Arc<limusic_core::state::AppState>) {
    use crate::update::{FRONT_KEY, RAN_KEY};
    if std::env::var_os("LIMUSIC_MULTI").is_some() {
        return;
    }
    std::thread::spawn(move || {
        std::thread::sleep(UP_FOR);
        let db = &state.db;
        if db.get_setting(RAN_KEY).is_none() {
            return db.set_setting(RAN_KEY, "1");
        }
        if db.get_setting(FRONT_KEY).is_some() || !crate::version().contains('-') {
            if let Err(e) = run() {
                tracing::warn!("the classic app stays: {e}");
            }
            // The shortcuts it wrote anew wear no picked icon yet.
            crate::appicon::sync(db);
        }
    });
}

/// `limusic-native --take-over`, for the test in native.yml: no window, no profile, no waiting.
pub fn run() -> Result<(), String> {
    // A cargo build must never uninstall anything.
    if crate::update::installed().is_none() {
        return Err("this copy was not installed by the setup".into());
    }
    let Some(classic) = crate::update::classic_windows(false) else { return Ok(()) };
    let own = std::env::current_exe().map_err(|e| e.to_string())?;
    // Read before the uninstaller runs, written after, whatever that version of it does.
    let at_login = crate::autostart::is_on();
    adopt_shortcuts(&classic, &own)?;
    uninstall(&classic)?;
    if at_login {
        crate::autostart::set(true)?;
    }
    tracing::info!("the classic app is uninstalled");
    Ok(())
}

/// The desktop, the pinned taskbar buttons and the Start menu. The Start menu's is deleted: the
/// setup makes ours there, over the classic one unless the user renamed it. One that cannot be
/// changed (a desktop Windows guards against ransomware) stops the takeover: the classic app it
/// opens hands over to this one, and without it the shortcut would open nothing.
fn adopt_shortcuts(classic: &Path, own: &Path) -> Result<(), String> {
    let roaming = dirs::config_dir();
    let pins = r"Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar";
    let menu = r"Microsoft\Windows\Start Menu\Programs";
    // SAFETY: COM on this thread only, which holds no other apartment.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
    for link in links(dirs::desktop_dir()).chain(links(roaming.as_ref().map(|d| d.join(pins)))) {
        if points_at(&link, classic) {
            write_link(&link, own).map_err(|e| format!("{}: {e}", link.display()))?;
        }
    }
    for link in links(roaming.map(|d| d.join(menu))) {
        if points_at(&link, classic) {
            std::fs::remove_file(&link).map_err(|e| format!("{}: {e}", link.display()))?;
        }
    }
    Ok(())
}

fn links(dir: Option<PathBuf>) -> impl Iterator<Item = PathBuf> {
    let entries = dir.and_then(|d| std::fs::read_dir(d).ok());
    entries
        .into_iter()
        .flatten()
        .filter_map(|e| Some(e.ok()?.path()))
        .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("lnk")))
}

/// By its target, not its name: the user may have renamed it.
fn points_at(link: &Path, exe: &Path) -> bool {
    let target = || -> windows::core::Result<String> {
        let mut buf = [0u16; 1024];
        // SAFETY: COM is up on this thread and every pointer lives through its call.
        unsafe {
            let shell: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
            let path = HSTRING::from(link);
            shell.cast::<IPersistFile>()?.Load(PCWSTR(path.as_ptr()), STGM_READ)?;
            shell.GetPath(&mut buf, std::ptr::null_mut(), SLGP_RAWPATH.0 as u32)?;
        }
        let end = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
        Ok(String::from_utf16_lossy(&buf[..end]))
    };
    target().is_ok_and(|t| t.to_lowercase() == exe.to_string_lossy().to_lowercase())
}

/// A new shortcut over the old one, rather than the old one edited: the classic setup stamped its
/// app id on it, and a pin with an id our window does not have opens a second taskbar button.
fn write_link(link: &Path, exe: &Path) -> windows::core::Result<()> {
    // SAFETY: as in `points_at`.
    unsafe {
        let shell: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        shell.SetPath(&HSTRING::from(exe))?;
        if let Some(dir) = exe.parent() {
            shell.SetWorkingDirectory(&HSTRING::from(dir))?;
        }
        let path = HSTRING::from(link);
        shell.cast::<IPersistFile>()?.Save(PCWSTR(path.as_ptr()), true)
    }
}

fn uninstall(classic: &Path) -> Result<(), String> {
    let exe = classic.with_file_name("uninstall.exe");
    Command::new(&exe)
        .args(["/S", "/UPDATE"])
        .spawn()
        .map_err(|e| format!("{}: {e}", exe.display()))?;
    let end = Instant::now() + UNINSTALL_LIMIT;
    while crate::update::classic_windows(false).is_some() {
        if Instant::now() > end {
            return Err("its uninstaller did not finish".into());
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    Ok(())
}
