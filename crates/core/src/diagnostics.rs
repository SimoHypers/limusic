//! The text a user hands over when something breaks: what this machine is, plus the tail of the
//! app's log with the secrets taken out. Both apps build it here; each adds the lines only it
//! knows (the WebKitGTK version, the install kind) to the header it passes in.
//!
//! A report used to cost a round of questions (version, distro, how they installed it) and then
//! walking someone to the log file by hand. This is that conversation, precomputed, behind one
//! button in Settings ▸ About.
//!
//! Redaction is the part that is not allowed to be lazy. The blob is written to be pasted into a
//! public GitHub issue, and the log carries cookies, PoTokens, signed googlevideo URLs and the
//! user's IP. The rules in [`redact`] are deliberately over-eager: losing a detail costs one
//! follow-up question, leaking a SAPISID costs the user their account.

use std::fmt::Write as _;
use std::io::{Read as _, Seek as _, SeekFrom};
use std::path::Path;
use std::sync::LazyLock;
use std::time::Duration;

use regex::Regex;

use crate::db::Db;

/// Ceiling on the whole report. A GitHub issue comment tops out at 65,536 characters and the point
/// of this is that it can be pasted into one.
const MAX_CHARS: usize = 60_000;

/// A current log shorter than this is a fresh launch, so the run that actually broke is the
/// previous one: include it too rather than handing back six lines of startup. Covers the common
/// "it broke, I restarted, then I reported it". Also how much of a long run's opening is kept:
/// the startup lines (which GPU and renderer were picked) that the tail would otherwise cut.
const FRESH_LOG_BYTES: u64 = 4096;

/// A run younger than this also brings the previous one along, however much it has logged: a
/// window that froze after hours is restarted and reported a few minutes later (#807), by which
/// time startup alone can pass [`FRESH_LOG_BYTES`].
const FRESH_RUN: Duration = Duration::from_secs(30 * 60);

/// The most of the budget the previous run may take. This run gets the rest.
const PREVIOUS_RUN_CHARS: usize = 20_000;

/// Env vars worth knowing about in a report. Anything whose value can carry a credential is
/// reported as `set` instead of printed.
const ENV_KEYS: &[&str] = &[
    "RUST_LOG",
    "LIMUSIC_MPV_LOG",
    "LIMUSIC_PROXY",
    "LIMUSIC_DISABLED_CLIENTS",
    "LIMUSIC_CIPHER",
    "WEBKIT_DISABLE_DMABUF_RENDERER",
    "WEBKIT_DMABUF_RENDERER_FORCE_SHM",
    "WEBKIT_USE_SKIA_FOR_COMPOSITION",
    "WEBKIT_FORCE_DMABUF_RENDERER",
    "WEBKIT_SKIA_ENABLE_CPU_RENDERING",
    "__NV_DISABLE_EXPLICIT_SYNC",
    "GDK_BACKEND",
    "LIMUSIC_GDK_BACKEND",
    "LIMUSIC_WEB_RECOVERY",
    "WGPU_BACKEND",
    "APPIMAGE",
];

/// Env vars printed as `set`, never by value.
///
/// APPIMAGE is here for privacy rather than secrecy: its value is the full path to the bundle,
/// which on most systems contains the user's account name, and this text is written to be pasted
/// into a public issue. `redact` turns $HOME into ~, which covers the usual case, but not an
/// AppImage run from /opt or a mounted volume. Whether this is an AppImage install is already on
/// the header's first line.
const SECRET_ENV_KEYS: &[&str] =
    &["LIMUSIC_PROXY", "LIMUSIC_COOKIE", "LIMUSIC_VISITOR_DATA", "APPIMAGE"];

/// The redacted `header` plus the redacted tail of `<dir>/<log>.log` (and of `<log>.log.1` when
/// this run is young), capped at [`MAX_CHARS`]. `header` is the caller's unredacted environment
/// block, ending in [`settings`]; `uptime` is how long this process has run, `None` when unknown.
pub fn report(header: &str, dir: &Path, log: &str, uptime: Option<Duration>) -> String {
    let mut out = String::new();
    out.push_str(
        "# Limusic diagnostics. Paste this into your bug report.\n\
         # Cookies, tokens, signed URLs, file paths and IP addresses have been removed.\n\n",
    );
    out.push_str(&redact(header));

    let budget = MAX_CHARS.saturating_sub(out.chars().count() + 64);
    let log = redact(&log_text(dir, log, budget, uptime));
    out.push_str("\n--- log ---\n");
    // Redaction can grow the text (a short token becomes `<redacted>`), so trim again, from the
    // front: the lines nearest the failure are the last ones.
    push_tail_chars(&mut out, &log, budget);
    out
}

