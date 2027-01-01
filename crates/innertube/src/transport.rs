//! HTTP transport. context/01. Pure — no Tauri/webview/mpv.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use reqwest::header::{HeaderMap, HeaderName, HeaderValue, SET_COOKIE};
use serde::Serialize;
use sha1::{Digest, Sha1};
use tokio::sync::{watch, Mutex, Notify};

use crate::ailist::{Ai, AiList};
use crate::blocklist::BlockList;
use crate::clients::YouTubeClient;
use crate::models::context::Locale;
use crate::models::subtitles::{parse_cues, Cue};

pub const BASE_URL: &str = "https://music.youtube.com/youtubei/v1/";
pub const ORIGIN: &str = "https://music.youtube.com";
pub const REFERER: &str = "https://music.youtube.com/";
pub const SW_JS_DATA_URL: &str = "https://music.youtube.com/sw.js_data";
const FRONT_PAGE_URL: &str = "https://music.youtube.com/";

/// How long a rejected request waits for a heal it has no evidence is running.
///
/// Deliberately *not* sized to the healer's worst case, because nothing here can know it: the
/// app's refresh allows 45s for its webview alone, then reads a cookie jar off the main thread
/// with no deadline of its own, then signs in over requests that each retry three times against
/// a 60s client timeout. Any number picked here would be a guess, and reports a false "session
/// expired" the moment a slow heal outruns it. So a waiter that can see a heal genuinely in
/// flight ([`InnerTube::begin_heal`]) keeps waiting, and this bounds only the case where nothing
/// answered at all, including no listener: the crate stays pure, so it cannot require one.
pub const HEAL_TIMEOUT: Duration = Duration::from_secs(90);

tokio::task_local! {
    /// Set for the span of the app's own healing and auth work. See [`without_healing`].
    static NO_HEALING: ();
}

/// Run `f` with heal-waiting turned off for anything it requests.
///
/// Wraps the healer itself (`refresh_session` -> `sign_in` -> `account_menu` -> [`InnerTube::post`]):
/// a 401 in there has to come straight back, because waiting would park the healing task on the
/// heal it is itself performing. The auth flows take it for their own reason, that they are
/// validating a cookie already in hand and want its real answer rather than a rescue.
///
/// Task-local rather than a flag on the transport: `InnerTube` is cloned everywhere and shares
/// its state, so a flag would also silence healing for unrelated requests that merely overlapped
/// a heal, which is the false "session expired" all of this exists to prevent. A task-local is
/// not inherited by `tokio::spawn`, so anything spawned out of these flows heals as usual.
pub async fn without_healing<F: std::future::Future>(f: F) -> F::Output {
    NO_HEALING.scope((), f).await
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("http: {0}")]
    Http(#[from] reqwest::Error),
    #[error("json: {0}")]
    Json(#[from] serde_json::Error),
    #[error("visitorData not found in sw.js_data")]
    VisitorDataNotFound,
    #[error("Your YouTube Music session expired. Open the account menu and sign in again.")]
    SessionExpired,
    #[error("This track is already in the playlist.")]
    AlreadyInPlaylist,
    /// YouTube refused an add to a playlist this account doesn't own. See
    /// [`InnerTube::playlist_add`].
    #[error("Only the playlist's owner can add songs to it.")]
    PlaylistNotEditable,
    /// A post or reply that may have reached YouTube with its answer lost. See
    /// [`InnerTube::post_write`].
    #[error("The request may have reached YouTube.")]
    WriteUncertain,
    /// The signed-in account changed since the comments were read.
    #[error("The signed-in account changed.")]
    AccountChanged,
    /// A comment action or write answered 200 without success.
    #[error("YouTube did not accept that action.")]
    ActionRejected,
    #[error(
        "YouTube Music only allows custom playlist art on accounts with a verified phone number."
    )]
    CoverRefused,
    /// YouTube would not open a playlist to collaborators. See
    /// [`InnerTube::playlist_enable_collaboration`].
    #[error("YouTube Music wouldn't turn collaboration on for this playlist.")]
    CollaborationRefused,
    /// A collaboration invite YouTube no longer takes: turned off, expired, or never valid.
    #[error("This invite link doesn't work anymore.")]
    InviteInvalid,
    #[error("{0}")]
    Other(String),
}

impl Error {
    /// YouTube answered 404: for a request about one comment, the comment is gone.
    pub fn is_not_found(&self) -> bool {
        matches!(self, Error::Http(e) if e.status().is_some_and(|s| s.as_u16() == 404))
    }
}

/// `s` if it looks like an enum value (`STATUS_SUCCEEDED`), safe to log.
pub(crate) fn enum_like(s: &str) -> Option<&str> {
    (s.len() <= 64 && s.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_'))
        .then_some(s)
}

/// Session state, set once at startup / login. context/01 §mutable session state.
#[derive(Debug, Clone, Default)]
pub struct Session {
    pub locale: Locale,
    pub visitor_data: Option<String>,
    pub data_sync_id: Option<String>,
    /// Full cookie string (Phase 3). Present ⇒ authenticated requests possible.
    pub cookie: Option<String>,
    /// The `data_sync_id` of a brand channel and its `pageId`, in that order: the
    /// watch-history ping names the channel with it (#736). Only sent while `data_sync_id` still
    /// is that id, so a rollback or a switch that never set it can't send a stale channel.
    pub page_id: Option<(String, String)>,
}

impl Session {
    /// Pull the `SAPISID` value out of the cookie string, if present.
    fn sapisid(&self) -> Option<String> {
        self.cookie.as_deref().and_then(cookie_sapisid).map(str::to_owned)
    }
}

/// Extract the `SAPISID` (or its modern `__Secure-3PAPISID` alias) value from a Cookie header
/// string. Public so the login flow (context/15) can validate a pasted cookie before setting it.
pub fn cookie_sapisid(cookie: &str) -> Option<&str> {
    cookie.split(';').find_map(|kv| {
        let (k, v) = kv.split_once('=')?;
        matches!(k.trim(), "SAPISID" | "__Secure-3PAPISID").then(|| v.trim())
    })
}

/// A sign-in window's cookie store as the `Cookie` header YouTube gets, from `(domain, name,
/// value)` triples: the youtube.com cookies only, HttpOnly and secure ones included.
///
/// Domains are matched by hand rather than through the webview's own "cookies for this URL":
/// WKWebView compares the cookie's domain to the host with `==`, so `.youtube.com` never matched
/// music.youtube.com and macOS got an empty jar. Anything outside youtube.com is dropped, google.com
/// included: a cookie for a domain we don't send to doesn't belong in the header. On a name
/// collision the most specific domain wins, the way a browser resolves one.
pub fn youtube_cookie_header<'a>(
    cookies: impl IntoIterator<Item = (&'a str, &'a str, &'a str)>,
) -> String {
    let mut cookies: Vec<_> = cookies
        .into_iter()
        .map(|(domain, name, value)| (domain.trim_start_matches('.'), name, value))
        .filter(|(domain, ..)| *domain == "youtube.com" || domain.ends_with(".youtube.com"))
        .collect();
    // Shortest domain first, so the most specific is inserted last and wins.
    cookies.sort_by_key(|(domain, ..)| domain.len());
    let mut jar = std::collections::BTreeMap::new();
    for (_, name, value) in cookies {
        jar.insert(name, value);
    }
    jar.into_iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("; ")
}

/// Same cookies, whatever order they came out in. The stored header is rebuilt by two different
/// paths (a sign-in window's export sorts, the transport's rotation merge appends), so comparing
/// the strings would report a change on every launch.
pub fn same_jar(a: &str, b: &str) -> bool {
    let pairs = |s: &str| {
        let mut v: Vec<String> = s.split(';').map(|kv| kv.trim().to_owned()).collect();
        v.sort();
        v
    };
    pairs(a) == pairs(b)
}

/// Apply `Set-Cookie` response values to a `Cookie` request header, returning the new header only
/// when something actually changed. Existing names keep their position; new ones go on the end.
///
/// No domain/path matching: every response this is fed comes from music.youtube.com and the jar
/// only ever goes back there, so a `Domain=` a browser would reject cannot reach us.
///
/// ponytail: deletions (`NAME=;`) are ignored rather than applied. A cookie Google wants gone is
/// dead server-side anyway, so carrying it costs nothing, while honouring the deletion would let
/// one odd response drop `SAPISID` and silently sign the user out.
pub(crate) fn merge_set_cookie(cookie: &str, set_cookie: &[&str]) -> Option<String> {
    let mut jar: Vec<(String, String)> = cookie
        .split(';')
        .filter_map(|kv| kv.split_once('='))
        .map(|(k, v)| (k.trim().to_owned(), v.trim().to_owned()))
        .collect();
    let mut changed = false;
    for line in set_cookie {
        let pair = line.split(';').next().unwrap_or_default();
        let Some((name, value)) = pair.split_once('=') else { continue };
        let (name, value) = (name.trim(), value.trim());
        if name.is_empty() || value.is_empty() {
            continue;
        }
        match jar.iter_mut().find(|(n, _)| n == name) {
            Some(entry) if entry.1 == value => {}
            Some(entry) => {
                entry.1 = value.to_owned();
                changed = true;
            }
            None => {
                jar.push((name.to_owned(), value.to_owned()));
                changed = true;
            }
        }
    }
    changed.then(|| jar.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("; "))
}

/// What the app's session healer is doing, as one value so a waiter can never read half of it.
///
/// `active` alone cannot answer the question a waiter actually has, because it reads zero both
/// before anything started and after everything finished. `completed` is what separates the two.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct HealState {
    /// Heals running right now. More than one is not reachable through the app's single healing
    /// task, but `begin_heal` is public and nothing here needs to assume that.
    active: usize,
    /// Heals that have finished, ever.
    completed: u64,
}

