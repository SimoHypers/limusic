//! Listen Together client. Owns the WebSocket connection to a self-hosted `limusic-sync` server
//! (context/19), the room state, and reconnection. It knows nothing about mpv or the orchestrator:
//! playback for guests is driven through an mpsc channel of [`SyncCommand`]s that a bridge task
//! (in `lib.rs`) applies to `AppState`. The host's playback is broadcast by `AppState` calling
//! [`LtSession::broadcast_playback`].
//!
//! No back-reference to `AppState` (avoids an Arc cycle): everything the connection needs is the
//! `AppHandle` (to emit UI events) and the sync channel.

pub mod follow;
pub mod invite;

use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::host::App;
use follow::RoomClock;
use futures_util::{SinkExt, StreamExt};
use listen_protocol::{
    ClientMessage, Playback, PlaybackKind, RemoteAction, RoomState, ServerMessage, Suggestion,
    Track, User,
};
pub use listen_protocol::{Face, TINTS};
use tokio::net::TcpStream;
use tokio::sync::{mpsc, Mutex};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::{Error as WsError, Message};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

/// The [`Face`] this listener picked, as JSON.
pub const FACE_KEY: &str = "native_lt_face";

/// "1" while the host lets guests control playback.
pub const CONTROL_KEY: &str = "lt_guest_control";
/// The same for a room opened for a friend, where it is on until the host says "0": they picked who
/// comes in.
pub const FRIENDS_CONTROL_KEY: &str = "lt_friends_control";

/// Playback intents the connection hands to the bridge task to apply to the local player.
#[derive(Debug, Clone)]
pub enum SyncCommand {
    /// Full state (after join / reconnect / request-sync): resolve current track, seek to live
    /// position, set play/pause, mirror the queue.
    ApplyState(RoomState),
    /// `track` is `None` when the host is on something a guest can't play (a local file).
    ChangeTrack { track: Option<Track>, queue: Vec<Track> },
    /// The room played, paused or moved: be where it is now ([`LtSession::room_at`]).
    Align,
    /// Guest: mirror the host's upcoming queue (a guest added/the host removed a track).
    SyncQueue { queue: Vec<Track> },
    /// Guest: the host's shuffle and repeat, for the buttons (#603).
    Modes { shuffle: bool, repeat: String },
    /// Host: a guest's track to insert at the guest boundary (auto-approved suggestion,
    /// `queued_by` already stamped with the guest's name).
    GuestAdd { track: Track },
    /// Host: a guest's control, already let through by [`Inner::admit_guest`]. A queue row is
    /// named by its place in the queue the guests were sent: 0 the playing track, then the
    /// shareable rows after it (`AppState::current_change_track`).
    GuestControl(RemoteAction),
    /// We just became host of a freshly-created room — seed the room with our current now-playing.
    HostSeed,
    /// We left / were kicked / became host — stop applying remote playback.
    Release,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    None,
    Host,
    Guest,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Status {
    Disconnected,
    Connecting,
    Connected,
}

impl Status {
    fn as_str(self) -> &'static str {
        match self {
            Status::Disconnected => "disconnected",
            Status::Connecting => "connecting",
            Status::Connected => "connected",
        }
    }
}

/// The server a user gets when they have set none of their own. Kept out of the UI on purpose:
/// the settings field seeds empty, `snapshot_of` reports it empty, and an invite minted on it is a
/// bare room code, so nobody has to see (or retype) somebody else's hostname to listen together.
/// An empty `server_url` means "this one", resolved at connect time in [`LtSession::run`], so
/// clearing the field is how a self-hoster comes back to the default.
pub(crate) const DEFAULT_SERVER: &str = "wss://sync.limusic.app/ws";

/// The previous default, a Tailscale Funnel address some ISP filters reset (#627). Builds that
/// pre-filled the server field saved it into the setting and minted it into invites, so it still
/// arrives from both. It means the default, so it is stored as empty and moves with
/// [`DEFAULT_SERVER`].
const OLD_DEFAULT_SERVER: &str = "wss://fedora-1.tail9c4985.ts.net/ws";

pub(crate) fn stored_url(url: String) -> String {
    if url.trim() == OLD_DEFAULT_SERVER {
        String::new()
    } else {
        url
    }
}

#[derive(Default)]
struct Inner {
    status_connected: bool,
    connecting: bool,
    /// We've asked to create/join and are waiting for the room to materialize (host approval).
    /// Drives the guest's "waiting" UI and blocks duplicate requests.
    requesting: bool,
    role: Role,
    server_url: String,
    room_code: Option<String>,
    my_id: Option<String>,
    session_token: Option<String>,
    users: Vec<User>,
    current_track: Option<Track>,
    queue: Vec<Track>,
    pending_joins: Vec<(String, String, Face)>, // (user_id, username, face)
    suggestions: Vec<Suggestion>,
    outbound: Option<mpsc::UnboundedSender<ClientMessage>>,
    /// Host: answer every join request with an approval, no row to click. A preference, so
    /// `reset_room` keeps it. Done here rather than on the server so it works with any server
    /// version, and a guest who becomes host goes by their own choice.
    auto_admit: bool,
    /// Host: let guests play, pause, skip, seek and edit the queue (#603). A preference like
    /// `auto_admit`: each host announces it on taking the role, since the server drops it on a
    /// host change.
    allow_guests: bool,
    /// The room was opened for a friend: this choice goes in place of `allow_guests`, and both are
    /// kept apart ([`FRIENDS_CONTROL_KEY`]). `None` in every other room.
    for_friends: Option<bool>,
    /// Host: people invited by name, who come in without being asked about. Each name lets one
    /// person into this room, for as long as an invite is good.
    // shortcut: a name is no proof. Whoever has the room's code and takes the name first gets in; a
    // ticket in the join message when the sync server's protocol is next extended.
    expected: Vec<(String, Instant)>,
    /// What this listener picked to stand for them. A preference like the two above.
    face: Face,
    /// The Friends face `face` was last set to: a newer one takes its place, a picked one does not.
    lent: Option<Face>,
    /// The room's flag: the host lets guests control it. What a guest's controls go by.
    guest_control: bool,
    /// Host: when the last guest track change ran, for [`GUEST_SKIP_GAP`].
    last_guest_skip: Option<Instant>,
}

/// Host: the least time between two guest track changes. Each is a stream resolve on the host's
/// IP, so a guest holding Next must not turn into a burst of them.
const GUEST_SKIP_GAP: Duration = Duration::from_millis(500);

/// How long an invite by name holds: what the friends server keeps one for.
const INVITED_FOR: Duration = Duration::from_secs(friends_protocol::ROOM_SECS as u64);