/// Distro, kernel and session on Linux, as one line; nothing elsewhere, where the header's
/// os/arch line is all a report has needed so far.
pub fn system() -> String {
    #[cfg(target_os = "linux")]
    {
        // ponytail: read straight out of /etc and /proc, no dependency.
        let distro = std::fs::read_to_string("/etc/os-release")
            .ok()
            .and_then(|s| {
                s.lines().find_map(|l| {
                    l.strip_prefix("PRETTY_NAME=").map(|v| v.trim_matches('"').to_string())
                })
            })
            .unwrap_or_else(|| "unknown distro".into());
        let kernel = std::fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default();
        format!(
            "System: {distro}, kernel {}, {} session on {}\n",
            kernel.trim(),
            std::env::var("XDG_SESSION_TYPE").unwrap_or_else(|_| "?".into()),
            std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_else(|_| "?".into()),
        )
    }
    #[cfg(not(target_os = "linux"))]
    String::new()
}

/// The settings that most often explain a report, and the env vars set for this run.
pub fn settings(db: &Db) -> String {
    let mut out = String::new();
    // The key the setting is stored under (`AppState::disabled_clients`). This used to read
    // `disabled_clients`, which nothing writes, so it said "none" on every machine: the field
    // that matters most when a report says nothing plays.
    let disabled = db.get_setting("disabled_stream_clients").unwrap_or_default();
    let _ = writeln!(
        out,
        "Signed in: {} | Language: {} | Proxy: {} | Quality: {} | Normalize: {} | Crossfade: {} | Music videos: {} | Hide videos: {} | Disabled clients: {}",
        yes_no(db.get_setting("session_cookie").is_some_and(|c| !c.is_empty())),
        // The `hl` YouTube answers in, which decides which home shelves are recognised (#741).
        db.get_setting("locale").unwrap_or_else(|| "en".into()),
        yes_no(db.get_setting("proxy").is_some_and(|p| !p.is_empty())),
        db.get_setting("quality").unwrap_or_else(|| "HIGH".into()),
        yes_no(db.get_setting("normalize_volume").as_deref() != Some("false")),
        crate::state::saved_crossfade(db).map_or_else(|| "off".into(), |s| format!("{s}s")),
        yes_no(db.get_setting("music_videos").as_deref() == Some("true")),
        yes_no(db.get_setting("hide_videos").as_deref() == Some("true")),
        if disabled.is_empty() { "none".into() } else { disabled },
    );

    let env: Vec<String> = ENV_KEYS
        .iter()
        .filter_map(|k| {
            let raw = std::env::var(k).ok()?;
            Some(if SECRET_ENV_KEYS.contains(k) {
                format!("{k}=set")
            } else {
                format!("{k}={raw}")
            })
        })
        .collect();
    if !env.is_empty() {
        let _ = writeln!(out, "Env: {}", env.join(", "));
    }
    out
}

pub fn yes_no(b: bool) -> &'static str {
    if b {
        "yes"
    } else {
        "no"
    }
}

/// Whether the previous run's log belongs in the report: this run is under [`FRESH_RUN`] old, or
/// has logged under [`FRESH_LOG_BYTES`]. `uptime` is `None` when unknown.
fn include_previous(uptime: Option<Duration>, current_bytes: u64) -> bool {
    uptime.is_some_and(|u| u < FRESH_RUN) || current_bytes < FRESH_LOG_BYTES
}

/// The log to include: this run, preceded by the previous one when this run has barely started.
/// A run too long to fit keeps its opening lines above the tail.
fn log_text(dir: &Path, log: &str, budget: usize, uptime: Option<Duration>) -> String {
    let current = dir.join(format!("{log}.log"));
    let previous = dir.join(format!("{log}.log.1"));
    let mut text = String::new();
    let current_bytes = std::fs::metadata(&current).map(|m| m.len()).unwrap_or(0);
    if include_previous(uptime, current_bytes) {
        if let Some(t) = tail(&previous, PREVIOUS_RUN_CHARS.min(budget / 2)) {
            let _ = write!(
                text,
                "=== previous run ({log}.log.1) ===\n{t}\n=== this run ({log}.log) ===\n"
            );
        }
    }
    let left = budget.saturating_sub(text.len());
    let start = FRESH_LOG_BYTES as usize;
    if current_bytes as usize > left && left > 2 * start {
        if let Some(h) = head(&current, start) {
            let _ = write!(text, "{h}(lines cut)\n");
        }
    }
    let left = budget.saturating_sub(text.len());
    text.push_str(&tail(&current, left).unwrap_or_else(|| "(no log file)".into()));
    text
}

