//! Limusic "Listen Together" sync server. A self-hosted WebSocket hub that relays small playback
//! control messages between a host and guests — audio never touches it; every client streams
//! direct from YouTube (context/19). Host-authoritative, server-extrapolated position.
//!
//! Plain `ws://` on `0.0.0.0:PORT` (default 8080). TLS is terminated by whatever you front it with
//! (Tailscale Funnel / Cloudflare Tunnel), so there's none here.
//!
//! ponytail: one global `Mutex<HashMap<room, Room>>`. If it ever needs to scale, shard by room.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use futures_util::{SinkExt, StreamExt};
use listen_protocol::{
    ClientMessage, Face, Playback, PlaybackKind, RoomState, ServerMessage, Suggestion, Track, User,
};
use rand::Rng;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, Mutex, Notify};
use tokio_tungstenite::tungstenite::Message;

/// How long a dropped participant's slot (and session token) survives for reconnection.
const RECONNECT_GRACE: Duration = Duration::from_secs(120);
/// How long a dropped host keeps the role before it moves to someone connected. Long enough to
/// ride out a network blip (the client reconnects within seconds), short enough that a room isn't
/// left without anyone driving it.
const HOST_GRACE: Duration = Duration::from_secs(20);
/// How often expired slots and hosts are swept. Bounds how late a handoff can be.
const SWEEP_EVERY: Duration = Duration::from_secs(5);
const MAX_USERS_PER_ROOM: usize = 50;
/// Rooms the server holds at once. The default server is public, and every room is memory.
const MAX_ROOMS: usize = 1000;
/// Upcoming tracks a room keeps. The client sends at most 50.
const MAX_QUEUE: usize = 50;
/// Largest message accepted. A full 50-track queue is ~40 KiB; tungstenite's default is 64 MiB.
const MAX_MESSAGE: usize = 256 * 1024;
/// Longest a track's texts may be together. A real one is a few hundred bytes.
const MAX_TRACK: usize = 4 * 1024;
/// Guests' songs a room holds until its host's app takes them, as JSON: about 2,000. The app takes
/// each at once, so they only add up behind a big add or a host whose socket is down.
const MAX_SUGGESTED: usize = 1024 * 1024;
/// Most one client may have waiting to be sent. Twice what a host coming back to a full room is
/// sent, so only a client that stopped reading gets there.
const MAX_BACKLOG: usize = 4 * 1024 * 1024;
/// The same for all clients together. Past it, whoever has more than [`SMALL_BACKLOG`] waiting goes.
const MAX_BACKLOG_ALL: usize = 512 * 1024 * 1024;
const SMALL_BACKLOG: usize = 64 * 1024;
/// What a queued message costs on top of its text.
const QUEUED_COST: usize = 128;
/// A connection that sends nothing for this long is dropped. Clients ping every 25s.
const IDLE_LIMIT: Duration = Duration::from_secs(90);
/// Device link rooms held at once. Counted apart from [`MAX_ROOMS`], so linked desktops can never
/// lock anyone out of Listen Together. ponytail: a link room holds up to a 50-track queue
/// (~40 KiB) and a [`MAX_LINK_STATUS`] status, so the worst case is ~210 MB on the owner's laptop;
/// raise it only with a bigger host.
const MAX_LINK_ROOMS: usize = 2000;
/// Largest `link_status` kept. The player's queue window (~120 rows) is about half of it.
const MAX_LINK_STATUS: usize = 64 * 1024;
const MAX_LINK_DEVICES: usize = 8;
/// A link room with no device connected is forgotten after this. Its devices just join again.
const LINK_IDLE_TTL: Duration = Duration::from_secs(12 * 60 * 60);
/// How long a pairing code can be claimed.
const PAIR_TTL: Duration = Duration::from_secs(120);
/// Pairing claims one connection may make, right or wrong.
const MAX_PAIR_CLAIMS: u8 = 3;
/// Link rooms live in the same map as Listen Together rooms, under this prefix plus the secret.
/// No room code contains `:`, so the two can't collide.
const LINK_PREFIX: &str = "link:";
/// Room code alphabet — no `I`/`O` to avoid confusion (context/19 §2.2).
const CODE_ALPHABET: &[u8] = b"1234567890QWERTYUPASDFGHJKLZXCVBNM";

/// What every client together has waiting to be sent.
static BACKLOG_ALL: AtomicUsize = AtomicUsize::new(0);

/// A client's way out. Messages wait as the JSON the socket gets, so a broadcast is one string
/// however many read it, and they are counted: a client that sends requests and never reads the
/// answers would otherwise fill the server's memory within a second.
#[derive(Clone)]
struct Tx {
    queue: mpsc::UnboundedSender<Queued>,
    backlog: Arc<Backlog>,
}

#[derive(Default)]
struct Backlog {
    bytes: AtomicUsize,
    /// Told when the client is too far behind. Its connection ends rather than skip a message: the
    /// app reconnects by itself and gets the whole room again.
    full: Notify,
}

/// A message waiting for its client, counted until it is sent or dropped with the connection.
struct Queued {
    text: Arc<str>,
    backlog: Arc<Backlog>,
}

impl Drop for Queued {
    fn drop(&mut self) {
        let cost = self.text.len() + QUEUED_COST;
        self.backlog.bytes.fetch_sub(cost, Ordering::Relaxed);
        BACKLOG_ALL.fetch_sub(cost, Ordering::Relaxed);
    }
}

impl Tx {
    fn new() -> (Tx, mpsc::UnboundedReceiver<Queued>) {
        let (queue, rx) = mpsc::unbounded_channel();
        (Tx { queue, backlog: Arc::default() }, rx)
    }

    fn send(&self, msg: ServerMessage) {
        self.send_text(msg.to_json().into());
    }

    fn send_text(&self, text: Arc<str>) {
        let cost = text.len() + QUEUED_COST;
        let waiting = self.backlog.bytes.fetch_add(cost, Ordering::Relaxed);
        let all = BACKLOG_ALL.fetch_add(cost, Ordering::Relaxed);
        // From here on its drop takes the cost off again, wherever that happens.
        let queued = Queued { text, backlog: self.backlog.clone() };
        if waiting + cost > MAX_BACKLOG || (all + cost > MAX_BACKLOG_ALL && waiting > SMALL_BACKLOG)
        {
            self.backlog.full.notify_one();
            return;
        }
        // Fails once the connection is gone; the cleanup path removes the client.
        let _ = self.queue.send(queued);
    }
}

/// A guest's song the host's app hasn't answered yet.
struct Waiting {
    from_user_id: String,
    /// The `suggestion_received` line, kept to send again to a host that comes back.
    line: Arc<str>,
}

struct Peer {
    username: String,
    face: Face,
    tx: Tx,
    connected: bool,
    session_token: String,
    disconnected_at: Option<Instant>,
}

/// A joiner awaiting host approval (not yet a room member).
struct Pending {
    username: String,
    face: Face,
    tx: Tx,
}

struct Room {
    /// In a link room: the device that is playing, or played last (`""` before anyone has).
    host_id: String,
    peers: HashMap<String, Peer>,
    pending: HashMap<String, Pending>,
    suggestions: HashMap<String, Waiting>,
    current_track: Option<Track>,
    is_playing: bool,
    position_ms: i64,
    last_update_ms: i64,
    volume: f64,
    queue: Vec<Track>,
    /// A device link room: keyed by a secret, no approval step, host = the playing device.
    link: bool,
    /// Link rooms: since when no device has been connected (set by the sweep).
    idle_since: Option<Instant>,
    /// Link rooms: the live pairing code and when it expires. One per room.
    pair: Option<(String, Instant)>,
    /// Link rooms: the player's last `link_status` (its queue), kept unread for devices that join.
    status: Option<serde_json::Value>,
    /// Listen Together: the host forwards guests' controls to itself (#603). Off on every host
    /// change: the new host's app may predate it, and would ignore what reached it.
    guest_control: bool,
    /// Listen Together: the host's shuffle and repeat, for guests let in later.
    shuffle: bool,
    repeat: String,
}

impl Room {
    fn empty(link: bool) -> Room {
        Room {
            host_id: String::new(),
            peers: HashMap::new(),
            pending: HashMap::new(),
            suggestions: HashMap::new(),
            current_track: None,
            is_playing: false,
            position_ms: 0,
            last_update_ms: 0,
            volume: 1.0,
            queue: Vec::new(),
            link,
            idle_since: None,
            pair: None,
            status: None,
            guest_control: false,
            shuffle: false,
            repeat: String::new(),
        }
    }

    fn wire_users(&self) -> Vec<User> {
        self.peers
            .iter()
            .map(|(id, p)| User {
                user_id: id.clone(),
                username: p.username.clone(),
                is_host: *id == self.host_id,
                is_connected: p.connected,
                face: p.face.clone(),
            })
            .collect()
    }

    fn wire_state(&self, code: &str) -> RoomState {
        RoomState {
            // A link room's key holds its secret: never echo it.
            room_code: if self.link { String::new() } else { code.to_string() },
            host_id: self.host_id.clone(),
            users: self.wire_users(),
            current_track: self.current_track.clone(),
            is_playing: self.is_playing,
            position_ms: self.position_ms,
            last_update_ms: self.last_update_ms,
            volume: self.volume,
            queue: self.queue.clone(),
            guest_control: self.guest_control,
            shuffle: self.shuffle,
            repeat: self.repeat.clone(),
        }
    }

    /// Send to every connected peer except `except`.
    fn broadcast(&self, msg: &ServerMessage, except: Option<&str>) {
        let line: Arc<str> = msg.to_json().into();
        for (id, p) in &self.peers {
            if p.connected && Some(id.as_str()) != except {
                p.tx.send_text(line.clone());
            }
        }
    }

    fn send_to(&self, uid: &str, msg: ServerMessage) {
        if let Some(p) = self.peers.get(uid) {
            p.tx.send(msg);
        }
    }

    fn is_host(&self, uid: &str) -> bool {
        self.host_id == uid
    }

    /// Pick any connected non-host peer to promote (for host handoff). None if nobody's around.
    fn any_connected_other(&self, besides: &str) -> Option<String> {
        self.peers
            .iter()
            .find(|(id, p)| p.connected && id.as_str() != besides)
            .map(|(id, _)| id.clone())
    }

    /// Hand the host role to `id` and tell everyone.
    fn set_host(&mut self, id: String) {
        // A new player's queue is its own, which it sends next.
        if self.host_id != id {
            self.status = None;
        }
        self.host_id = id.clone();
        // Clients drop it on `host_changed` too, and a new host that wants it sets it again.
        self.guest_control = false;
        self.broadcast(&ServerMessage::HostChanged { host_id: id }, None);
        self.brief_host();
    }

