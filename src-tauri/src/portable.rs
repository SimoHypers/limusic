//! Portable mode: keep every file Limusic writes inside one folder next to the executable.
//!
//! Portable mode is opt-in. It turns on when any of these is true:
//!
//! - a file named `portable.txt`, `portable` or `limusic.portable` sits next to the executable
//!   (or, on Linux, next to the AppImage);
//! - `--portable` is on the command line;
//! - `LIMUSIC_PORTABLE=1` is in the environment;
//! - `LIMUSIC_PORTABLE_DIR` is set (the value is the root, so it also enables the mode).
//!
//! The root defaults to `<executable dir>/LimusicData`; `LIMUSIC_PORTABLE_DIR` overrides it. A
//! relative override is resolved against the executable directory, not the shell's cwd, so a
//! shortcut cannot put the data somewhere unexpected.
//!
//! [`init`] redirects the process's platform directories before Tauri, wry, WebKit or WebView2
//! reads them. The explicit [`webview_dir`] is also handed to every webview builder, because
//! WebView2 keeps its profile (cookies, localStorage, IndexedDB) somewhere different from the
//! app's SQLite file. Tauri's own `app.path()` uses `dirs`, which asks Windows for the known
//! folders and ignores the environment, so the app resolves its directories through the helpers
//! here instead of the platform environment alone.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

const ROOT_DIR: &str = "LimusicData";
const MARKERS: &[&str] = &["portable.txt", "portable", "limusic.portable"];

static ACTIVE: OnceLock<PathBuf> = OnceLock::new();

/// Paths under one portable root. Kept separate from the environment writes so they can be tested
/// without mutating the test process's environment.
#[derive(Debug)]
struct Layout {
    data: PathBuf,
    config: PathBuf,
    cache: PathBuf,
    webview: PathBuf,
    temp: PathBuf,
    home: PathBuf,
}

impl Layout {
    fn new(root: &Path) -> Self {
        Self {
            data: root.join("data"),
            config: root.join("config"),
            cache: root.join("cache"),
            webview: root.join("webview"),
            temp: root.join("temp"),
            home: root.join("home"),
        }
    }

    fn all(&self) -> [&Path; 6] {
        [&self.data, &self.config, &self.cache, &self.webview, &self.temp, &self.home]
    }
}

/// The portable root, when this process is running in portable mode.
pub fn active() -> Option<&'static Path> {
    ACTIVE.get().map(PathBuf::as_path)
}

/// The app's data directory, when portable mode is on.
///
/// Tauri's `app_data_dir()` uses `dirs`, which asks Windows for the real known folders and ignores
/// `APPDATA`; every path the app resolves through Tauri has to go through these helpers instead.
pub fn data_dir() -> Option<PathBuf> {
    active().map(|root| Layout::new(root).data)
}

/// The app's cache directory, when portable mode is on.
pub fn cache_dir() -> Option<PathBuf> {
    active().map(|root| Layout::new(root).cache)
}

/// The app's config directory, when portable mode is on.
pub fn config_dir() -> Option<PathBuf> {
    active().map(|root| Layout::new(root).config)
}

/// The WebView profile directory, when portable mode is on.
pub fn webview_dir() -> Option<PathBuf> {
    active().map(|root| Layout::new(root).webview)
}

/// Absolute path for the window-state plugin, or `None` outside portable mode.
///
/// The plugin joins this with `app_config_dir()`; an absolute filename replaces that base on every
/// platform, which is what keeps the state file inside the portable root despite `dirs`.
pub fn window_state_file() -> Option<PathBuf> {
    config_dir().map(|dir| dir.join("window-state.json"))
}

/// Whether `arg` is the portable-mode switch, so it does not reach the UI as a launch argument.
pub fn is_flag(arg: &str) -> bool {
    arg == "--portable"
}

/// Turn on portable mode if the marker, flag or environment asks for it.
///
/// Returns the root when the mode is active. The caller must invoke this before any Tauri builder
/// or webview exists; the environment writes only affect paths read after this point.
pub fn init() -> Option<PathBuf> {
    if !requested() {
        return None;
    }
    let root = root_dir()?;
    let layout = Layout::new(&root);
    for dir in layout.all() {
        if let Err(e) = std::fs::create_dir_all(dir) {
            // There is no logger yet, and a release build has no console. Failing here leaves the
            // normal (non-portable) path available for the caller, but the marker said portable:
            // writing a message where a launcher can see it is the best that can be done.
            eprintln!(
                "limusic: portable mode could not create {}: {e}; falling back to normal data paths",
                dir.display()
            );
            return None;
        }
    }

    // Self-restarts (the tray's Restart, an update relaunch) may not replay `--portable`, but they
    // do inherit the environment. Remember the decision so the next process is portable too.
    std::env::set_var("LIMUSIC_PORTABLE", "1");
    redirect(&layout);

    // `set` can only fail if another thread already initialised it; startup is single-threaded.
    let _ = ACTIVE.set(root.clone());
    Some(root)
}

