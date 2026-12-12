//! Google sign-in through `limusic-login` (crates/login, native/DECISIONS.md D43): this app never loads a
//! webview, so the sign-in window is a program of its own, next to this one, that prints the
//! `Cookie` header and exits. The cookie then goes through the engine's sign-in, the same one the
//! Tauri app's login webview feeds.

use std::process::{Output, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use limusic_core::state::AppState;
use tokio::io::AsyncWriteExt as _;
use tokio::sync::Notify;

/// The helper's exit codes (crates/login/src/main.rs).
const CANCELLED: i32 = 2;
const CLEAR_FAILED: i32 = 4;

/// One helper at a time: two would share one browser profile.
static HELPER: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
/// A sign-in the user started outranks a heal running in the background.
static STOP_HEAL: Notify = Notify::const_new();

/// How the window should look: its title, and the app's theme so it doesn't flash white.
pub struct Look {
    pub title: String,
    pub dark: bool,
    /// `RRGGBB`.
    pub background: String,
}

/// How the sign-in window ended.
pub enum Window {
    /// Signed in: the youtube.com cookies.
    Jar(String),
    /// Closed before signing in.
    Cancelled,
    /// Add account could not sign the window out of the Google account already there.
    ClearFailed,
    /// It never opened, or died: no WebKitGTK or WebView2, or the helper is missing.
    Failed,
}

/// Open the sign-in window and wait for it. Dropping the future closes the window.
pub async fn window(add_account: bool, look: Look) -> Window {
    STOP_HEAL.notify_waiters();
    let _turn = HELPER.lock().await;
    let theme = if look.dark { "dark" } else { "light" };
    let mut args = vec!["--title", &look.title, "--theme", theme, "--background", &look.background];
    if add_account {
        args.push("--add-account");
    }
    let out = match run(&args, None).await {
        Ok(out) => out,
        Err(e) => {
            tracing::warn!(error = %e, "could not start the sign-in window");
            return Window::Failed;
        }
    };
    let jar = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    match out.status.code() {
        Some(0) if !jar.is_empty() => Window::Jar(jar),
        // Nothing printed is the window closed: macOS's Quit ends it with 0.
        Some(0 | CANCELLED) => Window::Cancelled,
        Some(CLEAR_FAILED) => Window::ClearFailed,
        status => {
            tracing::warn!(?status, "the sign-in window failed");
            Window::Failed
        }
    }
}

/// YouTube turned the session down: load YouTube Music in a hidden window of the same profile,
/// which still holds the long-lived Google session, and sign in again with the rotated cookies
/// (#165, KI-2). Only ever the account that is signed in: the profile holds one Google session,
/// and after an Add account it is another account's.
pub async fn heal(state: Arc<AppState>) {
    if !state.it.is_logged_in() {
        return;
    }
    // A sign-in window is open: it will hand over a fresh session itself.
    let Ok(_turn) = HELPER.try_lock() else { return };
    if !claim_refresh() {
        return;
    }
    let current = state.it.cookie().unwrap_or_default();
    let Some(account) = innertube::cookie_sapisid(&current).map(str::to_owned) else { return };
    let stop = STOP_HEAL.notified();
    tokio::pin!(stop);
    stop.as_mut().enable();
    // The helper gives up on the page at 45 s; this is the backstop if it hangs.
    let out = tokio::select! {
        out = tokio::time::timeout(Duration::from_secs(60), run(&["--refresh"], Some(current))) => out,
        _ = stop => return,
    };
    let jar = match out {
        Ok(Ok(out)) if out.status.success() => {
            String::from_utf8_lossy(&out.stdout).trim().to_owned()
        }
        _ => {
            tracing::debug!("session refresh: the sign-in profile had nothing fresher");
            return;
        }
    };
    // The account is checked again under the engine's auth lock: a switch can land meanwhile.
    match state.sign_in(jar, Some(&account)).await {
        Ok(_) => tracing::info!("re-minted the login session from the sign-in profile"),
        Err(error) => tracing::warn!(%error, "could not re-mint the login session"),
    }
}

/// One refresh at a time, and not more than one per five minutes: a stale session throws off a
/// burst of 401s, and each is a signal to heal.
fn claim_refresh() -> bool {
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap();
    if last.is_some_and(|t| t.elapsed() < Duration::from_secs(5 * 60)) {
        return false;
    }
    *last = Some(Instant::now());
    true
}

/// Run the helper, with `first_line` written to it. Its stdin stays open until it ends: when this
/// app goes, the pipe closes and so does the window. The proxy goes in the environment, where other
/// users can't read it. Killed if the future is dropped.
async fn run(args: &[&str], first_line: Option<String>) -> std::io::Result<Output> {
    let name = format!("limusic-login{}", std::env::consts::EXE_SUFFIX);
    let mut cmd = tokio::process::Command::new(std::env::current_exe()?.with_file_name(name));
    cmd.args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if let Some(proxy) = limusic_core::http::proxy() {
        cmd.env("LIMUSIC_LOGIN_PROXY", proxy);
    }
    // CREATE_NO_WINDOW: a debug helper is a console program.
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000);
    let mut child = cmd.spawn()?;
    // Its account of what it saw (pages by host, cookie names), into this app's log as it happens.
    if let Some(stderr) = child.stderr.take() {
        tokio::spawn(async move {
            use tokio::io::AsyncBufReadExt as _;
            let mut lines = tokio::io::BufReader::new(stderr).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                tracing::info!(target: "limusic_login", "{line}");
            }
        });
    }
    let mut pipe = child.stdin.take();
    if let (Some(line), Some(pipe)) = (first_line, pipe.as_mut()) {
        pipe.write_all(format!("{line}\n").as_bytes()).await?;
        pipe.flush().await?;
    }
    let out = child.wait_with_output().await;
    drop(pipe);
    out
}
