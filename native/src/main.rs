//! Limusic on GPUI: the same engine as the Tauri app (`crates/core`), drawn natively instead of in
//! a webview. It shares the Tauri app's profile (data dir, SQLite, accounts), so the two never run
//! at once: each claims the same single-instance name and hands a second launch to the one running.

// No console window behind the app in a Windows release build, as the Tauri app and limusic-login.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod appicon;
mod autostart;
#[cfg(test)]
mod bidi_tests;
mod front;
mod hotkeys;
mod i18n;
mod model;
mod notify;
mod pointer;
mod probe;
mod signin;
#[cfg(windows)]
mod takeover;
#[cfg(windows)]
mod taskbar;
mod theme;
mod tray;
mod ui;
mod update;

use std::path::Path;
use std::sync::Arc;

use limusic_core::{boot, cipher, host};

use front::Msg;

/// The version, plus the commit CI built it from, so a tester's report or log names its build.
pub fn version() -> String {
    let version = env!("CARGO_PKG_VERSION");
    match option_env!("GITHUB_SHA") {
        Some(sha) => format!("{version}+{}", &sha[..sha.len().min(8)]),
        None => version.into(),
    }
}

/// When this run started, for whether a diagnostics report brings the previous run's log along.
static STARTED: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();

/// How long this process has run. `None` before `main` sets it (in tests).
pub fn uptime() -> Option<std::time::Duration> {
    STARTED.get().map(|t| t.elapsed())
}

/// What users read as this app's name: window title, About, tray, notifications (D121). The ids
/// stay `limusic-native` (binary, install folder, bundle id, app id), so an installed alpha updates
/// in place.
pub const APP_NAME: &str = "Limusic";

/// The windows' app id, and the name of the package's `.desktop` file and icon, which is how a Linux
/// desktop finds both from a window.
pub const APP_ID: &str = "limusic-native";

/// The profile. The Tauri app's `app_data_dir()`, `<data dir>/<identifier>` on every platform, or a
/// portable copy's own.
pub fn data_dir() -> std::path::PathBuf {
    portable_dir().unwrap_or_else(|| {
        dirs::data_dir().unwrap_or_else(std::env::temp_dir).join("com.limusic.desktop")
    })
}

/// Where the Windows .zip keeps its profile (D218): `data` beside the exe, as long as the .zip's
/// `portable.txt` is there too. An AppImage has the same from its runtime (`<name>.AppImage.home`).
pub fn portable_dir() -> Option<std::path::PathBuf> {
    if !cfg!(windows) {
        return None;
    }
    portable_in(std::env::current_exe().ok()?.parent()?)
}

fn portable_in(dir: &std::path::Path) -> Option<std::path::PathBuf> {
    dir.join("portable.txt").is_file().then(|| dir.join("data"))
}

// The app menu's only item: quit. macOS-only, like the windowless state it covers (below).
#[cfg(target_os = "macos")]
gpui::actions!(limusic, [QuitApp]);

/// Cmd+Q is an app-level shortcut, but the app's own handler for it lives in the window's key
/// interception (ui::keys), which close_main drops along with the window, so with the
/// window closed and the app only in the Dock, nothing caught Cmd+Q. The menu item catches it
/// instead; its key equivalent is read from the keymap, hence the binding first.
#[cfg(target_os = "macos")]
fn macos_quit_menu(cx: &mut gpui::App) {
    cx.bind_keys([gpui::KeyBinding::new("cmd-q", QuitApp, None)]);
    cx.set_menus([
        gpui::Menu::new(APP_NAME).items([gpui::MenuItem::action(i18n::t("tray.quit"), QuitApp)])
    ]);
    cx.on_action(|_: &QuitApp, cx| cx.quit());
}

