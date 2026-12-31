//! Device link: Limusic on a phone as a remote for this desktop, and "Continue here" both ways.
//!
//! A link room lives on the Listen Together server (`crates/sync-server`), keyed by a long secret
//! instead of a room code: holding the secret is membership. The room's host is the device that is
//! playing. Starting playback on a device that isn't the player is a takeover (a `change_track`
//! with `playing`), and the old player pauses when it hears `host_changed`. Remote controls from
//! the phone arrive as `remote` messages and go through the same code paths as the OS media keys.
//!
//! It has its own socket, independent of [`crate::listentogether::LtSession`], and none at all
//! until the user links a device: no `device_link` settings row means no connection. Like the
//! Listen Together session it holds no reference to `AppState`; what it needs done to the player
//! goes out as a [`LinkCommand`] that a bridge task in `lib.rs` applies.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::host::App;
use base64::Engine as _;
use futures_util::{SinkExt, StreamExt};
use listen_protocol::{
    ClientMessage, LinkStatus, Playback, PlaybackKind, RemoteAction, RoomState, ServerMessage,
    Track, User,
};
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;

use crate::db::Db;
use crate::listentogether::{backoff_delay, connect_ws, shareable, stored_url, DEFAULT_SERVER};

mod sync;

/// What the player has to do for the link. Drained by the bridge task in `lib.rs`.
#[derive(Debug, Clone)]
pub enum LinkCommand {
    /// A control from another device. Only forwarded while we are the player.
    Remote(RemoteAction),
    /// Another device became the player: pause if we are playing.
    HostLost,
    /// We (re)joined the room: if we are playing, say so, or the room keeps what it last heard.
    Republish,
    /// Another device asks this one to play what the player plays (Continue here, from there).
    TakeOver,
    /// The link's state changed: whether this desktop shows another device's playback may have.
    Changed,
}

/// Paused longer than this, the device that played last stops being the one this desktop shows
/// and controls (the phone's rule too).
const STALE_PAUSE_MS: i64 = 10 * 60 * 1000;
/// A phone on mobile data drops for a moment now and then, and so can this socket: for this long
/// the player bar keeps showing the device it controls instead of flipping to ours and back.
const RECONNECT_GRACE: Duration = Duration::from_secs(10);

/// What another linked device plays, for this desktop to show and control (Spotify Connect style).
pub struct RemoteView {
    pub track: Track,
    pub playing: bool,
    /// Live, extrapolated from its last report.
    pub position_ms: i64,
    /// Its queue, once it has sent one.
    pub status: Option<LinkStatus>,
    /// The room's upcoming tracks, until it has.
    pub upcoming: Vec<Track>,
}

/// What [`LinkSession::publish`] did with a message. See [`send_rule`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Publish {
    Sent,
    /// A resume on a device that isn't the player: the caller sends a `change_track` built from
    /// what it plays instead.
    Takeover,
    Dropped,
}

/// The send rule. Only the player tells the room what is happening; a device that isn't playing
/// may only take over, by starting a track or resuming. This is why a desktop that restores its
/// last queue paused at startup never steals the room from a phone that is playing.
pub fn send_rule(is_player: bool, p: &Playback) -> Publish {
    if is_player {
        return Publish::Sent;
    }
    match p.kind {
        PlaybackKind::ChangeTrack if p.playing => Publish::Sent,
        PlaybackKind::Play => Publish::Takeover,
        _ => Publish::Dropped,
    }
}

/// The settings row. Never logged, never in `UI_SETTINGS`, never in the diagnostics report.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct LinkConfig {
    secret: String,
    /// The Listen Together server when the link was made; empty = [`DEFAULT_SERVER`].
    server: String,
    device_id: String,
}

const SETTING: &str = "device_link";
/// When this desktop last saw each other device online: `{device id: unix ms}`.
const SEEN: &str = "device_link_seen";

/// How long the server gets to answer `join_link` or `pair_start`. An older server ignores both.
const REPLY_TIMEOUT: Duration = Duration::from_secs(5);
/// No code this long after "Link a phone" means the server can't be reached from here: the
/// pairing screen says so instead of pulsing forever while the socket retries (#732).
const PAIR_DEADLINE: Duration = Duration::from_secs(20);
/// Two missed pongs plus slack, as in Listen Together.
const SILENCE_LIMIT: Duration = Duration::from_secs(60);

#[derive(Default)]
struct Inner {
    config: Option<LinkConfig>,
    connecting: bool,
    /// `link_joined` arrived on the current socket.
    joined: bool,
    /// Why the last pairing attempt stopped, as the UI's status: `unsupported` (a server of the
    /// user's own never answered, so it predates linking) or `unreachable`. Cleared when the user
    /// tries again or the server answers.
    failed: Option<&'static str>,
    error: Option<String>,
    /// "Link a phone" was pressed and no code has come back yet.
    want_pair: bool,
    /// When it was last pressed. Shared, so a watcher left over from a cancelled attempt times
    /// the new one from its own press, not from the old one.
    pair_pressed: Option<std::time::Instant>,
    /// This pairing attempt made the link, so cancelling it undoes the link too.
    pair_made_link: bool,
    /// When `pair_start` went out on the joined socket: the server's answer is timed from here.
    pair_sent: Option<std::time::Instant>,
    /// The live pairing code and when it expires (unix ms, this machine's clock).
    pair: Option<(String, i64)>,
    /// The room as the server last described it.
    room: RoomState,
    /// The player's queue, when another device plays.
    status: Option<LinkStatus>,
    /// The last `link_status` we sent as the player, so an unchanged queue isn't sent again.
    sent_status: Option<String>,
    /// The player bar shows another device's playback right now (`AppState` decides).
    showing_remote: bool,
    /// When this socket dropped from a joined room, and when the player went offline (unix ms):
    /// within [`RECONNECT_GRACE`] of either, the room as last heard still counts.
    lost_at: Option<i64>,
    host_lost_at: Option<i64>,
    outbound: Option<mpsc::UnboundedSender<ClientMessage>>,
    /// "Enter a code" is trading a code for a link ([`LinkSession::join_with_code`]).
    claiming: bool,
    /// Why the last code entered here did not link: `code_invalid`, `unreachable`, `unsupported`
    /// or `same_link`, as the UI's status. Cleared on the next try.
    claim_failed: Option<&'static str>,
    /// When this desktop last saw each other device online (unix ms), kept in [`SEEN`]: the
    /// server only says whether a device is online now.
    seen: HashMap<String, i64>,
}

