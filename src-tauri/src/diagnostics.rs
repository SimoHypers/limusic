//! The diagnostics report (`limusic_core::diagnostics`) with this app's own lines: its install
//! kind and the WebKitGTK it runs on.

use std::fmt::Write as _;
#[cfg(target_os = "linux")]
use std::path::Path;

use limusic_core::diagnostics::{self, yes_no};
use tauri::{AppHandle, Manager};

use crate::db::Db;

/// Environment header + redacted log tail. See `limusic_core::diagnostics::report`.
pub fn report(app: &AppHandle, db: &Db) -> String {
    let dir = app.path().app_data_dir().unwrap_or_else(|_| std::env::temp_dir());
    diagnostics::report(&header(app, db), &dir, "limusic", crate::uptime())
}

/// Just the environment block, for prefilling the `system` field of the GitHub bug form. Short
/// enough to travel in a URL, unlike [`report`].
pub fn summary(app: &AppHandle, db: &Db) -> String {
    diagnostics::redact(&header(app, db))
}

/// The environment block, unredacted. Both callers run it through `redact`.
fn header(app: &AppHandle, db: &Db) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "Limusic {} ({} {}, {})",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH,
        install_kind(app),
    );

    out.push_str(&diagnostics::system());
    #[cfg(target_os = "linux")]
    {
        // SAFETY: three parameterless getters returning compile-time constants from libwebkit.
        let (major, minor, micro) = unsafe {
            (
                webkit2gtk::ffi::webkit_get_major_version(),
                webkit2gtk::ffi::webkit_get_minor_version(),
                webkit2gtk::ffi::webkit_get_micro_version(),
            )
        };
        let _ = writeln!(
            out,
            "WebKitGTK: {major}.{minor}.{micro}, NVIDIA: {}",
            yes_no(Path::new("/dev/nvidiactl").exists()),
        );
    }

    out.push_str(&diagnostics::settings(db));
    out
}

/// How this copy was installed, which decides whether the in-app updater can do anything and how
/// the user should update. Mirrors [`crate::commands::can_self_update`]'s reasoning.
fn install_kind(app: &AppHandle) -> &'static str {
    if cfg!(debug_assertions) {
        return "dev build";
    }
    #[cfg(target_os = "linux")]
    {
        if app.env().appimage.is_some() {
            return "AppImage";
        }
        if std::env::current_exe().is_ok_and(|p| p.starts_with("/usr")) {
            return "system package";
        }
    }
    let _ = app;
    "installed"
}