impl Default for Role {
    fn default() -> Self {
        Role::None
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Join {
    Approve,
    Ask,
    Known,
}

impl Inner {
    fn status(&self) -> Status {
        if self.status_connected {
            Status::Connected
        } else if self.connecting {
            Status::Connecting
        } else {
            Status::Disconnected
        }
    }

    /// Clear all room membership (leave / kicked / fatal). Keeps `server_url`.
    fn reset_room(&mut self) {
        self.role = Role::None;
        self.room_code = None;
        self.my_id = None;
        self.session_token = None;
        self.users.clear();
        self.current_track = None;
        self.queue.clear();
        self.pending_joins.clear();
        self.expected.clear();
        self.suggestions.clear();
        self.guest_control = false;
        self.for_friends = None;
        self.outbound = None;
        self.status_connected = false;
        self.connecting = false;
        self.requesting = false;
    }

    /// What to do with a join request: approve it on the spot, list it for the host, or nothing
    /// (a re-sent request we already list).
    fn join_request(&mut self, user_id: &str, username: &str, face: Face) -> Join {
        if self.role == Role::Host && (self.auto_admit || self.was_invited(username)) {
            return Join::Approve;
        }
        if self.pending_joins.iter().any(|(id, ..)| id == user_id) {
            return Join::Known;
        }
        self.pending_joins.push((user_id.to_string(), username.to_string(), face));
        Join::Ask
    }

    fn was_invited(&mut self, username: &str) -> bool {
        self.expected.retain(|(_, at)| at.elapsed() < INVITED_FOR);
        let at = self.expected.iter().position(|(n, _)| n == username);
        at.map(|i| self.expected.remove(i)).is_some()
    }

    /// Set the preference; on, the host approves whoever is already waiting. Their rows go when
    /// `user_joined` comes back, as with a click, so a send lost to a dropped socket is retried
    /// when the server re-sends the request.
    fn set_auto_admit(&mut self, on: bool) -> Vec<String> {
        self.auto_admit = on;
        if on && self.role == Role::Host {
            self.pending_joins.iter().map(|(id, ..)| id.clone()).collect()
        } else {
            Vec::new()
        }
    }

    /// Host: whether guests may control this room.
    fn lets_guests(&self) -> bool {
        self.for_friends.unwrap_or(self.allow_guests)
    }

    /// Host: whether to run a guest's control. Only what a guest's player bar and queue panel
    /// send; adding goes through suggestions as before, and replacing the queue and the Autoplay
    /// setting stay the host's.
    fn admit_guest(&mut self, action: &RemoteAction, now: Instant) -> bool {
        if self.role != Role::Host || !self.lets_guests() {
            return false;
        }
        match action {
            RemoteAction::Play
            | RemoteAction::Pause
            | RemoteAction::Seek { .. }
            | RemoteAction::Remove { .. }
            | RemoteAction::Move { .. }
            | RemoteAction::SetShuffle { .. }
            | RemoteAction::SetRepeat { .. } => true,
            RemoteAction::Next | RemoteAction::Previous | RemoteAction::PlayIndex { .. } => {
                if self.last_guest_skip.is_some_and(|t| now.duration_since(t) < GUEST_SKIP_GAP) {
                    return false;
                }
                self.last_guest_skip = Some(now);
                true
            }
            _ => false,
        }
    }

    /// Take the server's room over. Whether it had an older face of ours.
    fn absorb(&mut self, state: &RoomState) -> bool {
        self.guest_control = state.guest_control;
        self.room_code = Some(state.room_code.clone());
        self.users = state.users.clone();
        self.current_track = state.current_track.clone();
        self.queue = state.queue.clone();
        self.wear()
    }

    /// Our own row wears what we picked, whatever the server knows of it: one that predates faces
    /// sends none, and one we were cut off from has the last. Whether the row changed.
    fn wear(&mut self) -> bool {
        let me = self.my_id.as_deref();
        let Some(own) = self.users.iter_mut().find(|u| Some(u.user_id.as_str()) == me) else {
            return false;
        };
        std::mem::replace(&mut own.face, self.face.clone()) != self.face
    }

    fn send_guest_control(&self, action: RemoteAction) -> bool {
        if self.role != Role::Guest || !self.guest_control {
            return false;
        }
        let Some(tx) = &self.outbound else { return false };
        let action = serde_json::to_value(action).expect("serialize RemoteAction");
        tx.send(ClientMessage::Remote { action, to: None }).is_ok()
    }
}

pub struct LtSession {
    app: App,
    inner: Arc<Mutex<Inner>>,
    sync_tx: mpsc::UnboundedSender<SyncCommand>,
    /// Where the room is, kept as its messages come in: a command waits its turn, the clock doesn't.
    clock: std::sync::Mutex<RoomClock>,
    /// Bumped to cancel the running connection loop (leave / new connection).
    gen: AtomicU64,
}

impl LtSession {
    /// Create the session. Returns the receiver the bridge task drains to drive guest playback.
    pub fn new(
        app: App,
        server_url: String,
        auto_admit: bool,
        allow_guests: bool,
        face: Face,
    ) -> (Arc<Self>, mpsc::UnboundedReceiver<SyncCommand>) {
        // rustls needs a process-wide crypto provider before the first `wss://` handshake.
        let _ = rustls::crypto::ring::default_provider().install_default();
        let (sync_tx, sync_rx) = mpsc::unbounded_channel();
        let inner = Inner {
            server_url: stored_url(server_url),
            auto_admit,
            allow_guests,
            face,
            ..Inner::default()
        };
        let s = Arc::new(LtSession {
            app,
            inner: Arc::new(Mutex::new(inner)),
            sync_tx,
            clock: Default::default(),
            gen: AtomicU64::new(0),
        });
        (s, sync_rx)
    }

    // --- public API (called by commands + AppState) -----------------------------------------

    pub async fn set_server_url(&self, url: String) {
        self.inner.lock().await.server_url = stored_url(url);
        self.emit_state().await;
    }

    /// Turning it on also lets in whoever is already waiting.
    pub async fn set_auto_admit(&self, on: bool) {
        let waiting = self.inner.lock().await.set_auto_admit(on);
        for user_id in waiting {
            self.send(ClientMessage::ApproveJoin { user_id }).await;
        }
        self.emit_state().await;
    }

    /// Host: let these people in when they knock, by the name they go by.
    pub async fn expect(&self, names: Vec<String>) {
        let now = Instant::now();
        self.inner.lock().await.expected.extend(names.into_iter().map(|n| (n, now)));
    }

    /// Host: let guests control playback, or stop. Sent at once when hosting, and on taking the
    /// role otherwise. Answers with the setting that keeps the choice: a room opened for a friend
    /// has its own.
    pub async fn set_allow_guests(&self, on: bool) -> &'static str {
        let key = {
            let mut inner = self.inner.lock().await;
            match &mut inner.for_friends {
                Some(f) => {
                    *f = on;
                    FRIENDS_CONTROL_KEY
                }
                None => {
                    inner.allow_guests = on;
                    CONTROL_KEY
                }
            }
        };
        self.announce_guest_control().await;
        self.emit_state().await;
        key
    }

    /// `face` for the next rooms, unless the user picked one for them.
    pub async fn wear_unless_picked(&self, face: Face) {
        let mut inner = self.inner.lock().await;
        if inner.face == Face::default() || inner.lent.as_ref() == Some(&inner.face) {
            inner.face = face.clone();
            inner.lent = Some(face);
        }
    }

    /// The face for this and every later room; the room we are in sees it at once.
    pub async fn set_face(&self, face: Face) {
        {
            let mut inner = self.inner.lock().await;
            inner.face = face.clone();
            inner.lent = None;
            inner.wear();
        }
        self.send(ClientMessage::SetFace { face }).await;
        self.emit_state().await;
    }

    /// As host, bring the room's flag to our choice. Runs on taking the role (the server starts
    /// every host at off) and on a reconnect (a change made while the socket was down was lost).
    /// An old server ignores the message.
    async fn announce_guest_control(&self) {
        let on = {
            let mut inner = self.inner.lock().await;
            if inner.role != Role::Host || inner.guest_control == inner.lets_guests() {
                return;
            }
            inner.guest_control = inner.lets_guests();
            inner.guest_control
        };
        self.send(ClientMessage::SetGuestControl { on }).await;
    }

    /// Guest, in a room whose host lets guests control it: send `action` to the host, whose app
    /// runs it and broadcasts the result. False otherwise (also while the socket is down), and the
    /// caller goes on as before.
    pub async fn guest_control(&self, action: RemoteAction) -> bool {
        self.inner.lock().await.send_guest_control(action)
    }

    /// `(is_guest, guest_control_allowed)` under one lock, for transport routing (#988).
    pub async fn guest_transport_state(&self) -> (bool, bool) {
        let inner = self.inner.lock().await;
        (inner.role == Role::Guest, inner.guest_control && inner.outbound.is_some())
    }

    /// True when we're in a room in any role.
    pub async fn in_room(&self) -> bool {
        self.inner.lock().await.role != Role::None
    }

    /// True when we're a guest in a room — the caller should block local playback control.
    pub async fn is_guest(&self) -> bool {
        self.inner.lock().await.role == Role::Guest
    }

    pub async fn is_host(&self) -> bool {
        self.inner.lock().await.role == Role::Host
    }

    /// Our own display name in the room (None outside one) — stamps the host's queue adds.
    pub async fn my_username(&self) -> Option<String> {
        let inner = self.inner.lock().await;
        let me = inner.my_id.as_deref()?;
        inner.users.iter().find(|u| u.user_id == me).map(|u| u.username.clone())
    }

    /// Where the room is right now in ms, and whether it plays. For a host, by what it said last.
    pub fn room_at(&self) -> Option<(f64, bool)> {
        self.clock.lock().unwrap().room_at(Instant::now())
    }

    /// Guest: the room will be at `position_ms`, asked for from here and not confirmed yet.
    pub fn expect_at(&self, position_ms: i64) {
        let mut clock = self.clock.lock().unwrap();
        let playing = clock.plays();
        clock.said(position_ms, playing, Instant::now());
    }

    /// The song the room is on.
    pub async fn room_track(&self) -> Option<String> {
        self.inner.lock().await.current_track.as_ref().map(|t| t.id.clone())
    }

    /// Host: broadcast a playback action to the room. No-op unless we're the host and connected.
    pub async fn broadcast_playback(&self, mut p: Playback) {
        keep_shareable(&mut p);
        let mut inner = self.inner.lock().await;
        if inner.role != Role::Host {
            return;
        }
        {
            let mut clock = self.clock.lock().unwrap();
            let playing = match p.kind {
                PlaybackKind::Play => Some(true),
                PlaybackKind::Pause => Some(false),
                PlaybackKind::Seek => Some(clock.plays()),
                // A file only this computer has: the room waits for the next song.
                PlaybackKind::ChangeTrack => Some(p.playing && p.track.is_some()),
                PlaybackKind::SyncQueue | PlaybackKind::SetVolume => None,
            };
            if let Some(playing) = playing {
                let now = Instant::now();
                clock.said(p.position_ms, playing, now);
                // As it is by the time the server has it, and when that is.
                p.server_time_ms = clock.arrival(now);
                if playing {
                    p.position_ms += clock.one_way() as i64;
                }
            }
        }
        // The server tells everyone but us, so what the dialog shows as playing is ours to keep.
        let moved = p.kind == PlaybackKind::ChangeTrack && inner.current_track != p.track;
        if moved {
            inner.current_track = p.track.clone();
        }
        if let Some(tx) = &inner.outbound {
            let _ = tx.send(ClientMessage::Playback(p));
        }
        drop(inner);
        if moved {
            self.emit_state().await;
        }
    }

    /// Send any client message on the current connection (best-effort).
    async fn send(&self, msg: ClientMessage) {
        if let Some(tx) = &self.inner.lock().await.outbound {
            let _ = tx.send(msg);
        }
    }

    pub async fn create_room(self: &Arc<Self>, username: String) {
        let face = self.inner.lock().await.face.clone();
        self.start(ClientMessage::CreateRoom { username, face }, None).await;
    }

    /// A room opened for a friend. `control`: whether they may control it.
    pub async fn create_room_for_friends(self: &Arc<Self>, username: String, control: bool) {
        let face = self.inner.lock().await.face.clone();
        self.start(ClientMessage::CreateRoom { username, face }, Some(control)).await;
    }

    pub async fn join_room(self: &Arc<Self>, code: String, username: String) {
        let face = self.inner.lock().await.face.clone();
        self.start(ClientMessage::JoinRoom { room_code: code, username, face }, None).await;
    }

    pub async fn approve_join(&self, user_id: String) {
        self.send(ClientMessage::ApproveJoin { user_id }).await;
    }
    pub async fn reject_join(&self, user_id: String) {
        // Drop it from our local pending list immediately (optimistic).
        {
            let mut inner = self.inner.lock().await;
            inner.pending_joins.retain(|(id, ..)| id != &user_id);
        }
        self.send(ClientMessage::RejectJoin { user_id }).await;
        self.emit_state().await;
    }
    pub async fn kick(&self, user_id: String) {
        self.send(ClientMessage::KickUser { user_id }).await;
    }
    pub async fn transfer_host(&self, user_id: String) {
        self.send(ClientMessage::TransferHost { user_id }).await;
    }
    pub async fn suggest(&self, track: Track) {
        if !shareable(&track) {
            return;
        }
        self.send(ClientMessage::Suggest { track }).await;
    }
    /// Host: approve a suggestion. Returns its track so the caller can add it to the real playback
    /// queue (the host owns the queue; the server just notifies the suggester).
    pub async fn approve_suggestion(&self, id: String) -> Option<Track> {
        let track = {
            let mut inner = self.inner.lock().await;
            let idx = inner.suggestions.iter().position(|s| s.id == id);
            idx.map(|i| inner.suggestions.remove(i).track)
        };
        self.send(ClientMessage::ApproveSuggestion { id }).await;
        self.emit_state().await;
        track
    }
    pub async fn reject_suggestion(&self, id: String) {
        {
            let mut inner = self.inner.lock().await;
            inner.suggestions.retain(|s| s.id != id);
        }
        self.send(ClientMessage::RejectSuggestion { id }).await;
        self.emit_state().await;
    }
    pub async fn request_sync(&self) {
        self.send(ClientMessage::RequestSync).await;
    }

    /// Leave the room and tear down the connection.
    pub async fn leave(&self) {
        self.send(ClientMessage::LeaveRoom).await;
        self.gen.fetch_add(1, Ordering::SeqCst); // cancel the connection loop
        self.inner.lock().await.reset_room();
        let _ = self.sync_tx.send(SyncCommand::Release);
        self.emit_state().await;
    }

    /// [`leave`](Self::leave) as the app closes: done once the server has been told. Closing the
    /// socket alone looks like a lost connection, which keeps our name in everyone's list for the
    /// two minutes we could come back in.
    pub async fn leave_for_good(&self) {
        let Some(tx) = self.inner.lock().await.outbound.clone() else { return };
        self.leave().await;
        // The writer stops after `LeaveRoom`, which closes this end.
        tx.closed().await;
    }

    /// A snapshot of the client-side LT state for the UI.
    pub async fn snapshot(&self) -> serde_json::Value {
        let inner = self.inner.lock().await;
        Self::snapshot_of(&inner)
    }

    // --- connection loop --------------------------------------------------------------------

    async fn start(self: &Arc<Self>, initial: ClientMessage, for_friends: Option<bool>) {
        // Cancel any existing connection, reset, then spawn a fresh loop.
        self.gen.fetch_add(1, Ordering::SeqCst);
        *self.clock.lock().unwrap() = RoomClock::default();
        {
            let mut inner = self.inner.lock().await;
            inner.reset_room();
            inner.for_friends = for_friends;
            inner.connecting = true;
            inner.requesting = true; // waiting for the room to materialize
        }
        self.emit_state().await;
        let gen = self.gen.load(Ordering::SeqCst);
        let me = self.clone();
        tokio::spawn(async move {
            me.run(gen, initial).await;
        });
    }

    async fn run(self: Arc<Self>, gen: u64, initial: ClientMessage) {
        let mut next_msg = initial;
        let mut attempt: u32 = 0;
        loop {
            if self.gen.load(Ordering::SeqCst) != gen {
                return;
            }
            let mut url = self.inner.lock().await.server_url.clone();
            if url.is_empty() {
                url = DEFAULT_SERVER.to_string();
            }
            {
                let mut inner = self.inner.lock().await;
                inner.connecting = true;
                inner.status_connected = false;
            }
            self.emit_state().await;

            match connect_ws(&url).await {
                Ok(ws) => {
                    // A connect that outlived its cancellation must not touch shared state:
                    // `leave()` and a second Host/Join click bump `gen`, but neither can interrupt
                    // an in-flight connect. Without this check a late arrival overwrites the live
                    // connection's `outbound` sender and re-sends its stale CreateRoom/JoinRoom on
                    // a second socket.
                    if self.gen.load(Ordering::SeqCst) != gen {
                        return;
                    }
                    attempt = 0;
                    let (mut sink, mut read) = ws.split();
                    let (otx, mut orx) = mpsc::unbounded_channel::<ClientMessage>();
                    {
                        let mut inner = self.inner.lock().await;
                        inner.outbound = Some(otx.clone());
                        inner.connecting = false;
                        inner.status_connected = true;
                    }
                    let _ = otx.send(next_msg.clone());
                    self.emit_state().await;

                    // Writer: drain outbound → socket.
                    let writer = tokio::spawn(async move {
                        while let Some(m) = orx.recv().await {
                            let last = matches!(m, ClientMessage::LeaveRoom);
                            if sink.send(Message::Text(m.to_json())).await.is_err() || last {
                                break;
                            }
                        }
                    });
                    // App-level keepalive.
                    let ping = {
                        let (tx, me) = (otx.clone(), self.clone());
                        me.clock.lock().unwrap().reconnected();
                        tokio::spawn(async move {
                            // The first few one after the other: they time the way there.
                            for wait in [0, 1, 1, 2].into_iter().chain(std::iter::repeat(25)) {
                                tokio::time::sleep(Duration::from_secs(wait)).await;
                                me.clock.lock().unwrap().asked(Instant::now());
                                if tx.send(ClientMessage::Ping).is_err() {
                                    break;
                                }
                            }
                        })
                    };

                    let mut last_heard = Instant::now();
                    loop {
                        // Poll the cancel generation even when idle: `leave()` bumps it but the
                        // server doesn't close the socket on LeaveRoom, so we'd otherwise park here.
                        let next = tokio::select! {
                            biased;
                            next = read.next() => next,
                            _ = tokio::time::sleep(Duration::from_millis(500)) => {
                                if self.gen.load(Ordering::SeqCst) != gen {
                                    break;
                                }
                                // The server answers every ping, so this much silence is a dead
                                // socket (sleep/resume, a network switch) that would otherwise
                                // sit here, looking connected, until TCP gives up minutes later.
                                if last_heard.elapsed() > SILENCE_LIMIT {
                                    tracing::warn!("listen-together: server went silent, reconnecting");
                                    break;
                                }
                                continue;
                            }
                        };
                        if self.gen.load(Ordering::SeqCst) != gen {
                            break;
                        }
                        let Some(next) = next else { break }; // stream ended
                        last_heard = Instant::now();
                        match next {
                            Ok(Message::Text(t)) => {
                                match serde_json::from_str::<ServerMessage>(&t) {
                                    Ok(sm) => {
                                        if self.handle(sm).await {
                                            break; // fatal (kicked / rejected) — stop reading
                                        }
                                    }
                                    Err(e) => tracing::debug!(error = %e, "bad server message"),
                                }
                            }
                            Ok(Message::Close(_)) | Err(_) => break,
                            _ => {}
                        }
                    }
                    ping.abort();
                    // Only if we still own the session: a newer connection may have replaced us.
                    if self.gen.load(Ordering::SeqCst) == gen {
                        self.inner.lock().await.outbound = None;
                    }
                    // Let the writer send what is queued and stop once the last sender is gone.
                    // `leave()` queues LeaveRoom right before cancelling us, and aborting could
                    // lose it: the server then took the leave for a dropped socket, kept the room
                    // up and handed the host role on instead of closing it. Bounded, because a
                    // half-open socket can block a write.
                    drop(otx);
                    let mut writer = writer;
                    if tokio::time::timeout(Duration::from_secs(2), &mut writer).await.is_err() {
                        writer.abort();
                    }
                }
                Err(e) => {
                    tracing::warn!(error = %e, "listen-together connect failed");
                }
            }

            if self.gen.load(Ordering::SeqCst) != gen {
                return;
            }
            // Reconnect only if we were in a room (have a token). Fresh create/join that never
            // landed just fails.
            let token = self.inner.lock().await.session_token.clone();
            let Some(t) = token else {
                self.close_locally("Couldn't reach the Listen Together server.").await;
                return;
            };
            attempt += 1;
            if attempt > 15 {
                self.close_locally("Lost connection to the room.").await;
                return;
            }
            {
                let mut inner = self.inner.lock().await;
                inner.status_connected = false;
                inner.connecting = true;
            }
            self.emit_state().await;
            next_msg = ClientMessage::Reconnect { session_token: t };
            tokio::time::sleep(backoff_delay(attempt)).await;
        }
    }

    /// Handle one server message. Returns `true` if the connection should close (fatal).
    async fn handle(&self, mut sm: ServerMessage) -> bool {
        sanitize(&mut sm);
        if let ServerMessage::JoinApproved { state, .. }
        | ServerMessage::Reconnected { state, .. }
        | ServerMessage::SyncState { state } = &sm
        {
            // The server works the position out as it answers. A host hears its own word back, late
            // if it took long to get there, and `lt_lead` puts that right.
            let (at, stamp, now) = (state.position_ms, state.last_update_ms, Instant::now());
            let mut clock = self.clock.lock().unwrap();
            clock.sent_at(stamp, now);
            clock.heard(at, stamp, state.is_playing, now);
        }
        match sm {
            ServerMessage::Pong { server_time_ms } => {
                self.clock.lock().unwrap().answered(server_time_ms, Instant::now());
                return false;
            }
            // Device link messages: the server never sends them to a Listen Together socket.
            ServerMessage::LinkJoined { .. }
            | ServerMessage::PairCode { .. }
            | ServerMessage::Paired { .. }
            | ServerMessage::LinkStatus { .. } => return false,

            // A guest's control (#603). One this build doesn't know is dropped.
            ServerMessage::Remote { action, .. } => {
                let Ok(action) = serde_json::from_value::<RemoteAction>(action) else {
                    return false;
                };
                let run = self.inner.lock().await.admit_guest(&action, Instant::now());
                if run {
                    let _ = self.sync_tx.send(SyncCommand::GuestControl(action));
                }
                return false;
            }
            ServerMessage::GuestControl { on } => {
                self.inner.lock().await.guest_control = on;
            }

            ServerMessage::RoomCreated { room_code: _, user_id, session_token, state } => {
                {
                    let mut inner = self.inner.lock().await;
                    inner.role = Role::Host;
                    inner.requesting = false;
                    inner.my_id = Some(user_id);
                    inner.session_token = Some(session_token);
                    inner.absorb(&state);
                }
                // Seed the room with whatever we're currently playing.
                let _ = self.sync_tx.send(SyncCommand::HostSeed);
                self.announce_guest_control().await;
            }

            ServerMessage::JoinRequest { user_id, username, face } => {
                let join = self.inner.lock().await.join_request(&user_id, &username, face);
                match join {
                    // The toast comes with `user_joined`, once they are actually in.
                    Join::Approve => self.send(ClientMessage::ApproveJoin { user_id }).await,
                    Join::Ask => self.emit_notice(&format!("{username} wants to join")).await,
                    Join::Known => {}
                }
            }

            ServerMessage::JoinApproved { user_id, session_token, state } => {
                {
                    let mut inner = self.inner.lock().await;
                    inner.role = Role::Guest;
                    inner.requesting = false;
                    inner.my_id = Some(user_id);
                    inner.session_token = Some(session_token);
                    inner.absorb(&state);
                }
                let _ = self.sync_tx.send(SyncCommand::ApplyState(state));
            }

            ServerMessage::JoinRejected { reason } => {
                self.emit_notice(&reason).await;
                self.close_locally("").await;
                return true;
            }

            ServerMessage::Reconnected { user_id, is_host, state } => {
                let changed = {
                    let mut inner = self.inner.lock().await;
                    inner.role = if is_host { Role::Host } else { Role::Guest };
                    inner.requesting = false;
                    inner.my_id = Some(user_id);
                    inner.absorb(&state).then(|| inner.face.clone())
                };
                // Picked while the socket was down.
                if let Some(face) = changed {
                    self.send(ClientMessage::SetFace { face }).await;
                }
                if is_host {
                    self.announce_guest_control().await;
                } else {
                    let _ = self.sync_tx.send(SyncCommand::ApplyState(state));
                }
            }

            ServerMessage::UserJoined { user } => {
                let announce = {
                    let mut inner = self.inner.lock().await;
                    inner.pending_joins.retain(|(id, ..)| id != &user.user_id);
                    let new = !inner.users.iter().any(|u| u.user_id == user.user_id);
                    let name = user.username.clone();
                    if new {
                        inner.users.push(user);
                    }
                    // Nobody clicked anything, so the host would not know otherwise.
                    (new && inner.auto_admit && inner.role == Role::Host).then_some(name)
                };
                if let Some(name) = announce {
                    let _ = self.app.emit("lt-joined", name);
                }
            }
            ServerMessage::UserLeft { user_id } => {
                let mut inner = self.inner.lock().await;
                inner.users.retain(|u| u.user_id != user_id);
                // Also covers a joiner who vanished while still pending: without this the host's
                // request list keeps a row that approving can never clear.
                inner.pending_joins.retain(|(id, ..)| id != &user_id);
            }
            ServerMessage::UserFace { user_id, face } => {
                let mut inner = self.inner.lock().await;
                if let Some(u) = inner.users.iter_mut().find(|u| u.user_id == user_id) {
                    u.face = face;
                }
            }
            ServerMessage::UserDisconnected { user_id } => {
                let mut inner = self.inner.lock().await;
                if let Some(u) = inner.users.iter_mut().find(|u| u.user_id == user_id) {
                    u.is_connected = false;
                }
            }
            ServerMessage::UserReconnected { user_id } => {
                let mut inner = self.inner.lock().await;
                if let Some(u) = inner.users.iter_mut().find(|u| u.user_id == user_id) {
                    u.is_connected = true;
                }
            }

            ServerMessage::HostChanged { host_id } => {
                let became_host = {
                    let mut inner = self.inner.lock().await;
                    for u in &mut inner.users {
                        u.is_host = u.user_id == host_id;
                    }
                    let me = inner.my_id.clone();
                    let became = me.as_deref() == Some(host_id.as_str());
                    inner.role = if became { Role::Host } else { Role::Guest };
                    // The server drops it with the role; the new host sets it again if they want.
                    inner.guest_control = false;
                    if !became {
                        // The server re-sends these to the new host; ours can't be acted on now.
                        inner.pending_joins.clear();
                        inner.suggestions.clear();
                    }
                    became
                };
                if became_host {
                    // We now control playback locally — stop applying remote sync.
                    let _ = self.sync_tx.send(SyncCommand::Release);
                    self.announce_guest_control().await;
                    self.emit_notice("You're the host now.").await;
                }
            }

            ServerMessage::SyncPlayback(p) => {
                // Only guests apply; the host originated it (server excludes us anyway).
                if self.inner.lock().await.role == Role::Guest {
                    self.apply_playback(p).await;
                }
            }

            ServerMessage::SyncState { state } => {
                {
                    let mut inner = self.inner.lock().await;
                    inner.absorb(&state);
                }
                if self.inner.lock().await.role == Role::Guest {
                    let _ = self.sync_tx.send(SyncCommand::ApplyState(state));
                }
            }

            ServerMessage::SuggestionReceived { suggestion } => {
                // Spotify-Jam-style: guest adds go straight into the queue — no host approval
                // step. Stamp who added it, tell the server it's handled (notifies the guest),
                // and hand the track to the bridge to insert at the guest boundary.
                let mut track = suggestion.track;
                if !shareable(&track) {
                    self.send(ClientMessage::RejectSuggestion { id: suggestion.id }).await;
                    return false;
                }
                track.queued_by = Some(suggestion.from_username.clone());
                let title = track.title.clone();
                self.send(ClientMessage::ApproveSuggestion { id: suggestion.id }).await;
                let _ = self.sync_tx.send(SyncCommand::GuestAdd { track });
                self.emit_notice(&format!("{} added {title}", suggestion.from_username)).await;
            }
            ServerMessage::SuggestionApproved { .. } => {
                self.emit_notice("Added to the session queue.").await;
            }
            ServerMessage::SuggestionRejected { reason, .. } => {
                self.emit_notice(&reason).await;
            }

            ServerMessage::Kicked { reason } => {
                self.emit_notice(&reason).await;
                self.close_locally("").await;
                return true;
            }
            ServerMessage::Error { code, message } => {
                self.emit_notice(&message).await;
                // Any error that arrives before we're actually in a room means create/join failed:
                // close instead of leaving the UI spinning on "waiting for the host". Once in a
                // room, only a dead session is fatal (`not_host` etc. are just refusals).
                let in_room = self.inner.lock().await.role != Role::None;
                if !in_room || code == "session_expired" {
                    self.close_locally("").await;
                    return true;
                }
            }
        }
        self.emit_state().await;
        false
    }

    /// Translate a broadcast playback action into a bridge command (guest side).
    async fn apply_playback(&self, p: Playback) {
        let undated = {
            let mut clock = self.clock.lock().unwrap();
            let playing = match p.kind {
                PlaybackKind::Play => Some(true),
                PlaybackKind::Pause => Some(false),
                PlaybackKind::Seek => Some(clock.plays()),
                PlaybackKind::ChangeTrack => Some(p.playing),
                PlaybackKind::SyncQueue | PlaybackKind::SetVolume => None,
            };
            if let Some(playing) = playing {
                clock.heard(p.position_ms, p.server_time_ms, playing, Instant::now());
            }
            // Nothing says how long this one took to get here. The answer to this does.
            playing == Some(true) && p.server_time_ms == 0
        };
        if undated {
            self.request_sync().await;
        }
        // Keep our mirror of current track/queue current so the UI reflects it.
        {
            let mut inner = self.inner.lock().await;
            match p.kind {
                PlaybackKind::ChangeTrack => {
                    inner.current_track = p.track.clone();
                    if let Some(q) = &p.queue {
                        inner.queue = q.clone();
                    }
                }
                PlaybackKind::SyncQueue => {
                    if let Some(q) = &p.queue {
                        inner.queue = q.clone();
                    }
                }
                _ => {}
            }
        }
        let modes = (p.shuffle.is_some() || p.repeat.is_some()).then(|| SyncCommand::Modes {
            shuffle: p.shuffle.unwrap_or_default(),
            repeat: p.repeat.clone().unwrap_or_default(),
        });
        let cmd = match p.kind {
            PlaybackKind::Play | PlaybackKind::Pause | PlaybackKind::Seek => {
                Some(SyncCommand::Align)
            }
            PlaybackKind::ChangeTrack => Some(SyncCommand::ChangeTrack {
                track: p.track,
                queue: p.queue.unwrap_or_default(),
            }),
            PlaybackKind::SyncQueue => p.queue.map(|queue| SyncCommand::SyncQueue { queue }),
            PlaybackKind::SetVolume => None,
        };
        for cmd in [cmd, modes].into_iter().flatten() {
            let _ = self.sync_tx.send(cmd);
        }
    }

    /// Tear down room membership locally (no server round-trip). `notice` optional.
    async fn close_locally(&self, notice: &str) {
        if !notice.is_empty() {
            self.emit_notice(notice).await;
        }
        self.gen.fetch_add(1, Ordering::SeqCst);
        self.inner.lock().await.reset_room();
        let _ = self.sync_tx.send(SyncCommand::Release);
        self.emit_state().await;
    }

    // --- UI events --------------------------------------------------------------------------

    fn snapshot_of(inner: &Inner) -> serde_json::Value {
        let role = match inner.role {
            Role::None => "none",
            Role::Host => "host",
            Role::Guest => "guest",
        };
        serde_json::json!({
            "status": inner.status().as_str(),
            "role": role,
            "requesting": inner.requesting,
            "roomCode": inner.room_code,
            "myId": inner.my_id,
            "serverUrl": inner.server_url,
            "autoAdmit": inner.auto_admit,
            "allowGuests": inner.lets_guests(),
            // A guest's controls go to the host (#603).
            "guestControl": inner.guest_control,
            // Sent so the settings panel can show what "the default" actually is once the user
            // opens it. `serverUrl` stays empty until they pick their own, which is what keeps the
            // address off every other screen.
            "defaultServerUrl": DEFAULT_SERVER,
            "users": inner.users,
            "currentTrack": inner.current_track,
            "queue": inner.queue,
            "pendingJoins": inner.pending_joins.iter()
                .map(|(id, name, face)| {
                    serde_json::json!({ "userId": id, "username": name, "face": face })
                })
                .collect::<Vec<_>>(),
            "suggestions": inner.suggestions,
        })
    }

    async fn emit_state(&self) {
        let snap = { Self::snapshot_of(&*self.inner.lock().await) };
        let _ = self.app.emit("lt-state", snap);
    }

    async fn emit_notice(&self, msg: &str) {
        let _ = self.app.emit("lt-notice", msg);
    }
}

/// Whether a track may cross the wire: only a YouTube video id. Ids come from the relay and from
/// every other member of the room, and the player resolves a `LOCAL:<path>` id straight to a file,
/// so a peer could point us at any path. On Windows a UNC path (`\\host\share`) makes the OS
/// connect to that host and offer the user's NTLM credentials. Outbound, the same rule keeps our
/// local paths, and the username in them, off the relay; guests couldn't play the file anyway.
pub(crate) fn shareable(t: &Track) -> bool {
    shareable_id(&t.id)
}

pub(crate) fn shareable_id(id: &str) -> bool {
    id.len() == 11 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn keep_shareable(p: &mut Playback) {
    p.track = p.track.take().filter(shareable);
    if let Some(q) = &mut p.queue {
        q.retain(shareable);
    }
}

/// Drop every track that isn't [`shareable`] before anything reads the message. Suggestions are
/// checked where they're handled, so a bad one can be rejected rather than left pending. No
/// wildcard arm: a new message that carries tracks has to be decided on here.
fn sanitize(sm: &mut ServerMessage) {
    match sm {
        ServerMessage::RoomCreated { state, .. }
        | ServerMessage::JoinApproved { state, .. }
        | ServerMessage::Reconnected { state, .. }
        | ServerMessage::SyncState { state }
        | ServerMessage::LinkJoined { state, .. } => {
            state.current_track = state.current_track.take().filter(shareable);
            state.queue.retain(shareable);
        }
        ServerMessage::SyncPlayback(p) => keep_shareable(p),
        ServerMessage::SuggestionReceived { .. }
        | ServerMessage::Pong { .. }
        | ServerMessage::JoinRequest { .. }
        | ServerMessage::JoinRejected { .. }
        | ServerMessage::UserJoined { .. }
        | ServerMessage::UserFace { .. }
        | ServerMessage::UserLeft { .. }
        | ServerMessage::UserDisconnected { .. }
        | ServerMessage::UserReconnected { .. }
        | ServerMessage::HostChanged { .. }
        | ServerMessage::SuggestionApproved { .. }
        | ServerMessage::SuggestionRejected { .. }
        | ServerMessage::Kicked { .. }
        | ServerMessage::Error { .. }
        | ServerMessage::GuestControl { .. }
        // A guest's control: `admit_guest` lets through none that carries a track.
        | ServerMessage::Remote { .. }
        | ServerMessage::PairCode { .. }
        | ServerMessage::Paired { .. }
        | ServerMessage::LinkStatus { .. } => {}
    }
}

/// How long one address gets to complete a TCP handshake before we move to the next.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(4);
/// How long the TLS and WebSocket handshakes get once TCP is up. A network that drops the
/// ClientHello used to hang this await for good, and with it the retry loop around it (#732).
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

/// No frame from the server for this long means the connection is dead. Pings go out every 25s
/// and each gets a Pong, so this is two missed answers plus slack.
const SILENCE_LIMIT: Duration = Duration::from_secs(60);

/// Open the WebSocket, giving every resolved address its own short deadline.
///
/// `tokio_tungstenite::connect_async` hands `host:port` straight to `TcpStream::connect`, which
/// walks the resolved addresses one at a time and waits out the OS SYN timeout (~127s on Linux) on
/// each dead one. Tailscale Funnel publishes three AAAA and three A records for a node, and the
/// AAAA ingress is a black hole from some networks; glibc sorts IPv6 first, so a host with working
/// IPv6 burned six minutes on dead addresses before ever trying the IPv4 that works. Same reason a
/// join request never reached the host: the socket carrying it was still in a SYN retry.
pub(crate) async fn connect_ws(
    url: &str,
) -> Result<WebSocketStream<MaybeTlsStream<TcpStream>>, WsError> {
    let req = url.into_client_request()?;
    let uri = req.uri().clone();
    let host = uri
        .host()
        .ok_or(WsError::Url(tokio_tungstenite::tungstenite::error::UrlError::NoHostName))?;
    let port = uri.port_u16().unwrap_or(if uri.scheme_str() == Some("ws") { 80 } else { 443 });

    let addrs: Vec<SocketAddr> = tokio::net::lookup_host((host, port)).await?.collect();
    let socket = connect_first(&addrs).await.map_err(WsError::Io)?;

    let handshake = tokio_tungstenite::client_async_tls_with_config(req, socket, None, None);
    let (ws, _) = tokio::time::timeout(HANDSHAKE_TIMEOUT, handshake).await.map_err(|_| {
        WsError::Io(std::io::Error::new(std::io::ErrorKind::TimedOut, "handshake timed out"))
    })??;
    Ok(ws)
}

/// First address that completes a handshake within [`CONNECT_TIMEOUT`], in order.
async fn connect_first(addrs: &[SocketAddr]) -> std::io::Result<TcpStream> {
    let mut last: Option<std::io::Error> = None;
    for &addr in addrs {
        match tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(addr)).await {
            Ok(Ok(s)) => return Ok(s),
            Ok(Err(e)) => {
                tracing::debug!(%addr, error = %e, "listen-together: address refused");
                last = Some(e);
            }
            Err(_) => {
                tracing::debug!(%addr, "listen-together: address timed out");
                last = Some(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    format!("{addr} did not answer in {CONNECT_TIMEOUT:?}"),
                ));
            }
        }
    }
    Err(last.unwrap_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::AddrNotAvailable, "host resolved to nothing")
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    impl LtSession {
        /// As if a room had let this app in.
        pub(crate) async fn be_a_guest(&self) {
            self.inner.lock().await.role = Role::Guest;
        }
    }