/// The transport client. One shared `reqwest::Client`; proxy must be set before the
/// first request or reqwest snapshots it as none (context/12, the App.kt gotcha).
///
/// `session` is behind a shared lock: the app clones `InnerTube` into the orchestrator, and a
/// runtime login (context/15) must be visible through every clone. Reads/writes are quick and
/// never held across an `.await`, so a std `RwLock` is right (no async lock needed).
#[derive(Clone)]
pub struct InnerTube {
    http: reqwest::Client,
    session: Arc<RwLock<Session>>,
    /// "Hide music videos" (off by default): drop non-ATV rows from the surfaces YouTube
    /// generates. Shared like `session` so a settings toggle reaches every clone, and an atomic
    /// rather than part of `Session` because the endpoints read it on every parse.
    hide_videos: Arc<AtomicBool>,
    /// Artists the user blocked: dropped from the surfaces YouTube generates (radio, autoplay,
    /// home, carousels), never from a list the user opened. Shared like `session` so a settings
    /// change reaches every clone. A `RwLock` rather than an atomic because it is a set, and the
    /// same reasoning as `session` applies: reads are quick and never held across an `.await`.
    blocked: Arc<RwLock<BlockList>>,
    /// "Hide AI-generated music" (`ailist`). Empty, so off, until the app pushes one in.
    ai: Arc<RwLock<AiList>>,
    /// Pinged whenever a signed-in request comes back rejected (401/403, or a 200 carrying the
    /// logged-out browse state). The app listens and re-mints the cookie; this crate stays pure,
    /// so it only raises the flag. `notify_one` stores a permit, so a single listener that is
    /// busy healing still sees the next rejection.
    session_rejected: Arc<Notify>,
    /// What the app's healer is doing. A `watch` rather than a flag plus a `Notify`, because a
    /// waiter has to read the state and wait for the next change without a gap between the two:
    /// `send_modify` publishes the new value and the wakeup together, and a change that lands
    /// before the waiter gets back to `changed()` is still seen. Both halves of the answer are
    /// carried here too, so a heal that starts, runs and finishes between two polls cannot be
    /// mistaken for one that never ran.
    ///
    /// Deliberately not "a cookie was written": the healer declines most of a burst on its own
    /// cooldown, and a sign-out or a rolled-back sign-in write a cookie without healing anything.
    /// A waiter that treated either as success would retry straight into the same 401.
    heal: Arc<watch::Sender<HealState>>,
    /// Pinged when a response's `Set-Cookie` actually changed the stored jar, so the app can
    /// write the rotated cookie back to disk. See [`InnerTube::absorb_cookies`].
    cookie_changed: Arc<Notify>,
    /// Where `post` sends to: [`BASE_URL`], except in tests, which point it at a local server.
    base_url: String,
    /// What [`InnerTube::music_offered`] last came to, and when. Held while it asks, so songs failing
    /// together share one request.
    offered: Arc<Mutex<Option<(Instant, Option<bool>)>>>,
}

