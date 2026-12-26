//! PoToken / BotGuard generator (context/04, context/13).
//!
//! Two tokens per session/video (context/04): a session token (minted from visitorData, cached in
//! Rust with its TTL — [`PoTokenGenerator::get_session_po_token`]) → the `/player` request body; a
//! per-video streaming token (minted from videoId, lazy —
//! [`PoTokenGenerator::get_streaming_po_token`]) → `&pot=` on the stream URL. Everything is wrapped
//! so a failure or timeout returns `None` and the orchestrator falls through to the non-PoToken
//! clients (graceful degradation — context/06 §5).
//!
//! BotGuard itself runs in [`botguard`], on `rustypipe-botguard` (deno_core + JSDOM), **not** in a
//! hidden webview. That is the 2026-08-25 fix for KI-1: googlevideo rejects every token a real
//! browser engine mints, whatever origin, engine, user agent or settings it is given, because
//! `/GenerateIT` hands that attestation an integrity token of the wrong class. See `botguard.rs`
//! and `progress/KNOWN-ISSUES.md` KI-1.

mod botguard;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::sync::Mutex;
use tokio::time::timeout;

use crate::db::{now_secs, Db};
use crate::http::WEB_UA;

/// Overall budget for a full bootstrap. Generous because it covers up to `MAX_BOOTSTRAPS` BotGuard
/// solves (each one a `/Create`, a VM run and a `/GenerateIT`, measured at ~0.8s) while it hunts
/// for the accepted integrity-token class.
const MINT_BUDGET: Duration = Duration::from_secs(60);
/// Budget for one mint on an already-bootstrapped runtime. Pure JS, no network.
const CALL_TIMEOUT: Duration = Duration::from_secs(15);
/// Safety margin before the integrity token's TTL (context/04 §GenerateIT).
const EXPIRY_MARGIN: Duration = Duration::from_secs(10 * 60);
/// A bootstrap that has nothing to show after this long and then fails, or is given up on, marks
/// BotGuard as stuck (see [`PoTokenGenerator::stuck`]). One that fails sooner (no network, a
/// refused connection) costs a track start next to nothing, so the next one simply tries again.
const STUCK_AFTER: Duration = Duration::from_secs(5);

struct Minter {
    session_id: String,
    expires_at: Instant,
    inner: botguard::Minter,
    last_used: Instant,
}

impl Minter {
    fn valid_for(&self, session_id: &str) -> bool {
        self.session_id == session_id && Instant::now() < self.expires_at
    }
}

/// Where the session token is persisted between runs. Internal: not in `UI_SETTINGS`, so the
/// webview can neither read nor write it.
const SESSION_TOKEN_KEY: &str = "potoken_session";

/// Cached session token (context/04: minted from visitorData, ~12h TTL). Lives OUTSIDE the
/// [`Minter`] so the mint-and-drop idle teardown doesn't force a full BotGuard bootstrap on the
/// next track start just to re-learn a string we already had.
///
/// Also survives the process, in `settings`. Google's own `/GenerateIT` says how long it is good
/// for (43200s, ~12h), and re-minting means standing up a V8 isolate and solving BotGuard several
/// times over to re-learn a string we were told stays valid until tomorrow. `expires_at` is
/// therefore wall-clock, not an `Instant`, which cannot outlive the process.
#[derive(serde::Serialize, serde::Deserialize)]
struct SessionToken {
    session_id: String,
    token: String,
    expires_at: i64,
}

impl SessionToken {
    fn valid_for(&self, session_id: &str, now: i64) -> bool {
        self.session_id == session_id && now < self.expires_at
    }
}

pub struct PoTokenGenerator {
    db: Arc<Db>,
    minter: Mutex<Option<Minter>>,
    /// Session token cache — see [`SessionToken`].
    session_token: Mutex<Option<SessionToken>>,
    /// Latched once the JS runtime proves unusable — thereafter always degrade to the non-PoToken
    /// clients (context/04 §BadWebViewException).
    runtime_bad: AtomicBool,
    /// The last bootstrap hung: some networks take the connection to `/Create` and never answer
    /// (#613). Until a token is minted again, nobody waits for one: every caller degrades at once
    /// and leaves a retry running behind it, so the track after the network recovers has a token.
    stuck: AtomicBool,
}

