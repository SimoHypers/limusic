//! Song notifications (#94): a system notification as a new song starts, behind Settings ▸
//! General's `track_notifications` (the Tauri app's key and rule, `src-tauri/src/notify.rs`). The
//! engine decides when a song notifies (`state.rs`); this decides whether a Limusic window has the
//! keyboard, and shows it.
//!
//! notify-rust, as the Tauri app, not GPUI's own `show_system_notification`: on Linux that leaves
//! every song's notification up (no close, no replace), and on Windows it sets the process's
//! AppUserModelID, which splits a running window from its pinned taskbar button.

#[cfg(all(unix, not(target_os = "macos")))]
use std::sync::Mutex;

use gpui::App;

/// The last song's notification, closed before the next is shown so a run of skips leaves one up.
/// Not `replaces_id`: Plasma updates an expired one in place in its history and never pops it up
/// again.
#[cfg(all(unix, not(target_os = "macos")))]
static PREV: Mutex<Option<notify_rust::NotificationHandle>> = Mutex::new(None);

/// The AppUserModelID toasts are filed under, registered in the user's registry on first use.
#[cfg(windows)]
const APP_ID: &str = "com.limusic.native";

/// A song started. Only while no Limusic window has the keyboard, unless the song started on its
/// own and the user asked for those too (`even_focused`).
pub fn track_changed(title: &str, artists: &str, even_focused: bool, cx: &App) {
    if !even_focused && cx.active_window().is_some() {
        tracing::debug!("notification skipped: a Limusic window has focus");
        return;
    }
    let mut n = notify_rust::Notification::new();
    n.summary(title).body(artists).appname("Limusic");
    #[cfg(all(unix, not(target_os = "macos")))]
    // The .desktop file's icon; an AppImage that was never integrated gets the daemon's own.
    n.icon("limusic-native").hint(notify_rust::Hint::SuppressSound(true));
    #[cfg(windows)]
    n.app_id(APP_ID);
    // A blocking D-Bus / WinRT / AppKit call: off the main thread.
    std::thread::spawn(move || {
        #[cfg(windows)]
        register_app_id();
        // Which app macOS files it under, set once a process. A binary outside a bundle (a dev
        // build) posts as Terminal.
        // shortcut: on macOS a notification posted while Limusic is frontmost may stay hidden (the
        // Tauri app patches mac-notification-sys's delegate for that); matters only with "Also while
        // using Limusic" on. Port `present_while_frontmost` if a tester misses them.
        #[cfg(target_os = "macos")]
        {
            let bundled = std::env::current_exe()
                .is_ok_and(|p| p.to_string_lossy().contains(".app/Contents/MacOS/"));
            let _ = notify_rust::set_application(if bundled {
                "com.limusic.native"
            } else {
                "com.apple.Terminal"
            });
        }
        // Held across close and show, so two quick skips cannot both close the same one.
        #[cfg(all(unix, not(target_os = "macos")))]
        let mut prev = PREV.lock().unwrap_or_else(|e| e.into_inner());
        #[cfg(all(unix, not(target_os = "macos")))]
        if let Some(h) = prev.take() {
            h.close();
        }
        match n.show() {
            #[cfg(all(unix, not(target_os = "macos")))]
            Ok(h) => *prev = Some(h),
            #[cfg(not(all(unix, not(target_os = "macos"))))]
            Ok(_) => {}
            Err(e) => tracing::debug!("notification: {e}"),
        }
    });
}

/// Windows delivers a toast only for an AppUserModelID it knows. The installer's Start menu
/// shortcut names none, so the app registers its own under HKCU (as Windows documents for apps
/// without a package), with the name the toast shows. Every time: it is one small write, and an
/// uninstall or a cleaner may have taken it.
#[cfg(windows)]
fn register_app_id() {
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE,
        REG_OPTION_NON_VOLATILE, REG_SZ,
    };
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let path = wide(&format!(r"Software\Classes\AppUserModelId\{APP_ID}"));
    let (name, value) = (wide("DisplayName"), wide("Limusic"));
    let mut key: HKEY = std::ptr::null_mut();
    // SAFETY: every pointer is a live, NUL-terminated UTF-16 buffer or an out pointer to `key`,
    // and the key is closed before return.
    unsafe {
        let made = RegCreateKeyExW(
            HKEY_CURRENT_USER,
            path.as_ptr(),
            0,
            std::ptr::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            std::ptr::null(),
            &mut key,
            std::ptr::null_mut(),
        );
        if made != 0 {
            tracing::debug!("notification: could not register the app id ({made})");
            return;
        }
        RegSetValueExW(
            key,
            name.as_ptr(),
            0,
            REG_SZ,
            value.as_ptr().cast(),
            (value.len() * 2) as u32,
        );
        RegCloseKey(key);
    }
}