impl Inner {
    fn me(&self) -> &str {
        self.config.as_ref().map(|c| c.device_id.as_str()).unwrap_or("")
    }
    fn is_player(&self) -> bool {
        !self.room.host_id.is_empty() && self.room.host_id == self.me()
    }
    fn send(&self, m: ClientMessage) {
        if let Some(tx) = &self.outbound {
            let _ = tx.send(m);
        }
    }
    /// The room as the server describes it. It brings the position up to now before it sends, by its
    /// own clock: stamped with that, a computer whose clock differs shows another place in the song.
    fn set_room(&mut self, mut state: RoomState) {
        state.queue.retain(shareable);
        state.last_update_ms = now_ms();
        self.room = state;
    }
    fn others(&self) -> usize {
        self.room.users.iter().filter(|u| u.user_id != self.me()).count()
    }
    /// Every other device online right now was seen now.
    fn saw_online(&mut self) {
        let now = now_ms();
        let me = self.me().to_string();
        for u in self.room.users.iter().filter(|u| u.is_connected && u.user_id != me) {
            self.seen.insert(u.user_id.clone(), now);
        }
    }
    fn saw(&mut self, id: &str) {
        if id != self.me() {
            self.seen.insert(id.to_string(), now_ms());
        }
    }
}

pub struct LinkSession {
    app: App,
    db: Arc<Db>,
    inner: Mutex<Inner>,
    cmd_tx: mpsc::UnboundedSender<LinkCommand>,
    /// Bumped to cancel the running connection loop.
    gen: AtomicU64,
    /// Bumped by each code entered and by every teardown: a claim that answers after either
    /// changes nothing.
    claim_gen: AtomicU64,
    name: String,
    /// History, searches and the look shared with the other devices (`sync.rs`). Locked after
    /// `inner` when both are needed, never before.
    sync: Mutex<sync::SyncState>,
}

impl LinkSession {
    pub fn new(app: App, db: Arc<Db>) -> (Arc<Self>, mpsc::UnboundedReceiver<LinkCommand>) {
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        let config = db
            .get_setting(SETTING)
            .and_then(|s| serde_json::from_str::<LinkConfig>(&s).ok())
            .map(|c| LinkConfig { server: stored_url(c.server), ..c });
        let name = gethostname::gethostname().to_string_lossy().trim().to_string();
        let seen =
            db.get_setting(SEEN).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        let s = Arc::new(LinkSession {
            app,
            db,
            inner: Mutex::new(Inner { config, seen, ..Inner::default() }),
            cmd_tx,
            gen: AtomicU64::new(0),
            claim_gen: AtomicU64::new(0),
            name: if name.is_empty() { "Limusic desktop".into() } else { name },
            sync: Mutex::default(),
        });
        if s.linked() {
            s.connect();
        }
        (s, cmd_rx)
    }