impl InnerTube {
    pub fn new(session: Session, proxy: Option<&str>) -> Result<Self, Error> {
        let mut builder = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(30))
            .timeout(Duration::from_secs(60))
            .pool_idle_timeout(Duration::from_secs(300))
            .pool_max_idle_per_host(10);
        if let Some(p) = proxy {
            builder = builder.proxy(reqwest::Proxy::all(p)?);
        }
        // Tests talk to a server on localhost: a system proxy must not get in the way.
        #[cfg(test)]
        {
            builder = builder.no_proxy();
        }
        Ok(InnerTube {
            http: builder.build()?,
            session: Arc::new(RwLock::new(session)),
            hide_videos: Arc::new(AtomicBool::new(false)),
            blocked: Arc::new(RwLock::new(BlockList::default())),
            ai: Arc::new(RwLock::new(AiList::default())),
            session_rejected: Arc::new(Notify::new()),
            heal: Arc::new(watch::Sender::new(HealState::default())),
            cookie_changed: Arc::new(Notify::new()),
            base_url: BASE_URL.to_owned(),
            offered: Arc::default(),
        })
    }

    /// Point `post` somewhere else: a local test server, here and in the engine's tests.
    #[doc(hidden)]
    pub fn set_base_url(&mut self, url: &str) {
        self.base_url = url.to_owned();
    }

    /// Signal raised when YouTube rejects the signed-in session. See the field.
    pub fn session_rejected(&self) -> Arc<Notify> {
        self.session_rejected.clone()
    }

    /// Signal raised when the stored cookie jar was updated from a response. See the field.
    pub fn cookie_changed(&self) -> Arc<Notify> {
        self.cookie_changed.clone()
    }

    /// The session no longer authenticates. Every place that finds out (transport 401/403, the
    /// logged-out browse payload, the app's keep-alive) routes through here so the healer hears
    /// about it.
    pub fn reject_session(&self) -> Error {
        self.session_rejected.notify_one();
        Error::SessionExpired
    }

    /// Merge a response's `Set-Cookie` into the stored jar.
    ///
    /// Google rotates `__Secure-1PSIDTS` / `__Secure-3PSIDTS` on the very requests this client
    /// makes, and invalidates the previous value when it does. Dropping the new one (which is
    /// what a `reqwest` client with no cookie store does) is what killed the login a few hours
    /// into every session — issue #165 / KI-2. Note that `cookie_store(true)` would not help:
    /// reqwest skips its own store whenever a `Cookie` header is already set, and `headers()`
    /// always sets one.
    fn absorb_cookies(&self, headers: &HeaderMap) {
        if headers.get(SET_COOKIE).is_none() {
            return;
        }
        let set_cookie: Vec<&str> =
            headers.get_all(SET_COOKIE).iter().filter_map(|v| v.to_str().ok()).collect();
        {
            let mut s = self.session.write().unwrap();
            let Some(merged) = s.cookie.as_deref().and_then(|c| merge_set_cookie(c, &set_cookie))
            else {
                return;
            };
            s.cookie = Some(merged);
        }
        // Names only, never values: this line ends up in the log a user attaches to a bug report,
        // and it is the one piece of evidence that says whether rotation is being kept.
        let names: Vec<&str> = set_cookie
            .iter()
            .filter_map(|line| line.split(';').next()?.split_once('='))
            .map(|(name, _)| name.trim())
            .collect();
        tracing::debug!(cookies = ?names, "kept rotated cookies");
        self.cookie_changed.notify_one();
    }

    /// Turn "hide music videos" on/off (context: the user setting, default off).
    pub fn set_hide_videos(&self, on: bool) {
        self.hide_videos.store(on, Ordering::Relaxed);
    }

    pub(crate) fn hide_videos(&self) -> bool {
        self.hide_videos.load(Ordering::Relaxed)
    }

    /// Replace the blocked-artist list (the app rebuilds it from the stored settings row on every
    /// change; there is no incremental update).
    pub fn set_blocked(&self, list: BlockList) {
        *self.blocked.write().unwrap() = list;
    }

    pub(crate) fn blocked(&self) -> std::sync::RwLockReadGuard<'_, BlockList> {
        self.blocked.read().unwrap()
    }

    /// Replace the AI filter: the downloaded lists plus the user's own marks, or an empty list
    /// when the setting is off.
    pub fn set_ai(&self, list: AiList) {
        *self.ai.write().unwrap() = list;
    }

    pub(crate) fn ai(&self) -> std::sync::RwLockReadGuard<'_, AiList> {
        self.ai.read().unwrap()
    }

    /// The AI filter's verdict on a row, for the screens that badge or fold rows themselves
    /// (search, playlists, the library) rather than losing them at the fetch.
    pub fn ai_song(&self, s: &crate::SongItem) -> Ai {
        self.ai().song(s)
    }

    pub fn ai_card(&self, c: &crate::BrowseItem) -> Ai {
        self.ai().card(c)
    }

    pub fn ai_artist(&self, id: Option<&str>, name: &str) -> Ai {
        self.ai().artist(id, name)
    }

    /// Entries in the downloaded lists and their newest build time.
    pub fn ai_stats(&self) -> (usize, u64) {
        self.ai().stats()
    }

    // --- session accessors (context/15) -----------------------------------------------------

    /// True when a login cookie is set.
    pub fn is_logged_in(&self) -> bool {
        self.session.read().unwrap().cookie.is_some()
    }

    /// The current visitorData (read fresh per resolve — a login may have refreshed it).
    pub fn visitor_data(&self) -> Option<String> {
        self.session.read().unwrap().visitor_data.clone()
    }

    /// The current cookie header, if logged in (for the stream-validation HEAD request).
    pub fn cookie(&self) -> Option<String> {
        self.session.read().unwrap().cookie.clone()
    }

    pub fn set_cookie(&self, cookie: Option<String>) {
        self.session.write().unwrap().cookie = cookie;
    }

    pub fn set_data_sync_id(&self, id: Option<String>) {
        self.session.write().unwrap().data_sync_id = id;
    }

    pub fn data_sync_id(&self) -> Option<String> {
        self.session.read().unwrap().data_sync_id.clone()
    }

    /// A brand channel's `(data_sync_id, pageId)`. `None` for a Google account's own channel,
    /// which has no page id. See [`Session::page_id`].
    pub fn set_page_id(&self, page: Option<(String, String)>) {
        self.session.write().unwrap().page_id = page;
    }

    /// The selected brand channel's `pageId`, if there is one and it belongs to the identity
    /// requests are being made as right now.
    fn brand_page_id(&self) -> Option<String> {
        let s = self.session.read().unwrap();
        s.cookie.as_ref()?;
        let (dsid, page_id) = s.page_id.as_ref()?;
        (s.data_sync_id.as_ref() == Some(dsid)).then(|| page_id.clone())
    }

    /// Who is signed in, for comment tokens that must not cross accounts or channels: a hash of
    /// `SAPISID` and `data_sync_id`, so a rotated `__Secure-*SIDTS` keeps it. `None` signed out.
    /// Not for logging.
    pub fn comments_identity(&self) -> Option<String> {
        let s = self.session.read().unwrap();
        let sapisid = s.sapisid()?;
        let dsid = s.data_sync_id.as_deref().unwrap_or_default();
        Some(sha1_hex(&format!("limusic-comments-identity-v1\0{sapisid}\0{dsid}")))
    }

    pub fn set_visitor_data(&self, vd: Option<String>) {
        self.session.write().unwrap().visitor_data = vd;
    }

    /// The language YouTube answers in (`hl`), from the UI's own language setting.
    ///
    /// Home shelf titles, mood chips, playlist subtitles and auto-playlist names are YouTube's
    /// text, not ours, so a Korean UI left on `hl=en` reads half English (#274). `gl` stays where
    /// it is: that picks *which* feed comes back, not the language of its labels, and a user who
    /// switches the interface to Korean has not asked for a different catalogue.
    ///
    /// Ignores anything that is not tag-shaped. The value comes from the webview and ends up in a
    /// request header, and a locale we do not recognize is better dropped than sent.
    pub fn set_locale(&self, hl: &str) {
        if hl.is_empty() || !hl.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
            tracing::warn!(hl, "ignoring an unusable locale");
            return;
        }
        self.session.write().unwrap().locale.hl = hl.to_owned();
    }

    /// Build the request `context` for a client from the current session. Crate-internal — the
    /// endpoints facade calls it. Reads and drops the lock synchronously (no `.await` inside).
    pub(crate) fn context_for(&self, client: &YouTubeClient) -> crate::models::context::Context {
        let s = self.session.read().unwrap();
        // `onBehalfOfUser` makes Google *require* a credential: with no cookie it turns a request
        // that would have worked anonymously into a hard 401. Only send it when we can authenticate.
        let dsid = s.cookie.as_ref().and(s.data_sync_id.as_deref());
        client.to_context(&s.locale, s.visitor_data.as_deref(), dsid)
    }

    /// A context with no account attached, for requests that must not be attributed to the user:
    /// no `onBehalfOfUser`, and the caller passes `set_login = false` so no cookie goes with it.
    pub(crate) fn context_anonymous(
        &self,
        client: &YouTubeClient,
    ) -> crate::models::context::Context {
        let s = self.session.read().unwrap();
        client.to_context(&s.locale, s.visitor_data.as_deref(), None)
    }

    /// Build a one-off authenticated context for identity validation without changing the shared
    /// session seen by concurrent browse/playback requests. The caller commits the id only after
    /// the validation response succeeds.
    pub(crate) fn context_for_identity(
        &self,
        client: &YouTubeClient,
        data_sync_id: &str,
    ) -> crate::models::context::Context {
        let s = self.session.read().unwrap();
        let dsid = s.cookie.as_ref().map(|_| data_sync_id);
        client.to_context(&s.locale, s.visitor_data.as_deref(), dsid)
    }

    /// POST a JSON body to an InnerTube endpoint with this client's headers, retrying
    /// transient network errors (3 attempts, 500ms × 2 backoff). context/01 §retry.
    pub async fn post<B: Serialize>(
        &self,
        path: &str,
        client: &YouTubeClient,
        body: &B,
        set_login: bool,
    ) -> Result<serde_json::Value, Error> {
        self.post_inner(path, client, body, set_login, true, true).await
    }

    /// [`InnerTube::post`] that hands a 401/403 back as `Error::Http` instead of waking the healer,
    /// for a read the user did not ask for. The caller decides, normally by asking anonymously.
    pub(crate) async fn post_no_heal<B: Serialize>(
        &self,
        path: &str,
        client: &YouTubeClient,
        body: &B,
        set_login: bool,
    ) -> Result<serde_json::Value, Error> {
        self.post_inner(path, client, body, set_login, false, true).await
    }

    /// [`InnerTube::post`] for a write that is not idempotent (post, reply): never retried, since a
    /// lost answer would mean a duplicate. A refusal is still healed and re-sent. A failure after
    /// the request went out (timeout, reset, unreadable answer) is `Error::WriteUncertain`.
    pub(crate) async fn post_write<B: Serialize>(
        &self,
        path: &str,
        client: &YouTubeClient,
        body: &B,
        set_login: bool,
    ) -> Result<serde_json::Value, Error> {
        match self.post_inner(path, client, body, set_login, true, false).await {
            Err(Error::Http(e)) if e.status().is_none() && !e.is_connect() && !e.is_builder() => {
                tracing::debug!(
                    timeout = e.is_timeout(),
                    decode = e.is_decode(),
                    "comment write outcome unknown"
                );
                Err(Error::WriteUncertain)
            }
            other => other,
        }
    }

    /// `heal`: a 401/403 on a signed-in request may wake the healer. `retry`: a connect error or
    /// timeout is sent again. Both `true` for [`InnerTube::post`].
    async fn post_inner<B: Serialize>(
        &self,
        path: &str,
        client: &YouTubeClient,
        body: &B,
        set_login: bool,
        heal: bool,
        retry: bool,
    ) -> Result<serde_json::Value, Error> {
        // `path` may already carry query params (e.g. browse continuations); chain accordingly.
        let sep = if path.contains('?') { '&' } else { '?' };
        let url = format!("{}{path}{sep}prettyPrint=false", self.base_url);
        let body = serde_json::to_vec(body)?;

        let mut delay = Duration::from_millis(500);
        let mut attempt = 0;
        let mut healed = false;

        loop {
            attempt += 1;
            // Rebuild headers on every iteration so retried requests use the updated session cookie.
            let headers = self.headers(client, set_login);

            let res = self
                .http
                .post(&url)
                .headers(headers)
                .body(body.clone())
                .send()
                .await
                .and_then(|r| r.error_for_status());

            match res {
                Ok(resp) => {
                    self.absorb_cookies(resp.headers());
                    return Ok(resp.json().await?);
                }
                // Retry only on connect/timeout (transient), matching Metrolist's IOException filter.
                Err(e)
                    if retry
                        && attempt < 3
                        && (e.is_timeout() || e.is_connect() || e.is_request()) =>
                {
                    tracing::warn!(attempt, error = %e, "retrying InnerTube POST {path}");
                    tokio::time::sleep(delay).await;
                    delay *= 2;
                }
                // Signed in and Google says "no credential" (401) or "not for you" (403): the
                // stored cookie has gone stale. Most of these are survivable: the healer
                // re-mints from the login webview's own Google session, so wait for it and try
                // once more rather than telling a user whose session is about to come back that
                // it expired (#211). Only for a request that actually carried the cookie: a deliberately
                // anonymous one (a search preview) is refused for its own reasons and says
                // nothing about the session, and `headers` sends the cookie only for a client
                // that supports login, so every anonymous stream client in the fallback chain
                // would otherwise sign the user out on the 403 that made the orchestrator move to
                // the next one. `healing_suspended` keeps the healer's own validation call from
                // waiting on the healer that is making it.
                Err(e)
                    if heal
                        && set_login
                        && client.login_supported
                        && self.is_logged_in()
                        && !healed
                        && !self.healing_suspended()
                        && e.status().is_some_and(|s| s == 401 || s == 403) =>
                {
                    healed = true;
                    tracing::warn!(status = ?e.status(), "InnerTube {path} rejected the session, healing");
                    self.wait_for_session_heal().await?;
                    tracing::info!("heal finished, retrying {path}");
                    continue;
                }
                // Rejected again with whatever the heal produced, or with healing unavailable:
                // the session really is dead. Raw reqwest text here reads as a broken app and
                // hands the user a URL instead of the one thing that fixes it, so this stays
                // `SessionExpired`.
                Err(e)
                    if heal
                        && set_login
                        && client.login_supported
                        && self.is_logged_in()
                        && e.status().is_some_and(|s| s == 401 || s == 403) =>
                {
                    tracing::warn!(status = ?e.status(), "InnerTube {path} rejected the session");
                    return Err(self.reject_session());
                }
                Err(e) => {
                    // The window tells the listener in words, so this is where the status is kept.
                    tracing::warn!(error = %e, "InnerTube {path} failed");
                    return Err(e.into());
                }
            }
        }
    }

    /// POST raw bytes to a path on the same origin that is *not* under `/youtubei`, with this
    /// client's headers plus `extra`, and hand back the response headers along with the body.
    ///
    /// Google's resumable uploader ("Scotty") lives on its own path and answers the first step in
    /// a header, so neither `post`'s URL shape nor its JSON-only return works here. The
    /// `content-type: application/json` the client headers carry stays put even when the body is
    /// an image: the uploader ignores it, and that is the shape known to work.
    pub(crate) async fn post_upload(
        &self,
        path: &str,
        client: &YouTubeClient,
        extra: &[(&'static str, String)],
        body: Vec<u8>,
    ) -> Result<(HeaderMap, Vec<u8>), Error> {
        let mut headers = self.headers(client, true);
        for (name, value) in extra {
            if let Ok(v) = HeaderValue::from_str(value) {
                headers.insert(HeaderName::from_static(name), v);
            }
        }
        // Explicitly, from the body we are about to send: reqwest omits `content-length` entirely
        // when the body is empty, and the uploader answers the empty "start" call with a bare
        // 411 Length Required. Sending it ourselves costs nothing on the calls that carry bytes.
        if let Ok(v) = HeaderValue::from_str(&body.len().to_string()) {
            headers.insert(reqwest::header::CONTENT_LENGTH, v);
        }
        let resp = self
            .http
            .post(format!("{ORIGIN}/{path}"))
            .headers(headers)
            .body(body)
            .send()
            .await?
            .error_for_status()?;
        let headers = resp.headers().clone();
        self.absorb_cookies(&headers);
        Ok((headers, resp.bytes().await?.to_vec()))
    }

    /// Per-request headers. context/01 §ytClient. Note `X-YouTube-Client-Name` carries the
    /// numeric client **id**, not the name string — intentional and required.
    fn headers(&self, client: &YouTubeClient, set_login: bool) -> HeaderMap {
        let mut h = HeaderMap::new();
        let set = |h: &mut HeaderMap, k: &'static str, v: &str| {
            if let Ok(val) = HeaderValue::from_str(v) {
                h.insert(HeaderName::from_static(k), val);
            }
        };
        set(&mut h, "content-type", "application/json");
        set(&mut h, "accept", "application/json");
        set(&mut h, "x-goog-api-format-version", "1");
        set(&mut h, "x-youtube-client-name", &client.client_id);
        set(&mut h, "x-youtube-client-version", &client.client_version);
        set(&mut h, "x-origin", ORIGIN);
        set(&mut h, "referer", REFERER);
        set(&mut h, "user-agent", &client.user_agent);

        let s = self.session.read().unwrap();
        set(&mut h, "accept-language", &s.locale.accept_language());
        if let Some(vd) = &s.visitor_data {
            set(&mut h, "x-goog-visitor-id", vd);
        }

        // SAPISIDHASH cookie auth — only when logged in AND the client supports it (Phase 3).
        if set_login && client.login_supported {
            if let Some(cookie) = &s.cookie {
                set(&mut h, "cookie", cookie);
                if let Some(sapisid) = s.sapisid() {
                    if let Ok(val) = HeaderValue::from_str(&sapisid_hash(&sapisid, ORIGIN)) {
                        h.insert(HeaderName::from_static("authorization"), val);
                    }
                }
            }
        }
        h
    }

    /// Bootstrap `visitorData` anonymously by scraping `sw.js_data`. context/04 §A.
    pub async fn fetch_visitor_data(&self) -> Result<String, Error> {
        let text = self.http.get(SW_JS_DATA_URL).send().await?.error_for_status()?.text().await?;
        parse_visitor_data(&text)
    }

    /// Whether YouTube Music is offered where this connection comes out, for a caller that got an
    /// empty or refused answer and wants to say why. Its front page sends visitors from a country
    /// without it, or behind a VPN that ends in one, to `/coming-soon`. `None` when it did not
    /// answer, or with an error. One request a minute at most, however many songs fail in a row.
    pub async fn music_offered(&self, client: &YouTubeClient) -> Option<bool> {
        self.offered_at(FRONT_PAGE_URL, client).await
    }

    async fn offered_at(&self, url: &str, client: &YouTubeClient) -> Option<bool> {
        let mut last = self.offered.lock().await;
        if let Some((at, offered)) = *last {
            if at.elapsed() < Duration::from_secs(60) {
                return offered;
            }
        }
        // Without the account's cookies: the country decides, and a paid account may get past it.
        let req = self.http.get(url).header("user-agent", &client.user_agent);
        let offered = match req.timeout(Duration::from_secs(5)).send().await {
            // The client followed the redirect, so this is the page it ended on. Its body stays unread.
            Ok(resp) if resp.url().path().starts_with("/coming-soon") => {
                tracing::warn!("YouTube Music is not offered where this connection comes out");
                Some(false)
            }
            Ok(resp) => resp.status().is_success().then_some(true),
            Err(_) => None,
        };
        *last = Some((Instant::now(), offered));
        offered
    }

    /// Register a play in watch history: GET the response's
    /// `playbackTracking.videostatsPlaybackUrl.baseUrl` with `c`/`cpn`/`ver` (+ `list`/`referrer`
    /// in a playlist) and the authed client headers. context/01 §registerPlayback. Best-effort —
    /// the caller logs-and-ignores errors.
    pub async fn register_playback(
        &self,
        client: &YouTubeClient,
        base_url: &str,
        cpn: &str,
        playlist_id: Option<&str>,
    ) -> Result<(), Error> {
        let url = build_playback_url(base_url, &client.client_name, cpn, playlist_id);
        self.stats_get(client, url).await
    }

    /// Report watch time for a registered play: GET the response's
    /// `playbackTracking.videostatsWatchtimeUrl.baseUrl` with the stretches heard since the last
    /// report (#764). Best-effort, like [`Self::register_playback`].
    pub async fn report_watchtime(
        &self,
        client: &YouTubeClient,
        base_url: &str,
        cpn: &str,
        report: &Watchtime,
    ) -> Result<(), Error> {
        let url = build_watchtime_url(base_url, client, cpn, report);
        self.stats_get(client, url).await
    }

    /// One track of a video's subtitles, from the address its `/player` reply gave. Without the
    /// account: the address is signed and opens for whoever asked for the video.
    pub async fn subtitle_cues(
        &self,
        client: &YouTubeClient,
        url: &str,
    ) -> Result<Vec<Cue>, Error> {
        let req = self.http.get(url).query(&[("fmt", "json3")]);
        let req = req.header("user-agent", &client.user_agent).timeout(Duration::from_secs(12));
        // The address holds the listener's IP, so it stays out of the error, which gets logged.
        let text = async { req.send().await?.error_for_status()?.text().await };
        Ok(parse_cues(&text.await.map_err(reqwest::Error::without_url)?))
    }

    /// The GET behind both stats pings, as `client` with its authed headers.
    async fn stats_get(&self, client: &YouTubeClient, mut url: String) -> Result<(), Error> {
        let mut headers = self.headers(client, true);
        // A GET has no body, so the `onBehalfOfUser` that delegates every POST to a brand channel
        // never reaches the ping, and the play never shows in that channel's history. The Android
        // app, whose brand plays do register, names the channel in
        // `X-Goog-PageId` and pings music.youtube.com instead of s.youtube.com; this sends that
        // same request. A Google account's own channel keeps the request it always had (#736).
        if let Some(page_id) = self.brand_page_id().filter(|_| client.login_supported) {
            if let Ok(v) = HeaderValue::from_str(&page_id) {
                headers.insert(HeaderName::from_static("x-goog-pageid"), v);
            }
            if let Some(rest) = url.strip_prefix("https://s.youtube.com/") {
                url = format!("{ORIGIN}/{rest}");
            }
        }
        let resp = self.http.get(&url).headers(headers).send().await?.error_for_status()?;
        self.absorb_cookies(resp.headers());
        Ok(())
    }

    #[cfg(any(test, feature = "integration-tests"))]
    pub fn http(&self) -> &reqwest::Client {
        &self.http
    }

    /// Raise the rejection flag and wait for the app's healer to have its go, so the caller can
    /// retry once with whatever it managed to re-mint.
    ///
    /// Returns as soon as a heal has run its course, whether or not it re-minted anything: the
    /// caller retries either way, and one that really is dead can then say so instead of holding
    /// a spinner. While a heal is still running the wait continues however long it takes, since
    /// [`HEAL_TIMEOUT`] is our deadline and not evidence about the session. The timeout only
    /// resolves the case where nothing ever started.
    pub(crate) async fn wait_for_session_heal(&self) -> Result<(), Error> {
        let mut heals = self.heal.subscribe();
        let start = *heals.borrow_and_update();

        self.session_rejected.notify_one();

        loop {
            let waited = tokio::time::timeout(HEAL_TIMEOUT, heals.changed()).await;
            // The transport outlives every waiter in the app, so this is shutdown, not a heal.
            if matches!(waited, Ok(Err(_))) {
                return Err(Error::SessionExpired);
            }
            let now = *heals.borrow_and_update();

            if now.active == 0 && now.completed > start.completed {
                return Ok(());
            }
            if waited.is_err() && now.active == 0 {
                tracing::warn!("no answer from the session healer within {HEAL_TIMEOUT:?}");
                return Err(Error::SessionExpired);
            }
            if waited.is_err() {
                tracing::debug!("heal still running past {HEAL_TIMEOUT:?}, keeping the wait");
            }
        }
    }

    /// Mark a heal as under way. Dropping the guard records it as finished, which is what
    /// releases the waiters. `Drop` rather than an explicit call because the app's healer returns
    /// from a dozen places, and the one path that forgot to signal would be a hang.
    pub fn begin_heal(&self) -> Healing {
        self.heal.send_modify(|s| s.active += 1);
        Healing(self.heal.clone())
    }

    pub(crate) fn healing_suspended(&self) -> bool {
        NO_HEALING.try_with(|()| ()).is_ok()
    }
}

