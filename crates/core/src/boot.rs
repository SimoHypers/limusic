//! Engine startup, shared by every front-end: the database, the network client, the player, the
//! extraction stack, the integrations and [`AppState`] ([`build`]), then the background loops and
//! the player event pump ([`Engine::start`]). A front-end does its own window work around these two
//! calls; this module never touches a window except through [`App`].

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use innertube::{Clients, InnerTube, Locale, Session};
use player::{Player, PlayerEvent};
use tokio::sync::mpsc::UnboundedReceiver;

use crate::cipher::{self, CipherDeobfuscator, PlayerConfigStore};
use crate::db::Db;
use crate::host::App;
use crate::orchestrator::Orchestrator;
use crate::potoken::PoTokenGenerator;
use crate::state::{self, AppState};
use crate::{
    audioproxy, autopause, blocked, devicelink, discord, friends, http, karaoke, karaoke_model,
    lastfm, listentogether, local, media, rt, videoproxy,
};

/// Startup failed in a way the app cannot run without: what failed, and the detail for the log.
#[derive(Debug)]
pub struct Fatal(pub &'static str, pub String);

/// Open the database, or move an unreadable one aside and start fresh.
pub fn open_db(data_dir: &Path) -> Result<Arc<Db>, Fatal> {
    let (db, quarantined) =
        Db::open_or_quarantine(&data_dir.join("limusic.sqlite")).map_err(|e| {
            Fatal(
                "Limusic could not open or create its database",
                format!("{}: {e}", data_dir.display()),
            )
        })?;
    // Log only: nothing tells the UI yet, so to the user this is an empty library. A notice needs
    // a startup-event path to the UI, and there is none to reuse.
    if let Some(aside) = &quarantined {
        tracing::warn!("started with a fresh database; the previous one is at {}", aside.display());
    }
    Ok(Arc::new(db))
}

/// The proxy every request goes through, applied to the shared HTTP client before its first use.
/// `LIMUSIC_PROXY` overrides the stored setting, so a region-locked surface can be tested for one
/// run without a system-wide VPN.
pub fn proxy(db: &Db) -> Option<String> {
    let proxy = std::env::var("LIMUSIC_PROXY")
        .ok()
        .filter(|p| !p.trim().is_empty())
        .or_else(|| db.get_setting("proxy").filter(|p| !p.trim().is_empty()))
        // The setting is free text from the UI. An unparseable one used to fail `InnerTube::new`
        // below, and that `expect` bricks the app: no window, so no way to reach settings and undo
        // it. Drop it once here, for every consumer.
        .filter(|p| match reqwest::Proxy::all(p.as_str()) {
            Ok(_) => true,
            // Scheme only: the URI can carry credentials in its userinfo (see http.rs).
            Err(e) => {
                let scheme = p.split_once("://").map_or("(none)", |(s, _)| s);
                tracing::warn!(scheme, "unusable proxy setting, going direct: {e}");
                false
            }
        });
    // Before the first fetch: the shared client builds itself on first use.
    http::set_proxy(proxy.as_deref());
    proxy
}

/// The engine, built and not yet running: [`Engine::start`] spawns its loops.
pub struct Engine {
    pub state: Arc<AppState>,
    pub cipher: Arc<CipherDeobfuscator>,
    pub potoken: Arc<PoTokenGenerator>,
    pub karaoke_models: Arc<karaoke_model::ModelManager>,
    pub karaoke: Arc<karaoke::KaraokeEngine>,
    events: UnboundedReceiver<PlayerEvent>,
    lt_sync_rx: UnboundedReceiver<listentogether::SyncCommand>,
    link_rx: UnboundedReceiver<devicelink::LinkCommand>,
    needs_visitor_bootstrap: bool,
    visitor_for_prewarm: Option<String>,
}

/// Build the engine over `db`. `js` runs the cipher's player.js; `hwnd` is the main window on
/// Windows, for the system media controls.
pub fn build(
    front: App,
    db: Arc<Db>,
    proxy: Option<&str>,
    data_dir: &Path,
    js: Arc<dyn cipher::JsEngine>,
    hwnd: Option<usize>,
) -> Result<Engine, Fatal> {
    let cache_dir = data_dir.join("audio-cache");
    std::fs::create_dir_all(&cache_dir).ok();

    // Session bootstrap (context/15 startup ordering): load the persisted login session
    // (cookie/dataSyncId/visitorData) from settings; fetch visitorData anonymously (context/04 §A)
    // only if we've never stored one.
    let cookie = db.get_setting("session_cookie").filter(|s| !s.is_empty());
    let data_sync_id = state::persisted_data_sync_id(&db);
    let visitor_data = db.get_setting("visitor_data").filter(|s| !s.is_empty());
    // First run (no stored visitorData): bootstrap it in the background after the window is up,
    // rather than blocking startup on a network GET (up to 60s on a bad connection). See `start`.
    let needs_visitor_bootstrap = visitor_data.is_none();
    if cookie.is_some() {
        tracing::info!("loaded persisted login session");
    }

    let visitor_for_prewarm = visitor_data.clone();
    let session = Session {
        locale: Locale::default(),
        visitor_data,
        data_sync_id,
        cookie,
        page_id: state::persisted_page_id(&db),
    };
    let it = InnerTube::new(session, proxy)
        .map_err(|e| Fatal("Limusic could not start its network client", e.to_string()))?;
    // Shelf titles, mood chips and playlist subtitles are YouTube's text, so the UI's language has
    // to go out with the request (#274). Persisted rather than pushed from the UI at startup,
    // because the first home fetch is already in flight by the time the UI could tell us; the UI
    // writes it whenever it changes (`set_setting`).
    if let Some(hl) = db.get_setting("locale") {
        it.set_locale(&hl);
    }
    it.set_hide_videos(db.get_setting("hide_videos").as_deref() == Some("true"));
    it.set_blocked(blocked::block_list(&db));
    let clients = Clients::bundled();

    let mut player = Player::new(&cache_dir.to_string_lossy()).map_err(|e| {
        Fatal(
            "Limusic could not load libmpv, which it uses to play audio",
            format!(
                "{e}. On Linux, install your distribution's mpv library \
                 (Fedora: mpv-libs, Debian/Ubuntu: libmpv2)."
            ),
        )
    })?;
    // The audio bytes are the one request that never went through the proxy setting (#241).
    if let Err(e) = player.set_http_proxy(proxy) {
        tracing::warn!("mpv refused the proxy setting: {e}");
    }
    // Before anything can play: the first track of a restored queue has to come out at the level
    // the user left, not at 100.
    let volume = state::saved_volume(&db);
    let _ = player.set_volume(volume);
    if volume > 0 {
        // The level a mute hotkey returns to, when the app muted before any change.
        state::LAST_NONZERO_VOLUME.store(volume, std::sync::atomic::Ordering::Relaxed);
    }
    player.set_crossfade(state::saved_crossfade(&db));
    let events = player.take_events().ok_or_else(|| {
        Fatal(
            "Limusic could not start its audio event loop",
            "the player's event channel was already taken, which is a bug".into(),
        )
    })?;

    // Phase 2 extraction stack: cipher + PoToken behind the orchestrator.
    let config = Arc::new(PlayerConfigStore::new(data_dir));
    let cipher = Arc::new(CipherDeobfuscator::new(js, data_dir, config));
    let potoken = Arc::new(PoTokenGenerator::new(db.clone()));
    let orchestrator =
        Arc::new(Orchestrator::new(it.clone(), clients.clone(), cipher.clone(), potoken.clone()));

    // OS media controls (MPRIS/SMTC/NowPlaying). Its callback resolves AppState lazily, so it's
    // fine to spawn before AppState exists. context/16, D11.
    let media = media::spawn(front.clone(), hwnd);
    // MPRIS starts at 1.0 and would show 100% until the first change.
    if let Some(m) = &media {
        m.set_volume(volume);
    }

    // Discord rich presence: off unless the user opted in; parks on its channel until then.
    let discord = discord::spawn(
        db.get_setting("discord_rpc").as_deref() == Some("true") && !db.private_session(),
        discord::RpcConfig::parse(db.get_setting("discord_rpc_config").as_deref()),
    );

    // Scrobbler: one task, one clock for Last.fm + ListenBrainz. Each half parks until its own
    // credential exists (session key via the titlebar flow, user token via settings).
    let lastfm = lastfm::spawn(
        front.clone(),
        db.get_setting("lastfm_session_key").filter(|s| !s.is_empty()),
        db.get_setting("listenbrainz_token")
            .filter(|s| !s.is_empty())
            .map(|t| (db.get_setting("listenbrainz_url").unwrap_or_default(), t)),
        lastfm::ScrobbleConfig::load(&db),
    );
    if db.private_session() {
        lastfm.set_private(true);
    }

    // Listen Together session (context/19). Server URL is a DB setting so "home PC → VPS" is
    // config, not a rebuild. The sync channel feeds the guest-playback bridge in `start`. Empty
    // means the built-in default, which `LtSession` resolves when it connects. The URL does not
    // live here so that nothing ever has to hand it to the UI.
    let lt_url = db.get_setting("lt_server_url").unwrap_or_default();
    let lt_auto_admit = db.get_setting("lt_auto_admit").as_deref() == Some("1");
    let lt_allow_guests = db.get_setting(listentogether::CONTROL_KEY).as_deref() == Some("1");
    let lt_face = db.get_setting(listentogether::FACE_KEY).unwrap_or_default();
    let (lt, lt_sync_rx) = listentogether::LtSession::new(
        front.clone(),
        lt_url,
        lt_auto_admit,
        lt_allow_guests,
        serde_json::from_str(&lt_face).unwrap_or_default(),
    );
    // Device link: opens a socket only once the user has linked a device.
    let (link, link_rx) = devicelink::LinkSession::new(front.clone(), db.clone());
    // Friends: the same, once there is a profile.
    let friends = friends::FriendsSession::new(front.clone(), db.clone(), data_dir);

    let state = Arc::new(AppState::new(
        it,
        clients,
        player,
        db.clone(),
        front.clone(),
        orchestrator,
        lt,
        link,
        friends,
        cache_dir,
        data_dir.to_path_buf(),
        media,
        discord,
        lastfm,
    ));
    front.manage(state.clone());
    // Before the first track, and off this thread: it checks mpv's filters on a player of its own.
    state.apply_equalizer();

    state.set_auto_pause_enabled(
        state.db.get_setting("auto_pause_other_audio").as_deref() == Some("true"),
    );
    autopause::spawn(state.clone());

    // The player view's <video> pulls its bytes from Rust over loopback, so the webview never sees
    // a googlevideo URL (context/11). videoproxy.rs explains why a socket and not a custom scheme.
    videoproxy::start(state.clone());

    // mpv's audio goes through a second loopback socket so the open-ended range ffmpeg sends
    // becomes bounded ranges upstream, which is the difference between 32 KB/s and several MB/s on
    // the same URL. audioproxy.rs has the measurements.
    audioproxy::start();

    // Local music artwork reaches the webview over the asset protocol, whose configured scope is
    // empty: the folders it may read are the ones the user picked (local.rs).
    local::allow_music_paths(&state);

    let karaoke_models = Arc::new(karaoke_model::ModelManager::new(data_dir));
    let karaoke = karaoke::KaraokeEngine::new(front, data_dir, karaoke_models.clone());
    let _ = state.karaoke.set(karaoke.clone());
    state.spawn_karaoke_listener();

    Ok(Engine {
        state,
        cipher,
        potoken,
        karaoke_models,
        karaoke,
        events,
        lt_sync_rx,
        link_rx,
        needs_visitor_bootstrap,
        visitor_for_prewarm,
    })
}

impl Engine {
    /// Spawn the background loops and the player event pump: restore the queue, bootstrap the
    /// session, keep the login alive, prewarm and tear down the extraction stack.
    pub fn start(self) {
        let Engine {
            state: app_state,
            cipher,
            potoken,
            events,
            lt_sync_rx,
            link_rx,
            needs_visitor_bootstrap,
            visitor_for_prewarm,
            ..
        } = self;

        // Playlists imported from Spotify with "Keep up to date" follow their source (import.rs).
        crate::import::spawn_auto_updates(app_state.clone());

        // Bridge: apply Listen Together sync commands (guest playback / host seed) to AppState.
        {
            let st = app_state.clone();
            let mut rx = lt_sync_rx;
            rt::spawn(async move {
                while let Some(cmd) = rx.recv().await {
                    st.apply_sync(cmd).await;
                }
            });
        }

        // Bridge: apply what the device link asks of the player (remote controls, pause on a
        // takeover by another device).
        {
            let st = app_state.clone();
            let mut rx = link_rx;
            rt::spawn(async move {
                while let Some(cmd) = rx.recv().await {
                    st.apply_link(cmd).await;
                }
            });
        }

        // Restore the last session's queue, then optionally start playback.
        {
            let st = app_state.clone();
            rt::spawn(async move {
                st.restore_queue().await;
                st.play_on_start().await;
            });
        }

        // First-run visitorData bootstrap, off the startup path. `set_visitor_data` writes through
        // the shared session (Arc<RwLock>), so the orchestrator's InnerTube clone sees it; resolves
        // degrade gracefully (no PoToken) until it lands. context/04 §A.
        if needs_visitor_bootstrap {
            let st = app_state.clone();
            let potoken = potoken.clone();
            rt::spawn(async move {
                match st.it.fetch_visitor_data().await {
                    Ok(vd) => {
                        st.it.set_visitor_data(Some(vd.clone()));
                        st.db.set_setting("visitor_data", &vd);
                        tracing::info!("visitorData bootstrapped (background)");
                        potoken.prewarm(&vd).await;
                    }
                    Err(e) => {
                        tracing::warn!(error = %e, "visitorData bootstrap failed (continuing)")
                    }
                }
            });
        }

        // Keep the login alive by itself (#165 / KI-2). Two tasks: a refused keep-alive waits for a
        // renewal like any other request, so it must not hold up the task that renews.
        rt::spawn(renew_session(app_state.clone()));
        rt::spawn(keep_session_alive(app_state.clone()));

        // Pump mpv events → UI events + queue advance. context/11 events, context/14 §TrackEnded.
        spawn_event_pump(app_state, events);

        // Prewarm the extraction stack off the first-play path (context/04 §startup). The delays
        // let the front-end's event loop come up first (a webview cipher needs it pumping).
        {
            let cipher = cipher.clone();
            rt::spawn(async move {
                tokio::time::sleep(Duration::from_millis(1500)).await;
                cipher.prewarm().await;
            });
        }
        if let Some(vd) = visitor_for_prewarm {
            let potoken = potoken.clone();
            rt::spawn(async move {
                tokio::time::sleep(Duration::from_millis(2500)).await;
                potoken.prewarm(&vd).await;
            });
        }
        // Mint-and-destroy policy (Phase-0 decision), now applied to the BotGuard V8 isolate
        // rather than a webview. Measured: the live isolate costs ~92 MB RSS, of which a teardown
        // returns ~39 MB (the rest is V8 platform + arenas, retained for the life of the process
        // once BotGuard has run at all).
        //
        // The idle window has to outlast a track, not a track gap. The gapless lookahead mints for
        // the next track seconds after the current one starts, so the runtime then sits idle for
        // the whole song: at 60s it was torn down and rebuilt once per track, and a cold bootstrap
        // (~0.8-2.3s) landed on the critical path whenever a track started from a stop. 10 minutes
        // covers any normal song, so continuous playback keeps one isolate, and the memory still
        // comes back ten minutes after the user stops listening.
        //
        // The cipher's isolate rides the same tick, for the same reason: it is held for two
        // functions that run once per track resolve. Windows is skipped, a leftover: see
        // `CipherDeobfuscator::teardown_if_idle`.
        rt::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(30)).await;
                potoken.teardown_if_idle(Duration::from_secs(600)).await;
                cipher.teardown_if_idle(Duration::from_secs(600)).await;
            }
        });
    }
}