    /// A session in its room as the player, with what it sends instead of a socket.
    #[cfg(test)]
    pub(crate) fn joined_as_player(
        app: App,
        db: Arc<Db>,
    ) -> (Arc<Self>, mpsc::UnboundedReceiver<ClientMessage>) {
        let (s, _) = Self::new(app, db);
        let (tx, sent) = mpsc::unbounded_channel();
        {
            let mut inner = s.lock();
            inner.config = Some(LinkConfig {
                secret: String::new(),
                server: String::new(),
                device_id: "me".into(),
            });
            inner.room.host_id = "me".into();
            inner.joined = true;
            inner.outbound = Some(tx);
        }
        (s, sent)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Whether this desktop is linked at all. Cheap: checked on every track change.
    pub fn linked(&self) -> bool {
        self.lock().config.is_some()
    }

    /// Send a playback change through the [`send_rule`]. Never blocks.
    pub fn publish(&self, mut p: Playback) -> Publish {
        let decision = {
            let mut inner = self.lock();
            if !inner.joined {
                return Publish::Dropped;
            }
            let decision = send_rule(inner.is_player(), &p);
            if decision == Publish::Sent {
                keep_linkable(&mut p);
                inner.send(ClientMessage::Playback(p.clone()));
                // Our own mirror too: the device list's Playing badge reads it, and a takeover is
                // ours from now on rather than once the server's `host_changed` comes back.
                if p.kind == PlaybackKind::ChangeTrack && p.playing {
                    inner.room.host_id = inner.me().to_string();
                }
                apply_playback(&mut inner.room, &p, now_ms());
            }
            decision
        };
        if decision == Publish::Sent && p.kind != PlaybackKind::SetVolume {
            self.emit_state();
        }
        decision
    }

    /// Our song is heard at `position_ms`. Says so as a seek when the other devices, going by what
    /// was published last, are more than a second off, and sends nothing otherwise.
    pub fn publish_heard(&self, position_ms: i64) {
        let shown = self.lock().room.live_position_ms(now_ms());
        if (shown - position_ms).abs() > 1000 {
            self.publish(Playback::at(PlaybackKind::Seek, position_ms));
        }
    }

    /// Our queue for the other devices, while we are the player. Local files keep their place in
    /// it with their name only, as the playing track does (`keep_linkable`). Never blocks.
    pub fn publish_status(&self, mut status: LinkStatus) {
        let mut inner = self.lock();
        if !inner.joined || !inner.is_player() {
            return;
        }
        for item in &mut status.items {
            if !shareable(&item.track) {
                item.track.id.clear();
                item.track.thumbnail = None;
            }
        }
        let Ok(value) = serde_json::to_value(&status) else { return };
        let json = value.to_string();
        if inner.sent_status.as_deref() == Some(json.as_str()) {
            return;
        }
        inner.sent_status = Some(json);
        inner.send(ClientMessage::LinkStatus { status: value });
    }

    /// Another device's playback, while it is the player, online, and playing or paused less than
    /// [`STALE_PAUSE_MS`] ago.
    pub fn remote_view(&self) -> Option<RemoteView> {
        let inner = self.lock();
        let now = now_ms();
        let recent =
            |at: Option<i64>| at.is_some_and(|t| now - t < RECONNECT_GRACE.as_millis() as i64);
        if (!inner.joined && !recent(inner.lost_at)) || inner.is_player() {
            return None;
        }
        let host = inner.room.users.iter().find(|u| u.user_id == inner.room.host_id)?;
        if !host.is_connected && !recent(inner.host_lost_at) {
            return None;
        }
        let track = inner.room.current_track.clone()?;
        if !inner.room.is_playing && now - inner.room.last_update_ms > STALE_PAUSE_MS {
            return None;
        }
        Some(RemoteView {
            track,
            playing: inner.room.is_playing,
            position_ms: inner.room.live_position_ms(now),
            status: inner.status.clone(),
            upcoming: inner.room.queue.clone(),
        })
    }

    /// A control for the device that plays, or for `to`.
    pub fn remote(&self, action: RemoteAction, to: Option<String>) {
        if let Ok(action) = serde_json::to_value(&action) {
            self.lock().send(ClientMessage::Remote { action, to });
        }
    }

    /// The room's player, when it is another device.
    pub fn player_id(&self) -> Option<String> {
        let inner = self.lock();
        (!inner.room.host_id.is_empty() && !inner.is_player()).then(|| inner.room.host_id.clone())
    }

    /// `AppState` says whether the player bar shows another device; the device picker reads it.
    pub fn set_showing_remote(&self, on: bool) {
        let changed = {
            let mut inner = self.lock();
            std::mem::replace(&mut inner.showing_remote, on) != on
        };
        if changed {
            let _ = self.app.emit("link-state", self.snapshot());
        }
    }

    /// The room's track, upcoming queue, live position and repeat ("off", "all", "one", or nothing
    /// known), when another device holds them and they can be played here.
    pub fn handoff(&self) -> Option<(Track, Vec<Track>, i64, Option<String>)> {
        let inner = self.lock();
        let track = inner.room.current_track.clone().filter(shareable)?;
        if inner.is_player() {
            return None;
        }
        let queue = inner.room.queue.iter().filter(|t| shareable(t)).cloned().collect();
        let repeat = inner.status.as_ref().map(|s| s.repeat.clone());
        Some((track, queue, inner.room.live_position_ms(now_ms()), repeat))
    }

    /// "Link a phone": make the link if there is none, join the room and ask for a code.
    pub fn start_pairing(self: &Arc<Self>) {
        let start = {
            let mut inner = self.lock();
            if inner.config.is_none() {
                let mut secret = [0u8; 32];
                rand::Rng::fill(&mut rand::thread_rng(), &mut secret);
                let config = LinkConfig {
                    secret: base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(secret),
                    // The old ts.net default is still saved on some installs: it means the default.
                    server: stored_url(self.db.get_setting("lt_server_url").unwrap_or_default()),
                    device_id: new_device_id(),
                };
                self.db.set_setting(SETTING, &serde_json::to_string(&config).unwrap_or_default());
                inner.config = Some(config);
                inner.pair_made_link = true;
            }
            inner.want_pair = true;
            inner.pair_pressed = Some(std::time::Instant::now());
            inner.pair = None;
            inner.error = None;
            if inner.joined {
                inner.send(ClientMessage::PairStart);
                inner.pair_sent = Some(std::time::Instant::now());
            }
            // Not in the room: connect now instead of waiting out a backoff (up to 32s, past the
            // deadline below). A previous failed attempt starts again from scratch the same way.
            inner.failed = None;
            !inner.joined
        };
        if start {
            self.connect();
        }
        self.emit_state();
        // Timed from when `pair_start` reaches a joined socket, not from the press: a connect or a
        // reconnect backoff can take longer than the timeout on a server that supports linking. A
        // server that ignores `join_link` altogether is the run loop's to catch. No code at all by
        // the deadline ends the attempt but not the socket, which keeps retrying for an existing
        // link.
        let me = self.clone();
        crate::rt::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(1)).await;
                let silent = {
                    let mut inner = me.lock();
                    if !inner.want_pair || inner.pair.is_some() || inner.failed.is_some() {
                        return;
                    }
                    if inner.pair_pressed.is_some_and(|t| t.elapsed() > PAIR_DEADLINE) {
                        inner.want_pair = false;
                        inner.failed = Some("unreachable");
                        drop(inner);
                        me.emit_state();
                        return;
                    }
                    inner.joined && inner.pair_sent.is_some_and(|t| t.elapsed() > REPLY_TIMEOUT)
                };
                if silent {
                    me.give_up_silent();
                    return;
                }
            }
        });
    }

    /// Cancel on the pairing screen. With nothing linked yet that undoes the link itself.
    pub fn cancel_pairing(&self) {
        let nobody = {
            let mut inner = self.lock();
            inner.want_pair = false;
            inner.pair = None;
            // Only a link this attempt made: an existing one can show no devices while the room
            // is still rejoining, and cancelling then must not delete it.
            std::mem::take(&mut inner.pair_made_link) && inner.others() == 0
        };
        if nobody {
            self.forget();
        } else {
            self.emit_state();
        }
    }

    /// Unlink another device. Unlinking the last one leaves the room and deletes the link.
    pub fn unlink(&self, device_id: &str) {
        let nobody = {
            let mut inner = self.lock();
            inner.send(ClientMessage::KickUser { user_id: device_id.to_string() });
            inner.room.users.retain(|u| u.user_id != device_id);
            inner.others() == 0
        };
        self.sync_forget(Some(device_id));
        if nobody {
            self.forget();
        } else {
            self.emit_state();
        }
    }

    /// Leave the room and delete the link.
    pub fn forget(&self) {
        self.drop_link();
        self.emit_state();
    }

    fn drop_link(&self) {
        self.claim_gen.fetch_add(1, Ordering::SeqCst);
        {
            let mut inner = self.lock();
            inner.send(ClientMessage::LeaveRoom);
            *inner = Inner::default();
        }
        self.gen.fetch_add(1, Ordering::SeqCst);
        self.db.delete_setting(SETTING);
        self.db.delete_setting(SEEN);
        self.sync_forget(None);
    }

    /// "Enter a code": join the link another device shows a pairing code for (`CODE`, or
    /// `CODE@host` on a server of its own), so several computers and phones share one link. The
    /// code is traded for the link's secret on a socket of its own, as a phone does. A link this
    /// desktop was in is left first, and its other devices stay on it.
    pub fn join_with_code(self: &Arc<Self>, raw: &str) {
        let invite = crate::listentogether::invite::parse(raw)
            .filter(|i| !i.code.is_empty() && i.code.chars().all(|c| c.is_ascii_alphanumeric()));
        {
            let mut inner = self.lock();
            if inner.claiming {
                return;
            }
            inner.claim_failed = None;
            if invite.is_none() {
                inner.claim_failed = Some("code_invalid");
            }
            inner.claiming = invite.is_some();
        }
        self.emit_state();
        let Some(invite) = invite else { return };
        let attempt = self.claim_gen.fetch_add(1, Ordering::SeqCst) + 1;
        let me = self.clone();
        crate::rt::spawn(async move {
            let server = stored_url(invite.server);
            let got = claim(&server, &invite.code).await;
            // The link was left, or another code entered, while this one was out.
            if me.claim_gen.load(Ordering::SeqCst) != attempt {
                return;
            }
            let secret = match got {
                Ok(secret) if me.lock().config.as_ref().is_some_and(|c| c.secret == secret) => {
                    Err("same_link")
                }
                other => other,
            };
            match secret {
                Ok(secret) => {
                    // No state goes out in between: the page would flash "nothing linked".
                    if me.linked() {
                        me.drop_link();
                    }
                    let config = LinkConfig { secret, server, device_id: new_device_id() };
                    me.db.set_setting(SETTING, &serde_json::to_string(&config).unwrap_or_default());
                    {
                        let mut inner = me.lock();
                        inner.config = Some(config);
                        inner.claiming = false;
                    }
                    me.connect();
                }
                Err(why) => {
                    let mut inner = me.lock();
                    inner.claiming = false;
                    inner.claim_failed = Some(why);
                }
            }
            me.emit_state();
        });
    }

    /// The UI's view (the `link-state` event).
    pub fn snapshot(&self) -> serde_json::Value {
        let inner = self.lock();
        let me = inner.me();
        let status = if inner.config.is_none() {
            "off"
        } else if let Some(failed) = inner.failed {
            failed
        } else if inner.joined {
            "connected"
        } else {
            "connecting"
        };
        let (shares, theirs, prompt) = self.sync_view();
        let devices: Vec<_> = inner
            .room
            .users
            .iter()
            .filter(|u| u.user_id != me)
            .map(|u| {
                serde_json::json!({
                    "id": u.user_id,
                    "name": u.username,
                    "online": u.is_connected,
                    "playing": u.user_id == inner.room.host_id && inner.room.is_playing,
                    "share": shares.get(&u.user_id).copied().flatten(),
                    // Its last hello's history flag; null until it said hello.
                    "theyShare": theirs.get(&u.user_id).copied(),
                    "lastSeen": (!u.is_connected).then(|| inner.seen.get(&u.user_id)).flatten(),
                })
            })
            .collect();
        let prompt = prompt.and_then(|id| inner.room.users.iter().find(|u| u.user_id == id));
        let player = inner.room.users.iter().find(|u| u.user_id == inner.room.host_id);
        serde_json::json!({
            "status": status,
            "error": inner.error,
            "server": inner.config.as_ref().map(|c| c.server.as_str()).unwrap_or(""),
            "selfName": self.name,
            "pairing": inner.pair.as_ref().map(|(code, until)| serde_json::json!({
                "code": code,
                "expiresAt": until,
            })),
            "devices": devices,
            // Another device that is or was last playing, with what it plays. Drives the strip.
            "player": player.filter(|u| u.user_id != me).map(|u| serde_json::json!({
                "id": u.user_id,
                "name": u.username,
                "online": u.is_connected,
            })),
            "track": inner.room.current_track,
            "isPlaying": inner.room.is_playing,
            "remote": inner.showing_remote,
            // A device waiting on "share history and searches with it?".
            "prompt": prompt.map(|u| serde_json::json!({ "id": u.user_id, "name": u.username })),
            "matchTheme": self.match_theme(),
            // "Enter a code": under way, or why the last one did not link.
            "claiming": inner.claiming,
            "claimFailed": inner.claim_failed,
        })
    }

    /// Look again once a grace period is over: nothing else changes when nothing comes back.
    fn recheck_after_grace(&self) {
        let tx = self.cmd_tx.clone();
        crate::rt::spawn(async move {
            tokio::time::sleep(RECONNECT_GRACE + Duration::from_millis(100)).await;
            let _ = tx.send(LinkCommand::Changed);
        });
    }

    fn keep_seen(&self, inner: &Inner) {
        self.db.set_setting(SEEN, &serde_json::to_string(&inner.seen).unwrap_or_default());
    }

    fn emit_state(&self) {
        let _ = self.app.emit("link-state", self.snapshot());
        let _ = self.cmd_tx.send(LinkCommand::Changed);
    }

    /// The server opened a socket and never answered: stop until the user tries again. A server
    /// of the user's own may predate linking, but the default one doesn't, so there something on
    /// the network swallowed the reply (a VPN, a proxy or a filter; the Discord report on 1.4.0).
    fn give_up_silent(&self) {
        {
            let mut inner = self.lock();
            let custom = inner.config.as_ref().is_some_and(|c| !c.server.is_empty());
            inner.failed = Some(if custom { "unsupported" } else { "unreachable" });
            inner.want_pair = false;
            inner.connecting = false;
            inner.joined = false;
            inner.outbound = None;
        }
        self.gen.fetch_add(1, Ordering::SeqCst);
        self.emit_state();
    }

    // --- connection ----------------------------------------------------------------------------

    fn connect(self: &Arc<Self>) {
        let gen = self.gen.fetch_add(1, Ordering::SeqCst) + 1;
        self.lock().connecting = true;
        let me = self.clone();
        crate::rt::spawn(async move { me.run(gen).await });
    }

    async fn run(self: Arc<Self>, gen: u64) {
        let mut attempt: u32 = 0;
        loop {
            let live = || self.gen.load(Ordering::SeqCst) == gen;
            let Some(config) = self.lock().config.clone() else { return };
            let url = if config.server.is_empty() { DEFAULT_SERVER } else { &config.server };
            {
                let mut inner = self.lock();
                inner.connecting = true;
                inner.joined = false;
            }
            self.emit_state();

            match connect_ws(url).await {
                Ok(ws) => {
                    if !live() {
                        return;
                    }
                    let (mut sink, mut read) = ws.split();
                    let (otx, mut orx) = mpsc::unbounded_channel::<ClientMessage>();
                    let _ = otx.send(ClientMessage::JoinLink {
                        secret: config.secret.clone(),
                        device_id: config.device_id.clone(),
                        name: self.name.clone(),
                    });
                    self.lock().outbound = Some(otx.clone());
                    let writer = tokio::spawn(async move {
                        while let Some(m) = orx.recv().await {
                            if sink.send(Message::Text(m.to_json())).await.is_err() {
                                break;
                            }
                        }
                    });
                    let ping = {
                        let tx = otx.clone();
                        tokio::spawn(async move {
                            loop {
                                tokio::time::sleep(Duration::from_secs(25)).await;
                                if tx.send(ClientMessage::Ping).is_err() {
                                    break;
                                }
                            }
                        })
                    };
                    let opened = std::time::Instant::now();
                    let mut last_heard = opened;
                    let mut silent = false;
                    loop {
                        let next = tokio::select! {
                            biased;
                            next = read.next() => next,
                            _ = tokio::time::sleep(Duration::from_millis(500)) => {
                                if !live() || last_heard.elapsed() > SILENCE_LIMIT {
                                    break;
                                }
                                if !self.lock().joined && opened.elapsed() > REPLY_TIMEOUT {
                                    silent = true;
                                    break;
                                }
                                continue;
                            }
                        };
                        if !live() {
                            break;
                        }
                        let Some(next) = next else { break };
                        last_heard = std::time::Instant::now();
                        match next {
                            Ok(Message::Text(t)) => match serde_json::from_str::<ServerMessage>(&t)
                            {
                                Ok(sm) => {
                                    if self.handle(sm) {
                                        break;
                                    }
                                }
                                Err(e) => {
                                    tracing::debug!(error = %e, "device link: bad server message")
                                }
                            },
                            Ok(Message::Close(_)) | Err(_) => break,
                            _ => {}
                        }
                    }
                    ping.abort();
                    if live() {
                        let mut inner = self.lock();
                        if inner.joined {
                            inner.lost_at = Some(now_ms());
                            inner.saw_online();
                            self.keep_seen(&inner);
                            self.recheck_after_grace();
                        }
                        inner.outbound = None;
                        inner.joined = false;
                    }
                    // Let a queued LeaveRoom go out (see LtSession::run).
                    drop(otx);
                    let mut writer = writer;
                    if tokio::time::timeout(Duration::from_secs(2), &mut writer).await.is_err() {
                        writer.abort();
                    }
                    if silent && live() {
                        tracing::warn!("device link: the server doesn't answer join_link");
                        self.give_up_silent();
                        return;
                    }
                    if live() {
                        attempt = 0;
                    }
                }
                Err(e) => tracing::warn!(error = %e, "device link: connect failed"),
            }
            if !live() {
                return;
            }
            // The link is the user's devices, so it keeps trying for as long as it exists.
            attempt = attempt.saturating_add(1);
            self.emit_state();
            tokio::time::sleep(backoff_delay(attempt)).await;
        }
    }

    /// One server message. Returns true when the connection should stop for good.
    pub(crate) fn handle(&self, sm: ServerMessage) -> bool {
        let mut stop = false;
        let mut alone = false;
        // Sync goes out once the lock is let go: a peer that came online, or a `sync_*` action.
        let mut hello: Option<String> = None;
        let mut sync: Option<(String, serde_json::Value)> = None;
        // `seen` changed and goes to the database.
        let mut seen = false;
        {
            let mut inner = self.lock();
            match sm {
                ServerMessage::LinkJoined { state, status } => {
                    // Another device took over while our socket was down: it stays the player.
                    let other_player = !state.host_id.is_empty() && state.host_id != inner.me();
                    inner.set_room(state);
                    inner.lost_at = None;
                    inner.host_lost_at = None;
                    inner.status = status.and_then(|s| serde_json::from_value(s).ok());
                    // A restarted server has none of ours: the republish below sends it again.
                    inner.sent_status = None;
                    inner.joined = true;
                    inner.connecting = false;
                    inner.failed = None;
                    inner.saw_online();
                    seen = true;
                    self.sync_rejoined();
                    if inner.want_pair {
                        inner.send(ClientMessage::PairStart);
                        inner.pair_sent = Some(std::time::Instant::now());
                    }
                    let _ = self.cmd_tx.send(if other_player {
                        LinkCommand::HostLost
                    } else {
                        LinkCommand::Republish
                    });
                }
                ServerMessage::PairCode { code, expires_in_s } => {
                    // Late, but here: the deadline may have passed a moment ago.
                    inner.failed = None;
                    inner.want_pair = false;
                    inner.pair = Some((code, now_ms() + i64::from(expires_in_s) * 1000));
                }
                ServerMessage::UserJoined { user } => {
                    // The phone took the code: the pairing screen gives way to the device list.
                    inner.pair = None;
                    inner.want_pair = false;
                    inner.pair_made_link = false;
                    inner.room.users.retain(|u| u.user_id != user.user_id);
                    if user.user_id != inner.me() {
                        hello = Some(user.user_id.clone());
                    }
                    inner.saw(&user.user_id);
                    seen = true;
                    inner.room.users.push(user);
                }
                ServerMessage::UserLeft { user_id } => {
                    inner.room.users.retain(|u| u.user_id != user_id);
                    seen = inner.seen.remove(&user_id).is_some();
                    if inner.room.host_id == user_id {
                        inner.room.host_id.clear();
                        inner.room.is_playing = false;
                    }
                    // The last other device unlinked itself: same as unlinking it from here.
                    alone = inner.others() == 0 && inner.pair.is_none() && !inner.want_pair;
                }
                ServerMessage::UserDisconnected { user_id } => {
                    if user_id == inner.room.host_id {
                        inner.host_lost_at = Some(now_ms());
                        self.recheck_after_grace();
                    }
                    inner.saw(&user_id);
                    seen = true;
                    set_online(&mut inner.room.users, &user_id, false)
                }
                ServerMessage::UserReconnected { user_id } => {
                    if user_id == inner.room.host_id {
                        inner.host_lost_at = None;
                    }
                    set_online(&mut inner.room.users, &user_id, true);
                    inner.saw(&user_id);
                    seen = true;
                    if user_id != inner.me() {
                        hello = Some(user_id);
                    }
                }
                ServerMessage::HostChanged { host_id } => {
                    for u in &mut inner.room.users {
                        u.is_host = u.user_id == host_id;
                    }
                    inner.room.host_id = host_id;
                    // The new player's queue follows; ours goes out again if we play again.
                    inner.status = None;
                    inner.sent_status = None;
                    if !inner.is_player() {
                        let _ = self.cmd_tx.send(LinkCommand::HostLost);
                    }
                }
                ServerMessage::SyncPlayback(mut p) => {
                    if let Some(q) = &mut p.queue {
                        q.retain(shareable);
                    }
                    apply_playback(&mut inner.room, &p, now_ms());
                }
                ServerMessage::SyncState { state } => inner.set_room(state),
                ServerMessage::LinkStatus { status } => {
                    inner.status = serde_json::from_value(status).ok();
                }
                // Before the player check: history and the rest move whoever plays.
                ServerMessage::Remote { from, action }
                    if action
                        .get("kind")
                        .and_then(|k| k.as_str())
                        .is_some_and(|k| k.starts_with("sync_")) =>
                {
                    sync = Some((from, action));
                }
                ServerMessage::Remote { action, .. } => {
                    match serde_json::from_value::<RemoteAction>(action) {
                        // Only a device that isn't playing can take over; everything else is for
                        // the player.
                        Ok(RemoteAction::TakeOver) if !inner.is_player() => {
                            let _ = self.cmd_tx.send(LinkCommand::TakeOver);
                        }
                        Ok(RemoteAction::TakeOver) => {}
                        Ok(action) if inner.is_player() => {
                            let _ = self.cmd_tx.send(LinkCommand::Remote(action));
                        }
                        Ok(_) => {}
                        // A newer device's action: nothing to do with it here.
                        Err(e) => tracing::debug!(error = %e, "device link: unknown remote action"),
                    }
                }
                ServerMessage::Kicked { .. } => {
                    // Unlinked from another device.
                    self.claim_gen.fetch_add(1, Ordering::SeqCst);
                    *inner = Inner::default();
                    self.db.delete_setting(SETTING);
                    self.db.delete_setting(SEEN);
                    seen = false;
                    self.sync_forget(None);
                    self.gen.fetch_add(1, Ordering::SeqCst);
                    stop = true;
                }
                ServerMessage::Error { code, message } => {
                    tracing::warn!(%code, "device link: server error");
                    if matches!(code.as_str(), "bad_secret" | "room_full" | "server_full") {
                        inner.error = Some(message);
                        inner.joined = false;
                        self.gen.fetch_add(1, Ordering::SeqCst);
                        stop = true;
                    }
                }
                ServerMessage::Pong { .. } => return false,
                // Listen Together only, or a reply to a claim this desktop never makes.
                ServerMessage::RoomCreated { .. }
                | ServerMessage::JoinRequest { .. }
                | ServerMessage::JoinApproved { .. }
                | ServerMessage::JoinRejected { .. }
                | ServerMessage::Reconnected { .. }
                | ServerMessage::SuggestionReceived { .. }
                | ServerMessage::SuggestionApproved { .. }
                | ServerMessage::SuggestionRejected { .. }
                | ServerMessage::GuestControl { .. }
                | ServerMessage::UserFace { .. }
                | ServerMessage::Paired { .. } => return false,
            }
            if seen {
                self.keep_seen(&inner);
            }
        }
        if alone {
            self.forget();
            return true;
        }
        if let Some(id) = hello {
            self.sync_hello(&id, true);
        }
        if let Some((from, action)) = sync {
            self.on_sync(&from, &action);
        }
        self.emit_state();
        stop
    }
}

