//! "Now playing" notifications on a track change (issue #94), behind the `track_notifications`
//! setting. Off by default: Linux desktops already show the MPRIS widget, and a notification per
//! song is a preference, not something everyone wants.
//!
//! Only while no Limusic window has focus, unless the song started on its own and the user opted
//! into `track_notifications_focused`: a song they just picked in the app needs no toast, but one
//! that rolls over while Limusic sits in front may go unseen. Best-effort like `media.rs`: a
//! missing notification daemon is a `debug!` line.

#[cfg(all(unix, not(target_os = "macos")))]
use std::sync::Mutex;
use tauri::{AppHandle, Manager};

/// The last song's notification, closed before the next one is shown so a run of skips leaves one
/// up, not a stack. Not `replaces_id`: Plasma updates an expired notification in place in its
/// history and never pops it up again, so only the first skip was visible.
#[cfg(all(unix, not(target_os = "macos")))]
static PREV: Mutex<Option<notify_rust::NotificationHandle>> = Mutex::new(None);

pub fn track_changed(app: &AppHandle, title: &str, artists: &str, even_focused: bool) {
    if !even_focused && app.webview_windows().values().any(|w| w.is_focused().unwrap_or(false)) {
        tracing::debug!("notification skipped: a Limusic window has focus");
        return;
    }
    send(app, title, artists, None);
}

/// Best-effort feedback notification for an explicit background action (such as a global hotkey),
/// shown regardless of window focus or the track-change notification setting and auto-dismissed
/// after ~3 seconds so it doesn't linger over full-screen games.
pub fn action(app: &AppHandle, title: &str, body: &str) {
    #[cfg(target_os = "windows")]
    {
        let app_id = if tauri::is_dev() {
            POWERSHELL_AUMID.to_owned()
        } else {
            app.config().identifier.clone()
        };
        let (title, body) = (title.to_owned(), body.to_owned());
        let fallback_app = app.clone();
        std::thread::spawn(move || {
            if let Err(e) = show_windows_action(&app_id, &title, &body) {
                tracing::debug!("winrt action toast failed, falling back: {e}");
                send(&fallback_app, &title, &body, Some(3000));
            }
        });
    }
    #[cfg(not(target_os = "windows"))]
    send(app, title, body, Some(3000));
}

fn send(app: &AppHandle, title: &str, body: &str, timeout_ms: Option<u32>) {
    let mut n = notify_rust::Notification::new();
    n.summary(title).body(body).appname("Limusic");
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        // The binary name is the icon name the .deb/.rpm install. An AppImage has no themed icon,
        // so there the daemon shows its generic one.
        n.auto_icon().hint(notify_rust::Hint::SuppressSound(true));
        if let Some(ms) = timeout_ms {
            n.timeout(notify_rust::Timeout::Milliseconds(ms));
        }
    }
    #[cfg(not(all(unix, not(target_os = "macos"))))]
    let _ = timeout_ms;
    // A toast is only delivered for an AppUserModelID that a Start menu shortcut registers, and the
    // NSIS installer registers the bundle identifier. A dev build has no shortcut, so it keeps
    // notify-rust's default (PowerShell's).
    #[cfg(target_os = "windows")]
    if !tauri::is_dev() {
        n.app_id(&app.config().identifier);
    }
    // Which app macOS files the notification under. Errors after the first call (it is set once per
    // process), which is fine. A dev binary has no bundle, so it posts as Terminal.
    #[cfg(target_os = "macos")]
    let _ = notify_rust::set_application(if tauri::is_dev() {
        "com.apple.Terminal"
    } else {
        &app.config().identifier
    });
    #[cfg(target_os = "macos")]
    present_while_frontmost();
    // A blocking D-Bus / WinRT / AppKit call: keep it off the playback path.
    std::thread::spawn(move || {
        // Held across close + show, so two quick skips can't both close the same one.
        #[cfg(all(unix, not(target_os = "macos")))]
        let mut prev = PREV.lock().unwrap_or_else(|e| e.into_inner());
        #[cfg(all(unix, not(target_os = "macos")))]
        if let Some(h) = prev.take() {
            h.close();
        }
        tracing::debug!("notification sent");
        match n.show() {
            #[cfg(all(unix, not(target_os = "macos")))]
            Ok(h) => *prev = Some(h),
            #[cfg(not(all(unix, not(target_os = "macos"))))]
            Ok(_) => {}
            Err(e) => tracing::debug!("notification: {e}"),
        }
    });
}