/// Answer the transport's two signals: `cookie_changed` when a response rotated `__Secure-*SIDTS`
/// (persist it, or the next launch starts from a dead snapshot again), and `session_rejected` when
/// YouTube turned the session down (re-mint it through the front-end's `heal_session`, instead of
/// leaving the user with a "sign in again" they have to act on).
///
/// Nothing in this loop may wait for a heal: it is the only one that runs them.
async fn renew_session(st: Arc<AppState>) {
    let rejected = st.it.session_rejected();
    let rotated = st.it.cookie_changed();
    // Ask once, up front, rather than waiting for whatever the UI happens to request first: the
    // app can start straight to the tray, with nothing on screen to run into the dead session and
    // report it. One request, and the 401 it may come back with goes down the same healing path as
    // any other.
    if st.it.is_logged_in() {
        if let Some(client) = st.clients.get(innertube::METADATA_CLIENT) {
            // No heal-waiting for it: this runs *before* the loop below, so there is nobody to
            // answer a wait yet, and a dead session would stall the healer's own startup for the
            // whole timeout. Its 401 raises the flag instead, and the loop picks that up on entry.
            let _ = innertube::without_healing(st.it.account_menu(client)).await;
        }
    }
    loop {
        tokio::select! {
            _ = rejected.notified() => {
                // The guard is what parked requests are watching: while it lives they keep waiting
                // however long this takes, and dropping it releases them whether or not anything
                // was re-minted. They retry either way, so the ones that really are dead can say
                // so instead of holding a spinner until the timeout.
                let _heal = st.it.begin_heal();
                innertube::without_healing(st.app.heal_session(st.clone())).await;
            }
            _ = rotated.notified() => st.persist_rotated_cookie(),
        }
    }
}