/// Trade a pairing code for its link's secret, on a socket that joins nothing (the server allows
/// a claim only from one that is in no room).
async fn claim(server: &str, code: &str) -> Result<String, &'static str> {
    let url = if server.is_empty() { DEFAULT_SERVER } else { server };
    // A server of the user's own that never answers may predate linking; the default does not.
    let silent = if server.is_empty() { "unreachable" } else { "unsupported" };
    let ws = match tokio::time::timeout(PAIR_DEADLINE, connect_ws(url)).await {
        Ok(Ok(ws)) => ws,
        _ => return Err("unreachable"),
    };
    let (mut sink, mut read) = ws.split();
    let line = ClientMessage::PairClaim { code: code.to_string() }.to_json();
    if sink.send(Message::Text(line.into())).await.is_err() {
        return Err("unreachable");
    }
    let reply = tokio::time::timeout(REPLY_TIMEOUT, async {
        while let Some(Ok(m)) = read.next().await {
            let Message::Text(t) = m else { continue };
            match serde_json::from_str::<ServerMessage>(&t) {
                Ok(ServerMessage::Paired { secret }) => return Ok(secret),
                Ok(ServerMessage::Error { code, .. }) if code == "pair_code_invalid" => {
                    return Err("code_invalid")
                }
                Ok(ServerMessage::Error { .. }) => return Err(silent),
                _ => {}
            }
        }
        Err("unreachable")
    })
    .await
    .unwrap_or(Err(silent));
    let _ = sink.close().await;
    reply
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn set_online(users: &mut [User], id: &str, online: bool) {
    if let Some(u) = users.iter_mut().find(|u| u.user_id == id) {
        u.is_connected = online;
    }
}