fn main() {
    let first = std::env::args_os().nth(1);
    // The classic app runs a download with this before putting it in its own place (D119): a
    // binary that gets here loaded every library it needs. No window, no profile, nothing else.
    if first.as_deref() == Some(std::ffi::OsStr::new("--self-check")) {
        println!("limusic-native {}", version());
        return;
    }
    #[cfg(windows)]
    if first.as_deref() == Some(std::ffi::OsStr::new(update::START_AFTER)) {
        update::start_after(std::env::args_os().skip(2));
        return;
    }
    // The classic app's removal by itself, for native.yml's test of it: no window, no profile.
    #[cfg(windows)]
    if first.as_deref() == Some(std::ffi::OsStr::new("--take-over")) {
        if let Err(e) = takeover::run() {
            eprintln!("{e}");
            std::process::exit(1);
        }
        return;
    }
    let data_dir = data_dir();
    std::fs::create_dir_all(&data_dir).ok();
    // The profile is its owner's: other users of the computer have no business in it.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&data_dir, std::fs::Permissions::from_mode(0o700)).ok();
    }

    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    // Started by an update: the copy it replaces still holds the profile until it exits.
    update::wait_for_parent();
    // Started by the classic app's Try the new Limusic, which may not have exited yet.
    update::wait_for_switch();
    // First: a running copy of either app owns the profile, and gets this launch instead.
    // `LIMUSIC_MULTI=1` lifts the guard, as in the Tauri app (pair it with another XDG_DATA_HOME).
    let _instance = match std::env::var_os("LIMUSIC_MULTI") {
        Some(_) => None,
        None => match single_instance::claim(tx.clone()) {
            Ok(held) => Some(held),
            Err(single_instance::Taken) => return,
        },
    };

    STARTED.get_or_init(std::time::Instant::now);
    init_logging(&data_dir);
    tracing::info!("limusic-native {}", version());
    // First of the slow things, so it is done by the time the window asks for a font.
    #[cfg(target_os = "linux")]
    cosmic_text::FontSystem::preload(data_dir.join("system-fonts.list"));
    // `limusic-native <link>` opens it once the window is up (#348), through the same channel a
    // second launch and a `limusic://` open use. Skipped in the copy an update starts: that one
    // replays the old argv, and the link it was opened with has already played.
    let mut args: Vec<String> =
        std::env::args_os().skip(1).map(|a| a.to_string_lossy().into_owned()).collect();
    autostart::note_launch(&args);
    // The login entry's flag is no link either: handed on, it would bring the window up.
    args.retain(|a| a != autostart::ARG);
    if !update::relaunched() {
        // A `--hotkey` that found the app closed only starts it: its action is no link.
        if limusic_core::hotkeys::hotkey_arg(&args).is_none() && !args.is_empty() {
            let _ = tx.send(Msg::OpenLink(args));
        }
    }
    hotkeys::init(tx.clone());
    // Before anything can start an update, so it never deletes what a running swap would restore.
    update::clean();
    // Last.fm's keys, read once: the environment, the Tauri app's `<config dir>/lastfm.keys`, then
    // what the build baked in. Unread, Last.fm says it isn't set up, whatever the build carries.
    limusic_core::lastfm::init_keys(
        &dirs::config_dir().map_or_else(|| data_dir.clone(), |d| d.join("com.limusic.desktop")),
    );
    let db = boot::open_db(&data_dir).unwrap_or_else(|f| fatal(f));
    // The Tauri app's look, once, before anything reads a setting or a font.
    ui::carry::run(&db, &data_dir, &theme::fonts_dir());
    // Where the classic app finds this copy when it hands its launches over (D119).
    if let Some(path) = update::launch_path() {
        db.set_setting(update::EXE_KEY, &path.to_string_lossy());
    }
    let proxy = boot::proxy(&db);
    i18n::init(db.get_setting("locale").as_deref());

    let front = host::App::new(front::NativeFront(tx.clone()));
    // Windows' media session (SMTC) hangs on a window, and the main one is not up yet and goes
    // with close-to-tray and the mini player. The guard's hidden window lasts as long as the app;
    // without it (`LIMUSIC_MULTI`) there is no media session.
    #[cfg(windows)]
    let hwnd = single_instance::window();
    #[cfg(not(windows))]
    let hwnd = None;
    // No webview here, so V8 is the only cipher engine.
    let engine = boot::build(front, db, proxy.as_deref(), &data_dir, Arc::new(cipher::V8Js), hwnd)
        .unwrap_or_else(|f| fatal(f));
    let state = engine.state.clone();
    engine.start();
    // Hide AI-generated music: the native app's own (`limusic_core::aifilter`), so it starts here
    // and not in the engine the classic app shares.
    limusic_core::aifilter::apply(&state);
    limusic_core::aifilter::spawn(state.clone());
    {
        let st = state.clone();
        std::thread::spawn(move || {
            autostart::sync(&st.db);
            appicon::sync(&st.db);
        });
    }

    let app = gpui_platform::application().with_assets(front::Assets);
    // macOS: ✕ closes the window only and the app stays in the Dock; its icon then reopens
    // the window (`applicationShouldHandleReopen`, `ui::close_main`).
    #[cfg(target_os = "macos")]
    app.on_reopen(|cx| ui::show_main(cx));
    // macOS: a `limusic://` open arrives as an Apple Event rather than in argv (the Tauri app's
    // `RunEvent::Opened`), and can be there before the window is: the channel holds it, as it
    // holds a link at launch.
    #[cfg(target_os = "macos")]
    {
        let tx = tx.clone();
        app.on_open_urls(move |urls| {
            let _ = tx.send(Msg::OpenLink(urls));
        });
    }
    app.run(move |cx| {
        gpui_component::init(cx);
        i18n::translate_kit();
        cx.set_http_client(Arc::new(front::Http));
        theme::load_fonts(cx);
        theme::load_user_fonts(cx);
        #[cfg(target_os = "macos")]
        macos_quit_menu(cx);
        // Only over the bundle's own: setting nothing would draw that one twice.
        #[cfg(target_os = "macos")]
        if appicon::picked().is_some() {
            appicon::dock();
        }
        // Inside the running app: Windows and macOS make the icon on the main thread, whose event
        // loop must already be turning.
        tray::init(state.clone(), tx.clone());
        #[cfg(windows)]
        let st = state.clone();
        let shown = ui::open(state, rx, cx);
        // The window is up, or the app is in the tray: a restored queue may start now (Settings ▸
        // Resume playback on open), as the Tauri app does when it starts hidden.
        limusic_core::state::UI_MOUNTED.notify_one();
        if shown {
            #[cfg(windows)]
            takeover::after_start(st);
            cx.activate(true);
        }
    });
}