/// Last `budget` bytes of a file, starting at a line boundary (which is also a UTF-8 boundary).
/// Reads only those bytes: a long run's log can be far bigger than the report.
fn tail(path: &Path, budget: usize) -> Option<String> {
    let mut f = std::fs::File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    let cut = len.saturating_sub(budget as u64);
    f.seek(SeekFrom::Start(cut)).ok()?;
    let mut bytes = Vec::with_capacity(budget.min(len as usize));
    f.read_to_end(&mut bytes).ok()?;
    let start = if cut == 0 {
        0
    } else {
        bytes.iter().position(|b| *b == b'\n').map_or(bytes.len(), |i| i + 1)
    };
    Some(String::from_utf8_lossy(&bytes[start..]).into_owned())
}

/// First `budget` bytes of a file, ending at a line boundary.
fn head(path: &Path, budget: usize) -> Option<String> {
    let mut bytes = Vec::with_capacity(budget);
    std::fs::File::open(path).ok()?.take(budget as u64).read_to_end(&mut bytes).ok()?;
    let end = bytes.iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1);
    Some(String::from_utf8_lossy(&bytes[..end]).into_owned())
}

/// Append at most `budget` characters of `text`, keeping the end.
fn push_tail_chars(out: &mut String, text: &str, budget: usize) {
    let total = text.chars().count();
    if total <= budget {
        out.push_str(text);
        return;
    }
    out.push_str("(older lines trimmed)\n");
    out.extend(text.chars().skip(total - budget));
}