    fn track(id: &str) -> Track {
        Track {
            id: id.into(),
            title: String::new(),
            artist: String::new(),
            thumbnail: None,
            duration_ms: 0,
            queued_by: None,
        }
    }

    #[test]
    fn only_video_ids_cross_the_wire() {
        let mut p = Playback::new(PlaybackKind::ChangeTrack);
        p.track = Some(track(r"LOCAL:\\evil\share\a.mp3"));
        p.queue =
            Some(vec![track("dQw4w9WgXcQ"), track("LOCAL:/home/me/a.mp3"), track("dQw4w9WgXc")]);
        let mut sm = ServerMessage::SyncPlayback(p.clone());
        sanitize(&mut sm);
        let ServerMessage::SyncPlayback(got) = sm else { unreachable!() };
        assert!(got.track.is_none());
        assert_eq!(
            got.queue.unwrap().iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
            ["dQw4w9WgXcQ"]
        );

        // Outbound runs the same filter.
        keep_shareable(&mut p);
        assert!(p.track.is_none());
        assert_eq!(p.queue.unwrap().len(), 1);

        assert!(!shareable(&track("../../etc/pas")));
        assert!(shareable(&track("a-B_c123456")));
    }

    /// The bug: a dead address ahead of a live one used to cost a full OS SYN timeout (~127s on
    /// Linux, six minutes across Funnel's three AAAA records). It must now fall through fast.
    #[tokio::test]
    async fn dead_address_does_not_block_the_live_one() {
        let live = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let live_addr = live.local_addr().unwrap();
        // 198.51.100.0/24 is TEST-NET-2: routed nowhere, so this either hangs (→ our timeout) or
        // errors out, which is exactly the fall-through we want to exercise.
        let dead: SocketAddr = "198.51.100.1:443".parse().unwrap();

        let t = Instant::now();
        let s = connect_first(&[dead, live_addr]).await.expect("should reach the live address");
        assert_eq!(s.peer_addr().unwrap(), live_addr);
        assert!(
            t.elapsed() < CONNECT_TIMEOUT * 2,
            "fell through in {:?}, expected under {:?}",
            t.elapsed(),
            CONNECT_TIMEOUT * 2
        );
    }