/// A heal in progress. See [`InnerTube::begin_heal`].
pub struct Healing(Arc<watch::Sender<HealState>>);

impl Drop for Healing {
    fn drop(&mut self) {
        // One `send_modify` for both halves: a waiter cannot see `active` reach zero without the
        // matching `completed`, and cannot miss the wakeup that goes with them. Overlapping
        // heals therefore release nobody until the last one ends.
        self.0.send_modify(|s| {
            s.active -= 1;
            s.completed += 1;
        });
    }
}

/// Build the playback-tracking GET URL. context/01 §registerPlayback. Pure — unit-tested. The
/// `base_url` already carries YouTube's own query params, so we chain onto it.
fn build_playback_url(
    base_url: &str,
    client_name: &str,
    cpn: &str,
    playlist_id: Option<&str>,
) -> String {
    let sep = if base_url.contains('?') { '&' } else { '?' };
    let mut url = format!(
        "{base_url}{sep}c={}&cpn={}&ver=2",
        urlencoding::encode(client_name),
        urlencoding::encode(cpn),
    );
    if let Some(list) = playlist_id {
        let enc = urlencoding::encode(list);
        url.push_str(&format!("&list={enc}&referrer={enc}"));
    }
    url
}

/// One watch-time report (#764): the stretches of the track heard since the previous one, in
/// track seconds. Shaped on what music.youtube.com sends: `state=playing` plus when the next report
/// is due while it plays, `state=paused` otherwise, and `final=1` on the one that closes the play.
#[derive(Debug, Clone, PartialEq)]
pub struct Watchtime {
    /// `(start, end)` of each stretch heard (`st`/`et`). Empty on a closing report with nothing new.
    pub stretches: Vec<(f64, f64)>,
    /// The playhead (`cmt`).
    pub position: f64,
    /// Seconds since the play started (`rt`).
    pub elapsed: f64,
    /// Seconds until the next report while playing (`rtn` is `rt` plus this); `None` = paused.
    pub next_in: Option<f64>,
    /// Closes the play (`final=1`).
    pub last: bool,
    /// 0-100, as the player has it.
    pub volume: i64,
}