/// Whether the user asked for portable mode.
fn requested() -> bool {
    if std::env::var_os("LIMUSIC_PORTABLE").is_some_and(|v| truthy(&v.to_string_lossy())) {
        return true;
    }
    if std::env::var_os("LIMUSIC_PORTABLE_DIR").is_some_and(|v| !v.is_empty()) {
        return true;
    }
    if std::env::args_os().any(|a| a == "--portable") {
        return true;
    }
    app_dir().is_some_and(|dir| MARKERS.iter().any(|marker| dir.join(marker).is_file()))
}

fn truthy(value: &str) -> bool {
    matches!(value.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on")
}

/// The directory the executable lives in. On Linux an AppImage is a single file that mounts
/// itself elsewhere, so `APPIMAGE` is the only way to find the user-visible folder. On macOS the
/// `.app` bundle is the thing the user moves, not the binary inside `Contents/MacOS`.
fn app_dir() -> Option<PathBuf> {
    if let Some(appimage) = std::env::var_os("APPIMAGE") {
        if let Some(parent) = Path::new(&appimage).parent() {
            return Some(parent.to_path_buf());
        }
    }

    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?.to_path_buf();

    #[cfg(target_os = "macos")]
    {
        use std::ffi::OsStr;
        let macos = dir.file_name().is_some_and(|n| n == OsStr::new("MacOS"));
        let contents =
            dir.parent().filter(|p| p.file_name().is_some_and(|n| n == OsStr::new("Contents")));
        let bundle = contents
            .and_then(Path::parent)
            .filter(|p| p.extension().is_some_and(|e| e == OsStr::new("app")));
        if macos {
            if let Some(parent) = bundle.and_then(Path::parent) {
                return Some(parent.to_path_buf());
            }
        }
    }

    Some(dir)
}

fn root_dir() -> Option<PathBuf> {
    let app = app_dir()?;
    if let Some(value) = std::env::var_os("LIMUSIC_PORTABLE_DIR") {
        let value = PathBuf::from(value);
        if !value.as_os_str().is_empty() {
            return Some(if value.is_absolute() { value } else { app.join(value) });
        }
    }
    Some(app.join(ROOT_DIR))
}

fn redirect(layout: &Layout) {
    // Windows: WebView2 reads `WEBVIEW2_USER_DATA_FOLDER` when wry creates its environment, and
    // `TEMP`/`TMP` keep transient files here too. `APPDATA`/`LOCALAPPDATA` cover crates that read
    // the environment directly, but Tauri's own path resolver uses `dirs`, which asks Windows for
    // the real known folders and ignores both — hence the explicit data_dir()/config_dir() helpers.
    #[cfg(windows)]
    {
        set_env("APPDATA", &layout.data);
        set_env("LOCALAPPDATA", &layout.data);
        set_env("WEBVIEW2_USER_DATA_FOLDER", &layout.webview);
        set_env("TEMP", &layout.temp);
        set_env("TMP", &layout.temp);
    }

    // Linux: every XDG root and TMPDIR. WebKitGTK keeps its website data under XDG_DATA_HOME and
    // its caches under XDG_CACHE_HOME, so both have to move.
    #[cfg(target_os = "linux")]
    {
        set_env("XDG_DATA_HOME", &layout.data);
        set_env("XDG_CONFIG_HOME", &layout.config);
        set_env("XDG_CACHE_HOME", &layout.cache);
        set_env("XDG_STATE_HOME", &layout.data);
        set_env("TMPDIR", &layout.temp);
    }

    // macOS has no XDG. `dirs`/Tauri resolve Application Support, Caches and WebKit storage from
    // HOME, so moving HOME is what makes the profile and the database land in the portable root.
    #[cfg(target_os = "macos")]
    {
        // CoreFoundation and the WebKit network process read `CFFIXED_USER_HOME` in preference to
        // HOME, so both have to point at the portable root.
        set_env("HOME", &layout.home);
        set_env("CFFIXED_USER_HOME", &layout.home);
        set_env("TMPDIR", &layout.temp);
    }
}

fn set_env(key: &str, value: &Path) {
    std::env::set_var(key, value);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_is_under_one_root() {
        let root = Path::new("/tmp/limusic-portable");
        let layout = Layout::new(root);
        for dir in layout.all() {
            assert!(dir.starts_with(root), "{} escaped {}", dir.display(), root.display());
        }
        assert_eq!(layout.webview, root.join("webview"));
    }

    #[test]
    fn truthy_is_strict_enough() {
        for yes in ["1", "true", "TRUE", " yes ", "On"] {
            assert!(truthy(yes), "{yes}");
        }
        for no in ["", "0", "false", "no", "off", "2"] {
            assert!(!truthy(no), "{no}");
        }
    }

    #[test]
    fn portable_txt_is_a_marker() {
        assert!(MARKERS.contains(&"portable.txt"));
    }

    #[test]
    fn flag_is_not_a_launch_argument() {
        assert!(is_flag("--portable"));
        assert!(!is_flag("--portable-dir"));
        assert!(!is_flag("portable"));
    }
}