    /// The bug (#732): a server that takes the TCP connection and never answers the TLS hello hung
    /// `connect_ws` for good, and the retry loop around it. It must fail instead.
    #[tokio::test]
    async fn a_silent_handshake_fails_instead_of_hanging() {
        // The kernel completes the TCP handshake from the backlog; nothing ever answers after it.
        let silent = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("wss://127.0.0.1:{}/ws", silent.local_addr().unwrap().port());
        let r = tokio::time::timeout(HANDSHAKE_TIMEOUT * 2, connect_ws(&url)).await;
        assert!(matches!(r, Ok(Err(_))), "the handshake should time out, not hang");
    }

    #[test]
    fn the_old_default_server_means_the_default() {
        assert_eq!(stored_url(OLD_DEFAULT_SERVER.into()), "");
        assert_eq!(stored_url("wss://my.host/ws".into()), "wss://my.host/ws");
    }

    fn host(auto_admit: bool) -> Inner {
        Inner { role: Role::Host, auto_admit, ..Inner::default() }
    }

    #[test]
    fn auto_admit_approves_instead_of_listing() {
        let mut on = host(true);
        assert_eq!(on.join_request("a", "Ann", Face::default()), Join::Approve);
        assert!(on.pending_joins.is_empty());

        // Off, the request waits for a click, and a re-sent one is not listed twice.
        let mut off = host(false);
        assert_eq!(off.join_request("a", "Ann", Face::default()), Join::Ask);
        assert_eq!(off.join_request("a", "Ann", Face::default()), Join::Known);
        assert_eq!(off.pending_joins.len(), 1);
    }

