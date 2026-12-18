//! The app's one outbound HTTP client.
//!
//! There used to be six of these inside `src-tauri` (orchestrator, PoToken, cipher fetcher, cipher
//! config, lyrics, and Last.fm twice), each built from its own `Client::builder()`. `reqwest` pools
//! connections and holds its TLS config per client, so that was six rustls configs, six connection
//! pools and six sets of idle sockets to the same handful of Google hosts.
//!
//! Everything the separate clients were configured for (a User-Agent, a timeout) is per-request
//! state, so it moved to the call sites. The User-Agent is deliberately NOT a default here: what
//! YouTube serves for `player.js` depends on it, so it should be visible at the fetch rather than
//! inherited from somewhere else and quietly lost in a later edit.
//!
//! `crates/innertube` keeps its own client on purpose. It is the other side of the transport
//! boundary (context/11) and it configures a proxy per session, which is client-level state.

use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Desktop Chrome. YouTube serves the web `player.js` and the BotGuard endpoints against this, so
/// the cipher fetcher and the PoToken minter both send it.
pub const WEB_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

static PROXY: OnceLock<String> = OnceLock::new();

/// Point this client at the user's proxy. Called once during setup, before anything fetches:
/// [`client`] reads it when it builds, so a later call changes nothing (the setting already
/// says "restart to apply").
///
/// The `proxy` setting used to reach `crates/innertube` alone, which left player.js, the BotGuard
/// endpoints, lyrics and the music-video proxy going direct (#241).
pub fn set_proxy(proxy: Option<&str>) {
    if let Some(p) = proxy.map(str::trim).filter(|p| !p.is_empty()) {
        let _ = PROXY.set(p.to_owned());
    }
}

/// Whether [`client`] was pointed at a user proxy. mpv gets the same setting as its `http-proxy`
/// (#241), and ffmpeg would send a loopback URL through it, so the audio proxy has to stand down
/// when this is set. See `state::mpv_stream_url`.
pub fn has_proxy() -> bool {
    PROXY.get().is_some()
}

/// The proxy setting itself, for an mpv built after startup (the Recap's preview player).
pub fn proxy() -> Option<&'static str> {
    PROXY.get().map(String::as_str)
}

/// The proxy setting in the one shape a webview takes: `http://` or `socks5://` with an explicit
/// port. Anything else fails the window build in `tauri-runtime-wry` (`parse_proxy_url`), so it
/// leaves the webviews on the system proxy instead. Credentials do not travel in this URL: wry
/// turns it into a WebView2 browser argument, which takes a host and a port only, so
/// [`answer_proxy_auth`] hands WebView2 the userinfo separately (#901).
///
/// The webviews load the artwork and the sign-in page themselves, so before this the setting never
/// reached them and the images broke behind a proxy that only Limusic knew about (#465).
#[cfg_attr(target_os = "macos", allow(dead_code))]
pub fn webview_proxy() -> Option<tauri::Url> {
    static URL: OnceLock<Option<tauri::Url>> = OnceLock::new();
    URL.get_or_init(|| {
        let p = PROXY.get()?;
        let url = webview_url(p);
        if url.is_none() {
            // Scheme only, as in `client`.
            let scheme = p.split_once("://").map_or("(none)", |(s, _)| s);
            tracing::warn!(scheme, "webviews need http:// or socks5:// with a port, going direct");
        }
        url
    })
    .clone()
}

#[cfg_attr(target_os = "macos", allow(dead_code))]
fn webview_url(proxy: &str) -> Option<tauri::Url> {
    tauri::Url::parse(proxy).ok().filter(|u| {
        matches!(u.scheme(), "http" | "socks5") && u.host_str().is_some() && u.port().is_some()
    })
}

/// Gives a webview window the user's proxy, on Windows. Every webview has to get the same one:
/// wry turns it into a WebView2 browser argument, and WebView2 refuses to create an environment
/// whose options differ from the one already running on the same data folder (ERROR_INVALID_STATE),
/// so a window built without it would fail to open. Linux sets it once on the shared WebKit context
/// instead (`tune_webview`), and macOS would need tauri's `macos-proxy` feature.
pub fn proxied<'a, R: tauri::Runtime, M: tauri::Manager<R>>(
    b: tauri::WebviewWindowBuilder<'a, R, M>,
) -> tauri::WebviewWindowBuilder<'a, R, M> {
    #[cfg(windows)]
    if let Some(url) = webview_proxy() {
        return b.proxy_url(url);
    }
    b
}