/// Google rolls its short-lived tokens on the requests the app makes, so an idle night leaves the
/// jar to expire on its own. Half-hourly is well inside the window and costs one request.
///
/// A sleep and not an interval: Windows' clock counts the time the computer slept, and an interval
/// would send every keep-alive of the night at once on waking.
async fn keep_session_alive(st: Arc<AppState>) {
    loop {
        tokio::time::sleep(Duration::from_secs(30 * 60)).await;
        st.keep_session_alive().await;
    }
}

/// Decide whether a position tick is worth forwarding to the UI. Passes ~4 Hz of steady playback
/// through, plus any discontinuity (seek/track change) immediately so the slider never lags a
/// jump. Pure so it's testable; the pump owns the state.
// ponytail: fixed 250ms cadence; make it adaptive only if someone ever wants sub-second UI time.
struct PositionThrottle {
    last_emit: std::time::Instant,
    last_pos: f64,
}

impl PositionThrottle {
    fn new() -> Self {
        Self {
            last_emit: std::time::Instant::now() - std::time::Duration::from_secs(1),
            last_pos: f64::NAN,
        }
    }
    fn should_emit(&mut self, pos: f64, now: std::time::Instant) -> bool {
        let dt = now.duration_since(self.last_emit);
        // A jump is any move that couldn't be normal playback since the last emit (+0.75s slack).
        let jumped =
            self.last_pos.is_nan() || (pos - self.last_pos).abs() > dt.as_secs_f64() + 0.75;
        if jumped || dt >= std::time::Duration::from_millis(250) {
            self.last_emit = now;
            self.last_pos = pos;
            return true;
        }
        false
    }
}