    #[test]
    fn someone_invited_by_name_comes_in_once() {
        let mut h = host(false);
        h.expected.push(("Maya".into(), Instant::now()));
        h.expected.extend(Instant::now().checked_sub(INVITED_FOR).map(|t| ("Leo".into(), t)));
        assert_eq!(h.join_request("a", "Maya", Face::default()), Join::Approve);
        assert_eq!(h.join_request("b", "Maya", Face::default()), Join::Ask, "the name is used up");
        assert_eq!(h.join_request("c", "Leo", Face::default()), Join::Ask, "the invite ran out");
        h.role = Role::Guest;
        h.expected.push(("Noor".into(), Instant::now()));
        assert_eq!(h.join_request("d", "Noor", Face::default()), Join::Ask);
        h.reset_room();
        h.role = Role::Host;
        assert_eq!(
            h.join_request("e", "Noor", Face::default()),
            Join::Ask,
            "that was another room"
        );
    }

    /// A guest's own setting is not theirs to apply until they hold the host role.
    #[test]
    fn a_guest_never_approves() {
        let mut guest = Inner { role: Role::Guest, auto_admit: true, ..Inner::default() };
        assert_ne!(guest.join_request("a", "Ann", Face::default()), Join::Approve);
        assert!(guest.set_auto_admit(true).is_empty());
    }