#[cfg(target_os = "windows")]
const POWERSHELL_AUMID: &str =
    "{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\\WindowsPowerShell\\v1.0\\powershell.exe";

#[cfg(target_os = "windows")]
static WIN_ACTION_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Show a silent WinRT toast and hide it after ~3 s (or sooner when a newer action toast arrives),
/// since Windows has no native banner duration below 5 s.
#[cfg(target_os = "windows")]
fn show_windows_action(app_id: &str, title: &str, body: &str) -> windows::core::Result<()> {
    use std::sync::atomic::Ordering;
    use std::time::Duration;
    use windows::core::HSTRING;
    use windows::Data::Xml::Dom::XmlDocument;
    use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};
    use windows::UI::Notifications::{ToastNotification, ToastNotificationManager};

    // SAFETY: initializes COM on this worker thread; paired with CoUninitialize below after all
    // WinRT objects have been dropped.
    let com_ok = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
    let res = (|| -> windows::core::Result<()> {
        let xml = format!(
            "<toast><audio silent=\"true\"/><visual><binding template=\"ToastGeneric\">\
             <text>{}</text><text>{}</text></binding></visual></toast>",
            xml_escape(title),
            xml_escape(body),
        );
        let doc = XmlDocument::new()?;
        doc.LoadXml(&HSTRING::from(xml))?;
        let toast = ToastNotification::CreateToastNotification(&doc)?;
        let id = HSTRING::from(app_id);
        let notifier = ToastNotificationManager::CreateToastNotifierWithId(&id)?;
        let gen = WIN_ACTION_GEN.fetch_add(1, Ordering::SeqCst) + 1;
        notifier.Show(&toast)?;
        for _ in 0..30 {
            std::thread::sleep(Duration::from_millis(100));
            if WIN_ACTION_GEN.load(Ordering::SeqCst) != gen {
                break;
            }
        }
        let _ = notifier.Hide(&toast);
        Ok(())
    })();
    if com_ok {
        // SAFETY: matched with a successful CoInitializeEx on this thread, after WinRT drops.
        unsafe { CoUninitialize() };
    }
    res
}

#[cfg(any(target_os = "windows", test))]
fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::xml_escape;

    #[test]
    fn escapes_xml_special_chars() {
        assert_eq!(xml_escape("A&B <\"C\"> 'D'"), "A&amp;B &lt;&quot;C&quot;&gt; &apos;D&apos;");
    }
}

/// AppKit hides a notification posted by the frontmost app unless the center's delegate answers
/// `shouldPresentNotification:` with YES, and mac-notification-sys's delegate doesn't implement it
/// (still true in 0.6.15). Add it to their class, so `track_changed` alone decides when a song
/// notifies. Untested on a real Mac (#94).
#[cfg(target_os = "macos")]
fn present_while_frontmost() {
    use objc2::runtime::{AnyClass, AnyObject, Bool, Imp, Sel};
    use objc2::{sel, Encode};

    extern "C-unwind" fn yes(
        _: *mut AnyObject,
        _: Sel,
        _: *mut AnyObject,
        _: *mut AnyObject,
    ) -> Bool {
        Bool::YES
    }
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let Some(cls) = AnyClass::get(c"NotificationCenterDelegate") else {
            tracing::debug!("notification: mac-notification-sys delegate class not found");
            return;
        };
        let types = std::ffi::CString::new(format!("{}@:@@", Bool::ENCODING)).unwrap();
        type Present =
            extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject, *mut AnyObject) -> Bool;
        // SAFETY: the class exists and lacks this selector, `yes` matches the encoding in `types`,
        // and `Imp` is the type-erased pointer the runtime calls back through.
        unsafe {
            objc2::ffi::class_addMethod(
                cls as *const AnyClass as *mut AnyClass,
                sel!(userNotificationCenter:shouldPresentNotification:),
                std::mem::transmute::<Present, Imp>(yes),
                types.as_ptr(),
            );
        }
    });
}
