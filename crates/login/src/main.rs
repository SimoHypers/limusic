//! The native app's Google sign-in window (native/DECISIONS.md D43), the Tauri app's login webview
//! (`src-tauri/src/session.rs`) as a program of its own. The app runs it and reads stdout:
//!
//! - `limusic-login [--add-account] [--title T] [--theme dark|light] [--background RRGGBB]`
//!   opens Google's sign-in, and once it lands on music.youtube.com signed in, prints the
//!   youtube.com cookies as a `Cookie` header and exits.
//! - `limusic-login --refresh`, the current `Cookie` header as stdin's first line: loads YouTube
//!   Music in a hidden window and prints the same account's rotated jar (session healing, #165,
//!   KI-2).
//!
//! The app keeps stdin open for as long as it wants the window, and the window closes when it shuts
//! (the app quit or crashed), so none is left behind with nobody to hand the cookie to. On Windows
//! it stays a while after printing, hidden, until the profile is saved ([`SAVE`]).
//!
//! `LIMUSIC_LOGIN_PROXY` carries the app's proxy (an environment variable, not an argument: other
//! users can read a process's arguments). Exit codes: 0 printed a jar, [`CANCELLED`],
//! [`NOTHING_NEW`], [`CLEAR_FAILED`]; anything else failed, the reason on stderr.
//!
//! The browser profile is the Tauri app's, so the Google session carries over between the two
//! apps and a later sign-in is one click.

// No console window flashing up on Windows; the app reads stdout through a pipe either way.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::io::{Read as _, Write as _};
use std::path::PathBuf;
use std::time::Duration;

use tao::dpi::{LogicalSize, PhysicalPosition};
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy};
use tao::window::{Theme, Window, WindowBuilder};
use wry::{PageLoadEvent, ProxyConfig, ProxyEndpoint, WebContext, WebView, WebViewBuilder};

/// The user closed the window.
const CANCELLED: i32 = 2;
/// Refresh: the profile had nothing fresher for this account.
const NOTHING_NEW: i32 = 3;
/// Add account: the profile's Google session could not be cleared, so the sign-in would have
/// landed on the account already there.
const CLEAR_FAILED: i32 = 4;

/// Google sign-in with `continue` back to YTM, so success redirects to music.youtube.com.
const LOGIN_URL: &str =
    "https://accounts.google.com/ServiceLogin?service=youtube&continue=https://music.youtube.com/";
/// Google's own "Add account" screen: a fresh sign-in rather than continuing on the session
/// already there.
const ADD_ACCOUNT_URL: &str =
    "https://accounts.google.com/AddSession?service=youtube&continue=https://music.youtube.com/";
/// An already-signed-in jar needs rotating, not a login: YouTube's own startup hands out the
/// rotated cookies.
const REFRESH_URL: &str = "https://music.youtube.com/";
/// How long a refresh waits for the page.
const REFRESH_TIMEOUT: Duration = Duration::from_secs(45);
const POLL: Duration = Duration::from_millis(500);
/// WebView2 writes its cookies to disk every 30 seconds, and closing it throws away what is still
/// waiting. Closed right after a sign-in, the profile kept the session before it, and a refresh
/// had nothing to renew. So on Windows the window stays, hidden, until the new one is saved.
const SAVE: Duration = Duration::from_secs(35);

/// Safari on a Mac for WebKitGTK and WKWebView: the same engine, so the least likely to trip
/// Google's "this browser may not be secure". Windows keeps WebView2's own Edge UA, which agrees
/// with the client hints it sends anyway (#152). The fragile part: tune here (context/15 Path A).
#[cfg(not(target_os = "windows"))]
const LOGIN_UA: Option<&str> = Some(
    "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 \
     (KHTML, like Gecko) Version/17.4.1 Safari/605.1.15",
);
#[cfg(target_os = "windows")]
const LOGIN_UA: Option<&str> = None;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Mode {
    SignIn,
    AddAccount,
    Refresh,
}

enum Ev {
    /// A page started or finished loading: on music.youtube.com or not.
    Page(bool),
    /// Look at the jar again, for the round of polling that asked.
    Poll(u32),
    /// Refresh: the page never came.
    GiveUp,
    /// The cookies are on disk ([`SAVE`]).
    Saved,
}

#[derive(Debug, PartialEq)]
struct Args {
    mode: Mode,
    title: String,
    dark: Option<bool>,
    background: Option<(u8, u8, u8)>,
}