/// Answers WebView2's proxy authentication challenge with the credentials from the setting (#901).
///
/// `--proxy-server=http://host:port` is all wry can give WebView2, so a proxy that asks for a
/// password answered `407` to everything the webviews fetched on their own: the artwork was broken,
/// and the one way through was the native dialog that the sign-in window happened to show. WebView2
/// raises `BasicAuthenticationRequested` for a proxy challenge too, and a handler that fills in the
/// response's credentials makes it retry the request with `Proxy-Authorization`: no dialog, no
/// change to the setting.
///
/// Per window, because the event lives on the webview and not on the environment. A challenge that
/// is not the proxy's is left alone, so a site's own `401` still prompts instead of receiving the
/// proxy's password. Answers stop after a burst of them ([`allow_answer`]) and the dialog takes
/// over, since a password the proxy rejects would otherwise loop the same request forever.
#[cfg(windows)]
pub fn answer_proxy_auth(win: &tauri::WebviewWindow) {
    use webview2_com::BasicAuthenticationRequestedEventHandler;
    use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2_10;
    use windows::core::{Interface, HSTRING};

    let Some((user, pass)) = PROXY.get().and_then(|p| credentials(p)) else {
        return;
    };
    let Some(proxy) = webview_proxy() else { return };
    let host = proxy.host_str().unwrap_or_default().to_owned();
    let port = proxy.port();
    let label = win.label().to_owned();

    let res = win.with_webview(move |wv| {
        let core = match unsafe { wv.controller().CoreWebView2() } {
            Ok(core) => core,
            Err(e) => return tracing::warn!(label, error = %e, "webview2: no core view to proxy"),
        };
        // Before this interface (runtime 1.0.1150.38, the release that first shipped it) there is
        // no event to answer, and the native dialog remains the only way through.
        let Ok(core) = core.cast::<ICoreWebView2_10>() else {
            return tracing::warn!(label, "webview2: runtime has no proxy auth event");
        };
        // The handler is moved into the webview and outlives this call, so its copy of the label is
        // its own: the outer one is still needed after the handler is installed.
        let handler_label = label.clone();
        let handler = BasicAuthenticationRequestedEventHandler::create(Box::new(move |_, args| {
            let Some(args) = args else { return Ok(()) };
            let Some(asked) = challenge_uri(&args) else { return Ok(()) };
            if !is_proxy_challenge(&asked, &host, port) {
                // Left to the webview. Logged because a wrong discriminator here looks exactly
                // like the bug this handler exists to fix: broken artwork, and no line saying
                // the handler saw the challenge and chose not to answer it.
                tracing::debug!(
                    label = %handler_label,
                    challenged = %asked,
                    host = %host,
                    port = ?port,
                    "webview2: a challenge that is not the proxy's is left to the webview"
                );
                return Ok(());
            }
            if !allow_answer() {
                tracing::debug!(
                    label = %handler_label,
                    "webview2: burst of proxy auth answers spent, leaving it to the dialog"
                );
                return Ok(());
            }
            if let Ok(response) = unsafe { args.Response() } {
                unsafe {
                    let _ = response.SetUserName(&HSTRING::from(user.as_str()));
                    let _ = response.SetPassword(&HSTRING::from(pass.as_str()));
                }
            }
            Ok(())
        }));
        let mut token = 0;
        if let Err(e) = unsafe { core.add_BasicAuthenticationRequested(&handler, &mut token) } {
            tracing::warn!(label, error = %e, "webview2: proxy auth handler refused");
        }
    });
    if let Err(e) = res {
        tracing::warn!(label = win.label(), error = %e, "could not install the proxy auth handler");
    }
}

/// Same call on every other engine: nothing to answer, since none of them is given a credential-less
/// proxy in the first place (Linux hands WebKit the whole URL, macOS uses the system proxy).
#[cfg(not(windows))]
pub fn answer_proxy_auth(_win: &tauri::WebviewWindow) {}