    #[test]
    fn turning_it_on_lets_in_who_is_waiting() {
        let mut h = host(false);
        h.join_request("a", "Ann", Face::default());
        h.join_request("b", "Bob", Face::default());
        assert_eq!(h.set_auto_admit(true), ["a", "b"]);
        // The rows stay until the server confirms each one.
        assert_eq!(h.pending_joins.len(), 2);
        assert!(h.set_auto_admit(false).is_empty());

        // A preference: leaving the room keeps it.
        h.set_auto_admit(true);
        h.reset_room();
        assert!(h.auto_admit);
    }

    #[test]
    fn a_host_runs_guest_controls_only_when_allowed() {
        let t0 = Instant::now();
        let mut h = host(false);
        assert!(!h.admit_guest(&RemoteAction::Pause, t0));
        h.allow_guests = true;
        assert!(h.admit_guest(&RemoteAction::Pause, t0));
        assert!(h.admit_guest(&RemoteAction::Seek { position_ms: 1000 }, t0));
        // Replacing the queue stays the host's.
        assert!(!h.admit_guest(&RemoteAction::PlayTrack { track: track("dQw4w9WgXcQ") }, t0));
        assert!(!h.admit_guest(&RemoteAction::ClearQueued, t0));
        assert!(!h.admit_guest(&RemoteAction::SetAutoplay { on: false }, t0));
        assert!(h.admit_guest(&RemoteAction::SetRepeat { mode: "one".into() }, t0));

        // A held Next is one track change per gap, whichever control asks for it.
        let soon = t0 + GUEST_SKIP_GAP / 2;
        assert!(h.admit_guest(&RemoteAction::Next, t0));
        assert!(!h.admit_guest(&RemoteAction::Next, soon));
        assert!(!h.admit_guest(&RemoteAction::PlayIndex { index: 2, id: "x".into() }, soon));
        assert!(h.admit_guest(&RemoteAction::Pause, soon));
        assert!(h.admit_guest(&RemoteAction::Previous, t0 + GUEST_SKIP_GAP));

        // A preference: leaving keeps it, the room's flag goes.
        h.guest_control = true;
        h.reset_room();
        assert!(h.allow_guests && !h.guest_control);

        // In a room opened for a friend, that room's choice goes, and only there.
        let mut h = host(false);
        h.for_friends = Some(true);
        assert!(h.admit_guest(&RemoteAction::Pause, t0));
        h.for_friends = Some(false);
        h.allow_guests = true;
        assert!(!h.admit_guest(&RemoteAction::Pause, t0));
        h.reset_room();
        assert!(h.lets_guests());

        // A guest's own preference is not theirs to apply.
        let mut g = Inner { role: Role::Guest, allow_guests: true, ..Inner::default() };
        assert!(!g.admit_guest(&RemoteAction::Pause, t0));
    }