fn main() {
    let args = parse(std::env::args().skip(1));
    // The jar being healed, before anything else.
    let mut current = String::new();
    if args.mode == Mode::Refresh {
        let _ = std::io::stdin().read_line(&mut current);
        if innertube::cookie_sapisid(&current).is_none() {
            std::process::exit(NOTHING_NEW);
        }
    }
    std::thread::spawn(|| {
        let mut sink = [0u8; 256];
        while matches!(std::io::stdin().read(&mut sink), Ok(n) if n > 0) {}
        std::process::exit(CANCELLED);
    });
    #[cfg(target_os = "linux")]
    webkit_env();
    if let Err(e) = run(args, current.trim().to_owned()) {
        eprintln!("{e}");
        std::process::exit(1);
    }
}

fn run(args: Args, current: String) -> Result<(), Box<dyn std::error::Error>> {
    let mode = args.mode;
    let event_loop = EventLoopBuilder::<Ev>::with_user_event().build();
    #[cfg(target_os = "macos")]
    let menu = edit_menu();
    // Hidden until centred, so it doesn't appear in one place and jump to another.
    let window = WindowBuilder::new()
        .with_title(&args.title)
        .with_inner_size(LogicalSize::new(480.0, 720.0))
        .with_min_inner_size(LogicalSize::new(360.0, 480.0))
        .with_theme(args.dark.map(|d| if d { Theme::Dark } else { Theme::Light }))
        .with_window_icon(icon())
        .with_visible(false)
        .build(&event_loop)?;

    let mut context = WebContext::new(profile_dir());
    let proxy = event_loop.create_proxy();
    let on_load = proxy.clone();
    let mut builder = WebViewBuilder::new_with_web_context(&mut context).with_on_page_load_handler(
        move |event, url| {
            // Hosts only, never the URL: Google's carry account and session parameters.
            let finished = matches!(event, PageLoadEvent::Finished);
            let host = host(&url).unwrap_or("?");
            eprintln!("{} {host}", if finished { "loaded" } else { "loading" });
            let _ = on_load.send_event(Ev::Page(host == "music.youtube.com"));
        },
    );
    if let Some(ua) = LOGIN_UA {
        builder = builder.with_user_agent(ua);
    }
    // The app's own background under the page while it loads, instead of a white flash.
    if let Some((r, g, b)) = args.background {
        builder = builder.with_background_color((r, g, b, 255));
    }
    // macOS would need wry's mac-proxy (macOS 14+), which the Tauri app goes without too.
    #[cfg(not(target_os = "macos"))]
    if let Some(p) = std::env::var("LIMUSIC_LOGIN_PROXY").ok().as_deref().and_then(proxy_config) {
        builder = builder.with_proxy_config(p);
    }
    #[cfg(windows)]
    if let Some(dark) = args.dark {
        use wry::WebViewBuilderExtWindows as _;
        builder = builder.with_theme(if dark { wry::Theme::Dark } else { wry::Theme::Light });
    }
    // Through GTK on Linux: the raw window handle path has no Wayland.
    #[cfg(target_os = "linux")]
    let webview = {
        use tao::platform::unix::WindowExtUnix as _;
        use wry::WebViewBuilderExtUnix as _;
        builder.build_gtk(window.default_vbox().ok_or("the window has no GTK box")?)?
    };
    #[cfg(not(target_os = "linux"))]
    let webview = builder.build(&window)?;
    #[cfg(target_os = "linux")]
    no_webgl(&webview);

    if mode == Mode::AddAccount {
        // The profile holds one Google session; Add account must not continue straight into it.
        // A half-cleared store would land on the wrong account, so stop instead.
        if let Err(e) = clear_google(&webview) {
            eprintln!("could not clear the previous Google session: {e}");
            std::process::exit(CLEAR_FAILED);
        }
    }
    webview.load_url(match mode {
        Mode::SignIn => LOGIN_URL,
        Mode::AddAccount => ADD_ACCOUNT_URL,
        Mode::Refresh => REFRESH_URL,
    })?;
    if mode == Mode::Refresh {
        let p = proxy.clone();
        std::thread::spawn(move || {
            std::thread::sleep(REFRESH_TIMEOUT);
            let _ = p.send_event(Ev::GiveUp);
        });
    } else {
        centre(&window);
        window.set_visible(true);
        window.set_focus();
    }

    // Every page event starts a round of polls, which runs while the window is on YouTube Music and
    // stops when it leaves; the old round's polls are dropped. Polled rather than read once on
    // arrival: YouTube Music can load signed out and sign itself in a moment later through a frame,
    // with no page load of its own to say so (the owner's first Add account sat on a signed-in YTM).
    let (mut round, mut tries, mut on_ytm) = (0u32, 0u32, false);
    let mut seen = String::new();
    // The jar is printed and the window only waits for [`Ev::Saved`].
    let mut saving = false;
    event_loop.run(move |event, _, flow| {
        *flow = ControlFlow::Wait;
        // Owned by the loop so they live as long as it: the profile must outlast its webview.
        #[cfg(target_os = "macos")]
        let _ = &menu;
        let _ = (&window, &context);
        if saving {
            if let Event::UserEvent(Ev::Saved) = event {
                *flow = ControlFlow::ExitWithCode(0);
            }
            return;
        }
        let poll = match event {
            Event::WindowEvent { event: WindowEvent::CloseRequested, .. } => {
                *flow = ControlFlow::ExitWithCode(CANCELLED);
                false
            }
            Event::UserEvent(Ev::Page(ytm)) => {
                (round, tries, on_ytm) = (round + 1, 0, ytm);
                ytm
            }
            Event::UserEvent(Ev::Poll(r)) => r == round && on_ytm,
            Event::UserEvent(Ev::GiveUp) => {
                *flow = ControlFlow::ExitWithCode(NOTHING_NEW);
                false
            }
            _ => false,
        };
        if !poll {
            return;
        }
        let jar = jar(&webview);
        // Names only, never values, and only when they change: this lands in the app's log.
        let names: Vec<&str> =
            jar.split("; ").filter_map(|kv| kv.split_once('=')).map(|(k, _)| k).collect();
        let names = names.join(" ");
        if names != seen {
            eprintln!("youtube.com cookies: {names}");
            seen = names;
        }
        if let Some(code) = check(&jar, mode, &current) {
            if code == 0 && cfg!(windows) {
                saving = true;
                window.set_visible(false);
                // Off the page, or it goes on rotating the session the app now holds.
                let _ = webview.load_url("about:blank");
                let p = proxy.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(SAVE);
                    let _ = p.send_event(Ev::Saved);
                });
            } else {
                *flow = ControlFlow::ExitWithCode(code);
            }
            return;
        }
        tries += 1;
        // A refresh gives the page four seconds to rotate; a sign-in waits for as long as it takes.
        if mode != Mode::Refresh || tries < 8 {
            poll_later(&proxy, round);
        } else {
            *flow = ControlFlow::ExitWithCode(NOTHING_NEW);
        }
    });
}