/// Fold one playback change into the room as the server does (`crates/sync-server`), so the strip
/// and Continue here see what the player last said.
fn apply_playback(room: &mut RoomState, p: &Playback, now_ms: i64) {
    match p.kind {
        PlaybackKind::Play => {
            room.is_playing = true;
            room.position_ms = p.position_ms;
            room.last_update_ms = now_ms;
        }
        PlaybackKind::Pause => {
            room.is_playing = false;
            room.position_ms = p.position_ms;
            room.last_update_ms = now_ms;
        }
        PlaybackKind::Seek => {
            room.position_ms = p.position_ms;
            room.last_update_ms = now_ms;
        }
        PlaybackKind::ChangeTrack => {
            room.current_track = p.track.clone();
            room.position_ms = p.position_ms;
            room.is_playing = p.playing;
            room.last_update_ms = now_ms;
            if let Some(q) = &p.queue {
                room.queue = q.clone();
            }
        }
        PlaybackKind::SyncQueue => {
            if let Some(q) = &p.queue {
                room.queue = q.clone();
            }
        }
        PlaybackKind::SetVolume => room.volume = p.volume,
    }
}

/// Our own devices may see that a local file is playing, but never its path: the track keeps its
/// title and artist and loses its id and artwork (a local path too). The phone shows it as "a
/// local file" with the controls only. Local tracks leave the queue, nobody else can play them.
fn keep_linkable(p: &mut Playback) {
    if let Some(t) = p.track.as_mut().filter(|t| !shareable(t)) {
        t.id.clear();
        t.thumbnail = None;
    }
    if let Some(q) = &mut p.queue {
        q.retain(shareable);
    }
}

