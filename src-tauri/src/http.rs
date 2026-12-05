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

use std::sync::OnceLock;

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
/// response's credentials makes it retry the request with `Proxy-Authorization` — no dialog, no
/// change to the setting.
///
/// Per window, because the event lives on the webview and not on the environment. A challenge that
/// is not the proxy's is left alone, so a site's own `401` still prompts instead of receiving the
/// proxy's password.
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
        // Before this interface (runtime 1.0.1108) there is no event to answer, and the native
        // dialog remains the only way through.
        let Ok(core) = core.cast::<ICoreWebView2_10>() else {
            return tracing::warn!(label, "webview2: runtime has no proxy auth event");
        };
        let handler = BasicAuthenticationRequestedEventHandler::create(Box::new(move |_, args| {
            let Some(args) = args else { return Ok(()) };
            if !challenge_from_proxy(&args, &host, port) {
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

/// Whether a WebView2 challenge came from the proxy itself: the event is the same one a site's
/// `401` raises, and the proxy's password is not that site's business.
#[cfg(windows)]
fn challenge_from_proxy(
    args: &webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2BasicAuthenticationRequestedEventArgs,
    host: &str,
    port: Option<u16>,
) -> bool {
    // For a proxy challenge this is the proxy's own URI (CoreWebView2 docs), and it is allocated
    // with CoTaskMemAlloc, so `take_pwstr` copies and frees it.
    let mut uri = windows::core::PWSTR::null();
    if unsafe { args.Uri(&mut uri) }.is_err() {
        return false;
    }
    tauri::Url::parse(&webview2_com::take_pwstr(uri))
        .is_ok_and(|u| u.host_str() == Some(host) && u.port() == port)
}

/// The user and password in the proxy setting's userinfo, percent-decoded. `None` when the setting
/// carries no username, which is also what a proxy without authentication looks like.
#[cfg_attr(not(windows), allow(dead_code))]
fn credentials(proxy: &str) -> Option<(String, String)> {
    let url = tauri::Url::parse(proxy).ok()?;
    let user = percent_decode(url.username());
    (!user.is_empty()).then(|| (user, percent_decode(url.password().unwrap_or_default())))
}

/// Percent-decodes one URI userinfo component (RFC 3986 §2.1). `+` stays a plus: it only means a
/// space in form encoding, and a password typed into the settings field is not form-encoded.
#[cfg_attr(not(windows), allow(dead_code))]
fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match (
            bytes[i],
            bytes.get(i + 1).and_then(|h| hex(*h)),
            bytes.get(i + 2).and_then(|l| hex(*l)),
        ) {
            (b'%', Some(hi), Some(lo)) => {
                out.push(hi << 4 | lo);
                i += 3;
            }
            (b, _, _) => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg_attr(not(windows), allow(dead_code))]
fn hex(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        b'A'..=b'F' => Some(c - b'A' + 10),
        _ => None,
    }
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
    use super::{credentials, percent_decode, webview_url};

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
    fn percent_decode_leaves_what_is_not_an_escape() {
        assert_eq!(percent_decode("p%40ss"), "p@ss");
        assert_eq!(percent_decode("a+b"), "a+b");
        assert_eq!(percent_decode("50%"), "50%");
        assert_eq!(percent_decode("%zz"), "%zz");
        assert_eq!(percent_decode(""), "");
    }
}
