//! Google sign-in through `limusic-login` (crates/login, native/DECISIONS.md D43): this app never loads a
//! webview, so the sign-in window is a program of its own, next to this one, that prints the
//! `Cookie` header and exits (on Windows once its profile is saved). The cookie then goes through
//! the engine's sign-in, the same one the Tauri app's login webview feeds.

use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use limusic_core::state::AppState;
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::process::Command;
use tokio::sync::{MutexGuard, Notify};

/// The helper's exit codes (crates/login/src/main.rs).
const CANCELLED: i32 = 2;
const CLEAR_FAILED: i32 = 4;

/// One helper at a time: two would share one browser profile.
static HELPER: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
/// A sign-in the user started outranks a heal, or a helper saving its profile, in the background.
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
    let turn = HELPER.lock().await;
    let theme = if look.dark { "dark" } else { "light" };
    let mut args = vec!["--title", &look.title, "--theme", theme, "--background", &look.background];
    if add_account {
        args.push("--add-account");
    }
    let (jar, code) = match run(&args, None, turn).await {
        Ok(ended) => ended,
        Err(e) => {
            tracing::warn!(error = %e, "could not start the sign-in window");
            return Window::Failed;
        }
    };
    match code {
        _ if !jar.is_empty() => Window::Jar(jar),
        // Nothing printed is the window closed: macOS's Quit ends it with 0.
        Some(0 | CANCELLED) => Window::Cancelled,
        Some(CLEAR_FAILED) => Window::ClearFailed,
        code => {
            tracing::warn!(?code, "the sign-in window failed");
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
    let Ok(turn) = HELPER.try_lock() else { return };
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
        out = tokio::time::timeout(Duration::from_secs(60), run(&["--refresh"], Some(current), turn)) => out,
        _ = stop => return,
    };
    let jar = match out {
        Ok(Ok((jar, _))) if !jar.is_empty() => jar,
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

/// Run the helper, with `first_line` written to it, until it prints a jar or ends without one: the
/// jar (empty if none) and its exit code. The proxy goes in the environment, where other users can't
/// read it.
async fn run(
    args: &[&str],
    first_line: Option<String>,
    turn: MutexGuard<'static, ()>,
) -> std::io::Result<(String, Option<i32>)> {
    let name = format!("limusic-login{}", std::env::consts::EXE_SUFFIX);
    let mut cmd = Command::new(std::env::current_exe()?.with_file_name(name));
    cmd.args(args);
    if let Some(proxy) = limusic_core::http::proxy() {
        cmd.env("LIMUSIC_LOGIN_PROXY", proxy);
    }
    if let Some(dir) = crate::portable_dir() {
        cmd.env("LIMUSIC_LOGIN_PROFILE", dir);
    }
    // CREATE_NO_WINDOW: a debug helper is a console program.
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000);
    first_jar(cmd, first_line, turn).await
}

/// `run`, for any program. Its stdin stays open until it ends: when this app goes, the pipe closes
/// and so does the window. Killed if the future is dropped before it answers.
///
/// On Windows the helper goes on after its jar, hidden, until the browser profile is on disk. It
/// keeps its `turn` for that, unless the user opens the sign-in window meanwhile.
async fn first_jar(
    mut cmd: Command,
    first_line: Option<String>,
    turn: MutexGuard<'static, ()>,
) -> std::io::Result<(String, Option<i32>)> {
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    // Its account of what it saw (pages by host, cookie names), into this app's log as it happens.
    if let Some(stderr) = child.stderr.take() {
        tokio::spawn(async move {
            let mut lines = BufReader::new(stderr).lines();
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
    let mut jar = String::new();
    if let Some(stdout) = child.stdout.take() {
        BufReader::new(stdout).read_line(&mut jar).await?;
    }
    let jar = jar.trim().to_owned();
    if jar.is_empty() {
        let code = child.wait().await?.code();
        drop(pipe);
        return Ok((jar, code));
    }
    let stop = STOP_HEAL.notified();
    tokio::spawn(async move {
        let _held = (turn, pipe);
        tokio::select! {
            _ = child.wait() => return,
            _ = stop => {}
        }
        let _ = child.kill().await;
    });
    Ok((jar, Some(0)))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// The app gets the jar at once, the helper keeps the profile while it saves, and a sign-in
    /// window takes it over.
    #[tokio::test]
    async fn a_jar_does_not_wait_for_the_profile_to_be_saved() {
        let sh = |script: &str| {
            let mut cmd = Command::new("sh");
            cmd.args(["-c", script]);
            cmd
        };
        let wait = |f| tokio::time::timeout(Duration::from_secs(10), f);

        let turn = HELPER.lock().await;
        let run =
            first_jar(sh("read l; echo \"$l; b=2\"; exec sleep 60"), Some("a=1".into()), turn);
        assert_eq!(wait(run).await.unwrap().unwrap(), ("a=1; b=2".to_owned(), Some(0)));
        assert!(HELPER.try_lock().is_err(), "a heal must not share the profile");
        STOP_HEAL.notify_waiters();
        let turn = tokio::time::timeout(Duration::from_secs(10), HELPER.lock()).await.unwrap();

        // No jar: how it ended is the answer.
        let run = first_jar(sh("exit 2"), None, turn);
        assert_eq!(wait(run).await.unwrap().unwrap(), (String::new(), Some(CANCELLED)));
        assert!(HELPER.try_lock().is_ok());
    }
}