fn fatal(f: boot::Fatal) -> ! {
    tracing::error!("fatal at startup: {}: {}", f.0, f.1);
    eprintln!("{}: {}", f.0, f.1);
    std::process::exit(1)
}

/// The log goes next to the Tauri app's, in a file of its own, so neither app's previous log is
/// rotated away by the other.
fn init_logging(dir: &Path) {
    use tracing_subscriber::layer::SubscriberExt;
    use tracing_subscriber::util::SubscriberInitExt;
    use tracing_subscriber::Layer;

    let filter = || {
        tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| {
            "info,limusic_native=debug,limusic_core=debug,innertube=debug,ort=warn,flacenc=warn"
                .into()
        })
    };
    let path = dir.join("limusic-native.log");
    let _ = std::fs::rename(&path, dir.join("limusic-native.log.1"));
    let file = std::fs::File::create(&path).ok().map(std::sync::Mutex::new);
    let file_layer = file.map(|f| {
        tracing_subscriber::fmt::layer().with_ansi(false).with_writer(f).with_filter(filter())
    });
    tracing_subscriber::registry()
        .with(tracing_subscriber::fmt::layer().with_filter(filter()))
        .with(file_layer)
        .init();
}

/// A second launch's arguments, argv[0] first, from the payload the single-instance guard hands
/// over: its working folder, then those arguments joined by the guard's own separator (the macOS
/// socket's NUL, the Windows window's `|`). A launch that brought no arguments gives none.
#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
fn handoff_args(payload: &str, sep: char) -> Vec<String> {
    let (_, args) = payload.trim_end_matches('\0').split_once(sep).unwrap_or((payload, ""));
    args.trim_start_matches(sep).split(sep).skip(1).map(str::to_owned).collect()
}