/// How many challenges one burst is answered. Every artwork the page asks for at once raises its own
/// challenge before WebView2 has the credentials cached, so one answer is not enough. A password the
/// proxy rejects makes the same request retry and challenge again, indefinitely, and answering that
/// forever keeps the native dialog off the screen, which is the only place it can be corrected.
#[cfg_attr(not(windows), allow(dead_code))]
const ANSWERS_PER_BURST: u32 = 8;

/// Answers spent on the current burst, and when the last one was. Once the credentials are cached
/// the challenges stop, so a challenge after a quiet spell is a proxy asking again (a restart, a
/// rotated password) and gets a fresh allowance.
#[cfg_attr(not(windows), allow(dead_code))]
static ANSWERS: Mutex<Answers> = Mutex::new(Answers { spent: 0, last: None });

#[cfg_attr(not(windows), allow(dead_code))]
struct Answers {
    spent: u32,
    last: Option<Instant>,
}

/// Whether this challenge gets the credentials, or the native dialog does.
#[cfg_attr(not(windows), allow(dead_code))]
fn allow_answer() -> bool {
    /// Nothing challenged for this long, so the last burst is over.
    const QUIET: Duration = Duration::from_secs(60);

    let mut answers = ANSWERS.lock().unwrap_or_else(|e| e.into_inner());
    let now = Instant::now();
    let fresh = match answers.last {
        Some(t) => now.saturating_duration_since(t) > QUIET,
        None => true,
    };
    if fresh {
        answers.spent = 0;
    }
    answers.spent += 1;
    answers.last = Some(now);
    answers.spent <= ANSWERS_PER_BURST
}

/// The URI a challenge names: the site's own address for the site's `401`, the proxy's for a proxy
/// challenge (CoreWebView2 docs). Allocated with CoTaskMemAlloc, so `take_pwstr` copies and frees it.
#[cfg(windows)]
fn challenge_uri(
    args: &webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2BasicAuthenticationRequestedEventArgs,
) -> Option<tauri::Url> {
    let mut uri = windows::core::PWSTR::null();
    if unsafe { args.Uri(&mut uri) }.is_err() {
        return None;
    }
    tauri::Url::parse(&webview2_com::take_pwstr(uri)).ok()
}

/// Whether a challenge came from the proxy itself: the event is the same one a site's `401` raises,
/// and the proxy's password is not that site's business. Host and port are compared rather than the
/// whole URI, since the challenge carries the proxy's address without the setting's userinfo.
#[cfg_attr(not(windows), allow(dead_code))]
fn is_proxy_challenge(asked: &tauri::Url, host: &str, port: Option<u16>) -> bool {
    asked.host_str() == Some(host) && asked.port() == port
}

/// The user and password in the proxy setting's userinfo, percent-decoded. `None` when the setting
/// carries no username, which is also what a proxy without authentication looks like.
#[cfg_attr(not(windows), allow(dead_code))]
fn credentials(proxy: &str) -> Option<(String, String)> {
    // Percent-decoded, since a password with `@` or `:` has to be encoded to survive the URI parse
    // and WebView2 wants it back as typed. `decode_binary` leaves `+` a plus (`+` only means a space
    // in form encoding) and passes an escape it cannot read through unchanged.
    let url = tauri::Url::parse(proxy).ok()?;
    let user = decode(url.username());
    let pass = decode(url.password().unwrap_or_default());
    (!user.is_empty()).then_some((user, pass))
}

/// One userinfo component percent-decoded to its own `String`, so the decode's buffer does not have
/// to outlive the borrow.
fn decode(s: &str) -> String {
    String::from_utf8_lossy(&urlencoding::decode_binary(s.as_bytes())).into_owned()
}

pub fn client() -> &'static reqwest::Client {
    static HTTP: OnceLock<reqwest::Client> = OnceLock::new();
    HTTP.get_or_init(|| {
        // No default User-Agent and no default timeout: both are set per request, by the callers
        // that actually need them.
        let mut b = reqwest::Client::builder();
        if let Some(p) = PROXY.get() {
            match reqwest::Proxy::all(p.as_str()) {
                Ok(proxy) => b = b.proxy(proxy),
                // Scheme only: the URI can carry credentials in its userinfo, and this lands in
                // limusic.log, which is what users attach to bug reports.
                Err(e) => {
                    let scheme = p.split_once("://").map_or("(none)", |(s, _)| s);
                    tracing::warn!(scheme, "unusable proxy setting, going direct: {e}")
                }
            }
        }
        b.build().unwrap_or_default()
    })
}