/// Strip everything a public issue must not carry. Over-eager on purpose, in this order:
///
/// 1. the home directory, which carries the user's account name, becomes `~`;
/// 2. known secret-bearing keys lose their value, however short it is (a `SAPISID` is under 40
///    characters, so rule 4 alone would miss it);
/// 3. every URL loses its query string, which is where `pot`, `sig`, `ip` and `ei` live;
/// 4. any run of 40+ token characters is assumed to be a credential;
/// 5. IPv4 addresses go, except loopback (the video proxy's own address is worth keeping).
pub fn redact(text: &str) -> String {
    static SECRET_KV: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            // The leading class rules out a Rust module path: `app_lib::potoken: …` is a tracing
            // target, not a `token: value` pair, and eating the rest of that line loses the message.
            // A JSON key keeps its closing quote; an `Authorization` value its scheme word.
            r#"(?im)(^|[^\w:])(cookie|authorization|sapisidhash|sapisid|hsid|ssid|apisid|psid|sid|__secure[a-z0-9_-]*|potoken|po_token|pot|signature|sig|api_sig|session_key|session_token|sk|token|visitor_?data|data_?sync_?id|api_?key)"?\s*[:=]\s*"?(?:(?:bearer|basic|sapisidhash)\s+)?([^\s",;&)]+)"#,
        )
        .unwrap()
    });
    static URL_QUERY: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"(https?://[^\s"'<>]+?)\?[^\s"'<>]*"#).unwrap());
    static LONG_TOKEN: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"[A-Za-z0-9_\-]{40,}").unwrap());
    static IPV4: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\b(?:\d{1,3}\.){3}\d{1,3}\b").unwrap());
    // Candidates only: a log time (`12:31:35`) or a module path (`core::db`) looks the same, so
    // the replace below keeps anything without a `::` or all eight groups, or without a digit.
    static IPV6: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)\b[0-9a-f]{1,4}(?::[0-9a-f]{0,4}){2,7}").unwrap());

    let mut text = text.to_string();
    for var in ["HOME", "USERPROFILE"] {
        if let Ok(home) = std::env::var(var) {
            if home.len() > 1 {
                text = text.replace(&home, "~");
            }
        }
    }
    let text = SECRET_KV.replace_all(&text, "${1}${2}=<redacted>");
    let text = URL_QUERY.replace_all(&text, "${1}?<redacted>");
    let text = IPV4.replace_all(&text, |c: &regex::Captures| {
        let ip = &c[0];
        if ip.starts_with("127.") || ip.starts_with("0.") {
            ip.to_string()
        } else {
            "<ip>".to_string()
        }
    });
    let text = IPV6.replace_all(&text, |c: &regex::Captures| {
        let ip = &c[0];
        let shaped = ip.contains("::") || ip.matches(':').count() == 7;
        if shaped && ip.bytes().any(|b| b.is_ascii_digit()) {
            "<ip>".to_string()
        } else {
            ip.to_string()
        }
    });
    LONG_TOKEN.replace_all(&text, "<redacted>").into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redaction_strips_what_a_public_issue_must_not_carry() {
        let log = concat!(
            "cookie: SAPISID=aB3dEfGhIjKlMnOpQr; __Secure-3PAPISID=zZ9\n",
            "GET https://rr5---sn-abc.googlevideo.com/videoplayback?pot=AbCdEf&ip=203.0.113.9&sig=xyz\n",
            "visitorData=CgtabcdefghijklmnopqrstuvwxyzABCDEFGHIJ0123456789\n",
            "video_id=dQw4w9WgXcQ proxy at 127.0.0.1:8080\n",
            "INFO app_lib::potoken: session token still valid, skipping the bootstrap\n",
            // mpv's own log reaches this file now (LIMUSIC_MPV_LOG), and at `v` it prints the
            // whole signed URL it was handed.
            "INFO mpv: [cplayer] Playing: https://rr5---sn-abc.googlevideo.com/videoplayback?expire=1789575360&sig=AE0s2JYwRgIhAIzeTLdUmzZHPIYZUZW7LL1NlnqZ50b1nk\n",
            "authorization: Bearer shortbearer1\n",
            "body {\"sid\":\"quotedsid2\",\"token\": \"quotedtok3\"}\n",
            "connect to [2001:db8::1234]:443 failed, local 2a00:1450:4001:82a:0:0:0:200e\n",
            "2026-12-20T12:31:35.418104Z INFO limusic_core::db::open: ready, mac aa:bb:cc:dd:ee:ff\n",
        );
        let out = redact(log);
        for leaked in [
            "aB3dEfGhIjKlMnOpQr",
            "AbCdEf",
            "203.0.113.9",
            "zZ9",
            "0123456789",
            "AE0s2JYwRgIhAIzeTLdUmzZHPIYZUZW7LL1NlnqZ50b1nk",
            "shortbearer1",
            "quotedsid2",
            "quotedtok3",
            "2001:db8",
            "4001:82a",
        ] {
            assert!(!out.contains(leaked), "{leaked} survived redaction:\n{out}");
        }
        // An mpv line keeps its subsystem prefix, which is the part that says where a stall was.
        assert!(out.contains("mpv: [cplayer] Playing:"), "{out}");
        // Still readable: the loopback proxy, the video id and the host stay.
        assert!(out.contains("dQw4w9WgXcQ"), "{out}");
        assert!(out.contains("127.0.0.1"), "{out}");
        assert!(out.contains("googlevideo.com/videoplayback"), "{out}");
        // A tracing target that merely ends in a secret-ish word keeps its message.
        assert!(out.contains("app_lib::potoken: session token still valid"), "{out}");
        // What only looks like an IPv6 address: a log time, a module path, a MAC.
        assert!(out.contains("12:31:35.418104Z INFO limusic_core::db::open: ready"), "{out}");
        assert!(out.contains("aa:bb:cc:dd:ee:ff"), "{out}");
    }

    // The header is built by each app from its own handles. The two tests below feed `redact`
    // header-shaped strings instead, which is the part that decides what reaches a public issue.

    #[test]
    fn redaction_takes_the_username_out_of_an_appimage_path() {
        // The real home, not a made-up one: setting HOME races every other test that reads it.
        let home = ["HOME", "USERPROFILE"]
            .iter()
            .find_map(|v| std::env::var(v).ok().filter(|h| h.len() > 1))
            .expect("a home directory");
        let out =
            redact(&format!("Env: RUST_LOG=info, APPIMAGE={home}/Downloads/limusic.AppImage\n"));
        assert!(!out.contains(&home), "username survived redaction:\n{out}");
        assert!(out.contains("Env: RUST_LOG=info, APPIMAGE=~/Downloads/limusic.AppImage"), "{out}");
    }

    #[test]
    fn redaction_leaves_the_header_readable() {
        let header = concat!(
            "Limusic 0.7.3 (linux x86_64, AppImage)\n",
            "System: Fedora Linux 44 (KDE Plasma), kernel 7.1.8-200.fc44.x86_64, wayland session on KDE\n",
            "WebKitGTK: 2.50.6, NVIDIA: yes\n",
            "Signed in: yes | Proxy: no | Quality: HIGH | Normalize: yes | Crossfade: 5s | Music videos: yes | Disabled clients: none\n",
        );
        let out = redact(header);
        for kept in [
            "Limusic 0.7.3",
            "Fedora Linux 44",
            "7.1.8-200.fc44.x86_64",
            "WebKitGTK: 2.50.6",
            "Quality: HIGH",
            "Normalize: yes",
            "Crossfade: 5s",
            "Disabled clients: none",
        ] {
            assert!(out.contains(kept), "{kept} lost to redaction:\n{out}");
        }
    }

    #[test]
    fn appimage_is_never_printed_by_value() {
        assert!(SECRET_ENV_KEYS.contains(&"APPIMAGE"));
    }

    #[test]
    fn tail_keeps_the_end_and_never_splits_a_line() {
        let dir = std::env::temp_dir().join("limusic-diag-test");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.log");
        std::fs::write(&path, "first line\nsecond line\nthird line\n").unwrap();
        let out = tail(&path, 20).unwrap();
        assert!(out.starts_with("second line") || out.starts_with("third line"), "{out}");
        assert!(out.ends_with("third line\n"), "{out}");
        assert_eq!(tail(&path, 10_000).unwrap(), "first line\nsecond line\nthird line\n");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn the_previous_run_comes_along_while_this_one_is_young_or_short() {
        let min = |m: u64| Some(Duration::from_secs(m * 60));
        // A young run, however much it logged.
        assert!(include_previous(min(5), 1_000_000));
        assert!(!include_previous(min(30), 1_000_000));
        // A short log, however old the run.
        assert!(include_previous(min(600), 100));
        assert!(include_previous(None, FRESH_LOG_BYTES - 1));
        assert!(!include_previous(None, FRESH_LOG_BYTES));
    }

    #[test]
    fn the_previous_run_takes_at_most_its_share() {
        let dir = std::env::temp_dir().join("limusic-diag-prev-test");
        std::fs::create_dir_all(&dir).unwrap();
        let line = "x".repeat(99) + "\n";
        std::fs::write(dir.join("limusic.log.1"), line.repeat(1000)).unwrap();
        std::fs::write(dir.join("limusic.log"), line.repeat(1000)).unwrap();

        let young = log_text(&dir, "limusic", 60_000, Some(Duration::from_secs(60)));
        let (prev, this) = young.split_once("=== this run (limusic.log) ===").unwrap();
        assert!(prev.starts_with("=== previous run (limusic.log.1) ===\n"), "{prev}");
        assert!(prev.len() <= PREVIOUS_RUN_CHARS + 64, "{}", prev.len());
        assert!(this.len() > 30_000, "{}", this.len());

        let old = log_text(&dir, "limusic", 60_000, Some(Duration::from_secs(3600)));
        assert!(!old.contains("previous run"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_long_run_keeps_its_opening_lines() {
        let dir = std::env::temp_dir().join("limusic-diag-head-test");
        std::fs::create_dir_all(&dir).unwrap();
        let body = ("x".repeat(99) + "\n").repeat(2000);
        std::fs::write(
            dir.join("limusic-native.log"),
            format!("Selected GPU adapter\n{body}last\n"),
        )
        .unwrap();
        let out = log_text(&dir, "limusic-native", 60_000, Some(Duration::from_secs(3600)));
        assert!(out.starts_with("Selected GPU adapter\n"), "{}", &out[..200]);
        assert!(out.contains("(lines cut)\n") && out.ends_with("last\n"));
        assert!(out.len() <= 60_000, "{}", out.len());
        // A short run is whole, with nothing cut.
        std::fs::write(dir.join("limusic-native.log"), "a\nb\n").unwrap();
        let out = log_text(&dir, "limusic-native", 60_000, Some(Duration::from_secs(3600)));
        assert_eq!(out, "a\nb\n");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn push_tail_chars_respects_the_budget() {
        let mut out = String::new();
        push_tail_chars(&mut out, "abcdefghij", 4);
        assert!(out.ends_with("ghij"), "{out}");
        let mut out = String::new();
        push_tail_chars(&mut out, "abc", 40);
        assert_eq!(out, "abc");
    }
}