/// A random version-4 UUID, made once per link.
fn new_device_id() -> String {
    let mut b: [u8; 16] = rand::random();
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &h[0..8], &h[8..12], &h[12..16], &h[16..20], &h[20..])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(id: &str) -> Track {
        Track {
            id: id.into(),
            title: "t".into(),
            artist: "a".into(),
            thumbnail: Some("/home/me/cover.jpg".into()),
            duration_ms: 0,
            queued_by: None,
        }
    }

    #[test]
    fn seen_keeps_the_other_devices_online_now() {
        let user = |id: &str, on: bool| User {
            user_id: id.into(),
            username: id.into(),
            is_host: false,
            is_connected: on,
            face: Default::default(),
        };
        let mut inner = Inner {
            config: Some(LinkConfig {
                secret: String::new(),
                server: String::new(),
                device_id: "me".into(),
            }),
            ..Inner::default()
        };
        inner.room.users = vec![user("me", true), user("phone", true), user("pc", false)];
        inner.seen.insert("pc".into(), 5);
        inner.saw_online();
        assert!(inner.seen["phone"] > 5);
        assert_eq!(inner.seen["pc"], 5, "an offline device keeps when it went");
        assert!(!inner.seen.contains_key("me"));
        inner.saw("me");
        assert!(!inner.seen.contains_key("me"));
    }

    #[test]
    fn the_send_rule() {
        let change = |playing| {
            let mut p = Playback::new(PlaybackKind::ChangeTrack);
            p.playing = playing;
            p
        };
        let play = Playback::new(PlaybackKind::Play);
        let pause = Playback::new(PlaybackKind::Pause);
        let seek = Playback::new(PlaybackKind::Seek);
        let queue = Playback::new(PlaybackKind::SyncQueue);
        let volume = Playback::new(PlaybackKind::SetVolume);

        for p in [&change(true), &change(false), &play, &pause, &seek, &queue, &volume] {
            assert_eq!(send_rule(true, p), Publish::Sent, "{:?}", p.kind);
        }
        assert_eq!(send_rule(false, &change(true)), Publish::Sent);
        assert_eq!(send_rule(false, &play), Publish::Takeover);
        for p in [&change(false), &pause, &seek, &queue, &volume] {
            assert_eq!(send_rule(false, p), Publish::Dropped, "{:?}", p.kind);
        }
    }

    #[test]
    fn local_files_cross_without_their_path() {
        let mut p = Playback::new(PlaybackKind::ChangeTrack);
        p.track = Some(track("LOCAL:/home/me/a.mp3"));
        p.queue = Some(vec![track("dQw4w9WgXcQ"), track("LOCAL:/home/me/b.mp3")]);
        keep_linkable(&mut p);
        let t = p.track.unwrap();
        assert_eq!((t.id.as_str(), t.title.as_str(), t.thumbnail), ("", "t", None));
        assert_eq!(p.queue.unwrap().len(), 1);

        let mut p = Playback::new(PlaybackKind::ChangeTrack);
        p.track = Some(track("dQw4w9WgXcQ"));
        keep_linkable(&mut p);
        assert_eq!(p.track.unwrap().thumbnail.as_deref(), Some("/home/me/cover.jpg"));
    }

    #[test]
    fn the_mirror_follows_the_player() {
        let mut room = RoomState::default();
        let mut p = Playback::at(PlaybackKind::ChangeTrack, 1000);
        p.track = Some(track("dQw4w9WgXcQ"));
        p.queue = Some(vec![track("a-B_c123456")]);
        p.playing = true;
        apply_playback(&mut room, &p, 10_000);
        assert!(room.is_playing);
        assert_eq!(room.live_position_ms(12_000), 3000);
        assert_eq!(room.queue.len(), 1);

        apply_playback(&mut room, &Playback::at(PlaybackKind::Pause, 2500), 11_500);
        assert!(!room.is_playing);
        assert_eq!(room.live_position_ms(20_000), 2500);

        let mut v = Playback::new(PlaybackKind::SetVolume);
        v.volume = 0.4;
        apply_playback(&mut room, &v, 0);
        assert_eq!(room.volume, 0.4);
    }

    /// The server's clock and ours differ by whatever the two computers' do.
    #[test]
    fn a_room_joined_late_reads_its_own_position_whatever_the_clocks_say() {
        for off in [-30_000, 0, 30_000] {
            let mut inner = Inner::default();
            inner.set_room(RoomState {
                is_playing: true,
                position_ms: 60_000,
                last_update_ms: now_ms() + off,
                ..RoomState::default()
            });
            let at = inner.room.live_position_ms(now_ms());
            assert!((60_000..61_000).contains(&at), "{at} with the clocks {off} ms apart");
            let later = inner.room.live_position_ms(now_ms() + 5_000);
            assert!((65_000..66_000).contains(&later), "{later} with the clocks {off} ms apart");
        }
    }

    #[test]
    fn device_ids_are_uuids() {
        let id = new_device_id();
        assert_eq!(id.len(), 36);
        assert_eq!(&id[14..15], "4");
        assert_ne!(id, new_device_id());
    }
}