/// Marks BotGuard as stuck when a bootstrap ends without a result after [`STUCK_AFTER`]. A drop,
/// not a check on the result: a caller that runs out of `MINT_BUDGET` drops the bootstrap, and
/// the mark has to be there before the minter lock goes to whoever queued behind it.
struct Attempt<'a> {
    started: Instant,
    stuck: &'a AtomicBool,
}

impl Drop for Attempt<'_> {
    fn drop(&mut self) {
        if self.started.elapsed() >= STUCK_AFTER {
            self.stuck.store(true, Ordering::SeqCst);
        }
    }
}

impl PoTokenGenerator {
    pub fn new(db: Arc<Db>) -> Self {
        // A token stored by a previous run is as good as one minted now, right up to its expiry.
        // A wrong-session or expired one is simply never returned by `cached_session_token`, so it
        // costs nothing to load it optimistically and let the normal validity check reject it.
        let stored: Option<SessionToken> =
            db.get_setting(SESSION_TOKEN_KEY).and_then(|raw| serde_json::from_str(&raw).ok());
        if let Some(t) = &stored {
            tracing::debug!(
                expires_in = t.expires_at - now_secs(),
                "loaded stored PoToken session"
            );
        }
        PoTokenGenerator {
            db,
            minter: Mutex::new(None),
            session_token: Mutex::new(stored),
            runtime_bad: AtomicBool::new(false),
            stuck: AtomicBool::new(false),
        }
    }

    /// Forget the session token, in memory and on disk.
    ///
    /// Called when a web-client stream is rejected (the orchestrator's off-hot-path self-heal).
    /// Without this a token that Google stopped honouring early would be replayed for the rest of
    /// its nominal 12 hours instead of only until the next launch.
    pub async fn invalidate_session_token(&self) {
        *self.session_token.lock().await = None;
        self.db.delete_setting(SESSION_TOKEN_KEY);
    }

    /// Session token for the `/player` request body (context/04). Cheap when cached; otherwise
    /// performs the full bootstrap (and leaves the minter warm for streaming-token mints).
    pub async fn get_session_po_token(self: &Arc<Self>, visitor_data: &str) -> Option<String> {
        if self.runtime_bad.load(Ordering::SeqCst) {
            return None;
        }
        if let Some(token) = self.cached_session_token(visitor_data).await {
            return Some(token);
        }
        if self.stuck.load(Ordering::SeqCst) {
            self.retry_in_background(visitor_data);
            return None;
        }
        match timeout(MINT_BUDGET, self.mint_session(visitor_data)).await {
            Ok(Ok(token)) => Some(token),
            Ok(Err(e)) => {
                self.on_failure("session", &e).await;
                None
            }
            Err(_) => {
                tracing::warn!("PoToken session mint timed out — degrading");
                self.teardown();
                None
            }
        }
    }

    /// Per-video streaming token for the `&pot=` URL param (context/04). Builds/reuses the
    /// minter; call ONLY when a web-client stream URL actually resolved (post-decipher).
    pub async fn get_streaming_po_token(
        self: &Arc<Self>,
        video_id: &str,
        visitor_data: &str,
    ) -> Option<String> {
        if self.runtime_bad.load(Ordering::SeqCst) {
            return None;
        }
        if self.stuck.load(Ordering::SeqCst) {
            self.retry_in_background(visitor_data);
            return None;
        }
        match timeout(MINT_BUDGET, self.mint_streaming(video_id, visitor_data)).await {
            Ok(Ok(pot)) => Some(pot),
            Ok(Err(e)) => {
                self.on_failure(video_id, &e).await;
                None
            }
            Err(_) => {
                tracing::warn!(video_id, "PoToken streaming mint timed out — degrading");
                self.teardown();
                None
            }
        }
    }

    async fn on_failure(&self, what: &str, e: &botguard::Error) {
        tracing::warn!(what, error = %e, "PoToken mint failed — degrading");
        if matches!(e, botguard::Error::Fatal(_)) {
            self.runtime_bad.store(true, Ordering::SeqCst);
        }
        self.teardown();
    }

    async fn cached_session_token(&self, visitor_data: &str) -> Option<String> {
        let now = now_secs();
        self.session_token
            .lock()
            .await
            .as_ref()
            .filter(|t| t.valid_for(visitor_data, now))
            .map(|t| t.token.clone())
    }