/// What the jar says: `Some(code)` ends the run, having printed it when the code is 0.
fn check(jar: &str, mode: Mode, current: &str) -> Option<i32> {
    // YouTube answers a dead session by clearing its cookies, all but the `__Secure-3P*` ones, and
    // the page may sign itself in again a moment later. What is left in between is no session,
    // though `cookie_sapisid` would take its `__Secure-3PAPISID`.
    if !jar.split("; ").any(|kv| kv.starts_with("SAPISID=")) {
        return None;
    }
    let found = innertube::cookie_sapisid(jar)?;
    if mode == Mode::Refresh {
        // Add account replaced the profile's session with another account's: handing that one
        // back would move the app to it behind the user's back.
        if Some(found) != innertube::cookie_sapisid(current) {
            return Some(NOTHING_NEW);
        }
        // Landed is not yet rotated: wait for a jar that differs.
        if innertube::same_jar(jar, current) {
            return None;
        }
    }
    let mut out = std::io::stdout().lock();
    Some(if writeln!(out, "{jar}").and_then(|_| out.flush()).is_ok() { 0 } else { 1 })
}

fn poll_later(proxy: &EventLoopProxy<Ev>, round: u32) {
    let p = proxy.clone();
    std::thread::spawn(move || {
        std::thread::sleep(POLL);
        let _ = p.send_event(Ev::Poll(round));
    });
}

/// The profile's youtube.com cookies as a `Cookie` header. Read on the event loop's thread, never
/// inside the page-load callback, where reading the store can deadlock.
fn jar(webview: &WebView) -> String {
    let cookies = webview.cookies().unwrap_or_else(|e| {
        eprintln!("could not read the cookies: {e}");
        Vec::new()
    });
    innertube::youtube_cookie_header(
        cookies.iter().map(|c| (c.domain().unwrap_or_default(), c.name(), c.value())),
    )
}

/// Every google.com and youtube.com cookie out of the profile. Only the window's Google session
/// goes: the app's saved accounts are rows in its database.
fn clear_google(webview: &WebView) -> wry::Result<()> {
    for cookie in webview.cookies()? {
        let domain = cookie.domain().unwrap_or_default().trim_start_matches('.');
        if ["google.com", "youtube.com"]
            .iter()
            .any(|d| domain == *d || domain.strip_suffix(d).is_some_and(|s| s.ends_with('.')))
        {
            webview.delete_cookie(&cookie)?;
        }
    }
    Ok(())
}