    /// (Re)send the host everything only a host can act on. Join requests and guest adds are sent
    /// to whoever was host when they arrived, so a host change, or a host whose socket was down,
    /// would otherwise leave a joiner waiting forever and drop the add without a word. The client
    /// ignores a join request it already lists, and a re-sent add lands on its earlier copy.
    fn brief_host(&self) {
        for (id, p) in &self.pending {
            self.send_to(
                &self.host_id,
                ServerMessage::JoinRequest {
                    user_id: id.clone(),
                    username: p.username.clone(),
                    face: p.face.clone(),
                },
            );
        }
        if let Some(host) = self.peers.get(&self.host_id) {
            for s in self.suggestions.values() {
                host.tx.send_text(s.line.clone());
            }
        }
    }

    /// A joiner gave up (cancelled, or their socket dropped) before the host answered. Without
    /// this the host keeps a request row that approving can never clear.
    fn drop_pending(&mut self, id: &str) -> bool {
        if self.pending.remove(id).is_none() {
            return false;
        }
        self.send_to(&self.host_id, ServerMessage::UserLeft { user_id: id.to_string() });
        true
    }

    /// `name`, or `name 2` when somebody here goes by it: songs say who added them by name. Someone
    /// whose socket is down doesn't count, since that is mostly the same person coming back.
    fn free_name(&self, name: String) -> String {
        let taken = |n: &str| {
            self.peers.values().any(|p| p.connected && p.username == n)
                || self.pending.values().any(|p| p.username == n)
        };
        if !taken(&name) {
            return name;
        }
        (2..).map(|i| format!("{name} {i}")).find(|n| !taken(n)).unwrap()
    }

    /// Is there a host who can actually answer a join request right now?
    fn host_is_reachable(&self) -> bool {
        self.peers.get(&self.host_id).map(|p| p.connected).unwrap_or(false)
    }

    /// Stop the clock where the music is now: the position becomes the live one, paused.
    fn freeze(&mut self) {
        let now = now_ms();
        self.position_ms = RoomState {
            is_playing: self.is_playing,
            position_ms: self.position_ms,
            last_update_ms: self.last_update_ms,
            ..Default::default()
        }
        .live_position_ms(now);
        self.is_playing = false;
        self.last_update_ms = now;
    }

    /// Link rooms: the player is gone for good (unlinked or left), so nobody is playing.
    fn clear_host(&mut self) {
        self.host_id.clear();
        self.freeze();
    }

    /// The pairing code, if it hasn't expired.
    fn live_pair(&self, now: Instant) -> Option<&str> {
        self.pair.as_ref().filter(|(_, until)| *until > now).map(|(c, _)| c.as_str())
    }
}

#[derive(Default)]
struct Server {
    rooms: Mutex<HashMap<String, Room>>,
}

fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

fn gen_code(len: usize) -> String {
    let mut rng = rand::thread_rng();
    (0..len).map(|_| CODE_ALPHABET[rng.gen_range(0..CODE_ALPHABET.len())] as char).collect()
}

fn gen_user_id() -> String {
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    format!("user_{}_{}", nanos, rand::thread_rng().gen_range(0..10000))
}