    /// Ensure `self.minter` holds a valid minter for `visitor_data`, (re)building it (which also
    /// refreshes the cached session token) if needed. Returns the locked guard so callers needing
    /// the minter (streaming mint) can keep using it without a re-lock race.
    async fn ensure_minter<'a>(
        &'a self,
        visitor_data: &str,
    ) -> Result<tokio::sync::MutexGuard<'a, Option<Minter>>, botguard::Error> {
        let mut guard = self.minter.lock().await;
        if !guard.as_ref().is_some_and(|m| m.valid_for(visitor_data)) {
            // Queued on the lock behind the bootstrap that hung: don't sit through another.
            if self.stuck.load(Ordering::SeqCst) {
                return Err(botguard::Error::Transient("the last bootstrap hung".into()));
            }
            *guard = Some(self.create_minter(visitor_data).await?);
        }
        Ok(guard)
    }

    /// Session token off a warm (or freshly built) minter.
    ///
    /// `create_minter` caches one on the way, but the orchestrator's self-heal drops the cached
    /// token and leaves the minter alive (`invalidate_session_token`, called from
    /// orchestrator.rs when a web-client stream fails HEAD validation). Minting here is what stops
    /// that from leaving the session with no session token until the idle teardown: while a queue
    /// keeps playing, `last_used` keeps refreshing and the minter never ages out.
    async fn mint_session(&self, visitor_data: &str) -> Result<String, botguard::Error> {
        let mut guard = self.ensure_minter(visitor_data).await?;
        if let Some(token) = self.cached_session_token(visitor_data).await {
            return Ok(token); // ensure_minter built one, which caches a token on the way
        }
        let minter = guard.as_mut().expect("minter present");
        minter.last_used = Instant::now();
        // The token is only good while the integrity token behind it is, which is what the
        // minter's own expiry tracks.
        let good_for = minter.expires_at.saturating_duration_since(Instant::now());
        let token = timeout(CALL_TIMEOUT, minter.inner.mint(visitor_data))
            .await
            .map_err(|_| botguard::Error::Transient("session mint timed out".into()))??;
        self.store_session_token(visitor_data, token.clone(), good_for).await;
        Ok(token)
    }

    /// Per-video token (identifier = videoId). One retry with a fresh minter on failure.
    async fn mint_streaming(
        &self,
        video_id: &str,
        visitor_data: &str,
    ) -> Result<String, botguard::Error> {
        let mut guard = self.ensure_minter(visitor_data).await?;
        let minter = guard.as_mut().expect("minter present");
        minter.last_used = Instant::now();
        match timeout(CALL_TIMEOUT, minter.inner.mint(video_id)).await {
            Ok(Ok(pot)) => Ok(pot),
            other => {
                let why = match other {
                    Ok(Err(e)) => e.to_string(),
                    _ => "mint timed out".to_owned(),
                };
                tracing::debug!(error = why, "per-video mint failed, rebuilding minter once");
                let fresh = self.create_minter(visitor_data).await?;
                let pot = timeout(CALL_TIMEOUT, fresh.inner.mint(video_id))
                    .await
                    .map_err(|_| botguard::Error::Transient("mint timed out".into()))??;
                *guard = Some(fresh);
                Ok(pot)
            }
        }
    }

    /// Full bootstrap: a BotGuard runtime that landed in the accepted integrity-token class, plus
    /// the session token it minted on the way (see [`botguard::Minter::spawn`]).
    async fn create_minter(&self, session_id: &str) -> Result<Minter, botguard::Error> {
        let attempt = Attempt { started: Instant::now(), stuck: &self.stuck };
        let b = botguard::Minter::spawn(WEB_UA.to_owned(), session_id.to_owned()).await?;
        // It worked, however long it took.
        std::mem::forget(attempt);
        // One lifetime, two clocks: the minter never outlives this process, so its expiry stays an
        // `Instant`, while the session token is written to disk and needs wall-clock.
        let good_for = Duration::from_secs(b.lifetime_secs).saturating_sub(EXPIRY_MARGIN);

        self.store_session_token(session_id, b.session_token, good_for).await;

        Ok(Minter {
            session_id: session_id.to_owned(),
            expires_at: Instant::now() + good_for,
            inner: b.minter,
            last_used: Instant::now(),
        })
    }

    /// Cache a session token good for `good_for`, in memory and on disk.
    ///
    /// Locks `session_token` and nothing else: every caller already holds the `minter` lock, so
    /// the one lock order in this file is minter → session_token.
    async fn store_session_token(&self, session_id: &str, token: String, good_for: Duration) {
        self.stuck.store(false, Ordering::SeqCst); // a token was just minted: BotGuard answers
        let token = SessionToken {
            session_id: session_id.to_owned(),
            token,
            expires_at: now_secs() + good_for.as_secs() as i64,
        };
        if let Ok(json) = serde_json::to_string(&token) {
            self.db.set_setting(SESSION_TOKEN_KEY, &json);
        }
        *self.session_token.lock().await = Some(token);
    }

    /// Warm the minter for `visitor_data` (context/04 §startup). Non-fatal.
    pub async fn prewarm(&self, visitor_data: &str) {
        if self.runtime_bad.load(Ordering::SeqCst) {
            return;
        }
        // The only reason to prewarm is to have the session token ready before the first /player
        // call, and one stored by a previous run is exactly that. The per-video streaming path
        // builds its own minter on demand if it ever needs one, so there is nothing else to warm.
        if self.cached_session_token(visitor_data).await.is_some() {
            tracing::info!("PoToken session token still valid — skipping the BotGuard bootstrap");
            return;
        }
        self.warm(visitor_data).await;
    }

    /// Build a minter, unless there is a good one or somebody is building one right now. One left
    /// from before a bootstrap hung is not good: nothing else would end `stuck`.
    async fn warm(&self, visitor_data: &str) {
        let Ok(mut guard) = self.minter.try_lock() else { return };
        let stuck = self.stuck.load(Ordering::SeqCst);
        if !stuck && guard.as_ref().is_some_and(|m| m.valid_for(visitor_data)) {
            return;
        }
        match timeout(MINT_BUDGET, self.create_minter(visitor_data)).await {
            Ok(Ok(m)) => *guard = Some(m),
            Ok(Err(e)) => tracing::warn!(error = %e, "PoToken prewarm failed"),
            Err(_) => tracing::warn!("PoToken prewarm timed out"),
        }
    }

    /// See [`PoTokenGenerator::stuck`]. One at a time, and only when a track asked for a token.
    fn retry_in_background(self: &Arc<Self>, visitor_data: &str) {
        let (me, visitor_data) = (self.clone(), visitor_data.to_owned());
        crate::rt::spawn(async move { me.warm(&visitor_data).await });
    }

    /// Drop the runtime if it's been idle longer than `idle` — the mint-and-drop memory policy
    /// (Phase-0 decision): keep it warm while the queue mints, drop it when idle. Dropping the
    /// minter ends its thread and frees the V8 isolate.
    // ponytail: called from a periodic task in lib.rs; no self-spawned monitor.
    pub async fn teardown_if_idle(&self, idle: Duration) {
        let mut guard = self.minter.lock().await;
        if guard.as_ref().is_some_and(|m| m.last_used.elapsed() >= idle) {
            *guard = None;
            tracing::debug!("BotGuard runtime torn down (idle)");
        }
    }

    /// Drop the runtime after a failure. A held lock means someone is replacing it already, and
    /// waiting for them would hold a caller that is about to degrade for a whole bootstrap.
    fn teardown(&self) {
        if let Ok(mut guard) = self.minter.try_lock() {
            *guard = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn token(session_id: &str, expires_at: i64) -> SessionToken {
        SessionToken { session_id: session_id.to_owned(), token: "tok".to_owned(), expires_at }
    }

    /// The self-heal sequence: orchestrator.rs invalidates the session token while the minter is
    /// still alive, and something has to be able to put one back (before this, nothing but
    /// `create_minter` ever wrote one, so the session stayed tokenless until the idle teardown).
    /// The mint itself needs V8 and the network, so the end-to-end proof is the `live` test in
    /// botguard.rs; this pins the cache and the `settings` row either side of it.
    #[tokio::test]
    async fn a_session_token_can_be_stored_again_after_invalidation() {
        let db = Arc::new(Db::open(std::path::Path::new(":memory:")).unwrap());
        let g = PoTokenGenerator::new(db);

        g.store_session_token("vd123", "tok".to_owned(), Duration::from_secs(3600)).await;
        assert_eq!(g.cached_session_token("vd123").await.as_deref(), Some("tok"));
        assert!(g.db.get_setting(SESSION_TOKEN_KEY).is_some());

        g.invalidate_session_token().await;
        assert_eq!(g.cached_session_token("vd123").await, None);
        assert_eq!(g.db.get_setting(SESSION_TOKEN_KEY), None);

        g.store_session_token("vd123", "tok2".to_owned(), Duration::from_secs(3600)).await;
        assert_eq!(g.cached_session_token("vd123").await.as_deref(), Some("tok2"));
    }

    /// #613: a network that takes the connection to BotGuard and never answers. One caller pays for
    /// finding out; after that nobody waits, and a retry gets through to the network even though
    /// the first bootstrap never came back.
    #[tokio::test]
    async fn a_hung_bootstrap_costs_one_wait_and_is_retried_off_the_hot_path() {
        // Every request BotGuard makes goes to this proxy, which accepts and says nothing.
        let proxy = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        std::env::set_var("HTTPS_PROXY", format!("http://{}", proxy.local_addr().unwrap()));
        let (tx, mut asked) = tokio::sync::mpsc::unbounded_channel();
        std::thread::spawn(move || {
            let mut open = Vec::new();
            for conn in proxy.incoming() {
                open.push(conn);
                let _ = tx.send(());
            }
        });
        let db = Arc::new(Db::open(std::path::Path::new(":memory:")).unwrap());
        let g = Arc::new(PoTokenGenerator::new(db));

        // Two tracks ask at once, and the first gives up on it.
        let (first, second) = tokio::join!(
            timeout(STUCK_AFTER + Duration::from_secs(1), g.mint_session("vd123")),
            async {
                tokio::time::sleep(Duration::from_millis(100)).await;
                g.mint_session("vd123").await
            }
        );
        assert!(first.is_err(), "the bootstrap hangs");
        assert!(second.is_err(), "whoever queued behind it is let go, not made to wait again");
        assert!(asked.try_recv().is_ok(), "the bootstrap did reach the network");

        let asked_at = Instant::now();
        assert_eq!(g.get_session_po_token("vd123").await, None);
        assert_eq!(g.get_streaming_po_token("vid", "vd123").await, None);
        assert!(asked_at.elapsed() < Duration::from_secs(1), "a track start waited");
        let retry = timeout(Duration::from_secs(20), asked.recv()).await;
        assert!(retry.is_ok(), "the hung bootstrap still holds the thread");

        g.store_session_token("vd123", "tok".to_owned(), Duration::from_secs(3600)).await;
        assert!(!g.stuck.load(Ordering::SeqCst), "a minted token ends it");
    }

    #[test]
    fn session_token_valid_for_matching_id_and_future_expiry() {
        assert!(token("vd123", 1_000).valid_for("vd123", 900));
    }

    #[test]
    fn session_token_invalid_for_wrong_id() {
        // Signing in or out changes visitorData, so a token minted for the old one must not be
        // replayed against the new one.
        assert!(!token("vd123", 1_000).valid_for("other", 900));
    }

    #[test]
    fn session_token_invalid_when_expired() {
        assert!(!token("vd123", 1_000).valid_for("vd123", 1_000), "expiry is exclusive");
        assert!(!token("vd123", 1_000).valid_for("vd123", 1_001));
    }

    #[test]
    fn session_token_survives_a_round_trip_through_settings() {
        // What is stored between runs. A shape change here silently turns every launch back into
        // a full BotGuard bootstrap (the load is a best-effort `ok()`), so pin it.
        let json = serde_json::to_string(&token("vd123", 4_000)).unwrap();
        let back: SessionToken = serde_json::from_str(&json).unwrap();
        assert!(back.valid_for("vd123", 3_999));
        assert_eq!(back.token, "tok");

        // Anything unreadable must read as "no token" rather than panic the constructor.
        assert!(serde_json::from_str::<SessionToken>("{}").is_err());
        assert!(serde_json::from_str::<SessionToken>("not json").is_err());
    }
}