    #[test]
    fn guest_control_sends_pause_and_play_only_when_room_allows() {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut guest = Inner {
            role: Role::Guest,
            guest_control: false,
            outbound: Some(tx),
            ..Inner::default()
        };
        assert!(!guest.send_guest_control(RemoteAction::Pause));
        assert!(rx.try_recv().is_err());

        guest.guest_control = true;
        assert!(guest.send_guest_control(RemoteAction::Pause));
        assert!(guest.send_guest_control(RemoteAction::Play));
        match rx.try_recv().unwrap() {
            ClientMessage::Remote { action, to } => {
                assert!(to.is_none());
                assert_eq!(
                    serde_json::from_value::<RemoteAction>(action).unwrap(),
                    RemoteAction::Pause
                );
            }
            other => panic!("unexpected message: {other:?}"),
        }
        match rx.try_recv().unwrap() {
            ClientMessage::Remote { action, to } => {
                assert!(to.is_none());
                assert_eq!(
                    serde_json::from_value::<RemoteAction>(action).unwrap(),
                    RemoteAction::Play
                );
            }
            other => panic!("unexpected message: {other:?}"),
        }

        // Socket down: never counts as sent.
        guest.outbound = None;
        assert!(!guest.send_guest_control(RemoteAction::Pause));
    }