/// The session-bus name `tauri-plugin-single-instance` claims for the Tauri app, served the same
/// way: whichever app holds it gets the other's launches as `ExecuteCallback`.
#[cfg(target_os = "linux")]
mod single_instance {
    use tokio::sync::mpsc::UnboundedSender;
    use zbus::blocking::{connection, Connection};

    use crate::front::Msg;

    const NAME: &str = "com.limusic.desktop.SingleInstance";
    const PATH: &str = "/com/limusic/desktop/SingleInstance";

    struct Handoff(UnboundedSender<Msg>);

    #[zbus::interface(name = "org.SingleInstance.DBus")]
    impl Handoff {
        fn execute_callback(&mut self, argv: Vec<String>, _cwd: String) {
            for msg in crate::front::handed(argv.into_iter().skip(1).collect()) {
                let _ = self.0.send(msg);
            }
        }
    }

    /// Another copy holds the name: it was told to show itself, and this one should exit.
    pub struct Taken;

    /// The connection holding the name, to keep for the life of the process.
    pub fn claim(tx: UnboundedSender<Msg>) -> Result<Option<Connection>, Taken> {
        // zbus may run on tokio, depending on what else in the tree enabled it.
        let _rt = limusic_core::rt::handle().enter();
        let built = connection::Builder::session()
            .and_then(|b| b.name(NAME))
            .map(|b| b.replace_existing_names(false).allow_name_replacements(false))
            .and_then(|b| b.serve_at(PATH, Handoff(tx)))
            .and_then(|b| b.build());
        match built {
            Ok(conn) => Ok(Some(conn)),
            Err(zbus::Error::NameTaken) => {
                eprintln!("Limusic is already running; showing it instead.");
                if let Ok(conn) = Connection::session() {
                    let argv: Vec<String> = std::env::args().collect();
                    let cwd = std::env::current_dir().unwrap_or_default();
                    let _ = conn.call_method(
                        Some(NAME),
                        PATH,
                        Some("org.SingleInstance.DBus"),
                        "ExecuteCallback",
                        &(argv, cwd.to_string_lossy().as_ref()),
                    );
                }
                Err(Taken)
            }
            // No session bus (a bare TTY, a container): run unguarded, as the Tauri plugin does.
            Err(e) => {
                eprintln!("single-instance guard unavailable: {e}");
                Ok(None)
            }
        }
    }
}

/// The Tauri app's guard on Windows (tauri-plugin-single-instance): a named mutex, and a hidden
/// window, found by its class and title, that takes the other app's launches as `WM_COPYDATA`.
#[cfg(windows)]
mod single_instance {
    use std::sync::OnceLock;