fn gen_token() -> String {
    let bytes: [u8; 16] = rand::thread_rng().gen();
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// A link secret: 32 random bytes in base64url without padding is 43 chars; allow up to 64.
fn valid_secret(s: &str) -> bool {
    (43..=64).contains(&s.len())
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn oversized(t: &Track) -> bool {
    let optional = |s: &Option<String>| s.as_ref().map_or(0, String::len);
    t.id.len() + t.title.len() + t.artist.len() + optional(&t.thumbnail) + optional(&t.queued_by)
        > MAX_TRACK
}

fn err(code: &str, message: &str) -> ServerMessage {
    ServerMessage::Error { code: code.into(), message: message.into() }
}

impl Server {
    /// Handle one decoded message. `uid`/`room_code` track this connection's identity and are
    /// updated in place as it creates/joins/reconnects. `claims` counts its pairing claims.
    async fn dispatch(
        &self,
        cm: ClientMessage,
        tx: &Tx,
        uid: &mut Option<String>,
        room_code: &mut Option<String>,
        claims: &mut u8,
    ) {
        // One identity per connection. The client opens a fresh socket for every create, join and
        // reconnect; a second one here would orphan the first: its slot stays `connected` and
        // nothing ever closes that room.
        if uid.is_some()
            && matches!(
                cm,
                ClientMessage::CreateRoom { .. }
                    | ClientMessage::JoinRoom { .. }
                    | ClientMessage::Reconnect { .. }
                    | ClientMessage::JoinLink { .. }
                    | ClientMessage::PairClaim { .. }
            )
        {
            tx.send(err("already_in_room", "Leave this room first."));
            return;
        }
        match cm {
            ClientMessage::Ping => {
                tx.send(ServerMessage::Pong { server_time_ms: now_ms() });
            }

            ClientMessage::CreateRoom { username, face } => {
                let mut rooms = self.rooms.lock().await;
                if rooms.values().filter(|r| !r.link).count() >= MAX_ROOMS {
                    tx.send(err("server_full", "The server is full, try again later."));
                    return;
                }
                let code = loop {
                    let c = gen_code(8);
                    if !rooms.contains_key(&c) {
                        break c;
                    }
                };
                let user_id = gen_user_id();
                let token = gen_token();
                let mut peers = HashMap::new();
                peers.insert(
                    user_id.clone(),
                    Peer {
                        username: sanitize(&username),
                        face,
                        tx: tx.clone(),
                        connected: true,
                        session_token: token.clone(),
                        disconnected_at: None,
                    },
                );
                let room = Room { host_id: user_id.clone(), peers, ..Room::empty(false) };
                let state = room.wire_state(&code);
                rooms.insert(code.clone(), room);
                *uid = Some(user_id.clone());
                *room_code = Some(code.clone());
                tx.send(ServerMessage::RoomCreated {
                    room_code: code,
                    user_id,
                    session_token: token,
                    state,
                });
            }

            ClientMessage::JoinRoom { room_code: code, username, face } => {
                let code = code.trim().to_uppercase();
                let mut rooms = self.rooms.lock().await;
                let Some(room) = rooms.get_mut(&code).filter(|r| !r.link) else {
                    tx.send(err("room_not_found", "No room with that code."));
                    return;
                };
                // No reachable host means nobody can ever approve this request — say so instead of
                // parking the joiner on "waiting for the host" forever.
                if !room.host_is_reachable() {
                    tx.send(err("host_unavailable", "The host isn't in that room right now."));
                    return;
                }
                if room.peers.len() + room.pending.len() >= MAX_USERS_PER_ROOM {
                    tx.send(err("room_full", "That room is full."));
                    return;
                }
                let user_id = gen_user_id();
                let username = room.free_name(sanitize(&username));
                room.send_to(
                    &room.host_id,
                    ServerMessage::JoinRequest {
                        user_id: user_id.clone(),
                        username: username.clone(),
                        face: face.clone(),
                    },
                );
                room.pending.insert(user_id.clone(), Pending { username, face, tx: tx.clone() });
                *uid = Some(user_id);
                *room_code = Some(code);
            }

            ClientMessage::ApproveJoin { user_id: joiner } => {
                let (Some(me), Some(code)) = (uid.clone(), room_code.clone()) else { return };
                let mut rooms = self.rooms.lock().await;
                let Some(room) = rooms.get_mut(&code) else { return };
                if !room.is_host(&me) {
                    tx.send(err("not_host", "Only the host can approve joins."));
                    return;
                }
                let Some(p) = room.pending.remove(&joiner) else { return };
                let token = gen_token();
                room.peers.insert(
                    joiner.clone(),
                    Peer {
                        username: p.username.clone(),
                        face: p.face.clone(),
                        tx: p.tx.clone(),
                        connected: true,
                        session_token: token.clone(),
                        disconnected_at: None,
                    },
                );
                // Normalize to the live position so the joiner seeks to where the host *is now*,
                // not where the host last reported (else they'd restart mid-song). context/19 §6.2.
                let now = now_ms();
                let mut state = room.wire_state(&code);
                state.position_ms = state.live_position_ms(now);
                state.last_update_ms = now;
                let user = User {
                    user_id: joiner.clone(),
                    username: p.username,
                    is_host: false,
                    is_connected: true,
                    face: p.face,
                };
                // The joiner gets the full state (their client resolves current_track + seeks to the
                // live position); everyone else just sees a new participant.
                p.tx.send(ServerMessage::JoinApproved {
                    user_id: joiner.clone(),
                    session_token: token,
                    state,
                });
                room.broadcast(&ServerMessage::UserJoined { user }, Some(&joiner));
            }

            ClientMessage::RejectJoin { user_id: joiner } => {
                let (Some(me), Some(code)) = (uid.clone(), room_code.clone()) else { return };
                let mut rooms = self.rooms.lock().await;
                let Some(room) = rooms.get_mut(&code) else { return };
                if !room.is_host(&me) {
                    return;
                }
                if let Some(p) = room.pending.remove(&joiner) {
                    p.tx.send(ServerMessage::JoinRejected {
                        reason: "The host declined your request.".into(),
                    });
                }
            }

            ClientMessage::Playback(mut p) => {
                let (Some(me), Some(code)) = (uid.clone(), room_code.clone()) else { return };
                if p.track.iter().chain(p.queue.iter().flatten()).any(oversized) {
                    tx.send(err("too_large", "That song's details are too long to share."));
                    return;
                }
                let mut rooms = self.rooms.lock().await;
                let Some(room) = rooms.get_mut(&code) else { return };
                if !room.is_host(&me) {
                    if !room.link {
                        tx.send(err("not_host", "Only the host controls playback."));
                        return;
                    }
                    // Device link: a device that starts playing takes the room over, and the old
                    // player pauses when it hears `host_changed`. Anything else from a device
                    // that isn't playing is dropped without a word.
                    let takeover = p.kind == PlaybackKind::ChangeTrack && p.playing;
                    if !takeover || !room.peers.contains_key(&me) {
                        return;
                    }
                    room.set_host(me.clone());
                }
                if let Some(q) = p.queue.as_mut() {
                    q.truncate(MAX_QUEUE);
                }
                if let Some(shuffle) = p.shuffle {
                    room.shuffle = shuffle;
                }
                // Kept for joiners, so only a mode name: anything longer is dropped, not stored.
                p.repeat = p.repeat.take().filter(|r| r.len() <= 3);
                if let Some(repeat) = &p.repeat {
                    room.repeat = repeat.clone();
                }
                // The host says when it was there: one message slower than the rest does not put the
                // room behind. An app that says nothing, or nonsense, was there just now.
                let now = now_ms();
                let at = Some(p.server_time_ms).filter(|t| (now - 3000..=now + 500).contains(t));
                let at = at.unwrap_or(now);
                if !matches!(p.kind, PlaybackKind::SyncQueue | PlaybackKind::SetVolume) {
                    p.server_time_ms = at;
                }
                match p.kind {
                    PlaybackKind::Play => {
                        room.is_playing = true;
                        room.position_ms = p.position_ms;
                        room.last_update_ms = at;
                    }
                    PlaybackKind::Pause => {
                        room.is_playing = false;
                        room.position_ms = p.position_ms;
                        room.last_update_ms = at;
                    }
                    PlaybackKind::Seek => {
                        room.position_ms = p.position_ms;
                        room.last_update_ms = at;
                    }
                    PlaybackKind::ChangeTrack => {
                        room.current_track = p.track.clone();
                        room.position_ms = p.position_ms;
                        room.is_playing = p.playing;
                        room.last_update_ms = at;
                        if let Some(q) = &p.queue {
                            room.queue = q.clone();
                        }
                    }
                    PlaybackKind::SyncQueue => {
                        if let Some(q) = &p.queue {
                            room.queue = q.clone();
                        }
                    }
                    PlaybackKind::SetVolume => {
                        room.volume = p.volume;
                    }
                }
                // Host already applied it locally; broadcast to guests only (no echo).
                room.broadcast(&ServerMessage::SyncPlayback(p), Some(&me));
            }

            ClientMessage::RequestSync => {
                let (Some(me), Some(code)) = (uid.clone(), room_code.clone()) else { return };
                let rooms = self.rooms.lock().await;
                let Some(room) = rooms.get(&code) else { return };
                if !room.peers.contains_key(&me) {
                    return; // a joiner still awaiting approval doesn't get the room's state
                }
                // Normalize to the live position so the requester seeks to the right spot.
                let now = now_ms();
                let mut state = room.wire_state(&code);
                state.position_ms = state.live_position_ms(now);
                state.last_update_ms = now;
                tx.send(ServerMessage::SyncState { state });
            }

            ClientMessage::Suggest { track } => {
                let (Some(me), Some(code)) = (uid.clone(), room_code.clone()) else { return };
                let mut rooms = self.rooms.lock().await;
                let Some(room) = rooms.get_mut(&code) else { return };
                if room.is_host(&me) {
                    return; // host adds tracks directly
                }
                let Some(peer) = room.peers.get(&me) else { return };
                if oversized(&track) {
                    tx.send(err("too_large", "That song's details are too long to share."));
                    return;
                }
                let id = gen_token();
                let suggestion = Suggestion {
                    id: id.clone(),
                    from_user_id: me.clone(),
                    from_username: peer.username.clone(),
                    track,
                };
                let line: Arc<str> =
                    ServerMessage::SuggestionReceived { suggestion }.to_json().into();
                let waiting: usize = room.suggestions.values().map(|s| s.line.len()).sum();
                if waiting + line.len() > MAX_SUGGESTED {
                    tx.send(err("too_many", "Too many songs are waiting for the host."));
                    return;
                }
                if let Some(host) = room.peers.get(&room.host_id) {
                    host.tx.send_text(line.clone());
                }
                room.suggestions.insert(id, Waiting { from_user_id: me, line });
            }

            ClientMessage::ApproveSuggestion { id } => {
                let (Some(me), Some(code)) = (uid.clone(), room_code.clone()) else { return };
                let mut rooms = self.rooms.lock().await;
                let Some(room) = rooms.get_mut(&code) else { return };
                if !room.is_host(&me) {
                    return;
                }
                // The host client does the actual queueing (it owns the playback queue) and will
                // broadcast a SyncQueue; here we just drop the pending suggestion and notify the
                // suggester.
                if let Some(s) = room.suggestions.remove(&id) {
                    room.send_to(&s.from_user_id, ServerMessage::SuggestionApproved { id });
                }
            }

            ClientMessage::RejectSuggestion { id } => {
                let (Some(me), Some(code)) = (uid.clone(), room_code.clone()) else { return };
                let mut rooms = self.rooms.lock().await;
                let Some(room) = rooms.get_mut(&code) else { return };
                if !room.is_host(&me) {
                    return;
                }
                if let Some(s) = room.suggestions.remove(&id) {
                    room.send_to(
                        &s.from_user_id,
                        ServerMessage::SuggestionRejected {
                            id,
                            reason: "The host declined your suggestion.".into(),
                        },
                    );
                }
            }

            ClientMessage::KickUser { user_id: target } => {
                let (Some(me), Some(code)) = (uid.clone(), room_code.clone()) else { return };
                let mut rooms = self.rooms.lock().await;
                let Some(room) = rooms.get_mut(&code) else { return };
                // In a link room this is Unlink, and any linked device may do it.
                let allowed =
                    if room.link { room.peers.contains_key(&me) } else { room.is_host(&me) };
                if !allowed || target == me {
                    return;
                }
                if let Some(p) = room.peers.remove(&target) {
                    let reason =
                        if room.link { "unlinked" } else { "The host removed you from the room." };
                    p.tx.send(ServerMessage::Kicked { reason: reason.into() });
                    if room.host_id == target {
                        room.clear_host();
                    }
                    room.broadcast(&ServerMessage::UserLeft { user_id: target }, None);
                }
            }

            ClientMessage::TransferHost { user_id: target } => {
                let (Some(me), Some(code)) = (uid.clone(), room_code.clone()) else { return };
                let mut rooms = self.rooms.lock().await;
                let Some(room) = rooms.get_mut(&code) else { return };
                // Not to someone whose socket is down: the room would have a host nobody can
                // reach, and joins are refused until they come back or their slot expires.
                if !room.is_host(&me) || !room.peers.get(&target).is_some_and(|p| p.connected) {
                    return;
                }
                room.set_host(target);
            }

            ClientMessage::Reconnect { session_token } => {
                let mut rooms = self.rooms.lock().await;
                // Find the room + user owning this token. Listen Together rooms only: a link
                // device's slot is reached by its secret, never by a token.
                let found = rooms.iter_mut().filter(|(_, r)| !r.link).find_map(|(code, room)| {
                    room.peers
                        .iter()
                        .find(|(_, p)| p.session_token == session_token)
                        .map(|(id, _)| (code.clone(), id.clone()))
                });
                let Some((code, user_id)) = found else {
                    tx.send(err("session_expired", "Your session has expired."));
                    return;
                };
                let room = rooms.get_mut(&code).unwrap();
                {
                    let peer = room.peers.get_mut(&user_id).unwrap();
                    peer.tx = tx.clone();
                    peer.connected = true;
                    peer.disconnected_at = None;
                }
                let is_host = room.is_host(&user_id);
                let now = now_ms();
                let mut state = room.wire_state(&code);
                state.position_ms = state.live_position_ms(now);
                state.last_update_ms = now;
                tx.send(ServerMessage::Reconnected { user_id: user_id.clone(), is_host, state });
                room.broadcast(
                    &ServerMessage::UserReconnected { user_id: user_id.clone() },
                    Some(&user_id),
                );
                if is_host {
                    room.brief_host();
                }
                *uid = Some(user_id);
                *room_code = Some(code);
            }

            ClientMessage::LeaveRoom => {
                if let (Some(me), Some(code)) = (uid.take(), room_code.take()) {
                    let mut rooms = self.rooms.lock().await;
                    self.remove_member(&mut rooms, &code, &me);
                }
            }

            ClientMessage::JoinLink { secret, device_id, name } => {
                if !valid_secret(&secret) {
                    tx.send(err("bad_secret", "That link isn't valid."));
                    return;
                }
                let key = format!("{LINK_PREFIX}{secret}");
                let device_id = sanitize(&device_id);
                let name = sanitize(&name);
                let mut rooms = self.rooms.lock().await;
                if !rooms.contains_key(&key) {
                    if rooms.values().filter(|r| r.link).count() >= MAX_LINK_ROOMS {
                        tx.send(err("server_full", "The server is full, try again later."));
                        return;
                    }
                    rooms.insert(key.clone(), Room::empty(true));
                }
                let room = rooms.get_mut(&key).unwrap();
                if let Some(peer) = room.peers.get_mut(&device_id) {
                    // The same device on a new socket: the old one's close is ignored later
                    // (`handle_disconnect` checks the channel).
                    peer.tx = tx.clone();
                    peer.connected = true;
                    peer.disconnected_at = None;
                    peer.username = name;
                    room.broadcast(
                        &ServerMessage::UserReconnected { user_id: device_id.clone() },
                        Some(&device_id),
                    );
                } else {
                    if room.peers.len() >= MAX_LINK_DEVICES {
                        tx.send(err("room_full", "Too many devices are linked."));
                        return;
                    }
                    room.peers.insert(
                        device_id.clone(),
                        Peer {
                            username: name.clone(),
                            face: Face::default(),
                            tx: tx.clone(),
                            connected: true,
                            // Never sent, and `Reconnect` skips link rooms; an empty token here
                            // would let `reconnect{session_token:""}` take this slot.
                            session_token: gen_token(),
                            disconnected_at: None,
                        },
                    );
                    let user = User {
                        user_id: device_id.clone(),
                        username: name,
                        is_host: room.is_host(&device_id),
                        is_connected: true,
                        face: Face::default(),
                    };
                    room.broadcast(&ServerMessage::UserJoined { user }, Some(&device_id));
                }
                let now = now_ms();
                let mut state = room.wire_state(&key);
                state.position_ms = state.live_position_ms(now);
                state.last_update_ms = now;
                tx.send(ServerMessage::LinkJoined { state, status: room.status.clone() });
                *uid = Some(device_id);
                *room_code = Some(key);
            }

            ClientMessage::Remote { action, to } => {
                let (Some(me), Some(code)) = (uid.clone(), room_code.clone()) else { return };
                let rooms = self.rooms.lock().await;
                let Some(room) = rooms.get(&code) else { return };
                if !room.peers.contains_key(&me) {
                    return;
                }
                if !room.link {
                    // Listen Together: a guest's control, for the host's app to run and broadcast
                    // like its own, so the host stays the only clock (#603).
                    if room.is_host(&me) {
                        return;
                    }
                    if !room.guest_control {
                        tx.send(err("not_host", "Only the host controls playback."));
                    } else if room.host_is_reachable() {
                        room.send_to(&room.host_id, ServerMessage::Remote { from: me, action });
                    }
                    return;
                }
                // Forwarded, not applied (nor read): the device runs it and publishes the result.
                let named = to.is_some();
                let target = to.unwrap_or_else(|| room.host_id.clone());
                if target == me || !room.peers.get(&target).is_some_and(|p| p.connected) {
                    tx.send(if named {
                        err("no_device", "That device isn't online.")
                    } else {
                        err("no_player", "No other device is playing right now.")
                    });
                    return;
                }
                room.send_to(&target, ServerMessage::Remote { from: me, action });
            }

            ClientMessage::SetGuestControl { on } => {
                let (Some(me), Some(code)) = (uid.clone(), room_code.clone()) else { return };
                let mut rooms = self.rooms.lock().await;
                let Some(room) = rooms.get_mut(&code) else { return };
                if room.link || !room.is_host(&me) || room.guest_control == on {
                    return;
                }
                room.guest_control = on;
                room.broadcast(&ServerMessage::GuestControl { on }, Some(&me));
            }

            ClientMessage::SetFace { face } => {
                let (Some(me), Some(code)) = (uid.clone(), room_code.clone()) else { return };
                let mut rooms = self.rooms.lock().await;
                let Some(room) = rooms.get_mut(&code).filter(|r| !r.link) else { return };
                let Some(peer) = room.peers.get_mut(&me).filter(|p| p.face != face) else { return };
                peer.face = face.clone();
                room.broadcast(&ServerMessage::UserFace { user_id: me.clone(), face }, Some(&me));
            }

            ClientMessage::LinkStatus { status } => {
                let (Some(me), Some(code)) = (uid.clone(), room_code.clone()) else { return };
                let mut rooms = self.rooms.lock().await;
                let Some(room) = rooms.get_mut(&code) else { return };
                // Only the player's queue is the room's; a takeover's status follows its track.
                if !room.link || !room.is_host(&me) || !room.peers.contains_key(&me) {
                    return;
                }
                if status.to_string().len() > MAX_LINK_STATUS {
                    tx.send(err("too_large", "The queue is too big to share."));
                    return;
                }
                room.status = Some(status.clone());
                room.broadcast(&ServerMessage::LinkStatus { status }, Some(&me));
            }

            ClientMessage::PairStart => {
                let (Some(me), Some(code)) = (uid.clone(), room_code.clone()) else { return };
                let mut rooms = self.rooms.lock().await;
                if !rooms.get(&code).is_some_and(|r| r.link && r.peers.contains_key(&me)) {
                    return;
                }
                let now = Instant::now();
                let pair = loop {
                    let c = gen_code(6);
                    if !rooms.values().any(|r| r.live_pair(now) == Some(c.as_str())) {
                        break c;
                    }
                };
                // A new code replaces the room's old one.
                rooms.get_mut(&code).unwrap().pair = Some((pair.clone(), now + PAIR_TTL));
                tx.send(ServerMessage::PairCode {
                    code: pair,
                    expires_in_s: PAIR_TTL.as_secs() as u32,
                });
            }

            ClientMessage::PairClaim { code } => {
                // ponytail: per-connection limit only; Tailscale Funnel gives every client the same IP, so a global claim rate is the upgrade if anyone brute-forces codes.
                if *claims >= MAX_PAIR_CLAIMS {
                    return;
                }
                *claims += 1;
                let code = code.trim().to_uppercase();
                let now = Instant::now();
                let mut rooms = self.rooms.lock().await;
                match rooms.iter_mut().find(|(_, r)| r.live_pair(now) == Some(code.as_str())) {
                    Some((key, room)) => {
                        room.pair = None; // single use
                        let secret = key[LINK_PREFIX.len()..].to_string();
                        tx.send(ServerMessage::Paired { secret });
                    }
                    None => {
                        tx.send(err("pair_code_invalid", "That code is wrong or expired."));
                    }
                }
            }
        }
    }

    /// Remove a member entirely (explicit leave, or reconnect grace expired) and tell the room.
    /// Handles host handoff and empty-room bookkeeping. An expired one was announced as
    /// disconnected before, but the apps keep that row for them to come back to: without
    /// `user_left` it stayed for as long as the room did, beside the same person's new one.
    fn remove_member(&self, rooms: &mut HashMap<String, Room>, code: &str, me: &str) {
        let Some(room) = rooms.get_mut(code) else { return };
        // Link rooms: no host handoff (the other devices aren't playing), and the room goes once
        // no device is left in it.
        if room.link {
            if room.peers.remove(me).is_some() {
                room.broadcast(&ServerMessage::UserLeft { user_id: me.to_string() }, None);
            }
            if room.host_id == me {
                room.clear_host();
            }
            if room.peers.is_empty() {
                rooms.remove(code);
            }
            return;
        }
        room.drop_pending(me);
        if room.peers.remove(me).is_some() {
            room.broadcast(&ServerMessage::UserLeft { user_id: me.to_string() }, None);
        }
        // Host left → hand off to any connected peer.
        if room.host_id == me {
            if let Some(next) = room.any_connected_other(me) {
                room.set_host(next);
            }
        }
        // Last member gone: nobody holds a session token for this room anymore, so it can never be
        // re-entered — only trap joiners. Close it, and turn away anyone still knocking.
        if room.peers.is_empty() {
            for (_, p) in room.pending.drain() {
                p.tx.send(ServerMessage::JoinRejected {
                    reason: "The host closed the session.".into(),
                });
            }
            rooms.remove(code);
            tracing::info!(room = %code, "room closed (last member left)");
        }
    }

    /// A socket dropped without leaving. Keep the slot for reconnection. A host keeps the role for
    /// [`HOST_GRACE`] before `cleanup` hands it on: handing it off at once moved it to a random
    /// guest on every network blip, and the host came back as a guest whose own playback was then
    /// overridden. Still bounded, so Metrolist's up-to-15-min dead zone (context/19 §4.7) stays
    /// fixed.
    async fn handle_disconnect(&self, uid: Option<String>, room_code: Option<String>, tx: &Tx) {
        let (Some(me), Some(code)) = (uid, room_code) else { return };
        let mut rooms = self.rooms.lock().await;
        let Some(room) = rooms.get_mut(&code) else { return };
        if room.drop_pending(&me) {
            return;
        }
        let Some(peer) = room.peers.get_mut(&me) else { return };
        // The user already reconnected on another socket, and this is the old one finally timing
        // out. Marking them disconnected would hand off their host role and, after the grace,
        // delete a live member who then silently stops getting the room's messages.
        if !peer.tx.queue.same_channel(&tx.queue) {
            return;
        }
        peer.connected = false;
        peer.disconnected_at = Some(Instant::now());
        room.broadcast(&ServerMessage::UserDisconnected { user_id: me.clone() }, Some(&me));
        // A link player that drops stops the music where it is. No `HOST_GRACE` handoff in link
        // rooms: the other devices aren't playing.
        if room.link && room.is_host(&me) && room.is_playing {
            room.freeze();
            let pause = Playback::at(PlaybackKind::Pause, room.position_ms);
            room.broadcast(&ServerMessage::SyncPlayback(pause), Some(&me));
        }
    }

    /// Sweep expired reconnection slots and empty rooms, and move the host role off a host who
    /// has been gone longer than [`HOST_GRACE`]. Link rooms instead keep their devices (the list
    /// is the user's devices), drop expired pairing codes, and go after [`LINK_IDLE_TTL`] with no
    /// device connected.
    async fn cleanup(&self, now: Instant) {
        let mut rooms = self.rooms.lock().await;
        let codes: Vec<String> = rooms.keys().cloned().collect();
        for code in codes {
            if rooms[&code].link {
                let room = rooms.get_mut(&code).unwrap();
                if room.live_pair(now).is_none() {
                    room.pair = None;
                }
                if room.peers.values().any(|p| p.connected) {
                    room.idle_since = None;
                } else if now - *room.idle_since.get_or_insert(now) > LINK_IDLE_TTL {
                    rooms.remove(&code);
                    tracing::info!("link room closed (idle)");
                }
                continue;
            }
            {
                let room = rooms.get_mut(&code).unwrap();
                let host_gone = room
                    .peers
                    .get(&room.host_id)
                    .and_then(|p| p.disconnected_at)
                    .is_some_and(|t| now - t > HOST_GRACE);
                if host_gone {
                    let host = room.host_id.clone();
                    if let Some(next) = room.any_connected_other(&host) {
                        room.set_host(next);
                    }
                }
            }
            // Collect peers past the grace window, then remove them via the shared path.
            let expired: Vec<String> = {
                let room = &rooms[&code];
                room.peers
                    .iter()
                    .filter(|(_, p)| {
                        !p.connected
                            && p.disconnected_at.map(|t| now - t > RECONNECT_GRACE).unwrap_or(false)
                    })
                    .map(|(id, _)| id.clone())
                    .collect()
            };
            for id in expired {
                // Drops the room too once the last slot expires (see `remove_member`).
                self.remove_member(&mut rooms, &code, &id);
            }
        }
    }
}

/// Trim + cap a user-supplied string (username), stripping control chars.
fn sanitize(s: &str) -> String {
    let cleaned: String = s.trim().chars().filter(|c| !c.is_control()).take(50).collect();
    if cleaned.is_empty() {
        "Guest".to_string()
    } else {
        cleaned
    }
}

async fn handle_conn(stream: TcpStream, server: Arc<Server>) {
    let config = tokio_tungstenite::tungstenite::protocol::WebSocketConfig {
        max_message_size: Some(MAX_MESSAGE),
        max_frame_size: Some(MAX_MESSAGE),
        ..Default::default()
    };
    let ws = match tokio_tungstenite::accept_async_with_config(stream, Some(config)).await {
        Ok(ws) => ws,
        Err(e) => {
            tracing::debug!(error = %e, "ws handshake failed");
            return;
        }
    };
    let (mut sink, mut read) = ws.split();
    let (tx, mut rx) = Tx::new();

    // Writer task: drain outbound messages to the socket.
    let writer = tokio::spawn(async move {
        while let Some(msg) = rx.recv().await {
            if sink.send(Message::Text(msg.text.to_string())).await.is_err() {
                break;
            }
        }
    });

    let mut uid: Option<String> = None;
    let mut room_code: Option<String> = None;
    let mut claims = 0u8;

    // Clients ping every 25s, so this much silence is a dead socket. Without a limit a half-open
    // one (the client slept or changed networks) holds its slot forever.
    loop {
        let next = tokio::select! {
            next = tokio::time::timeout(IDLE_LIMIT, read.next()) => next,
            _ = tx.backlog.full.notified() => {
                tracing::info!("dropped a client that stopped reading");
                break;
            }
        };
        let Ok(Some(next)) = next else { break };
        match next {
            Ok(Message::Text(t)) => match serde_json::from_str::<ClientMessage>(&t) {
                Ok(cm) => server.dispatch(cm, &tx, &mut uid, &mut room_code, &mut claims).await,
                Err(e) => tracing::debug!(error = %e, "bad client message"),
            },
            Ok(Message::Close(_)) | Err(_) => break,
            _ => {} // ping/pong/binary ignored (tungstenite auto-pongs)
        }
    }

    server.handle_disconnect(uid, room_code, &tx).await;
    writer.abort();
}

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info,sync_server=info".into()),
        )
        .init();

    let port: u16 = std::env::var("PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(8080);
    let addr = format!("0.0.0.0:{port}");
    let listener = TcpListener::bind(&addr).await.expect("bind");
    tracing::info!(%addr, "limusic-sync listening (plain ws — front with Tailscale/Cloudflare for wss)");

    let server = Arc::new(Server::default());

    // Background cleanup sweep.
    {
        let server = server.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(SWEEP_EVERY).await;
                server.cleanup(Instant::now()).await;
            }
        });
    }

    loop {
        match listener.accept().await {
            Ok((stream, _)) => {
                let server = server.clone();
                tokio::spawn(handle_conn(stream, server));
            }
            Err(e) => tracing::warn!(error = %e, "accept failed"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use listen_protocol::Playback;

    fn dummy_tx() -> (Tx, Rx) {
        let (tx, rx) = Tx::new();
        (tx, Rx(rx))
    }

    /// The other end of a [`Tx`], reading the lines back as messages.
    struct Rx(mpsc::UnboundedReceiver<Queued>);

    impl Rx {
        fn try_recv(&mut self) -> Result<ServerMessage, mpsc::error::TryRecvError> {
            self.0.try_recv().map(|q| serde_json::from_str(&q.text).unwrap())
        }
    }

    /// One connection as the dispatcher sees it: its channel plus the identity it has taken on.
    struct Conn {
        tx: Tx,
        rx: Rx,
        uid: Option<String>,
        code: Option<String>,
        claims: u8,
    }

    impl Conn {
        fn new() -> Self {
            let (tx, rx) = dummy_tx();
            Conn { tx, rx, uid: None, code: None, claims: 0 }
        }
        async fn send(&mut self, server: &Server, m: ClientMessage) {
            server.dispatch(m, &self.tx, &mut self.uid, &mut self.code, &mut self.claims).await;
        }
        fn drain(&mut self) -> Vec<ServerMessage> {
            std::iter::from_fn(|| self.rx.try_recv().ok()).collect()
        }
        fn id(&self) -> String {
            self.uid.clone().unwrap()
        }
    }

    /// A room with an approved guest. Returns (host, guest, guest's session token).
    async fn room_with_guest(server: &Server) -> (Conn, Conn, String) {
        let mut host = Conn::new();
        host.send(
            server,
            ClientMessage::CreateRoom { username: "host".into(), face: Face::default() },
        )
        .await;
        let mut guest = Conn::new();
        let room_code = host.code.clone().unwrap();
        guest
            .send(
                server,
                ClientMessage::JoinRoom {
                    room_code,
                    username: "guest".into(),
                    face: Face::default(),
                },
            )
            .await;
        host.send(server, ClientMessage::ApproveJoin { user_id: guest.id() }).await;
        let token = guest
            .drain()
            .into_iter()
            .find_map(|m| match m {
                ServerMessage::JoinApproved { session_token, .. } => Some(session_token),
                _ => None,
            })
            .expect("guest approved");
        host.drain();
        (host, guest, token)
    }

    fn song(title: &str) -> Track {
        Track {
            id: "dQw4w9WgXcQ".into(),
            title: title.into(),
            artist: "a".into(),
            thumbnail: None,
            duration_ms: 0,
            queued_by: None,
        }
    }

    /// A client that keeps asking for the room and never reads the answers: what waits for it stays
    /// under the cap, it is told to go, and its connection takes the count with it.
    #[tokio::test]
    async fn a_client_that_stops_reading_is_cut_off() {
        let server = Server::default();
        let (mut host, _guest, _) = room_with_guest(&server).await;
        let mut p = Playback::new(PlaybackKind::ChangeTrack);
        p.track = Some(song(&"t".repeat(MAX_TRACK - 100)));
        host.send(&server, ClientMessage::Playback(p)).await;
        for _ in 0..2 * MAX_BACKLOG / MAX_TRACK {
            host.send(&server, ClientMessage::RequestSync).await;
        }
        let backlog = host.tx.backlog.clone();
        let waiting = backlog.bytes.load(Ordering::Relaxed);
        assert!((MAX_BACKLOG / 2..=MAX_BACKLOG).contains(&waiting), "{waiting}");
        tokio::time::timeout(Duration::from_secs(1), backlog.full.notified()).await.unwrap();
        drop(host.rx);
        assert_eq!(backlog.bytes.load(Ordering::Relaxed), 0);
    }

    /// Guests' songs stop piling up while the host is away, and the ones kept still all reach it.
    #[tokio::test]
    async fn waiting_songs_and_track_texts_are_capped() {
        let server = Server::default();
        let (host, mut guest, _) = room_with_guest(&server).await;
        let code = host.code.clone().unwrap();
        let token = server.rooms.lock().await[&code].peers[&host.id()].session_token.clone();

        let huge = song(&"t".repeat(MAX_TRACK));
        guest.send(&server, ClientMessage::Suggest { track: huge.clone() }).await;
        assert_eq!(error_code(&guest.drain()), Some("too_large"));

        server.handle_disconnect(host.uid.clone(), host.code.clone(), &host.tx).await;
        guest.drain();
        let title = "t".repeat(MAX_TRACK / 2);
        while guest.drain().is_empty() {
            guest.send(&server, ClientMessage::Suggest { track: song(&title) }).await;
        }
        let kept = server.rooms.lock().await[&code].suggestions.len();
        assert!((100..=MAX_SUGGESTED / title.len()).contains(&kept), "{kept}");

        let mut back = Conn::new();
        back.send(&server, ClientMessage::Reconnect { session_token: token }).await;
        let got = back.drain();
        let songs = got.iter().filter(|m| matches!(m, ServerMessage::SuggestionReceived { .. }));
        assert_eq!(songs.count(), kept);

        let mut p = Playback::new(PlaybackKind::SyncQueue);
        p.queue = Some(vec![huge]);
        back.send(&server, ClientMessage::Playback(p)).await;
        assert_eq!(error_code(&back.drain()), Some("too_large"));
        assert!(server.rooms.lock().await[&code].queue.is_empty());
    }

    /// #603: a guest's control reaches the host only while the host allows it, and a host change
    /// takes that away until the new host allows it again.
    #[tokio::test]
    async fn guest_control_goes_to_the_host_while_allowed() {
        let server = Server::default();
        let (mut host, mut guest, _) = room_with_guest(&server).await;
        let code = host.code.clone().unwrap();
        let next =
            || ClientMessage::Remote { action: serde_json::json!({"kind": "next"}), to: None };

        guest.send(&server, next()).await;
        assert_eq!(error_code(&guest.drain()), Some("not_host"));
        assert!(host.drain().is_empty());

        // Only the host can allow it.
        guest.send(&server, ClientMessage::SetGuestControl { on: true }).await;
        assert!(!server.rooms.lock().await[&code].guest_control);

        host.send(&server, ClientMessage::SetGuestControl { on: true }).await;
        let got = guest.drain();
        assert!(
            got.iter().any(|m| matches!(m, ServerMessage::GuestControl { on: true })),
            "{got:?}"
        );
        guest.send(&server, next()).await;
        let got = host.drain();
        assert!(
            got.iter()
                .any(|m| matches!(m, ServerMessage::Remote { from, .. } if *from == guest.id())),
            "{got:?}"
        );

        // Someone let in later reads it from the room state.
        let mut late = Conn::new();
        late.send(
            &server,
            ClientMessage::JoinRoom {
                room_code: code,
                username: "late".into(),
                face: Face::default(),
            },
        )
        .await;
        host.send(&server, ClientMessage::ApproveJoin { user_id: late.id() }).await;
        let got = late.drain();
        assert!(
            got.iter().any(
                |m| matches!(m, ServerMessage::JoinApproved { state, .. } if state.guest_control)
            ),
            "{got:?}"
        );

        // The host's own is not sent back to it.
        host.drain();
        host.send(&server, next()).await;
        assert!(host.drain().is_empty());

        host.send(&server, ClientMessage::TransferHost { user_id: guest.id() }).await;
        host.drain();
        guest.drain();
        host.send(&server, next()).await;
        assert_eq!(error_code(&host.drain()), Some("not_host"));
        assert!(guest.drain().is_empty());
    }

    /// #603: the host's shuffle and repeat reach the guests, and are kept for whoever joins later.
    #[tokio::test]
    async fn the_hosts_modes_reach_the_guests() {
        let server = Server::default();
        let (mut host, mut guest, _) = room_with_guest(&server).await;
        let mut p = Playback::new(PlaybackKind::SyncQueue);
        p.queue = Some(vec![]);
        p.shuffle = Some(true);
        p.repeat = Some("one".into());
        host.send(&server, ClientMessage::Playback(p)).await;
        let got = guest.drain();
        assert!(
            got.iter().any(|m| matches!(m, ServerMessage::SyncPlayback(p)
                if p.shuffle == Some(true) && p.repeat.as_deref() == Some("one"))),
            "{got:?}"
        );
        let state = server.rooms.lock().await[&host.code.clone().unwrap()].wire_state("");
        assert!(state.shuffle);
        assert_eq!(state.repeat, "one");

        // A playback without them leaves them as they were.
        host.send(&server, play("x")).await;
        let state = server.rooms.lock().await[&host.code.clone().unwrap()].wire_state("");
        assert!(state.shuffle);
        assert_eq!(state.repeat, "one");
    }

    /// A join request and a guest add are sent to the host at the time. When the role moves, the
    /// new host has to get them, and a joiner who gives up has to disappear from the host's list.
    #[tokio::test]
    async fn pending_requests_follow_the_host() {
        let server = Server::default();
        let (mut host, mut guest, _) = room_with_guest(&server).await;
        let mut joiner = Conn::new();
        let room_code = host.code.clone().unwrap();
        joiner
            .send(
                &server,
                ClientMessage::JoinRoom { room_code, username: "j".into(), face: Face::default() },
            )
            .await;
        host.send(&server, ClientMessage::TransferHost { user_id: guest.id() }).await;
        let got = guest.drain();
        assert!(got.iter().any(|m| matches!(m, ServerMessage::JoinRequest { user_id, .. } if *user_id == joiner.id())), "{got:?}");

        let track = Track {
            id: "vid".into(),
            title: "t".into(),
            artist: "a".into(),
            thumbnail: None,
            duration_ms: 0,
            queued_by: None,
        };
        host.send(&server, ClientMessage::Suggest { track }).await;
        guest.drain();
        // The new host's socket drops before answering; the add must reach it on reconnect.
        let token = server.rooms.lock().await[&guest.code.clone().unwrap()].peers[&guest.id()]
            .session_token
            .clone();
        server.handle_disconnect(guest.uid.clone(), guest.code.clone(), &guest.tx).await;
        let mut back = Conn::new();
        back.send(&server, ClientMessage::Reconnect { session_token: token }).await;
        let got = back.drain();
        assert!(
            got.iter().any(|m| matches!(m, ServerMessage::SuggestionReceived { .. })),
            "{got:?}"
        );

        let joiner_id = joiner.id();
        joiner.send(&server, ClientMessage::LeaveRoom).await;
        let got = back.drain();
        assert!(
            matches!(&got[..], [ServerMessage::UserLeft { user_id }] if *user_id == joiner_id),
            "{got:?}"
        );
    }

    /// A second create on one socket used to make a second room and orphan the first, which then
    /// lived forever with a host marked connected.
    #[tokio::test]
    async fn one_room_per_connection() {
        let server = Server::default();
        let mut c = Conn::new();
        c.send(&server, ClientMessage::CreateRoom { username: "a".into(), face: Face::default() })
            .await;
        c.send(&server, ClientMessage::CreateRoom { username: "a".into(), face: Face::default() })
            .await;
        assert_eq!(server.rooms.lock().await.len(), 1);
        let got = c.drain();
        assert!(
            matches!(got.last(), Some(ServerMessage::Error { code, .. }) if code == "already_in_room"),
            "{got:?}"
        );
    }

    /// A user who reconnected on a new socket must not be marked gone when the old socket finally
    /// times out, or they lose the host role and, after the grace, their place in the room.
    #[tokio::test]
    async fn old_socket_closing_after_a_reconnect_is_ignored() {
        let server = Server::default();
        let (_host, guest, token) = room_with_guest(&server).await;
        let mut fresh = Conn::new();
        fresh.send(&server, ClientMessage::Reconnect { session_token: token }).await;
        assert!(matches!(fresh.drain()[..], [ServerMessage::Reconnected { .. }]));

        server.handle_disconnect(guest.uid.clone(), guest.code.clone(), &guest.tx).await;
        let rooms = server.rooms.lock().await;
        assert!(rooms[&guest.code.unwrap()].peers[&guest.uid.unwrap()].connected);
    }

    /// Someone whose app closed without leaving is out of everybody's list once their slot expires,
    /// and coming back before that takes their own name again, not a numbered one.
    #[tokio::test]
    async fn an_expired_slot_is_told_to_the_room() {
        let server = Server::default();
        let (mut host, guest, _) = room_with_guest(&server).await;
        let code = host.code.clone().unwrap();
        server.handle_disconnect(guest.uid.clone(), guest.code.clone(), &guest.tx).await;
        host.drain();

        let mut names = Vec::new();
        for _ in 0..2 {
            let mut c = Conn::new();
            let join = ClientMessage::JoinRoom {
                room_code: code.clone(),
                username: "guest".into(),
                face: Face::default(),
            };
            c.send(&server, join).await;
            host.send(&server, ClientMessage::ApproveJoin { user_id: c.id() }).await;
            names.push(server.rooms.lock().await[&code].peers[&c.id()].username.clone());
        }
        assert_eq!(names, ["guest", "guest 2"]);
        host.drain();

        server.cleanup(Instant::now() + RECONNECT_GRACE + Duration::from_secs(1)).await;
        let got = host.drain();
        assert!(
            matches!(&got[..], [ServerMessage::UserLeft { user_id }] if *user_id == guest.id()),
            "{got:?}"
        );
    }

    /// The host sees who is asking, everyone sees a change, and whoever comes later reads it from
    /// the room.
    #[tokio::test]
    async fn faces_reach_the_room() {
        let server = Server::default();
        let (mut host, mut guest, _) = room_with_guest(&server).await;
        let code = host.code.clone().unwrap();
        let pic = |p: &str| Face { pic: Some(p.into()), ..Face::default() };

        guest.send(&server, ClientMessage::SetFace { face: pic("fox") }).await;
        guest.send(&server, ClientMessage::SetFace { face: pic("fox") }).await;
        let got = host.drain();
        assert!(
            matches!(&got[..], [ServerMessage::UserFace { user_id, face }]
                if *user_id == guest.id() && *face == pic("fox")),
            "{got:?}"
        );

        let mut late = Conn::new();
        let join =
            ClientMessage::JoinRoom { room_code: code, username: "late".into(), face: pic("owl") };
        late.send(&server, join).await;
        let got = host.drain();
        assert!(
            matches!(&got[..], [ServerMessage::JoinRequest { face, .. }] if *face == pic("owl")),
            "{got:?}"
        );
        host.send(&server, ClientMessage::ApproveJoin { user_id: late.id() }).await;
        let got = late.drain();
        let [ServerMessage::JoinApproved { state, .. }] = &got[..] else { panic!("{got:?}") };
        let face = |id: String| &state.users.iter().find(|u| u.user_id == id).unwrap().face;
        assert_eq!((face(guest.id()), face(late.id())), (&pic("fox"), &pic("owl")));
    }

    #[tokio::test]
    async fn host_handoff_on_disconnect() {
        let server = Server::default();
        let (htx, _hrx) = dummy_tx();
        let (gtx, _grx) = dummy_tx();

        // Host creates a room.
        let (mut huid, mut hcode) = (None, None);
        server
            .dispatch(
                ClientMessage::CreateRoom { username: "host".into(), face: Face::default() },
                &htx,
                &mut huid,
                &mut hcode,
                &mut 0,
            )
            .await;
        let code = hcode.clone().unwrap();
        let host_id = huid.clone().unwrap();

        // Guest joins + host approves.
        let (mut guid, mut gcode) = (None, None);
        server
            .dispatch(
                ClientMessage::JoinRoom {
                    room_code: code.clone(),
                    username: "guest".into(),
                    face: Face::default(),
                },
                &gtx,
                &mut guid,
                &mut gcode,
                &mut 0,
            )
            .await;
        let guest_id = guid.clone().unwrap();
        server
            .dispatch(
                ClientMessage::ApproveJoin { user_id: guest_id.clone() },
                &htx,
                &mut huid,
                &mut hcode,
                &mut 0,
            )
            .await;

        // Host drops: a blip keeps the role, so a reconnect within the grace finds it unchanged.
        server.handle_disconnect(Some(host_id.clone()), Some(code.clone()), &htx).await;
        server.cleanup(Instant::now()).await;
        assert_eq!(server.rooms.lock().await[&code].host_id, host_id, "handed off on a blip");

        // Past the grace the role must move to the connected guest (no dead zone).
        server
            .rooms
            .lock()
            .await
            .get_mut(&code)
            .unwrap()
            .peers
            .get_mut(&host_id)
            .unwrap()
            .disconnected_at = Some(Instant::now() - HOST_GRACE - Duration::from_secs(1));
        server.cleanup(Instant::now()).await;
        let rooms = server.rooms.lock().await;
        assert_eq!(rooms[&code].host_id, guest_id, "host should hand off to the connected guest");
    }

    /// The server on a port of its own, and its address.
    async fn serve() -> (Arc<Server>, String) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}", listener.local_addr().unwrap());
        let server = Arc::new(Server::default());
        let accepting = server.clone();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                tokio::spawn(handle_conn(stream, accepting.clone()));
            }
        });
        (server, url)
    }

    /// The cap over a real socket: the connection of a client that stopped reading ends, and
    /// nothing keeps waiting for it.
    #[tokio::test]
    async fn a_socket_that_is_not_read_is_closed() {
        let (server, url) = serve().await;
        let (mut host, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
        let mut p = Playback::new(PlaybackKind::ChangeTrack);
        p.track = Some(song(&"t".repeat(MAX_TRACK - 100)));
        for m in [
            ClientMessage::CreateRoom { username: "host".into(), face: Face::default() },
            ClientMessage::Playback(p),
        ] {
            host.send(Message::Text(m.to_json())).await.unwrap();
        }
        // Several times what the cap and the system's own socket buffers hold.
        for _ in 0..40 * 1024 * 1024 / MAX_TRACK {
            if host.send(Message::Text(ClientMessage::RequestSync.to_json())).await.is_err() {
                break;
            }
        }
        let gone = async {
            loop {
                let rooms = server.rooms.lock().await;
                let peer = rooms.values().next().unwrap().peers.values().next().unwrap();
                if !peer.connected && peer.tx.backlog.bytes.load(Ordering::Relaxed) == 0 {
                    break;
                }
                drop(rooms);
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        };
        tokio::time::timeout(Duration::from_secs(10), gone).await.expect("connection still open");
    }

    /// Full happy path over a real TCP/WebSocket socket: create → join → approve → host broadcast
    /// reaches the guest. Exercises the accept loop, framing, and JSON serde end to end.
    #[tokio::test]
    async fn end_to_end_over_socket() {
        use futures_util::{SinkExt, StreamExt};
        use tokio::net::TcpStream;
        use tokio_tungstenite::{connect_async, MaybeTlsStream, WebSocketStream};

        type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;
        async fn recv(ws: &mut Ws) -> ServerMessage {
            loop {
                if let Message::Text(t) = ws.next().await.unwrap().unwrap() {
                    return serde_json::from_str(&t).unwrap();
                }
            }
        }
        async fn send(ws: &mut Ws, m: ClientMessage) {
            ws.send(Message::Text(m.to_json())).await.unwrap();
        }

        let (_server, url) = serve().await;

        let (mut host, _) = connect_async(&url).await.unwrap();
        send(
            &mut host,
            ClientMessage::CreateRoom { username: "host".into(), face: Face::default() },
        )
        .await;
        let code = match recv(&mut host).await {
            ServerMessage::RoomCreated { room_code, .. } => room_code,
            m => panic!("expected RoomCreated, got {m:?}"),
        };

        let (mut guest, _) = connect_async(&url).await.unwrap();
        send(
            &mut guest,
            ClientMessage::JoinRoom {
                room_code: code,
                username: "guest".into(),
                face: Face::default(),
            },
        )
        .await;
        let guest_id = match recv(&mut host).await {
            ServerMessage::JoinRequest { user_id, .. } => user_id,
            m => panic!("expected JoinRequest, got {m:?}"),
        };
        send(&mut host, ClientMessage::ApproveJoin { user_id: guest_id }).await;
        assert!(matches!(recv(&mut guest).await, ServerMessage::JoinApproved { .. }));

        // Host broadcasts a track change → the guest must receive it as SyncPlayback.
        let mut p = Playback::new(PlaybackKind::ChangeTrack);
        p.track = Some(Track {
            id: "vid".into(),
            title: "t".into(),
            artist: "a".into(),
            thumbnail: None,
            duration_ms: 0,
            queued_by: None,
        });
        p.playing = true;
        send(&mut host, ClientMessage::Playback(p)).await;
        match recv(&mut guest).await {
            ServerMessage::SyncPlayback(pb) => assert_eq!(pb.kind, PlaybackKind::ChangeTrack),
            m => panic!("expected SyncPlayback, got {m:?}"),
        }
    }

    #[tokio::test]
    async fn guest_playback_is_rejected() {
        let server = Server::default();
        let (htx, _hrx) = dummy_tx();
        let (gtx, mut grx) = dummy_tx();
        let (mut huid, mut hcode) = (None, None);
        server
            .dispatch(
                ClientMessage::CreateRoom { username: "host".into(), face: Face::default() },
                &htx,
                &mut huid,
                &mut hcode,
                &mut 0,
            )
            .await;
        let code = hcode.clone().unwrap();
        let (mut guid, mut gcode) = (None, None);
        server
            .dispatch(
                ClientMessage::JoinRoom {
                    room_code: code.clone(),
                    username: "g".into(),
                    face: Face::default(),
                },
                &gtx,
                &mut guid,
                &mut gcode,
                &mut 0,
            )
            .await;
        server
            .dispatch(
                ClientMessage::ApproveJoin { user_id: guid.clone().unwrap() },
                &htx,
                &mut huid,
                &mut hcode,
                &mut 0,
            )
            .await;
        // drain the JoinApproved
        while grx.try_recv().is_ok() {}
        // Guest tries to control playback → must get a not_host error, not a broadcast.
        server
            .dispatch(
                ClientMessage::Playback(Playback::at(PlaybackKind::Pause, 0)),
                &gtx,
                &mut guid,
                &mut gcode,
                &mut 0,
            )
            .await;
        let msg = grx.try_recv().expect("guest gets a reply");
        assert!(matches!(msg, ServerMessage::Error { code, .. } if code == "not_host"));
    }

    /// The host makes a room, copies the code and leaves: the room must be gone, and anyone
    /// joining with that code must be told so rather than parked on "waiting for the host".
    #[tokio::test]
    async fn room_closes_when_the_last_member_leaves() {
        let server = Server::default();
        let (htx, _hrx) = dummy_tx();
        let (mut huid, mut hcode) = (None, None);
        server
            .dispatch(
                ClientMessage::CreateRoom { username: "host".into(), face: Face::default() },
                &htx,
                &mut huid,
                &mut hcode,
                &mut 0,
            )
            .await;
        let code = hcode.clone().unwrap();
        server.dispatch(ClientMessage::LeaveRoom, &htx, &mut huid, &mut hcode, &mut 0).await;
        assert!(!server.rooms.lock().await.contains_key(&code), "room outlived its last member");

        let (jtx, mut jrx) = dummy_tx();
        let (mut juid, mut jcode) = (None, None);
        server
            .dispatch(
                ClientMessage::JoinRoom {
                    room_code: code,
                    username: "joiner".into(),
                    face: Face::default(),
                },
                &jtx,
                &mut juid,
                &mut jcode,
                &mut 0,
            )
            .await;
        let msg = jrx.try_recv().expect("joiner must get an answer, not silence");
        assert!(matches!(msg, ServerMessage::Error { code, .. } if code == "room_not_found"));
    }

    /// Same symptom, other route: the host's socket dropped and their slot is still in its
    /// reconnect grace window, so the room exists but nobody can approve a join.
    #[tokio::test]
    async fn join_is_refused_while_the_host_is_offline() {
        let server = Server::default();
        let (htx, _hrx) = dummy_tx();
        let (mut huid, mut hcode) = (None, None);
        server
            .dispatch(
                ClientMessage::CreateRoom { username: "host".into(), face: Face::default() },
                &htx,
                &mut huid,
                &mut hcode,
                &mut 0,
            )
            .await;
        let code = hcode.clone().unwrap();
        server.handle_disconnect(huid.clone(), hcode.clone(), &htx).await;

        let (jtx, mut jrx) = dummy_tx();
        let (mut juid, mut jcode) = (None, None);
        server
            .dispatch(
                ClientMessage::JoinRoom {
                    room_code: code,
                    username: "joiner".into(),
                    face: Face::default(),
                },
                &jtx,
                &mut juid,
                &mut jcode,
                &mut 0,
            )
            .await;
        let msg = jrx.try_recv().expect("joiner must get an answer, not silence");
        assert!(matches!(msg, ServerMessage::Error { code, .. } if code == "host_unavailable"));
    }

    /// A joiner still knocking when the host closes the room gets turned away, not stranded.
    #[tokio::test]
    async fn pending_joiner_is_told_when_the_host_closes_the_room() {
        let server = Server::default();
        let (htx, _hrx) = dummy_tx();
        let (mut huid, mut hcode) = (None, None);
        server
            .dispatch(
                ClientMessage::CreateRoom { username: "host".into(), face: Face::default() },
                &htx,
                &mut huid,
                &mut hcode,
                &mut 0,
            )
            .await;
        let code = hcode.clone().unwrap();

        let (jtx, mut jrx) = dummy_tx();
        let (mut juid, mut jcode) = (None, None);
        server
            .dispatch(
                ClientMessage::JoinRoom {
                    room_code: code.clone(),
                    username: "joiner".into(),
                    face: Face::default(),
                },
                &jtx,
                &mut juid,
                &mut jcode,
                &mut 0,
            )
            .await;
        server.dispatch(ClientMessage::LeaveRoom, &htx, &mut huid, &mut hcode, &mut 0).await;
        let msg = jrx.try_recv().expect("pending joiner must be told the room is gone");
        assert!(matches!(msg, ServerMessage::JoinRejected { .. }));
        assert!(!server.rooms.lock().await.contains_key(&code));
    }

    // Device link

    const SECRET: &str = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQ";
    const KEY: &str = "link:abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQ";

    async fn link(server: &Server, device: &str) -> Conn {
        let mut c = Conn::new();
        let (secret, device_id, name) = (SECRET.into(), device.into(), device.into());
        c.send(server, ClientMessage::JoinLink { secret, device_id, name }).await;
        c
    }

    /// Two linked devices with their join chatter drained.
    async fn two_devices(server: &Server) -> (Conn, Conn) {
        let mut a = link(server, "a").await;
        let mut b = link(server, "b").await;
        a.drain();
        b.drain();
        (a, b)
    }

    fn play(id: &str) -> ClientMessage {
        let mut p = Playback::at(PlaybackKind::ChangeTrack, 1000);
        p.track = Some(Track {
            id: id.into(),
            title: "t".into(),
            artist: "a".into(),
            thumbnail: None,
            duration_ms: 0,
            queued_by: None,
        });
        p.playing = true;
        ClientMessage::Playback(p)
    }

    fn error_code(got: &[ServerMessage]) -> Option<&str> {
        got.iter().find_map(|m| match m {
            ServerMessage::Error { code, .. } => Some(code.as_str()),
            _ => None,
        })
    }

    #[tokio::test]
    async fn link_join_creates_the_room_and_lists_devices() {
        let server = Server::default();
        let mut a = link(&server, "a").await;
        match &a.drain()[..] {
            [ServerMessage::LinkJoined { state, .. }] => {
                assert_eq!(state.room_code, "", "the secret must not be echoed");
                assert_eq!(state.host_id, "");
                assert_eq!(state.users.len(), 1);
            }
            got => panic!("{got:?}"),
        }
        let mut b = link(&server, "b").await;
        match &b.drain()[..] {
            [ServerMessage::LinkJoined { state, .. }] => {
                let mut ids: Vec<_> = state.users.iter().map(|u| u.user_id.as_str()).collect();
                ids.sort();
                assert_eq!(ids, ["a", "b"]);
            }
            got => panic!("{got:?}"),
        }
        let got = a.drain();
        assert!(
            matches!(&got[..], [ServerMessage::UserJoined { user }] if user.user_id == "b"),
            "{got:?}"
        );

        let mut bad = Conn::new();
        let (device_id, name) = ("c".into(), "c".into());
        bad.send(&server, ClientMessage::JoinLink { secret: "short".into(), device_id, name })
            .await;
        assert_eq!(error_code(&bad.drain()), Some("bad_secret"));
        assert!(bad.uid.is_none());

        // A link room can't be entered as a Listen Together room.
        let mut lt = Conn::new();
        let room_code = KEY.to_string();
        lt.send(
            &server,
            ClientMessage::JoinRoom { room_code, username: "x".into(), face: Face::default() },
        )
        .await;
        assert_eq!(error_code(&lt.drain()), Some("room_not_found"));
    }

    #[tokio::test]
    async fn rejoining_with_the_same_device_id_replaces_the_slot() {
        let server = Server::default();
        let (a, mut b) = two_devices(&server).await;
        let mut a2 = link(&server, "a").await;
        assert!(matches!(a2.drain()[..], [ServerMessage::LinkJoined { .. }]));
        let got = b.drain();
        assert!(
            matches!(&got[..], [ServerMessage::UserReconnected { user_id }] if user_id == "a"),
            "{got:?}"
        );
        // The old socket closing late must not mark the device gone.
        server.handle_disconnect(a.uid.clone(), a.code.clone(), &a.tx).await;
        let rooms = server.rooms.lock().await;
        assert_eq!(rooms[KEY].peers.len(), 2);
        assert!(rooms[KEY].peers["a"].connected);
    }

    #[tokio::test]
    async fn playing_takes_the_room_over() {
        let server = Server::default();
        let (mut a, mut b) = two_devices(&server).await;
        a.send(&server, play("one")).await;
        let got = b.drain();
        assert!(
            matches!(&got[..], [ServerMessage::HostChanged { host_id }, ServerMessage::SyncPlayback(p)]
                if host_id == "a" && p.kind == PlaybackKind::ChangeTrack),
            "{got:?}"
        );
        assert!(
            matches!(&a.drain()[..], [ServerMessage::HostChanged { host_id }] if host_id == "a")
        );

        b.send(&server, play("two")).await;
        let got = a.drain();
        assert!(
            matches!(&got[..], [ServerMessage::HostChanged { host_id }, ServerMessage::SyncPlayback(_)] if host_id == "b"),
            "{got:?}"
        );
        let rooms = server.rooms.lock().await;
        assert_eq!(rooms[KEY].host_id, "b");
        assert_eq!(rooms[KEY].current_track.as_ref().unwrap().id, "two");
    }

    #[tokio::test]
    async fn a_device_that_isnt_playing_cant_change_the_room() {
        let server = Server::default();
        let (mut a, mut b) = two_devices(&server).await;
        a.send(&server, play("one")).await;
        a.drain();
        b.drain();

        let ClientMessage::Playback(mut paused) = play("two") else { unreachable!() };
        paused.playing = false;
        b.send(&server, ClientMessage::Playback(paused)).await;
        b.send(&server, ClientMessage::Playback(Playback::at(PlaybackKind::Pause, 0))).await;
        assert!(a.drain().is_empty());
        assert!(b.drain().is_empty(), "dropped silently, no not_host");
        let rooms = server.rooms.lock().await;
        assert_eq!(rooms[KEY].host_id, "a");
        assert!(rooms[KEY].is_playing);
        assert_eq!(rooms[KEY].current_track.as_ref().unwrap().id, "one");
    }

    #[tokio::test]
    async fn remote_reaches_only_the_player() {
        let server = Server::default();
        let (mut a, mut b) = two_devices(&server).await;
        let mut c = link(&server, "c").await;
        c.drain();
        let next =
            || ClientMessage::Remote { action: serde_json::json!({"kind": "next"}), to: None };

        // Nobody has played yet.
        b.send(&server, next()).await;
        assert_eq!(error_code(&b.drain()), Some("no_player"));

        a.send(&server, play("one")).await;
        a.drain();
        b.drain();
        c.drain();
        b.send(&server, next()).await;
        let got = a.drain();
        assert!(
            matches!(&got[..], [ServerMessage::Remote { from, action }] if from == "b" && action["kind"] == "next"),
            "{got:?}"
        );
        assert!(b.drain().is_empty());
        assert!(c.drain().is_empty());

        // The player can't remote itself.
        a.send(&server, next()).await;
        assert_eq!(error_code(&a.drain()), Some("no_player"));

        server.handle_disconnect(a.uid.clone(), a.code.clone(), &a.tx).await;
        b.drain();
        b.send(&server, next()).await;
        assert_eq!(error_code(&b.drain()), Some("no_player"));
    }

    #[tokio::test]
    async fn remote_to_a_named_device() {
        let server = Server::default();
        let (mut a, mut b) = two_devices(&server).await;
        let take_over = |to: &str| ClientMessage::Remote {
            action: serde_json::json!({"kind": "take_over"}),
            to: Some(to.into()),
        };
        a.send(&server, play("one")).await;
        a.drain();
        b.drain();
        // The player asks a device that isn't playing to take over.
        a.send(&server, take_over("b")).await;
        let got = b.drain();
        assert!(
            matches!(&got[..], [ServerMessage::Remote { from, action }] if from == "a" && action["kind"] == "take_over"),
            "{got:?}"
        );
        assert!(a.drain().is_empty());
        // Not to itself, nor to a device that is offline or unknown.
        a.send(&server, take_over("a")).await;
        assert_eq!(error_code(&a.drain()), Some("no_device"));
        a.send(&server, take_over("z")).await;
        assert_eq!(error_code(&a.drain()), Some("no_device"));
        server.handle_disconnect(b.uid.clone(), b.code.clone(), &b.tx).await;
        a.drain();
        a.send(&server, take_over("b")).await;
        assert_eq!(error_code(&a.drain()), Some("no_device"));
    }

    #[tokio::test]
    async fn link_status_is_the_players_and_kept_for_joiners() {
        let server = Server::default();
        let (mut a, mut b) = two_devices(&server).await;
        let status =
            |n: u64| ClientMessage::LinkStatus { status: serde_json::json!({"current": n}) };

        // Nobody plays yet: nobody's queue is the room's.
        a.send(&server, status(0)).await;
        assert!(b.drain().is_empty());

        a.send(&server, play("one")).await;
        a.drain();
        b.drain();
        a.send(&server, status(1)).await;
        let got = b.drain();
        assert!(
            matches!(&got[..], [ServerMessage::LinkStatus { status }] if status["current"] == 1),
            "{got:?}"
        );
        assert!(a.drain().is_empty(), "not echoed to the player");
        // A device that isn't playing can't overwrite it.
        b.send(&server, status(9)).await;
        assert!(a.drain().is_empty());

        // A device that joins gets it with the room.
        let mut c = link(&server, "c").await;
        match &c.drain()[..] {
            [ServerMessage::LinkJoined { status: Some(s), .. }] => assert_eq!(s["current"], 1),
            got => panic!("{got:?}"),
        }

        // Too big is refused and the last one stands.
        let big = "x".repeat(MAX_LINK_STATUS);
        a.send(&server, ClientMessage::LinkStatus { status: serde_json::json!({"pad": big}) })
            .await;
        assert_eq!(error_code(&a.drain()), Some("too_large"));
        assert_eq!(server.rooms.lock().await[KEY].status.as_ref().unwrap()["current"], 1);

        // A takeover drops the old player's queue.
        b.send(&server, play("two")).await;
        assert!(server.rooms.lock().await[KEY].status.is_none());
    }

    async fn pair_code(server: &Server, c: &mut Conn) -> String {
        c.send(server, ClientMessage::PairStart).await;
        match &c.drain()[..] {
            [ServerMessage::PairCode { code, expires_in_s: 120 }] => {
                assert_eq!(code.len(), 6);
                code.clone()
            }
            got => panic!("{got:?}"),
        }
    }

    async fn claim(server: &Server, c: &mut Conn, code: &str) -> Vec<ServerMessage> {
        c.send(server, ClientMessage::PairClaim { code: code.into() }).await;
        c.drain()
    }

    #[tokio::test]
    async fn pair_codes_are_single_use_and_expire() {
        let server = Server::default();
        let mut a = link(&server, "a").await;
        a.drain();

        // Not a link member: no code.
        let mut outsider = Conn::new();
        outsider.send(&server, ClientMessage::PairStart).await;
        assert!(outsider.drain().is_empty());

        let code = pair_code(&server, &mut a).await;
        let got = claim(&server, &mut Conn::new(), &format!("  {} ", code.to_lowercase())).await;
        assert!(
            matches!(&got[..], [ServerMessage::Paired { secret }] if secret == SECRET),
            "{got:?}"
        );
        let got = claim(&server, &mut Conn::new(), &code).await;
        assert_eq!(error_code(&got), Some("pair_code_invalid"), "single use");

        // A new code replaces the old one.
        let old = pair_code(&server, &mut a).await;
        let new = pair_code(&server, &mut a).await;
        if old != new {
            let got = claim(&server, &mut Conn::new(), &old).await;
            assert_eq!(error_code(&got), Some("pair_code_invalid"));
        }

        // Expired.
        server.rooms.lock().await.get_mut(KEY).unwrap().pair.as_mut().unwrap().1 =
            Instant::now() - Duration::from_secs(1);
        let got = claim(&server, &mut Conn::new(), &new).await;
        assert_eq!(error_code(&got), Some("pair_code_invalid"));

        // Three claims per connection, then silence, even for the right code.
        let code = pair_code(&server, &mut a).await;
        let mut guesser = Conn::new();
        for _ in 0..3 {
            let got = claim(&server, &mut guesser, "AAAAAA").await;
            assert_eq!(error_code(&got), Some("pair_code_invalid"));
        }
        assert!(claim(&server, &mut guesser, &code).await.is_empty());

        // Only from a connection that isn't in a room.
        let got = claim(&server, &mut a, &code).await;
        assert_eq!(error_code(&got), Some("already_in_room"));
    }

    #[tokio::test]
    async fn a_position_holds_for_when_the_player_says_it_was() {
        let server = Server::default();
        let (mut a, mut b) = two_devices(&server).await;
        a.send(&server, play("one")).await;
        b.drain();
        let now = now_ms();
        for (said, near) in [(now - 700, now - 700), (0, now), (now + 60_000, now), (5, now)] {
            let mut p = Playback::at(PlaybackKind::Seek, 42_000);
            p.server_time_ms = said;
            a.send(&server, ClientMessage::Playback(p)).await;
            let got = b.drain();
            let [ServerMessage::SyncPlayback(p)] = &got[..] else { panic!("{got:?}") };
            assert!((near..near + 500).contains(&p.server_time_ms), "{said}: {}", p.server_time_ms);
            assert_eq!(server.rooms.lock().await[KEY].last_update_ms, p.server_time_ms);
        }
    }

    #[tokio::test]
    async fn a_player_that_drops_freezes_the_position() {
        let server = Server::default();
        let (mut a, mut b) = two_devices(&server).await;
        a.send(&server, play("one")).await;
        b.drain();
        // Pretend it has been playing for 5 s since it reported 1000 ms.
        server.rooms.lock().await.get_mut(KEY).unwrap().last_update_ms = now_ms() - 5000;

        server.handle_disconnect(a.uid.clone(), a.code.clone(), &a.tx).await;
        let got = b.drain();
        let [ServerMessage::UserDisconnected { .. }, ServerMessage::SyncPlayback(p)] = &got[..]
        else {
            panic!("{got:?}")
        };
        assert_eq!(p.kind, PlaybackKind::Pause);
        assert!((6000..7000).contains(&p.position_ms), "{}", p.position_ms);
        let rooms = server.rooms.lock().await;
        let room = &rooms[KEY];
        assert!(!room.is_playing);
        assert_eq!(room.position_ms, p.position_ms);
        assert_eq!(room.host_id, "a", "still the last player");
    }

    #[tokio::test]
    async fn an_empty_token_reconnect_cant_reach_a_link_device() {
        let server = Server::default();
        let _a = link(&server, "a").await;
        let token = server.rooms.lock().await[KEY].peers["a"].session_token.clone();
        assert!(!token.is_empty());
        for session_token in [String::new(), token] {
            let mut c = Conn::new();
            c.send(&server, ClientMessage::Reconnect { session_token }).await;
            assert_eq!(error_code(&c.drain()), Some("session_expired"));
            assert!(c.uid.is_none());
        }
    }

    #[tokio::test]
    async fn unlink_and_leave() {
        let server = Server::default();
        let (mut a, mut b) = two_devices(&server).await;
        a.send(&server, play("one")).await;
        a.drain();
        b.drain();
        b.send(&server, ClientMessage::KickUser { user_id: "a".into() }).await;
        assert!(
            matches!(&a.drain()[..], [ServerMessage::Kicked { reason }] if reason == "unlinked")
        );
        assert!(matches!(&b.drain()[..], [ServerMessage::UserLeft { user_id }] if user_id == "a"));
        {
            let rooms = server.rooms.lock().await;
            assert_eq!(rooms[KEY].host_id, "");
            assert!(!rooms[KEY].is_playing);
        }
        // The unlinked socket can't take the room back over.
        a.send(&server, play("two")).await;
        assert_eq!(server.rooms.lock().await[KEY].host_id, "");

        b.send(&server, ClientMessage::LeaveRoom).await;
        assert!(!server.rooms.lock().await.contains_key(KEY), "empty link room deleted");
    }

    #[tokio::test]
    async fn caps_count_link_rooms_apart() {
        let server = Server::default();
        {
            let mut rooms = server.rooms.lock().await;
            for i in 0..MAX_LINK_ROOMS {
                rooms.insert(format!("{LINK_PREFIX}{i}"), Room::empty(true));
            }
        }
        // MAX_ROOMS ignores link rooms.
        let mut host = Conn::new();
        host.send(
            &server,
            ClientMessage::CreateRoom { username: "h".into(), face: Face::default() },
        )
        .await;
        assert!(matches!(host.drain()[..], [ServerMessage::RoomCreated { .. }]));
        // ...and a new link room is refused at its own cap.
        let mut c = link(&server, "a").await;
        assert_eq!(error_code(&c.drain()), Some("server_full"));

        server.rooms.lock().await.clear();
        for i in 0..MAX_LINK_DEVICES {
            link(&server, &i.to_string()).await;
        }
        let mut extra = link(&server, "extra").await;
        assert_eq!(error_code(&extra.drain()), Some("room_full"));
    }

    #[tokio::test]
    async fn a_link_room_outlives_its_devices_until_the_ttl() {
        let server = Server::default();
        let mut a = link(&server, "a").await;
        a.drain();
        pair_code(&server, &mut a).await;
        server.cleanup(Instant::now() + PAIR_TTL + Duration::from_secs(1)).await;
        assert!(server.rooms.lock().await[KEY].pair.is_none(), "expired code swept");

        server.handle_disconnect(a.uid.clone(), a.code.clone(), &a.tx).await;
        let t0 = Instant::now();
        server.cleanup(t0).await;
        // Way past RECONNECT_GRACE and HOST_GRACE: the device stays listed.
        server.cleanup(t0 + LINK_IDLE_TTL - Duration::from_secs(1)).await;
        assert_eq!(server.rooms.lock().await[KEY].peers.len(), 1);

        server.cleanup(t0 + LINK_IDLE_TTL + Duration::from_secs(1)).await;
        assert!(!server.rooms.lock().await.contains_key(KEY));
    }
}