fn build_watchtime_url(base_url: &str, client: &YouTubeClient, cpn: &str, r: &Watchtime) -> String {
    // Milliseconds at most, trailing zeros dropped: `10.468`, `0`.
    let secs = |v: f64| {
        let s = format!("{v:.3}");
        s.trim_end_matches('0').trim_end_matches('.').to_owned()
    };
    // Nothing new still names a stretch: the official client closes with `st=et=cmt`.
    let stretches =
        if r.stretches.is_empty() { vec![(r.position, r.position)] } else { r.stretches.clone() };
    let (st, et): (Vec<String>, Vec<String>) =
        stretches.iter().map(|&(s, e)| (secs(s), secs(e))).unzip();
    // One value per stretch, as the official client lists them.
    let each = |v: String| vec![v; stretches.len()].join(",");
    let mut url = build_playback_url(base_url, &client.client_name, cpn, None);
    url.push_str(&format!(
        "&cver={}&cmt={}&st={}&et={}&state={}&rt={}&volume={}&muted={}",
        urlencoding::encode(&client.client_version),
        secs(r.position),
        urlencoding::encode(&st.join(",")),
        urlencoding::encode(&et.join(",")),
        if r.next_in.is_some() { "playing" } else { "paused" },
        secs(r.elapsed),
        urlencoding::encode(&each(r.volume.to_string())),
        urlencoding::encode(&each("0".into())),
    ));
    if let Some(n) = r.next_in {
        url.push_str(&format!("&rtn={}", secs(r.elapsed + n)));
    }
    if r.last {
        url.push_str("&final=1");
    }
    url
}

/// CPN alphabet — 64 URL-safe chars, exactly 6 bits each. context/01.
const CPN_CHARS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/// A fresh 16-char Content Playback Nonce for one playback. context/01 §registerPlayback.
// ponytail: time+counter-seeded xorshift, not crypto-rand — a CPN only needs to be unique per
// playback, not unpredictable; keeps the `rand` crate out of the tree.
pub fn generate_cpn() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let bump = COUNTER.fetch_add(1, Ordering::Relaxed).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    let mut state = (nanos ^ bump).wrapping_add(0x1234_567);
    if state == 0 {
        state = 0xDEAD_BEEF;
    }
    let mut out = String::with_capacity(16);
    for _ in 0..16 {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        out.push(CPN_CHARS[(state & 63) as usize] as char);
    }
    out
}

/// `Authorization: SAPISIDHASH <epoch>_<sha1(epoch SAPISID origin)>`. context/01.
pub fn sapisid_hash(sapisid: &str, origin: &str) -> String {
    let epoch = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format!("SAPISIDHASH {epoch}_{}", sha1_hex(&format!("{epoch} {sapisid} {origin}")))
}