    /// Closing the app in a room: by the time it may end, the server has the leave, so nobody is
    /// left looking at a name that is gone. Our face goes out with the room and is on our own row
    /// whatever the server says of it (this one predates faces).
    #[tokio::test]
    async fn closing_the_app_leaves_the_room() {
        let (url, server) = one_room().await;
        let fox = Face { pic: Some("fox".into()), ..Face::default() };
        let front = crate::host::App::new(crate::boot::tests::NoWindow);
        let (lt, mut sync) = LtSession::new(front, url, false, false, fox.clone());
        // Outside a room there is nobody to tell, and nothing to wait for.
        lt.leave_for_good().await;

        lt.create_room("Me".into()).await;
        assert!(matches!(sync.recv().await, Some(SyncCommand::HostSeed)));
        assert_eq!(lt.inner.lock().await.users[0].face, fox);

        tokio::time::timeout(Duration::from_secs(5), lt.leave_for_good()).await.unwrap();
        assert!(!lt.in_room().await);
        let heard = server.await.unwrap();
        assert!(heard[0].contains(r#""face":{"pic":"fox"}"#), "{heard:?}");
        assert_eq!(heard.last().unwrap(), r#"{"type":"leave_room"}"#);
    }

    #[tokio::test]
    async fn a_friend_may_control_the_room_opened_for_them() {
        let (url, server) = one_room().await;
        let front = crate::host::App::new(crate::boot::tests::NoWindow);
        let (lt, mut sync) = LtSession::new(front, url, false, false, Face::default());
        lt.create_room_for_friends("Me".into(), true).await;
        assert!(matches!(sync.recv().await, Some(SyncCommand::HostSeed)));
        assert_eq!(lt.set_allow_guests(false).await, FRIENDS_CONTROL_KEY);
        lt.leave_for_good().await;
        let heard = server.await.unwrap();
        let said = |on| format!(r#"{{"type":"set_guest_control","on":{on}}}"#);
        assert_eq!(heard[1..3], [said(true), said(false)]);
        // Every other room goes by the other choice.
        assert_eq!(lt.set_allow_guests(true).await, CONTROL_KEY);
    }

    /// A server that opens a room for whoever connects, and what it was told until they left.
    async fn one_room() -> (String, tokio::task::JoinHandle<Vec<String>>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}/ws", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
            let mut heard = Vec::new();
            while let Some(Ok(Message::Text(line))) = ws.next().await {
                // They come when the clock says, between any two of the others.
                if line.contains(r#""ping""#) {
                    continue;
                }
                if heard.is_empty() {
                    let made = r#"{"type":"room_created","room_code":"ABC","user_id":"me","session_token":"t",
                        "state":{"room_code":"ABC","host_id":"me","users":[{"user_id":"me","username":"Me",
                        "is_host":true,"is_connected":true}],"current_track":null,"is_playing":false,
                        "position_ms":0,"last_update_ms":0,"volume":1.0,"queue":[]}}"#;
                    ws.send(Message::Text(made.into())).await.unwrap();
                }
                heard.push(line);
                if heard.last().unwrap().contains("leave_room") {
                    break;
                }
            }
            heard
        });
        (url, server)
    }

    #[tokio::test]
    async fn a_friends_face_is_worn_until_one_is_picked() {
        let front = crate::host::App::new(crate::boot::tests::NoWindow);
        let (lt, _sync) = LtSession::new(front, String::new(), false, false, Face::default());
        let tint = |n| Face { tint: Some(n), ..Face::default() };
        for n in [3, 5] {
            lt.wear_unless_picked(tint(n)).await;
            assert_eq!(lt.inner.lock().await.face, tint(n));
        }
        // Picked: also when it is the very face that was worn.
        for n in [1, 5] {
            lt.set_face(tint(n)).await;
            lt.wear_unless_picked(tint(3)).await;
            assert_eq!(lt.inner.lock().await.face, tint(n));
        }
    }

    #[tokio::test]
    async fn no_addresses_is_an_error_not_a_hang() {
        assert!(connect_first(&[]).await.is_err());
    }
}

/// Exponential backoff, capped at 32s (context/19 Part B §1: the client's real ceiling).
pub(crate) fn backoff_delay(attempt: u32) -> Duration {
    let shift = attempt.clamp(1, 6) - 1; // 0..=5 → 1,2,4,8,16,32
    Duration::from_secs(1u64 << shift)
}