/// Whether YouTube Music answers at all. Any status counts, only getting no reply means the
/// network is down.
pub async fn network_reachable() -> bool {
    client()
        .head("https://music.youtube.com/")
        .timeout(std::time::Duration::from_secs(5))
        .send()
        .await
        .is_ok()
}

/// Waits about a minute for [`network_reachable`], probing again on a backoff. Returns false if
/// the network never came up.
pub async fn wait_for_network() -> bool {
    for delay in [0, 2, 4, 8, 15, 30] {
        tokio::time::sleep(std::time::Duration::from_secs(delay)).await;
        if network_reachable().await {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::{
        allow_answer, credentials, is_proxy_challenge, webview_url, ANSWERS, ANSWERS_PER_BURST,
    };

    #[test]
    fn webview_url_takes_only_what_wry_can_build() {
        assert!(webview_url("http://127.0.0.1:7890").is_some());
        assert!(webview_url("socks5://user:pass@proxy.lan:1080").is_some());
        // `parse_proxy_url` refuses these schemes, which would fail the window build.
        assert!(webview_url("https://proxy.lan:8443").is_none());
        assert!(webview_url("socks5h://proxy.lan:1080").is_none());
        // No port reaches wry as an empty one, and the url crate drops a default :80.
        assert!(webview_url("http://proxy.lan").is_none());
        assert!(webview_url("http://proxy.lan:80").is_none());
        assert!(webview_url("127.0.0.1:7890").is_none());
    }

    #[test]
    fn credentials_come_out_of_the_userinfo() {
        assert_eq!(
            credentials("http://Proxy_ID:Proxy_PW@proxy.lan:8080"),
            Some(("Proxy_ID".to_owned(), "Proxy_PW".to_owned()))
        );
        // The setting is plain text, but a password with `@` or `:` has to be encoded to survive
        // the URI parse, and WebView2 wants it back as typed.
        assert_eq!(
            credentials("http://user:p%40ss%3Aword@proxy.lan:8080"),
            Some(("user".to_owned(), "p@ss:word".to_owned()))
        );
        assert_eq!(
            credentials("http://user@proxy.lan:8080"),
            Some(("user".to_owned(), String::new()))
        );
        assert_eq!(credentials("http://proxy.lan:8080"), None);
        assert_eq!(credentials("proxy.lan:8080"), None);
    }

    #[test]
    fn answers_stop_after_a_burst() {
        let spent = || ANSWERS.lock().unwrap_or_else(|e| e.into_inner()).spent;
        let quiet = || {
            ANSWERS.lock().unwrap_or_else(|e| e.into_inner()).last = None;
        };
        ANSWERS.lock().unwrap_or_else(|e| e.into_inner()).spent = 0;
        for _ in 0..ANSWERS_PER_BURST {
            assert!(allow_answer());
        }
        assert_eq!(spent(), ANSWERS_PER_BURST);
        assert!(!allow_answer(), "a rejected password hands the request to the dialog");
        // Not a wrong password, but a proxy that starts asking again: the burst is over.
        quiet();
        assert!(allow_answer());
        assert_eq!(spent(), 1);
    }

    #[test]
    fn a_challenge_is_the_proxy_only_when_host_and_port_both_match() {
        let proxy = tauri::Url::parse("http://proxy.lan:8080/").expect("the proxy URI parses");
        assert!(is_proxy_challenge(&proxy, "proxy.lan", Some(8080)));
        // A site's own 401 names the site, and must never be handed the proxy's password.
        let site = tauri::Url::parse("https://music.youtube.com/").expect("a site URI parses");
        assert!(!is_proxy_challenge(&site, "proxy.lan", Some(8080)));
        // Same host, another port: a second proxy, not this one.
        assert!(!is_proxy_challenge(&proxy, "proxy.lan", Some(9090)));
        assert!(!is_proxy_challenge(&proxy, "proxy.lan", None));
        // A default port is no port in both shapes, so an 80-proxy still matches itself.
        let plain = tauri::Url::parse("http://proxy.lan/").expect("the proxy URI parses");
        assert!(is_proxy_challenge(&plain, "proxy.lan", None));
    }
}