    use tokio::sync::mpsc::UnboundedSender;
    use windows_sys::Win32::Foundation::{
        GetLastError, ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, HWND, LPARAM, LRESULT, WPARAM,
    };
    use windows_sys::Win32::System::DataExchange::COPYDATASTRUCT;
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::System::Threading::CreateMutexW;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DispatchMessageW, FindWindowW, GetMessageW,
        RegisterClassExW, SendMessageW, MSG, WM_COPYDATA, WNDCLASSEXW, WS_EX_NOACTIVATE,
        WS_EX_TOOLWINDOW,
    };

    use crate::front::Msg;
    use crate::handoff_args;

    const ID: &str = "com.limusic.desktop";
    /// The plugin's tag on its `WM_COPYDATA`.
    const TAG: usize = 1542;

    static TX: OnceLock<UnboundedSender<Msg>> = OnceLock::new();
    static WINDOW: OnceLock<usize> = OnceLock::new();

    /// The hidden window, once `claim` made it.
    pub fn window() -> Option<usize> {
        WINDOW.get().copied()
    }

    /// Another copy holds the mutex: it was told to show itself, and this one should exit.
    pub struct Taken;

    fn wide(s: String) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    pub fn claim(tx: UnboundedSender<Msg>) -> Result<(), Taken> {
        let class = wide(format!("{ID}-sic"));
        let title = wide(format!("{ID}-siw"));
        let mutex = wide(format!("{ID}-sim"));
        // Never closed: Windows releases it when the process exits.
        let held = unsafe { CreateMutexW(std::ptr::null(), 1, mutex.as_ptr()) };
        let err = unsafe { GetLastError() };
        // Access denied: a copy running as administrator holds it.
        if err == ERROR_ALREADY_EXISTS || (held.is_null() && err == ERROR_ACCESS_DENIED) {
            eprintln!("Limusic is already running; showing it instead.");
            let hwnd = unsafe { FindWindowW(class.as_ptr(), title.as_ptr()) };
            if !hwnd.is_null() {
                let cwd = std::env::current_dir().unwrap_or_default();
                let args: Vec<String> = std::env::args().collect();
                let data = format!("{}|{}\0", cwd.to_string_lossy(), args.join("|"));
                let cds = COPYDATASTRUCT {
                    dwData: TAG,
                    cbData: data.len() as u32,
                    lpData: data.as_ptr() as _,
                };
                unsafe { SendMessageW(hwnd, WM_COPYDATA, 0, &cds as *const _ as LPARAM) };
            }
            return Err(Taken);
        }
        if held.is_null() {
            eprintln!("single-instance guard unavailable: error {err}");
            return Ok(());
        }
        let _ = TX.set(tx);
        let (ready, created) = std::sync::mpsc::channel();
        // Its own thread and message loop, so a handoff never waits on GPUI's. A top-level window,
        // hidden, not a message-only one: FindWindowW, which the Tauri app calls, skips those. The
        // media session (SMTC) hangs on it too (`main`).
        std::thread::spawn(move || unsafe {
            let instance = GetModuleHandleW(std::ptr::null());
            let mut wc: WNDCLASSEXW = std::mem::zeroed();
            wc.cbSize = std::mem::size_of::<WNDCLASSEXW>() as u32;
            wc.lpfnWndProc = Some(proc);
            wc.hInstance = instance;
            wc.lpszClassName = class.as_ptr();
            RegisterClassExW(&wc);
            let hwnd = CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                class.as_ptr(),
                title.as_ptr(),
                0,
                0,
                0,
                0,
                0,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                instance,
                std::ptr::null(),
            );
            if !hwnd.is_null() {
                let _ = WINDOW.set(hwnd as usize);
            }
            let _ = ready.send(());
            if hwnd.is_null() {
                eprintln!("single-instance window failed: error {}", GetLastError());
                return;
            }
            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                DispatchMessageW(&msg);
            }
        });
        // The Tauri app, launched before the window exists, finds the mutex but no window and
        // starts anyway: the profile is not opened until the window is there.
        let _ = created.recv();
        Ok(())
    }

    unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        if msg == WM_COPYDATA {
            let data = &*(lp as *const COPYDATASTRUCT);
            if data.dwData == TAG {
                if let Some(tx) = TX.get() {
                    let payload = if data.lpData.is_null() || data.cbData == 0 {
                        &[][..]
                    } else {
                        std::slice::from_raw_parts(data.lpData as *const u8, data.cbData as usize)
                    };
                    let args = handoff_args(&String::from_utf8_lossy(payload), '|');
                    for msg in crate::front::handed(args) {
                        let _ = tx.send(msg);
                    }
                }
                return 1;
            }
        }
        DefWindowProcW(hwnd, msg, wp, lp)
    }
}