pub(crate) fn spawn_event_pump(state: Arc<AppState>, mut events: UnboundedReceiver<PlayerEvent>) {
    rt::spawn(async move {
        let app = state.app.clone();
        let mut throttle = PositionThrottle::new();
        while let Some(ev) = events.recv().await {
            match ev {
                PlayerEvent::Position(p) => {
                    // Quiet while the windows show another linked device's playback.
                    if throttle.should_emit(p, std::time::Instant::now()) && !state.showing_remote()
                    {
                        let _ = app.emit("position", serde_json::json!({ "position": p }));
                    }
                    state.on_position(p).await;
                }
                PlayerEvent::Duration(d) => {
                    if !state.showing_remote() {
                        let _ = app.emit("duration", serde_json::json!({ "duration": d }));
                    }
                    state.on_duration(d).await;
                }
                PlayerEvent::Playing(playing) => {
                    let remote = state.showing_remote();
                    if !remote {
                        let _ =
                            app.emit("playback-state", if playing { "playing" } else { "paused" });
                    }
                    if !playing {
                        state.flush_position(); // persist exact resume position on pause
                        if !remote {
                            let _ = app.emit(
                                "position",
                                serde_json::json!({ "position": state.current_position() }),
                            );
                        }
                    }
                    state.media_set_playing(playing);
                    // Playing here ends showing another linked device; pausing may start it.
                    state.link_remote_refresh().await;
                    // Keep the tray's toggle label honest: this arm is the same chokepoint MPRIS
                    // uses, so tray state can't drift from media-key state.
                    app.tray_playing(playing);
                }
                // Listen Together host: broadcast a pause/resume. Not from `Playing`, which also
                // flips when a track runs out, and that arrives here after the next track was
                // announced (`on_track_ended` loads it on this pump), with the old track's end as
                // the position. Guests then seek the new track to it, past the end of a shorter one.
                PlayerEvent::Paused(paused) => state.lt_on_play_state(!paused).await,
                PlayerEvent::TrackEnded => {
                    state.on_track_ended().await;
                }
                PlayerEvent::Looped => state.on_looped().await,
                PlayerEvent::TrackFailed(msg) => {
                    // The track died (dead/403 URL etc). on_track_failed records a WEB_REMIX 403
                    // (context/06 §2), evicts the poisoned cache, and retries the track once via
                    // the fallback clients; only toast the error if it gave up and advanced.
                    //
                    // Read the client before the retry: it advances the queue when it gives up,
                    // and which client served the dead URL is the one fact a bug report has to
                    // carry. Nobody can read the log on Windows (no console, no log file), so it
                    // goes in the message the user can see and copy. Issue #71.
                    let client = state.current_stream_client().await;
                    tracing::warn!(error = %msg, client = ?client, "track failed");
                    if !state.on_track_failed().await {
                        let msg = match client {
                            Some(c) => format!("{msg} ({c})"),
                            None => msg,
                        };
                        let _ = app.emit("playback-error", serde_json::json!({ "message": msg }));
                    }
                }
                PlayerEvent::AudioDeviceLost => {
                    tracing::warn!("audio device unavailable, holding the queue where it is");
                    state.on_audio_device_lost().await;
                    let _ = app.emit(
                        "playback-error",
                        serde_json::json!({
                            "message": "Your audio device is unavailable. Press play once it's back."
                        }),
                    );
                }
                PlayerEvent::LookaheadFailed(msg) => {
                    // No toast: the user is still hearing the current track and nothing they can
                    // see has gone wrong. The only thing owed is the eviction.
                    tracing::warn!(error = %msg, "lookahead preload failed");
                    state.on_lookahead_failed().await;
                }
                PlayerEvent::VideoFailed(audio) => state.on_video_failed(&audio).await,
                PlayerEvent::Starving(path) => state.on_starving(&path).await,
                PlayerEvent::Error(msg) => {
                    tracing::error!(error = %msg, "player error");
                    let _ = app.emit("playback-error", serde_json::json!({ "message": msg }));
                }
            }
        }
    });
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::time::Instant;
    use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};
    use tokio::net::{TcpListener, TcpStream};

    /// YouTube on localhost, for tests that decide which request is answered when.
    pub(crate) struct Server(TcpListener);

    pub(crate) struct Request {
        stream: BufReader<TcpStream>,
        pub head: String,
    }

    impl Server {
        pub async fn start() -> Self {
            Server(TcpListener::bind("127.0.0.1:0").await.unwrap())
        }

        /// A transport signed in as `SAPISID=a`, asking this server.
        pub fn client(&self) -> InnerTube {
            let session = Session { cookie: Some("SAPISID=a".into()), ..Default::default() };
            let mut it = InnerTube::new(session, None).unwrap();
            it.set_base_url(&format!("http://{}/", self.0.local_addr().unwrap()));
            it
        }

        /// The next request, `None` when none comes within `wait`.
        pub async fn next(&self, wait: Duration) -> Option<Request> {
            let (stream, _) = tokio::time::timeout(wait, self.0.accept()).await.ok()?.unwrap();
            let mut stream = BufReader::new(stream);
            let mut head = String::new();
            while !head.ends_with("\r\n\r\n") {
                assert_ne!(stream.read_line(&mut head).await.unwrap(), 0, "cut off: {head}");
            }
            let len = head.lines().find_map(|l| l.strip_prefix("content-length: ")).unwrap_or("0");
            let mut body = vec![0; len.parse().unwrap()];
            stream.read_exact(&mut body).await.unwrap();
            Some(Request { stream, head })
        }
    }

    impl Request {
        pub async fn answer(mut self, status: u16, body: &str) {
            let len = body.len();
            let reply = format!(
                "HTTP/1.1 {status} X\r\ncontent-length: {len}\r\nconnection: close\r\n\r\n{body}"
            );
            self.stream.write_all(reply.as_bytes()).await.unwrap();
        }
    }

    /// A window that shows nothing and renews the sign-in at once.
    pub(crate) struct NoWindow;

    impl crate::host::Frontend for NoWindow {
        fn emit_json(&self, _event: &str, _json: String) {}
        fn heal_session(&self, state: Arc<AppState>) -> crate::host::BoxFuture {
            Box::pin(async move { state.it.set_cookie(Some("SAPISID=a; PREF=renewed".into())) })
        }
    }

    /// The app's state around `it`, its loops not running. Its orchestrator is not on `it`: only
    /// play local files.
    pub(crate) fn app_state(it: InnerTube) -> Arc<AppState> {
        let app = App::new(NoWindow);
        let dir = std::env::temp_dir().join("limusic-core-tests");
        std::fs::create_dir_all(&dir).unwrap();
        let db = Arc::new(Db::open(Path::new(":memory:")).unwrap());
        Arc::new(AppState::new(
            it,
            Clients::bundled(),
            Player::new(&dir.to_string_lossy()).unwrap(),
            db.clone(),
            app.clone(),
            Arc::new(crate::orchestrator::tests::orchestrator()),
            listentogether::LtSession::new(
                app.clone(),
                String::new(),
                false,
                false,
                Default::default(),
            )
            .0,
            devicelink::LinkSession::new(app.clone(), db.clone()).0,
            friends::FriendsSession::new(app.clone(), db, &dir),
            dir.clone(),
            dir,
            None,
            None,
            lastfm::spawn(app, None, None, Default::default()),
        ))
    }

    /// The computer slept for a night and the sign-in died meanwhile. One keep-alive goes out, and
    /// what it is refused with is renewed at once: it used to wait 90 s for its own task.
    #[tokio::test]
    async fn after_a_night_one_keep_alive_goes_out_and_is_renewed_at_once() {
        const SOON: Duration = Duration::from_secs(5);
        let menu = include_str!("../../innertube/tests/fixtures/account_menu_single.json");
        let server = Server::start().await;
        let st = app_state(server.client());
        let account = crate::db::account_key("SAPISID=a").unwrap();
        st.db.set_setting("active_account", &account);
        tokio::spawn(renew_session(st.clone()));
        tokio::spawn(keep_session_alive(st.clone()));
        server.next(SOON).await.expect("asks once on startup").answer(200, menu).await;
        assert!(server.next(Duration::from_millis(200)).await.is_none(), "not due yet");

        // What waking up is on Windows: the clock moved on by the whole night.
        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(8 * 60 * 60)).await;
        tokio::time::resume();

        let ping = server.next(SOON).await.expect("a keep-alive is due");
        assert!(ping.head.contains("account/account_menu"), "{}", ping.head);
        ping.answer(401, "{}").await;
        let again = server.next(SOON).await.expect("the refusal is renewed at once");
        assert!(again.head.contains("PREF=renewed"), "{}", again.head);
        again.answer(200, menu).await;
        assert!(server.next(Duration::from_millis(500)).await.is_none(), "one for the whole night");
        let kept = st.db.get_setting("session_cookie");
        assert_eq!(kept.as_deref(), Some("SAPISID=a; PREF=renewed"), "and it is saved");
    }

    #[test]
    fn steady_playback_throttles_to_250ms() {
        let mut t = PositionThrottle::new();
        let base = Instant::now();
        // First tick ever → emitted regardless of cadence.
        assert!(t.should_emit(0.0, base));
        // 100ms later, small forward move → still within the 250ms window, suppressed.
        assert!(!t.should_emit(0.1, base + Duration::from_millis(100)));
        assert!(!t.should_emit(0.2, base + Duration::from_millis(200)));
        // 250ms accumulated since last emit → emitted again.
        assert!(t.should_emit(0.25, base + Duration::from_millis(250)));
    }

    #[test]
    fn forward_jump_emits_immediately() {
        let mut t = PositionThrottle::new();
        let base = Instant::now();
        assert!(t.should_emit(10.0, base));
        // 50ms later but position jumped +30s (e.g. media-key seek) → emit despite short dt.
        assert!(t.should_emit(40.0, base + Duration::from_millis(50)));
    }

    #[test]
    fn backward_jump_emits_immediately() {
        let mut t = PositionThrottle::new();
        let base = Instant::now();
        assert!(t.should_emit(60.0, base));
        // 50ms later but position jumped -30s → emit despite short dt.
        assert!(t.should_emit(30.0, base + Duration::from_millis(50)));
    }

    #[test]
    fn first_tick_ever_emits() {
        let mut t = PositionThrottle::new();
        // NaN last_pos (fresh throttle) → always emits on the very first tick, even at t=now.
        assert!(t.should_emit(5.0, Instant::now()));
    }
}