/// Where the Tauri app keeps its webviews' data: tauri's `LocalData/<identifier>` on Linux and
/// Windows. macOS keeps it per app bundle, which the two share. A portable copy names its own.
fn profile_dir() -> Option<PathBuf> {
    if cfg!(target_os = "macos") {
        return None;
    }
    let dir = match std::env::var_os("LIMUSIC_LOGIN_PROFILE") {
        Some(dir) => dir.into(),
        None => dirs::data_local_dir()?.join("com.limusic.desktop"),
    };
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir)
}

fn parse(mut it: impl Iterator<Item = String>) -> Args {
    let mut a =
        Args { mode: Mode::SignIn, title: "YouTube Music".into(), dark: None, background: None };
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--add-account" => a.mode = Mode::AddAccount,
            "--refresh" => a.mode = Mode::Refresh,
            "--title" => a.title = it.next().unwrap_or(a.title),
            "--theme" => a.dark = it.next().map(|t| t == "dark"),
            "--background" => a.background = it.next().as_deref().and_then(rgb),
            _ => {}
        }
    }
    a
}

fn rgb(hex: &str) -> Option<(u8, u8, u8)> {
    let hex = hex.trim_start_matches('#');
    let n = u32::from_str_radix(hex, 16).ok().filter(|_| hex.len() == 6)?;
    Some(((n >> 16) as u8, (n >> 8) as u8, n as u8))
}

fn host(url: &str) -> Option<&str> {
    url.split_once("://")?.1.split(['/', '?', '#', ':']).next()
}

/// `http://` or `socks5://` with a port, as the Tauri app's webviews take it. Credentials are
/// dropped: wry hands the webview only a host and port.
#[cfg_attr(target_os = "macos", allow(dead_code))]
fn proxy_config(url: &str) -> Option<ProxyConfig> {
    let (scheme, rest) = url.split_once("://")?;
    let addr = rest.trim_end_matches('/').rsplit('@').next()?;
    let (host, port) = addr.rsplit_once(':')?;
    port.parse::<u16>().ok()?;
    let end = ProxyEndpoint { host: host.to_owned(), port: port.to_owned() };
    match scheme {
        "http" => Some(ProxyConfig::Http(end)),
        "socks5" => Some(ProxyConfig::Socks5(end)),
        _ => None,
    }
}

/// On the monitor the window opened on. Wayland places windows itself and ignores this.
fn centre(window: &Window) {
    let Some(monitor) = window.current_monitor() else { return };
    let (at, area, size) = (monitor.position(), monitor.size(), window.outer_size());
    window.set_outer_position(PhysicalPosition::new(
        at.x + (area.width as i32 - size.width as i32) / 2,
        at.y + (area.height as i32 - size.height as i32) / 2,
    ));
}

fn icon() -> Option<tao::window::Icon> {
    let png = png::Decoder::new(&include_bytes!("../../../assets/icons/64x64.png")[..]);
    let mut reader = png.read_info().ok()?;
    let mut rgba = vec![0; reader.output_buffer_size()];
    let frame = reader.next_frame(&mut rgba).ok()?;
    if frame.color_type != png::ColorType::Rgba {
        return None;
    }
    rgba.truncate(frame.buffer_size());
    tao::window::Icon::from_rgba(rgba, frame.width, frame.height).ok()
}

/// WebGL off, as in the Tauri app's Google webviews: accounts.google.com and music.youtube.com
/// open a context for fingerprinting, and on some Linux GPU stacks that kills the web process
/// (the window goes blank). Both pages carry on without one.
#[cfg(target_os = "linux")]
fn no_webgl(webview: &WebView) {
    use webkit2gtk::{SettingsExt as _, WebViewExt as _};
    use wry::WebViewExtUnix as _;
    if let Some(settings) = webview.webview().settings() {
        settings.set_enable_webgl(false);
    }
}