fn sha1_hex(input: &str) -> String {
    let mut hasher = Sha1::new();
    hasher.update(input.as_bytes());
    hex::encode(hasher.finalize())
}

/// The `sw.js_data` body starts with a 4–5 char junk prefix (`)]}'`); strip it, parse JSON,
/// and find the element matching `^Cg[ts]` in `[0][2]`. context/04 §A.
fn parse_visitor_data(body: &str) -> Result<String, Error> {
    // Drop everything up to and including the first newline or the `)]}'` guard.
    let json_start = body.find('[').ok_or(Error::VisitorDataNotFound)?;
    let value: serde_json::Value = serde_json::from_str(&body[json_start..])?;
    let arr = value
        .get(0)
        .and_then(|v| v.get(2))
        .and_then(|v| v.as_array())
        .ok_or(Error::VisitorDataNotFound)?;
    arr.iter()
        .filter_map(|v| v.as_str())
        .find(|s| s.starts_with("Cgt") || s.starts_with("Cgs"))
        .map(str::to_owned)
        .ok_or(Error::VisitorDataNotFound)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha1_known_vector() {
        // SHA1("abc") = a9993e364706816aba3e25717850c26c9cd0d89d
        assert_eq!(sha1_hex("abc"), "a9993e364706816aba3e25717850c26c9cd0d89d");
    }

    #[test]
    fn sapisid_hash_shape() {
        let h = sapisid_hash("MYSAPISID", ORIGIN);
        assert!(h.starts_with("SAPISIDHASH "));
        let rest = &h["SAPISIDHASH ".len()..];
        let (epoch, hash) = rest.split_once('_').unwrap();
        assert!(epoch.parse::<u64>().is_ok());
        assert_eq!(hash.len(), 40); // sha1 hex
    }

    #[test]
    fn parse_visitor_data_from_blob() {
        // Shape of sw.js_data: outer array; [0][2] holds the visitorData among other strings.
        let blob = r#")]}'
[["wrs","x",["junk","CgtABCDEFG1234567%3D%3D","more"]],null]"#;
        assert_eq!(parse_visitor_data(blob).unwrap(), "CgtABCDEFG1234567%3D%3D");
    }

    #[test]
    fn playback_url_appends_params() {
        // Base URL already has query params → chained with `&`; playlist adds list+referrer.
        let u = build_playback_url(
            "https://s.youtube.com/api/stats/playback?cl=1&docid=abc",
            "WEB_REMIX",
            "CPN1234567890AB",
            Some("RDAMVMxyz"),
        );
        assert!(u.contains("?cl=1&docid=abc&c=WEB_REMIX&cpn=CPN1234567890AB&ver=2"));
        assert!(u.contains("&list=RDAMVMxyz&referrer=RDAMVMxyz"));
        // No existing query → first param uses `?`, no playlist params.
        let u2 = build_playback_url("https://s.youtube.com/x", "IOS", "abc", None);
        assert_eq!(u2, "https://s.youtube.com/x?c=IOS&cpn=abc&ver=2");
    }

    /// #764: the params music.youtube.com sends, one volume/muted value per stretch.
    #[test]
    fn watchtime_url_reports_the_stretches() {
        let clients = crate::clients::Clients::bundled();
        let web = clients.get(crate::clients::METADATA_CLIENT).unwrap();
        let base = "https://s.youtube.com/api/stats/watchtime?docid=x";
        let playing = Watchtime {
            stretches: vec![(61.395, 93.262), (95.56, 101.4)],
            position: 101.4,
            elapsed: 102.015,
            next_in: Some(40.0),
            last: false,
            volume: 15,
        };
        let u = build_watchtime_url(base, web, "cpn", &playing);
        assert!(u.starts_with(&format!("{base}&c=WEB_REMIX&cpn=cpn&ver=2&cver=")), "{u}");
        assert!(u.contains("&cmt=101.4&st=61.395%2C95.56&et=93.262%2C101.4&state=playing"), "{u}");
        assert!(u.contains("&rt=102.015&volume=15%2C15&muted=0%2C0&rtn=142.015"), "{u}");
        assert!(!u.contains("final"), "{u}");

        let closing =
            Watchtime { stretches: vec![], next_in: None, last: true, position: 259.5, ..playing };
        let u = build_watchtime_url(base, web, "cpn", &closing);
        assert!(u.contains("&cmt=259.5&st=259.5&et=259.5&state=paused"), "{u}");
        assert!(u.ends_with("&volume=15&muted=0&final=1"), "{u}");
    }

    #[test]
    fn cpn_is_16_url_safe_chars() {
        let cpn = generate_cpn();
        assert_eq!(cpn.len(), 16);
        assert!(cpn.bytes().all(|b| CPN_CHARS.contains(&b)));
        // Two calls in quick succession must differ (counter salt).
        assert_ne!(generate_cpn(), generate_cpn());
    }

    #[test]
    fn on_behalf_of_user_needs_a_cookie() {
        let clients = crate::clients::Clients::bundled();
        let web = clients.get(crate::clients::METADATA_CLIENT).unwrap();
        let session = Session { data_sync_id: Some("abc123".into()), ..Default::default() };

        let it = InnerTube::new(session, None).unwrap();
        assert_eq!(it.context_for(web).user.on_behalf_of_user, None, "no cookie ⇒ no obo (401)");

        it.set_cookie(Some("SAPISID=secret".into()));
        assert_eq!(it.context_for(web).user.on_behalf_of_user.as_deref(), Some("abc123"));
    }

    #[test]
    fn anonymous_context_carries_no_account() {
        let clients = crate::clients::Clients::bundled();
        let web = clients.get(crate::clients::METADATA_CLIENT).unwrap();
        let session = Session {
            cookie: Some("SAPISID=secret".into()),
            data_sync_id: Some("abc123".into()),
            visitor_data: Some("visitor".into()),
            ..Default::default()
        };
        let it = InnerTube::new(session, None).unwrap();

        // Signed in, yet `search` must stay unattributable (#203).
        let ctx = it.context_anonymous(web);
        assert_eq!(ctx.user.on_behalf_of_user, None);
        assert_eq!(ctx.client.visitor_data.as_deref(), Some("visitor"), "still a session, no user");
    }

    #[test]
    fn identity_validation_context_does_not_mutate_the_committed_session() {
        let clients = crate::clients::Clients::bundled();
        let web = clients.get(crate::clients::METADATA_CLIENT).unwrap();
        let session = Session {
            cookie: Some("SAPISID=secret".into()),
            data_sync_id: Some("committed-id".into()),
            ..Default::default()
        };
        let it = InnerTube::new(session, None).unwrap();

        assert_eq!(
            it.context_for_identity(web, "candidate-id").user.on_behalf_of_user.as_deref(),
            Some("candidate-id")
        );
        assert_eq!(it.context_for(web).user.on_behalf_of_user.as_deref(), Some("committed-id"));
    }

    #[test]
    fn the_comments_identity_tracks_the_account_and_channel_not_the_rotating_cookies() {
        let it = |cookie: Option<&str>, dsid: Option<&str>| {
            InnerTube::new(
                Session {
                    cookie: cookie.map(str::to_owned),
                    data_sync_id: dsid.map(str::to_owned),
                    ..Default::default()
                },
                None,
            )
            .unwrap()
        };
        assert_eq!(it(None, Some("d")).comments_identity(), None, "signed out has none");
        let base = it(Some("SAPISID=a; __Secure-3PSIDTS=old"), Some("d")).comments_identity();
        assert!(base.is_some());
        assert_eq!(
            base,
            it(Some("__Secure-3PSIDTS=new; SAPISID=a"), Some("d")).comments_identity(),
            "a rotated cookie is the same identity"
        );
        assert_ne!(base, it(Some("SAPISID=b"), Some("d")).comments_identity(), "another account");
        assert_ne!(base, it(Some("SAPISID=a"), Some("e")).comments_identity(), "another channel");
        assert_ne!(base, it(Some("SAPISID=a"), None).comments_identity(), "no channel selected");
        let shown = base.unwrap();
        assert_eq!(shown.len(), 40, "a sha1 hex digest, not the secret");
    }

    /// A write is never sent twice by the transport, and a lost answer is "uncertain", not a plain
    /// failure. The control is the ordinary `post`, which does retry the same hang-up.
    #[tokio::test]
    async fn a_write_is_sent_once_and_a_lost_answer_is_uncertain() {
        let server = crate::test_server::MockServer::start(|_| (0, String::new())); // hang up
        let it = signed_in_against(&server);
        let clients = crate::clients::Clients::bundled();
        let web = clients.get(crate::clients::METADATA_CLIENT).unwrap();

        let got = it.post_write("comment/x", web, &serde_json::json!({}), true).await;
        assert!(matches!(got, Err(Error::WriteUncertain)), "{got:?}");
        assert_eq!(server.requests().len(), 1, "exactly one request, no retry");

        // Control: the ordinary path retries the very same failure (3 attempts).
        let before = server.requests().len();
        let _ = it.post("comment/x", web, &serde_json::json!({}), true).await;
        assert!(server.requests().len() - before > 1, "post() was expected to retry");
    }

    /// The front page's redirect is the answer, and it is kept, as is getting none: a queue of dead
    /// songs asks once. No answer, or an error, says nothing about the country.
    #[tokio::test]
    async fn a_country_without_youtube_music_is_told_from_no_answer() {
        use std::io::{BufRead, BufReader, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        let paths = Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = paths.clone();
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let mut lines = BufReader::new(stream.try_clone().unwrap()).lines().flatten();
                let path = lines.next().unwrap_or_default().split(' ').nth(1).map(str::to_owned);
                lines.take_while(|l| !l.is_empty()).for_each(drop);
                let status = match path.as_deref() {
                    Some("/") => "302 Found\r\nLocation: /coming-soon/",
                    Some("/down") => "503 Service Unavailable",
                    _ => "200 OK",
                };
                seen.lock().unwrap().extend(path);
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                );
            }
        });
        let clients = crate::clients::Clients::bundled();
        let web = clients.get(crate::clients::METADATA_CLIENT).unwrap();
        let new = || InnerTube::new(Session::default(), None).unwrap();

        let it = new();
        let both = tokio::join!(it.offered_at(&url, web), it.offered_at(&url, web));
        assert_eq!(both, (Some(false), Some(false)));
        assert_eq!(it.offered_at(&url, web).await, Some(false));
        assert_eq!(*paths.lock().unwrap(), ["/", "/coming-soon/"], "asked once");

        let silent = new();
        assert_eq!(silent.offered_at("http://127.0.0.1:1/", web).await, None);
        assert_eq!(silent.offered_at(&url, web).await, None, "asked again within the minute");

        assert_eq!(new().offered_at(&format!("{url}down"), web).await, None);
        assert_eq!(new().offered_at(&format!("{url}home"), web).await, Some(true));
    }

    /// What is and is not uncertain: an answer that arrived is never uncertain unless it is
    /// unreadable (it was a 200, so the write may have happened); nothing sent is a plain error.
    #[tokio::test]
    async fn only_an_unknown_outcome_is_uncertain() {
        let clients = crate::clients::Clients::bundled();
        let web = clients.get(crate::clients::METADATA_CLIENT).unwrap();

        let refused = crate::test_server::MockServer::start(|_| (500, "{}".into()));
        let it = signed_in_against(&refused);
        let got = it.post_write("comment/x", web, &serde_json::json!({}), true).await;
        assert!(matches!(got, Err(Error::Http(_))), "a 500 is a plain failure: {got:?}");
        assert_eq!(refused.requests().len(), 1);

        let garbled = crate::test_server::MockServer::start(|_| (200, "not json".into()));
        let it = signed_in_against(&garbled);
        let got = it.post_write("comment/x", web, &serde_json::json!({}), true).await;
        assert!(matches!(got, Err(Error::WriteUncertain)), "accepted but unreadable: {got:?}");

        let ok = crate::test_server::MockServer::start(|_| (200, r#"{"ok":1}"#.into()));
        let it = signed_in_against(&ok);
        assert!(it.post_write("comment/x", web, &serde_json::json!({}), true).await.is_ok());

        // Nothing listening: the request was never sent, so it is not uncertain.
        let dead = {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            format!("http://{}/youtubei/v1/", l.local_addr().unwrap())
        };
        let mut it = signed_in_against(&ok);
        it.set_base_url(&dead);
        let got = it.post_write("comment/x", web, &serde_json::json!({}), true).await;
        assert!(matches!(got, Err(Error::Http(_))), "a connect failure sent nothing: {got:?}");
    }

    #[tokio::test]
    async fn a_404_is_not_found_and_other_failures_are_not() {
        let clients = crate::clients::Clients::bundled();
        let web = clients.get(crate::clients::METADATA_CLIENT).unwrap();
        for (status, gone) in [(404, true), (400, false), (403, false), (500, false)] {
            let server = crate::test_server::MockServer::start(move |_| (status, "{}".into()));
            let it = signed_in_against(&server);
            let got = it.post_write("comment/x", web, &serde_json::json!({}), false).await;
            let err = got.expect_err("a non-2xx is an error");
            assert_eq!(err.is_not_found(), gone, "{status}: {err:?}");
        }
        assert!(!Error::ActionRejected.is_not_found() && !Error::WriteUncertain.is_not_found());
    }

    #[test]
    fn sapisid_extracted_from_cookie() {
        let s = Session {
            cookie: Some("FOO=bar; SAPISID=secret123; OTHER=x".into()),
            ..Default::default()
        };
        assert_eq!(s.sapisid().as_deref(), Some("secret123"));
    }

    #[test]
    fn keeps_the_youtube_jar_and_drops_everything_else() {
        // `.youtube.com` is where the auth cookies actually live, and the domain WKWebView refuses
        // to match against music.youtube.com.
        let header = youtube_cookie_header([
            (".youtube.com", "SAPISID", "abc"),
            (".youtube.com", "SID", "def"),
            ("music.youtube.com", "VISITOR_INFO1_LIVE", "xyz"),
            (".google.com", "SAPISID", "notthisone"),
            ("", "nodomain", "1"),
            ("notyoutube.com", "X", "1"),
        ]);
        assert_eq!(header, "SAPISID=abc; SID=def; VISITOR_INFO1_LIVE=xyz");
        // What a sign-in waits on: no SAPISID means it hasn't completed.
        assert_eq!(cookie_sapisid(&header), Some("abc"));
    }

    #[test]
    fn the_most_specific_domain_wins_a_name_collision() {
        let header = youtube_cookie_header([
            ("music.youtube.com", "PREF", "specific"),
            (".youtube.com", "PREF", "broad"),
        ]);
        assert_eq!(header, "PREF=specific");
    }

    #[test]
    fn a_reordered_jar_is_not_a_fresher_one() {
        // Calling a reorder "changed" would re-sign-in on every launch; missing a real rotation
        // would leave the session dead.
        assert!(same_jar("SAPISID=a; SID=b", "SID=b; SAPISID=a"));
        assert!(!same_jar("SAPISID=a; __Secure-3PSIDTS=new", "SAPISID=a; __Secure-3PSIDTS=old"));
    }

    #[tokio::test]
    async fn only_the_end_of_a_heal_releases_a_waiter_not_a_cookie_write() {
        tokio::time::pause();
        let it = InnerTube::new(Session::default(), None).unwrap();
        let healer = it.clone();
        let waiter = it.clone();

        let waiting = tokio::spawn(async move { waiter.wait_for_session_heal().await });
        it.session_rejected.notified().await;

        let heal = healer.begin_heal();
        // A cookie write on its own must not count. Sign-out and a rolled-back sign-in write one
        // too, and neither healed anything.
        healer.set_cookie(Some("SAPISID=healed".into()));
        tokio::task::yield_now().await;
        assert!(!waiting.is_finished(), "a cookie write is not the end of a heal");

        drop(heal);
        waiting.await.unwrap().expect("the heal ended, so the waiter must be released");
        assert_eq!(it.cookie().as_deref(), Some("SAPISID=healed"));
    }

    // Overlapping heals: `begin_heal` is public, so the last one out is what releases a waiter.
    // Releasing on the first would send it back at a session the remaining heal has not fixed
    // yet, and its second 401 is final.
    #[tokio::test]
    async fn overlapping_heals_release_the_waiter_only_once_the_last_one_ends() {
        tokio::time::pause();
        let it = InnerTube::new(Session::default(), None).unwrap();
        let healer = it.clone();
        let waiter = it.clone();

        let waiting = tokio::spawn(async move { waiter.wait_for_session_heal().await });
        it.session_rejected.notified().await;

        let first = healer.begin_heal();
        let second = healer.begin_heal();
        drop(first);
        tokio::task::yield_now().await;
        assert!(!waiting.is_finished(), "the second heal is still running");

        drop(second);
        assert!(waiting.await.unwrap().is_ok());
    }

    // The burst case: the healer declines on its own cooldown and re-mints nothing, but it still
    // reports back. A waiter watching for a new cookie would hold the caller's spinner for the
    // full HEAL_TIMEOUT before returning the error it could have returned at once.
    #[tokio::test]
    async fn a_heal_that_re_minted_nothing_still_releases_the_waiter() {
        tokio::time::pause();
        let it = InnerTube::new(Session::default(), None).unwrap();
        let healer = it.clone();
        tokio::spawn(async move {
            healer.session_rejected.notified().await;
            drop(healer.begin_heal());
        });

        let start = tokio::time::Instant::now();
        assert!(it.wait_for_session_heal().await.is_ok());
        assert!(start.elapsed() < HEAL_TIMEOUT, "released by the healer, not by the timeout");
    }

    // The #211 case the timeout would otherwise re-create: the refresh webview, the jar read and
    // the sign-in that follows have no shared ceiling, so a heal can outrun any number picked
    // here. While one is demonstrably in flight the waiter holds instead of crying expired.
    #[tokio::test]
    async fn a_heal_running_past_the_timeout_is_waited_out() {
        tokio::time::pause();
        let it = InnerTube::new(Session::default(), None).unwrap();
        let healer = it.clone();
        let waiter = it.clone();

        let waiting = tokio::spawn(async move { waiter.wait_for_session_heal().await });
        it.session_rejected.notified().await;

        let heal = healer.begin_heal();
        tokio::time::advance(HEAL_TIMEOUT * 3).await;
        tokio::task::yield_now().await;
        assert!(!waiting.is_finished(), "a heal in flight outranks our own deadline");

        drop(heal);
        assert!(waiting.await.unwrap().is_ok());
    }

    // A heal that begins and ends entirely between two polls of the waiter. `active` is back to
    // zero by the time it looks, so only the completion count can tell this from "nothing ran".
    #[tokio::test]
    async fn a_heal_that_starts_and_ends_between_polls_still_releases_the_waiter() {
        tokio::time::pause();
        let it = InnerTube::new(Session::default(), None).unwrap();
        let healer = it.clone();
        let waiter = it.clone();

        let waiting = tokio::spawn(async move { waiter.wait_for_session_heal().await });
        it.session_rejected.notified().await;

        drop(healer.begin_heal());
        assert!(waiting.await.unwrap().is_ok());
    }

    #[tokio::test]
    async fn wait_for_session_heal_times_out_when_no_heal_ever_starts() {
        // Virtual time: this asserts on HEAL_TIMEOUT without spending it.
        tokio::time::pause();
        let it = InnerTube::new(Session::default(), None).unwrap();
        let waiter = it.clone();

        let handle = tokio::spawn(async move { waiter.wait_for_session_heal().await });
        tokio::task::yield_now().await;
        tokio::time::advance(HEAL_TIMEOUT + Duration::from_secs(1)).await;

        assert!(matches!(handle.await.unwrap(), Err(Error::SessionExpired)));
    }

    // A 401 inside the healer's own chain must come straight back, and only inside it: the
    // transport is cloned everywhere, so a flag on it would silence healing for every request
    // that merely overlapped a heal.
    #[tokio::test]
    async fn suspending_healing_covers_the_task_and_nothing_else() {
        let it = InnerTube::new(Session::default(), None).unwrap();
        assert!(!it.healing_suspended());

        let inside = it.clone();
        without_healing(async move {
            assert!(inside.healing_suspended());
            let spawned = inside.clone();
            // `tokio::spawn` does not inherit it, so work sent off the auth path heals as usual.
            tokio::spawn(async move { assert!(!spawned.healing_suspended()) }).await.unwrap();
        })
        .await;

        assert!(!it.healing_suspended(), "and it is gone once the scope ends");
    }

    // The #165 regression: the rotated value has to land in the jar, in place, or the login dies
    // a few hours in.
    #[test]
    fn a_rotated_cookie_replaces_the_stored_one() {
        let merged = merge_set_cookie(
            "SAPISID=keep; __Secure-3PSIDTS=old; PREF=x",
            &["__Secure-3PSIDTS=new; Path=/; Secure; HttpOnly", "YSC=fresh; Path=/"],
        );
        assert_eq!(
            merged.as_deref(),
            Some("SAPISID=keep; __Secure-3PSIDTS=new; PREF=x; YSC=fresh")
        );
    }

    /// A signed-in `InnerTube` talking to `server`, as the account `SAPISID=fixture-sapisid`.
    fn signed_in_against(server: &crate::test_server::MockServer) -> InnerTube {
        let session = Session {
            cookie: Some("SAPISID=fixture-sapisid; PREF=x".into()),
            data_sync_id: Some("fixture-dsid".into()),
            ..Default::default()
        };
        let mut it = InnerTube::new(session, None).unwrap();
        it.set_base_url(&server.base_url);
        it
    }

    /// #736: the ping names a brand channel in `X-Goog-PageId`, and only while requests are being
    /// made as that channel. A Google account's own channel (no page id) sends none.
    #[tokio::test]
    async fn the_watch_history_ping_names_the_brand_channel_it_was_issued_for() {
        let server = crate::test_server::MockServer::start(|_| (204, String::new()));
        let it = signed_in_against(&server);
        let clients = crate::clients::Clients::bundled();
        let web = clients.get(crate::clients::METADATA_CLIENT).unwrap();
        let ping = format!("{}api/stats/playback?docid=x", server.base_url);
        let sent_page_id = || async {
            it.register_playback(web, &ping, "cpn", None).await.unwrap();
            server.requests().last().unwrap().header("x-goog-pageid").map(str::to_owned)
        };

        assert_eq!(sent_page_id().await, None, "own channel: no page id");
        it.set_page_id(Some(("fixture-dsid".into(), "brand-page".into())));
        assert_eq!(sent_page_id().await.as_deref(), Some("brand-page"));
        it.set_data_sync_id(Some("another-channel".into()));
        assert_eq!(sent_page_id().await, None, "a page id never travels with another channel");
        it.set_cookie(None);
        it.set_data_sync_id(Some("fixture-dsid".into()));
        assert_eq!(sent_page_id().await, None, "nor without the cookie");
    }

    /// The point of `post_no_heal`: a refusal comes back to the caller, and the healer (which
    /// would open a hidden webview and may remount the page) is never told. The same request
    /// through `post` is the control: it does wake it, so the silence is meaningful.
    #[tokio::test]
    async fn a_refusal_through_post_no_heal_never_wakes_the_healer() {
        let server = crate::test_server::MockServer::start(|_| (401, "{}".into()));
        let it = signed_in_against(&server);
        let clients = crate::clients::Clients::bundled();
        let web = clients.get(crate::clients::METADATA_CLIENT).unwrap();
        let rejected = it.session_rejected();

        let got = it.post_no_heal("next", web, &serde_json::json!({}), true).await;
        assert!(
            matches!(&got, Err(Error::Http(e)) if e.status() == Some(reqwest::StatusCode::UNAUTHORIZED)),
            "the refusal is handed back as it is: {got:?}"
        );
        assert!(
            tokio::time::timeout(Duration::from_millis(150), rejected.notified()).await.is_err(),
            "session_rejected was raised"
        );
        assert_eq!(*it.heal.borrow(), HealState::default(), "no heal was started or awaited");
        assert!(it.is_logged_in(), "and nothing touched the session");

        // It was sent as the account: cookie and SAPISIDHASH both.
        let sent = server.requests();
        assert_eq!(sent.len(), 1, "no retry on a refusal");
        assert!(sent[0].header("cookie").is_some_and(|c| c.contains("SAPISID=")));
        assert!(sent[0].header("authorization").is_some_and(|a| a.starts_with("SAPISIDHASH ")));

        // Control: the ordinary path raises the signal on the same answer.
        let ordinary = it.clone();
        let web = web.clone();
        let parked =
            tokio::spawn(
                async move { ordinary.post("next", &web, &serde_json::json!({}), true).await },
            );
        tokio::time::timeout(Duration::from_secs(5), rejected.notified())
            .await
            .expect("post() raises session_rejected on a 401");
        parked.abort();
    }

    #[test]
    fn nothing_new_means_no_rewrite_and_no_deletions_applied() {
        // Same values back, plus a deletion we deliberately ignore: no change, so no disk write
        // and no chance of dropping the login.
        assert_eq!(
            merge_set_cookie("SAPISID=keep; PREF=x", &["PREF=x; Path=/", "SAPISID=; Max-Age=0"]),
            None
        );
    }
}