/// The Tauri app's guard on macOS (tauri-plugin-single-instance): a unix socket in /tmp. A launch
/// writes its folder and arguments to it, and the copy listening there shows itself.
#[cfg(target_os = "macos")]
mod single_instance {
    use std::io::{ErrorKind, Read, Write};
    use std::os::unix::net::{UnixListener, UnixStream};

    use tokio::sync::mpsc::UnboundedSender;

    use crate::front::Msg;
    use crate::handoff_args;

    const SOCKET: &str = "/tmp/com_limusic_desktop_si.sock";

    /// Another copy listens on the socket: it was told to show itself, and this one should exit.
    pub struct Taken;

    pub fn claim(tx: UnboundedSender<Msg>) -> Result<(), Taken> {
        if let Ok(stream) = UnixStream::connect(SOCKET) {
            return Err(hand_off(stream));
        }
        let listener = match UnixListener::bind(SOCKET) {
            Ok(listener) => listener,
            // The path is there: a copy that bound it a moment ago answers on it; a socket left by
            // a copy that quit or crashed does not, so take that one over.
            Err(e) if e.kind() == ErrorKind::AddrInUse => match UnixStream::connect(SOCKET) {
                Ok(stream) => return Err(hand_off(stream)),
                Err(_) => {
                    let _ = std::fs::remove_file(SOCKET);
                    match UnixListener::bind(SOCKET) {
                        Ok(listener) => listener,
                        Err(e) => {
                            eprintln!("single-instance guard unavailable: {e}");
                            return Ok(());
                        }
                    }
                }
            },
            Err(e) => {
                eprintln!("single-instance guard unavailable: {e}");
                return Ok(());
            }
        };
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let mut payload = Vec::new();
                let _ = stream.read_to_end(&mut payload);
                let args = handoff_args(&String::from_utf8_lossy(&payload), '\0');
                for msg in crate::front::handed(args) {
                    let _ = tx.send(msg);
                }
            }
        });
        Ok(())
    }

    /// Tells the copy listening on `stream` to show itself, as the Tauri plugin does.
    fn hand_off(mut stream: UnixStream) -> Taken {
        eprintln!("Limusic is already running; showing it instead.");
        let cwd = std::env::current_dir().unwrap_or_default();
        let args: Vec<String> = std::env::args().collect();
        let _ = write!(stream, "{}\0\0{}", cwd.to_string_lossy(), args.join("\0"));
        Taken
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_portable_copy_is_one_with_its_marker() {
        let dir = std::env::temp_dir().join(format!("limusic-portable-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("data")).unwrap();
        assert_eq!(portable_in(&dir), None, "a data folder alone is no portable copy");
        std::fs::write(dir.join("portable.txt"), "").unwrap();
        assert_eq!(portable_in(&dir), Some(dir.join("data")));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_hand_off_carries_the_arguments_its_launch_was_given() {
        // The macOS socket: the folder, a NUL of its own, then argv (main.rs's `hand_off`).
        let socket =
            "/Users/mac\0\0/Applications/limusic-native\0https://youtu.be/dQw4w9WgXcQ?si=x";
        assert_eq!(
            handoff_args(socket, '\0'),
            vec!["https://youtu.be/dQw4w9WgXcQ?si=x".to_owned()]
        );
        // The Windows window: the folder, then argv, joined by `|`, NUL-terminated.
        let window = "C:\\Users\\mac|C:\\limusic-native.exe|\
                      https://music.youtube.com/watch?v=dQw4w9WgXcQ\0";
        assert_eq!(
            handoff_args(window, '|'),
            vec!["https://music.youtube.com/watch?v=dQw4w9WgXcQ".to_owned()]
        );
        // A launch that brought nothing, and a guard that sent no payload at all.
        assert!(handoff_args("/Users/mac\0\0", '\0').is_empty());
        assert!(handoff_args("C:\\Users\\mac|\0", '|').is_empty());
        assert!(handoff_args("", '\0').is_empty());
    }
}