/// The WebKitGTK workarounds of the Tauri app's `run()` (src-tauri/src/lib.rs, where each is
/// measured) that keep this window alive and painting on NVIDIA. Before GTK starts.
///
/// shortcut: a hybrid laptop on X11 with Intel drawing gets FORCE_SHM too (the app asks EGL which
/// vendor draws); harmless for one sign-in page, port the vendor check if it ever is not.
#[cfg(target_os = "linux")]
fn webkit_env() {
    let default = |k: &str, v: &str| {
        if std::env::var_os(k).is_none() {
            std::env::set_var(k, v);
        }
    };
    // Otherwise "Error 71 (Protocol error) dispatching to Wayland display" at startup.
    default("__NV_DISABLE_EXPLICIT_SYNC", "1");
    if !std::path::Path::new("/dev/nvidiactl").exists() {
        return;
    }
    // The web process deadlocks in the driver when two threads free GL textures at once.
    default("WEBKIT_SKIA_ENABLE_CPU_RENDERING", "1");
    // On XWayland the driver cannot back the DMABUF renderer: the window never paints.
    let x11 = match std::env::var("GDK_BACKEND") {
        Ok(b) => b.starts_with("x11"),
        Err(_) => std::env::var_os("WAYLAND_DISPLAY").is_none(),
    };
    if x11 && std::env::var_os("WEBKIT_DISABLE_DMABUF_RENDERER").is_none() {
        default("WEBKIT_DMABUF_RENDERER_FORCE_SHM", "1");
    }
}

/// The app menu and an Edit menu: without one, macOS gives the page no Copy, Paste or Select All,
/// and a password manager pastes.
#[cfg(target_os = "macos")]
fn edit_menu() -> muda::Menu {
    use muda::{Menu, PredefinedMenuItem as P, Submenu};
    let menu = Menu::new();
    let app = Submenu::with_items("Limusic", true, &[&P::quit(None)]);
    let edit = Submenu::with_items(
        "Edit",
        true,
        &[
            &P::undo(None),
            &P::redo(None),
            &P::separator(),
            &P::cut(None),
            &P::copy(None),
            &P::paste(None),
            &P::select_all(None),
        ],
    );
    if let (Ok(app), Ok(edit)) = (app, edit) {
        let _ = menu.append_items(&[&app, &edit]);
    }
    menu.init_for_nsapp();
    menu
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(s: &str) -> Args {
        parse(s.split_whitespace().map(str::to_owned))
    }

    #[test]
    fn reads_what_the_app_passes() {
        let a = args("--add-account --title Sign --theme dark --background 0a0B0c");
        assert_eq!(
            a,
            Args {
                mode: Mode::AddAccount,
                title: "Sign".into(),
                dark: Some(true),
                background: Some((10, 11, 12)),
            }
        );
        assert_eq!(args("--refresh --theme light").mode, Mode::Refresh);
        assert_eq!(args("--theme light").dark, Some(false));
        // A bad colour is no colour, not black.
        assert_eq!(args("--background 12345").background, None);
        assert_eq!(args("--background zzzzzz").background, None);
    }

    #[test]
    fn host_of_a_page() {
        assert_eq!(host("https://music.youtube.com/"), Some("music.youtube.com"));
        assert_eq!(host("https://music.youtube.com?x=1"), Some("music.youtube.com"));
        assert_eq!(host("https://music.youtube.com:443/watch"), Some("music.youtube.com"));
        assert_eq!(
            host("https://accounts.google.com/x?continue=https://music.youtube.com/"),
            Some("accounts.google.com")
        );
        assert_eq!(host("about:blank"), None);
    }

    #[test]
    fn proxies_the_webview_can_take() {
        let Some(ProxyConfig::Http(e)) = proxy_config("http://user:pw@10.0.0.1:3128/") else {
            panic!("http with a port")
        };
        assert_eq!((e.host.as_str(), e.port.as_str()), ("10.0.0.1", "3128"));
        assert!(matches!(proxy_config("socks5://127.0.0.1:1080"), Some(ProxyConfig::Socks5(_))));
        assert!(proxy_config("http://10.0.0.1").is_none());
        assert!(proxy_config("https://10.0.0.1:443").is_none());
    }

    #[test]
    fn a_refresh_hands_back_only_a_fresher_jar_of_the_same_account() {
        let now = "SAPISID=a; __Secure-3PSIDTS=old";
        assert_eq!(check("SAPISID=a; __Secure-3PSIDTS=old", Mode::Refresh, now), None);
        assert_eq!(check("SAPISID=b; __Secure-3PSIDTS=new", Mode::Refresh, now), Some(NOTHING_NEW));
        assert_eq!(check("PREF=x", Mode::Refresh, now), None);
        // Signing in waits for SAPISID, whatever the app held before.
        assert_eq!(check("PREF=x", Mode::SignIn, ""), None);
        // What YouTube leaves of a dead session.
        let cleared = "__Secure-3PAPISID=a; __Secure-3PSID=x; __Secure-3PSIDTS=new";
        assert_eq!(check(cleared, Mode::Refresh, now), None);
        assert_eq!(check(cleared, Mode::SignIn, ""), None);
    }
}
