//! Friends: what they play right now, and songs sent to each other.
//!
//! Everything goes through our own server (`crates/friends-server`), and nothing here ever asks
//! YouTube for anything. No profile, no connection: without a `friends` settings row this module
//! does nothing at all, and with one a server that is away changes nothing but this page.
//!
//! What friends hear about is decided here, not on the server ([`Presence`]): a song counts once 3
//! seconds of it were heard, and local files, uploads, a private session and anything while sharing
//! is off never leave the computer.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub use listen_protocol::google_image;

pub use friends_protocol::{
    clean_code, clean_name, clean_note, is_photo, Blocked, Device, Face, Friend, Item, ItemKind,
    Link, LinkOwner, Me, Song, Status, Track, FRIENDS_MAX, KNOCK_SECS, NAME_MAX, NOTE_MAX,
    PHOTO_MAX_BYTES, PHOTO_SIDE, ROOM_SECS, SEND_MAX, TINTS,
};
use friends_protocol::{ClientMessage, Code, Profile, Send, Sent, ServerMessage, SignedIn};
use futures_util::{SinkExt, StreamExt};
use innertube::SongItem;
use reqwest::Method;
use serde::{Deserialize, Serialize};
use tokio::sync::{mpsc, Notify};
use tokio_tungstenite::tungstenite::Message;

use crate::db::{now_secs, Db};
use crate::host::App;
use crate::listentogether::{connect_ws, invite, shareable_id, FRIENDS_CONTROL_KEY};

const DEFAULT_SERVER: &str = "https://friends.limusic.app";
/// Who this device is signed in as. A credential: in a backup only with the others, never in
/// `UI_SETTINGS`, never in the diagnostics report.
pub(crate) const SETTING: &str = "friends";
/// The list as it last was, so it is there before the server answers. Without anybody's songs:
/// what friends play is on no disk, theirs or ours.
pub(crate) const CACHE: &str = "friends_cache";
/// When the newest thing the user has seen arrived, on the server's clock.
const SEEN: &str = "friends_seen";
/// Every row a profile has here. They come and go together.
pub(crate) const KEYS: [&str; 3] = [SETTING, CACHE, SEEN];

/// This much of a song has to be heard before friends see it: skipping past ten sends one, not ten.
const COUNTS: Duration = Duration::from_secs(3);
/// And this long after it stopped they still do: the gap before the next song is not the end of it.
const LINGERS: Duration = Duration::from_secs(10);
/// Nobody touched the app and nothing played for this long: idle.
const IDLE: Duration = Duration::from_secs(10 * 60);
const PING: Duration = Duration::from_secs(45);
/// How often the server is told again what it did not answer to ([`FriendsSession::settle`]).
const OWED: Duration = Duration::from_secs(5 * 60);
/// Two missed pongs plus slack.
const SILENCE: Duration = Duration::from_secs(110);

/// What a request failed with: a code from the server, `offline`, or `internal`.
pub type Res<T> = Result<T, String>;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Account {
    /// Empty once the server signed this device out: what is left is the way back in.
    #[serde(default)]
    key: String,
    /// Shown again in the profile window. A device signed in with a code has none until it asks
    /// for a new one.
    #[serde(default)]
    recovery: Option<String>,
    /// Out of a backup, so the key is another device's too ([`FriendsSession::own_key`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    copied: bool,
    /// Made here, and the user has not looked at the recovery code since ([`View::keep_code`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    unread: bool,
}

/// The [`SETTING`] row of a backup as it is restored here, over the row that is here now. `None`
/// when that one stays.
pub(crate) fn restored(row: &str, here: Option<&str>) -> Option<String> {
    let read = |s: &str| serde_json::from_str::<Account>(s).ok();
    let theirs = read(row)?;
    // One that signs in to nothing never takes the place of ours. The same one is ours as it was
    // then, and its recovery code may have been replaced since.
    let ours = here.and_then(read).filter(|h| !h.key.is_empty());
    if ours.is_some_and(|h| theirs.key.is_empty() || h.key == theirs.key) {
        return None;
    }
    // Without the code there is no other key to be had.
    if theirs.key.is_empty() || theirs.recovery.is_none() {
        return Some(row.into());
    }
    serde_json::to_string(&Account { copied: true, ..theirs }).ok()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Phase {
    /// No profile here.
    #[default]
    Off,
    Connecting,
    On,
    /// Not reached. What is shown is from before.
    Offline,
    /// Reached, and it has no room or is switched off: later.
    Full,
    /// This version is too old for the server.
    Update,
}

/// Everything the screens draw.
#[derive(Debug, Clone, Default)]
pub struct View {
    pub phase: Phase,
    pub me: Me,
    /// As the server sorts them: by name.
    pub friends: Vec<Friend>,
    /// What waits for the user, newest first.
    pub items: Vec<Item>,
    /// Friends asked "can I listen with you", until when (unix seconds).
    pub asked: HashMap<String, i64>,
    /// How many of `items` are new since the user last looked.
    pub unseen: usize,
    /// The server does not know this device any more: signed out from another one, or the profile is
    /// gone, or the server made a mistake.
    pub signed_out: bool,
    /// The recovery code is still here: [`FriendsSession::come_back`].
    pub way_back: bool,
    /// There are friends to lose, and the user has not looked at the one way back to them.
    pub keep_code: bool,
}

impl View {
    pub fn friend(&self, id: &str) -> Option<&Friend> {
        self.friends.iter().find(|f| f.id == id)
    }
}

#[derive(Default, Serialize, Deserialize)]
struct Cache {
    me: Me,
    friends: Vec<Friend>,
    items: Vec<Item>,
    #[serde(default)]
    owed: Vec<Wish>,
}

/// One of the switches that decide what friends see, and where the user put it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
enum Wish {
    Sharing(bool),
    Status(Status),
    /// Whether this one friend sees what plays here.
    Shows(String, bool),
}

impl Wish {
    /// Off, invisible: the side that needs nobody's yes.
    fn hides(&self) -> bool {
        matches!(self, Wish::Sharing(false) | Wish::Status(Status::Off) | Wish::Shows(_, false))
    }

    /// Whether both are about one switch.
    fn same(&self, other: &Wish) -> bool {
        match (self, other) {
            (Wish::Shows(a, _), Wish::Shows(b, _)) => a == b,
            _ => std::mem::discriminant(self) == std::mem::discriminant(other),
        }
    }

    /// Put the switch there on the screen. Returns where it was.
    fn show(&self, v: &mut View) -> Wish {
        match self {
            Wish::Sharing(on) => Wish::Sharing(std::mem::replace(&mut v.me.sharing, *on)),
            Wish::Status(s) => Wish::Status(std::mem::replace(&mut v.me.status, *s)),
            Wish::Shows(id, on) => {
                let f = v.friends.iter_mut().find(|f| f.id == *id);
                let was = f.is_some_and(|f| std::mem::replace(&mut f.shows, *on));
                Wish::Shows(id.clone(), was)
            }
        }
    }
}

/// What friends are told this desktop plays. Pure: the socket loop asks [`Presence::step`] what to
/// say and when to ask again.
#[derive(Default)]
struct Presence {
    /// The song on, unless it is one friends never hear about.
    track: Option<Track>,
    playing: bool,
    /// The lyric editor has the player: it loops lines, which is work and not listening.
    held: bool,
    private: bool,
    /// Somebody is there to see it: sharing is on and there is a friend.
    open: bool,
    heard: Duration,
    since: Option<Instant>,
    /// The song the server has from us, and since when it is no longer what plays.
    said: Option<String>,
    over: Option<Instant>,
    /// Hidden just now, which the server is still to hear: `true` drops the last song too.
    hid: Option<bool>,
    /// Hidden with the last song kept.
    kept: bool,
    /// When the app was last used, playing included.
    used: Option<Instant>,
    /// What the server was told about that.
    idle: bool,
}

impl Presence {
    fn clock(&mut self, now: Instant) {
        if let Some(s) = self.since.take() {
            self.heard += now.saturating_duration_since(s);
        }
        self.since = (self.playing && !self.held).then_some(now);
        if self.playing {
            self.used = Some(now);
        }
    }

    fn song(&mut self, track: Option<Track>, now: Instant) {
        self.clock(now);
        let same =
            track.is_some() && self.track.as_ref().map(|t| &t.id) == track.as_ref().map(|t| &t.id);
        if !same {
            self.heard = Duration::ZERO;
        }
        self.track = track.filter(|_| !self.private);
    }

    /// The song on as a private session starts or ends stays out: part of it was private.
    fn set_private(&mut self, on: bool) {
        self.private = on;
        self.track = None;
        self.hide(false);
    }

    /// `keep`: who turns invisible looks like somebody who left, and those keep their last song.
    fn set_open(&mut self, open: bool, keep: bool) {
        if !open && (self.open || self.kept && !keep) {
            self.hide(keep);
        }
        self.open = open;
    }

    fn hide(&mut self, keep: bool) {
        self.said = None;
        self.over = None;
        // One that drops the last song is not taken back by a later one that would keep it.
        self.hid = Some(!keep || self.hid == Some(true));
        self.kept = keep;
    }

    /// A new socket: the server may have let go of what it had.
    fn connected(&mut self) {
        self.said = None;
        self.over = None;
        if self.private {
            self.hid = Some(true);
        }
    }

    fn step(&mut self, now: Instant) -> (Option<ClientMessage>, Option<Duration>) {
        self.clock(now);
        if let Some(forget) = self.hid.take() {
            return (Some(ClientMessage::Stopped { forget }), Some(Duration::ZERO));
        }
        let unused = now.saturating_duration_since(*self.used.get_or_insert(now));
        if (unused >= IDLE) != self.idle {
            self.idle = !self.idle;
            return (Some(ClientMessage::Idle { on: self.idle }), Some(Duration::ZERO));
        }
        let (msg, wait) = self.song_step(now);
        let left = (!self.idle).then(|| IDLE - unused);
        (msg, wait.into_iter().chain(left).min())
    }

    fn song_step(&mut self, now: Instant) -> (Option<ClientMessage>, Option<Duration>) {
        let on = self.track.as_ref().filter(|_| self.since.is_some() && self.open);
        if let Some(t) = on.filter(|_| self.heard >= COUNTS) {
            self.over = None;
            if self.said.as_ref() != Some(&t.id) {
                self.said = Some(t.id.clone());
                return (Some(ClientMessage::Song { track: t.clone() }), None);
            }
            return (None, None);
        }
        let mut wait = on.map(|_| COUNTS - self.heard);
        if self.said.is_some() {
            let over = now.saturating_duration_since(*self.over.get_or_insert(now));
            if over >= LINGERS {
                self.said = None;
                self.over = None;
                return (Some(ClientMessage::Stopped { forget: false }), wait);
            }
            let left = LINGERS - over;
            wait = Some(wait.map_or(left, |w| w.min(left)));
        }
        (None, wait)
    }
}

/// The song as friends may see it. No local file and no upload: nobody else could play it, and its
/// name is the user's own business.
pub fn track_of(item: &SongItem) -> Option<Track> {
    if item.is_upload || !shareable_id(&item.video_id) {
        return None;
    }
    Some(Track {
        id: item.video_id.clone(),
        title: item.title.clone(),
        artist: item.artists.clone(),
        thumbnail: item.thumbnail.clone().filter(|u| listen_protocol::google_image(u)),
        duration_ms: 0,
        queued_by: None,
    })
}

/// How long to wait before the next try. After a socket that worked, up to 20 seconds, so a restart
/// does not bring everyone back in the same second; then twice as long each time, five minutes at
/// most, by half more or less. `roll` is 0 to 1.
fn pause_before(fails: u32, roll: f64) -> Duration {
    if fails == 0 {
        return Duration::from_secs_f64(20.0 * roll);
    }
    let secs = 2f64.powi(fails.min(9) as i32).min(300.0);
    Duration::from_secs_f64(secs * (0.5 + roll))
}

enum End {
    Dropped,
    Full(u64),
    SignedOut,
    Update,
}

#[derive(Default)]
struct Inner {
    account: Option<Account>,
    /// The recovery code of the profile the server signed this device out of.
    back: Option<String>,
    view: View,
    presence: Presence,
    out: Option<mpsc::UnboundedSender<ClientMessage>>,
    /// Dismissed while the server was away.
    gone: HashSet<String>,
    seen: i64,
    /// Hidden here, and the server has not heard it yet. It holds whatever the server says.
    owed: Vec<Wish>,
    /// One friend was switched off and the server may still pass songs on to them: until it has heard,
    /// no song leaves for anybody.
    quiet: bool,
    /// Switches whose request is on its way, in the order they were pressed.
    pressed: Vec<(u64, Wish)>,
    presses: u64,
}

impl Inner {
    fn refresh(&mut self) {
        let v = &mut self.view;
        for w in &self.owed {
            w.show(v);
        }
        v.items.retain(|i| i.kind != ItemKind::Unknown && !self.gone.contains(&i.id));
        v.items.sort_by_key(|i| std::cmp::Reverse(i.at));
        v.unseen = v.items.iter().filter(|i| i.at > self.seen).count();
        v.keep_code = !v.friends.is_empty() && self.account.as_ref().is_some_and(|a| a.unread);
        self.quiet &= self.owed.iter().any(|w| matches!(w, Wish::Shows(..)));
        let shares = v.me.sharing && !self.quiet && !v.friends.is_empty();
        self.presence.set_open(shares && v.me.status != Status::Off, shares);
    }

    fn put_friend(&mut self, f: Friend) {
        let v = &mut self.view.friends;
        match v.iter_mut().find(|x| x.id == f.id) {
            Some(x) => *x = f,
            None => v.push(f),
        }
        v.sort_by_cached_key(|f| (f.name.to_lowercase(), f.id.clone()));
    }

    fn drop_friend(&mut self, id: &str) {
        self.view.friends.retain(|f| f.id != id);
        self.view.items.retain(|i| i.from != id);
        self.view.asked.remove(id);
        self.owed.retain(|w| !matches!(w, Wish::Shows(f, _) if f == id));
    }

    /// Whether the user pressed the switch of `w` again after press `n`.
    fn pressed_since(&self, n: u64, w: &Wish) -> bool {
        self.pressed.iter().any(|(m, x)| *m > n && x.same(w))
    }

    fn put_item(&mut self, item: Item) {
        let song = |i: &Item| i.track.as_ref().map(|t| t.id.clone());
        self.view.items.retain(|i| {
            i.id != item.id
                && !(i.from == item.from && i.kind == item.kind && song(i) == song(&item))
        });
        self.view.items.push(item);
    }
}

pub struct FriendsSession {
    app: App,
    db: Arc<Db>,
    server: String,
    photos: PathBuf,
    inner: Mutex<Inner>,
    /// Bumped to end the running connection loop.
    gen: AtomicU64,
    /// Something [`Presence`] may want to say.
    changed: Notify,
    /// Stop waiting and try the server now.
    retry: Notify,
    fetching: AtomicBool,
    /// Switches reach the server one after the other, as they were pressed.
    switching: tokio::sync::Mutex<()>,
    /// Two friends invited at once go into the one room.
    opening: tokio::sync::Mutex<()>,
}

impl FriendsSession {
    pub fn new(app: App, db: Arc<Db>, data_dir: &std::path::Path) -> Arc<Self> {
        let server = std::env::var("LIMUSIC_FRIENDS_SERVER").unwrap_or(DEFAULT_SERVER.into());
        Self::on(app, db, data_dir, server.trim_end_matches('/').to_owned())
    }

    fn on(app: App, db: Arc<Db>, data_dir: &std::path::Path, server: String) -> Arc<Self> {
        let account: Option<Account> =
            db.get_setting(SETTING).and_then(|s| serde_json::from_str(&s).ok());
        let (account, back) = match account {
            Some(a) if a.key.is_empty() => (None, a.recovery),
            a => (a, None),
        };
        let mut inner = Inner { account, back, ..Inner::default() };
        inner.view.way_back = inner.back.is_some();
        inner.view.signed_out = inner.view.way_back;
        inner.presence.private = db.private_session();
        inner.seen = db.get_setting(SEEN).and_then(|s| s.parse().ok()).unwrap_or(0);
        if inner.account.is_some() {
            let c: Option<Cache> =
                db.get_setting(CACHE).and_then(|s| serde_json::from_str(&s).ok());
            let c = c.unwrap_or_default();
            inner.owed = c.owed;
            inner.quiet = true;
            inner.view = View {
                phase: Phase::Connecting,
                me: c.me,
                friends: c.friends,
                items: c.items,
                ..View::default()
            };
            inner.refresh();
        }
        let s = Arc::new(FriendsSession {
            app,
            db,
            server,
            photos: data_dir.join("friends"),
            inner: Mutex::new(inner),
            gen: AtomicU64::new(0),
            changed: Notify::new(),
            retry: Notify::new(),
            fetching: AtomicBool::new(false),
            switching: Default::default(),
            opening: Default::default(),
        });
        if s.signed_in() {
            s.connect();
        }
        s
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn view(&self) -> View {
        self.lock().view.clone()
    }

    pub fn signed_in(&self) -> bool {
        self.lock().account.is_some()
    }

    /// A profile, or what is left of one the server signed out: the way back into it.
    pub fn has_profile(&self) -> bool {
        let i = self.lock();
        i.account.is_some() || i.back.is_some()
    }

    pub fn recovery(&self) -> Option<String> {
        let i = self.lock();
        i.account.as_ref().and_then(|a| a.recovery.clone()).or_else(|| i.back.clone())
    }

    fn emit(&self) {
        let _ = self.app.emit("friends-state", ());
    }

    /// Change what is shown, and show it. `keep` writes it down for the next start too.
    fn change<T>(&self, keep: bool, f: impl FnOnce(&mut Inner) -> T) -> T {
        let (out, cache) = {
            let mut i = self.lock();
            let out = f(&mut i);
            i.refresh();
            let cache = (keep && i.account.is_some()).then(|| Cache {
                me: i.view.me.clone(),
                friends: i.view.friends.iter().cloned().map(at_rest).collect(),
                items: i.view.items.clone(),
                owed: i.owed.clone(),
            });
            (out, cache)
        };
        if let Some(c) = cache {
            self.db.set_setting(CACHE, &serde_json::to_string(&c).unwrap_or_default());
        }
        self.changed.notify_one();
        self.emit();
        out
    }

    /// [`Self::change`] with the answer to something profile `gen` asked: nothing happens once
    /// another one is here.
    fn change_for(&self, gen: u64, keep: bool, f: impl FnOnce(&mut Inner)) {
        self.change(keep, |i| {
            if self.gen.load(Ordering::SeqCst) == gen {
                f(i)
            }
        })
    }

    // --- What plays here ----------------------------------------------------------------------

    fn presence(&self, f: impl FnOnce(&mut Presence, Instant)) {
        f(&mut self.lock().presence, Instant::now());
        self.changed.notify_one();
    }

    /// A song started here.
    pub fn song(&self, item: &SongItem) {
        let track = track_of(item);
        self.presence(|p, now| p.song(track, now));
    }

    pub fn playing(&self, on: bool) {
        self.presence(|p, now| {
            p.clock(now);
            p.playing = on;
            p.clock(now);
        });
    }

    /// The lyric editor took the player, or gave it back.
    pub fn hold(&self, on: bool) {
        self.presence(|p, now| {
            p.clock(now);
            p.held = on;
            p.clock(now);
        });
    }

    pub fn set_private(&self, on: bool) {
        self.presence(|p, _| p.set_private(on));
    }

    /// Somebody is at the app. Called as often as they move.
    pub fn used(&self) {
        let mut i = self.lock();
        i.presence.used = Some(Instant::now());
        if i.presence.idle {
            self.changed.notify_one();
        }
    }

    // --- The socket ---------------------------------------------------------------------------

    fn connect(self: &Arc<Self>) {
        let gen = self.gen.fetch_add(1, Ordering::SeqCst) + 1;
        let me = self.clone();
        crate::rt::spawn(async move { me.run(gen).await });
    }

    /// The user asks for a try right now instead of waiting the pause out.
    pub fn retry(&self) {
        self.retry.notify_one();
    }

    async fn run(self: Arc<Self>, gen: u64) {
        let mut fails = 0;
        loop {
            self.own_key().await;
            let Some(key) = self.lock().account.as_ref().map(|a| a.key.clone()) else { return };
            let url = self.server.replacen("http", "ws", 1) + "/ws";
            // shortcut: straight to the server even with a proxy set, as Listen Together does.
            // Teach `connect_ws` the proxy when someone behind one asks.
            let (end, worked) = match connect_ws(&url).await {
                Ok(ws) => self.session(ws, key, gen).await,
                Err(e) => {
                    tracing::debug!(error = %e, "friends: no connection");
                    (End::Dropped, false)
                }
            };
            if self.gen.load(Ordering::SeqCst) != gen {
                return;
            }
            fails = if worked { 0 } else { fails + 1 };
            let mut wait = pause_before(fails, rand::random());
            match end {
                End::SignedOut => return self.forget_account(true),
                End::Update => return self.change(false, |i| i.view.phase = Phase::Update),
                End::Full(secs) => {
                    wait = Duration::from_secs_f64(secs as f64 * (0.5 + rand::random::<f64>()));
                    self.change(false, |i| {
                        i.view.phase = Phase::Full;
                        forget_presence(i);
                    });
                }
                // A blink of the network is not worth a word.
                End::Dropped if fails == 0 => {}
                End::Dropped => self.change(false, |i| {
                    i.view.phase = Phase::Offline;
                    forget_presence(i);
                }),
            }
            tokio::select! {
                () = tokio::time::sleep(wait) => {}
                () = self.retry.notified() => {}
            }
            if self.gen.load(Ordering::SeqCst) != gen {
                return;
            }
        }
    }

    /// A backup carries the key of the device it was made on. Two devices on one key are one to the
    /// server, and signing out on the old one would end this one too: ask for a key of our own first.
    /// Out of reach, the copied one works for now and this is asked again at the next connection.
    async fn own_key(&self) {
        let code = {
            let i = self.lock();
            i.account.as_ref().filter(|a| a.copied).and_then(|a| a.recovery.clone())
        };
        let Some(code) = code else { return };
        let c = Code { code, device: Some(device_name().into()) };
        let key = match self.get::<SignedIn>(Method::POST, "/v1/recover", c).await {
            Ok(s) => Some(s.key),
            // The code is an old one: the copied key is what there is.
            Err(e) if e == "gone" => None,
            Err(_) => return,
        };
        let row = {
            let mut i = self.lock();
            let Some(a) = &mut i.account else { return };
            a.copied = false;
            a.key = key.unwrap_or_else(|| a.key.clone());
            serde_json::to_string(a).unwrap_or_default()
        };
        self.db.set_setting(SETTING, &row);
    }

    /// One socket, until it ends. Whether it ever got as far as `state` comes with how it ended.
    async fn session<S>(
        self: &Arc<Self>,
        ws: tokio_tungstenite::WebSocketStream<S>,
        key: String,
        gen: u64,
    ) -> (End, bool)
    where
        S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
    {
        // Another profile may have signed in while this one was still connecting: `out` is theirs.
        let (tx, mut out) = mpsc::unbounded_channel();
        let ours = |i: &mut Inner, to| {
            let ours = self.gen.load(Ordering::SeqCst) == gen;
            if ours {
                i.out = to;
            }
            ours
        };
        if !ours(&mut self.lock(), Some(tx)) {
            return (End::Dropped, false);
        }
        let (mut say, mut hear) = ws.split();
        let line = |m: &ClientMessage| {
            Message::Text(serde_json::to_string(m).expect("a message serializes"))
        };
        let app = format!("desktop/{}", env!("CARGO_PKG_VERSION"));
        let idle = self.lock().presence.idle;
        let hello = ClientMessage::Hello { v: friends_protocol::VERSION, key, app, idle };
        if say.send(line(&hello)).await.is_err() {
            return (End::Dropped, false);
        }
        let mut worked = false;
        let mut ping = tokio::time::interval(PING);
        // The first one comes with `state`.
        let mut owed = tokio::time::interval(OWED);
        let mut heard = tokio::time::Instant::now();
        let end = loop {
            // Nothing is said before the server's first word.
            let (msg, wait) = match worked {
                true => self.lock().presence.step(Instant::now()),
                false => (None, None),
            };
            if let Some(m) = msg {
                if say.send(line(&m)).await.is_err() {
                    break End::Dropped;
                }
                continue;
            }
            let wait = wait.unwrap_or(Duration::from_secs(3600));
            tokio::select! {
                () = tokio::time::sleep(wait) => {}
                () = self.changed.notified() => {
                    if self.gen.load(Ordering::SeqCst) != gen {
                        break End::Dropped;
                    }
                }
                _ = ping.tick() => {
                    if heard.elapsed() > SILENCE || say.send(line(&ClientMessage::Ping)).await.is_err() {
                        break End::Dropped;
                    }
                }
                _ = owed.tick(), if worked => self.settle(),
                Some(m) = out.recv() => {
                    if say.send(line(&m)).await.is_err() {
                        break End::Dropped;
                    }
                }
                m = hear.next() => {
                    let Some(Ok(m)) = m else { break End::Dropped };
                    if self.gen.load(Ordering::SeqCst) != gen {
                        break End::Dropped;
                    }
                    heard = tokio::time::Instant::now();
                    let Message::Text(t) = m else { continue };
                    let Ok(m) = serde_json::from_str::<ServerMessage>(&t) else { continue };
                    worked |= matches!(m, ServerMessage::State { .. });
                    if let ServerMessage::Bye { reason, retry_after_s } = m {
                        break match reason.as_str() {
                            "signed_out" => End::SignedOut,
                            "update" => End::Update,
                            "full" => End::Full(retry_after_s.clamp(30, 3600)),
                            _ => End::Dropped,
                        };
                    }
                    self.heard(m);
                }
            }
        };
        ours(&mut self.lock(), None);
        (end, worked)
    }

    fn heard(self: &Arc<Self>, m: ServerMessage) {
        match m {
            ServerMessage::State { me, friends, items } => {
                self.change(true, |i| {
                    i.view.phase = Phase::On;
                    i.view.signed_out = false;
                    i.view.me = me;
                    i.view.friends = friends;
                    i.presence.connected();
                    // What was put away while the server was out of reach.
                    let late: Vec<_> = items.iter().filter(|x| i.gone.contains(&x.id)).collect();
                    for x in late {
                        if let Some(tx) = &i.out {
                            let _ = tx.send(ClientMessage::Dismiss { id: x.id.clone() });
                        }
                    }
                    i.view.items = items;
                });
                self.fetch_photos();
            }
            ServerMessage::Me { me } => {
                self.change(true, |i| i.view.me = me);
                self.fetch_photos();
            }
            ServerMessage::Friend { friend } => {
                self.change(true, |i| i.put_friend(friend));
                self.fetch_photos();
            }
            ServerMessage::FriendGone { id } => self.change(true, |i| i.drop_friend(&id)),
            ServerMessage::Presence { id, status, note } => self.change(false, |i| {
                if let Some(f) = i.view.friends.iter_mut().find(|f| f.id == id) {
                    (f.status, f.note) = (status, note);
                }
            }),
            ServerMessage::Playing { id, now, last } => self.change(false, |i| {
                if let Some(f) = i.view.friends.iter_mut().find(|f| f.id == id) {
                    (f.now, f.last) = (now, last);
                }
            }),
            ServerMessage::Item { item } => self.arrived(item),
            ServerMessage::ItemGone { id } => {
                self.change(true, |i| i.view.items.retain(|x| x.id != id))
            }
            ServerMessage::Bye { .. } | ServerMessage::Pong | ServerMessage::Unknown => {}
        }
    }

    fn arrived(self: &Arc<Self>, item: Item) {
        if item.kind == ItemKind::Unknown {
            return;
        }
        let answer = self.change(true, |i| {
            i.put_item(item.clone());
            item.kind == ItemKind::Room
                && i.view.asked.remove(&item.from).is_some_and(|until| until > now_secs())
        });
        // The answer to a knock opens by itself; the user already asked for it. Only on a server
        // they use anyway: another address is for them to agree to, as with any invite.
        if answer {
            let me = self.clone();
            crate::rt::spawn(async move {
                let same = me.same_server(&item).await;
                if same && me.join(&item).await.is_ok() {
                    return;
                }
                let _ = me.app.emit("friends-item", &item);
            });
            return;
        }
        let _ = self.app.emit("friends-item", &item);
    }

    // --- The server's answers -----------------------------------------------------------------

    async fn ask(&self, m: Method, path: &str, body: reqwest::Body) -> Res<reqwest::Response> {
        let mut r = crate::http::client()
            .request(m, format!("{}{path}", self.server))
            .header("User-Agent", concat!("Limusic/", env!("CARGO_PKG_VERSION")))
            .timeout(Duration::from_secs(15))
            .body(body);
        let key = self.lock().account.as_ref().map(|a| a.key.clone());
        if let Some(k) = key {
            r = r.bearer_auth(k);
        }
        let r = r.send().await.map_err(|e| {
            tracing::debug!(error = %e.without_url(), "friends: no answer");
            "offline".to_string()
        })?;
        if r.status().is_success() {
            return Ok(r);
        }
        #[derive(Deserialize)]
        struct Problem {
            error: String,
        }
        // Cloudflare answers for a server that is down, and not in our words.
        let away = matches!(r.status().as_u16(), 502..=504 | 520..=530);
        let code = r.json::<Problem>().await.map(|p| p.error).ok();
        Err(code.unwrap_or_else(|| if away { "offline" } else { "internal" }.into()))
    }

    async fn call(&self, m: Method, path: &str, body: impl Serialize) -> Res<()> {
        let body = serde_json::to_string(&body).map_err(|e| e.to_string())?;
        self.ask(m, path, body.into()).await.map(|_| ())
    }

    async fn get<T: serde::de::DeserializeOwned>(
        &self,
        m: Method,
        path: &str,
        body: impl Serialize,
    ) -> Res<T> {
        let body = serde_json::to_string(&body).map_err(|e| e.to_string())?;
        self.read(m, path, body.into()).await
    }

    async fn read<T: serde::de::DeserializeOwned>(
        &self,
        m: Method,
        path: &str,
        body: reqwest::Body,
    ) -> Res<T> {
        let gen = self.gen.load(Ordering::SeqCst);
        let answer = self.ask(m, path, body).await?.json().await.map_err(|_| "internal")?;
        // About a profile that was signed out meanwhile: none of it belongs in the one here now.
        if self.gen.load(Ordering::SeqCst) != gen {
            return Err("signed_out".into());
        }
        Ok(answer)
    }

    // --- The profile --------------------------------------------------------------------------

    fn sign_in(self: &Arc<Self>, s: SignedIn, recovery: Option<String>) {
        let account = Account {
            key: s.key,
            // The server gives one out only with a new profile.
            unread: s.recovery.is_some(),
            recovery: s.recovery.or(recovery),
            ..Account::default()
        };
        self.db.set_setting(SETTING, &serde_json::to_string(&account).unwrap_or_default());
        self.db.set_setting(SEEN, "0");
        self.change(true, |i| {
            i.account = Some(account);
            i.back = None;
            i.seen = 0;
            i.gone.clear();
            i.owed.clear();
            i.view = View { phase: Phase::Connecting, me: s.me, ..View::default() };
        });
        self.connect();
    }

    /// Make a profile. `photo` is a picture already cut to size.
    pub async fn create(
        self: &Arc<Self>,
        name: &str,
        face: Face,
        sharing: bool,
        photo: Option<Vec<u8>>,
    ) -> Res<()> {
        let p = Profile {
            name: Some(name.into()),
            face: Some(face),
            sharing: Some(sharing),
            device: Some(device_name().into()),
            ..Profile::default()
        };
        let s: SignedIn = self.get(Method::POST, "/v1/people", p).await?;
        self.sign_in(s, None);
        if let Some(jpeg) = photo {
            self.set_photo(jpeg).await?;
        }
        Ok(())
    }

    /// Back into a profile with its recovery code.
    pub async fn recover(self: &Arc<Self>, code: &str) -> Res<()> {
        let c = Code { code: code.into(), device: Some(device_name().into()) };
        let s: SignedIn = self.get(Method::POST, "/v1/recover", c).await?;
        self.sign_in(s, Some(clean_code(code)));
        Ok(())
    }

    /// Back in after the server signed this device out. The code stays whatever the answer is: one
    /// that is on the wrong database knows nobody.
    pub async fn come_back(self: &Arc<Self>) -> Res<()> {
        let code = self.lock().back.clone().ok_or("signed_out")?;
        let done = self.recover(&code).await;
        done.map_err(|e| if e == "gone" { "no_way_back".into() } else { e })
    }

    /// Into the profile of another device, with the code it shows.
    pub async fn claim(self: &Arc<Self>, code: &str) -> Res<()> {
        let c = Code { code: code.into(), device: Some(device_name().into()) };
        let s: SignedIn = self.get(Method::POST, "/v1/devices/claim", c).await?;
        self.sign_in(s, None);
        Ok(())
    }

    async fn update(&self, p: Profile) -> Res<()> {
        let gen = self.gen.load(Ordering::SeqCst);
        let me: Me = self.get(Method::PATCH, "/v1/me", p).await?;
        self.change_for(gen, true, |i| i.view.me = me);
        Ok(())
    }

    pub async fn set_name(&self, name: &str) -> Res<()> {
        self.update(Profile { name: Some(name.into()), ..Profile::default() }).await
    }

    /// A colour or a cover; either takes a picture away.
    pub async fn set_face(&self, face: Face) -> Res<()> {
        self.update(Profile { face: Some(face), ..Profile::default() }).await
    }

    /// Move a switch. It shows at once, and what hides needs nobody's yes: it holds here from this
    /// moment on, is written down, and the server is told until it has heard. Only what shows more
    /// goes back when it did not arrive. Returns whether the server knows by now.
    ///
    /// `again`: not the user but [`Self::settle`], which stands back once they decided otherwise.
    async fn switch(&self, w: Wish, again: bool) -> Res<bool> {
        let gen = self.gen.load(Ordering::SeqCst);
        let press = self.change(true, |i| {
            if again && !i.owed.contains(&w) {
                return None;
            }
            let owed = i.owed.iter().any(|x| x.same(&w));
            i.owed.retain(|x| !x.same(&w));
            let was = w.show(&mut i.view);
            if w.hides() {
                i.owed.push(w.clone());
            }
            i.presses += 1;
            i.pressed.push((i.presses, w.clone()));
            Some((i.presses, was, owed))
        });
        let Some((n, was, owed)) = press else { return Ok(true) };
        let one = self.switching.lock().await;
        // Pressed again since: that press tells the server.
        let late = self.lock().pressed_since(n, &w);
        let done = if late { Ok(None) } else { self.tell(&w).await };
        drop(one);
        // Gone: not friends any more, so there is nobody left to hide from.
        let heard = matches!(&done, Err(e) if e == "gone") || done.is_ok();
        self.change_for(gen, true, |i| {
            i.pressed.retain(|(m, _)| *m != n);
            if late || i.pressed_since(n, &w) {
                return;
            }
            if let Ok(Some(me)) = &done {
                i.view.me = me.clone();
            }
            if heard {
                i.owed.retain(|x| !x.same(&w));
            } else if w.hides() {
                i.quiet |= matches!(w, Wish::Shows(..));
            } else {
                // An off that is still owed is what it goes back to.
                if owed {
                    i.owed.push(was.clone());
                }
                was.show(&mut i.view);
            }
        });
        match done {
            Ok(_) => Ok(true),
            Err(e) if w.hides() && e != "gone" && e != "signed_out" => Ok(false),
            Err(e) => Err(e),
        }
    }

    /// Tell the server where a switch is. Answers with the profile where that is what changed.
    async fn tell(&self, w: &Wish) -> Res<Option<Me>> {
        let p = match w {
            Wish::Sharing(on) => Profile { sharing: Some(*on), ..Profile::default() },
            Wish::Status(s) => Profile { status: Some(*s), ..Profile::default() },
            Wish::Shows(id, on) => {
                let body = serde_json::json!({ "shows": on });
                return self
                    .call(Method::PATCH, &format!("/v1/friends/{id}"), body)
                    .await
                    .map(|()| None);
            }
        };
        self.get(Method::PATCH, "/v1/me", p).await.map(Some)
    }

    /// Tell the server what it has not heard yet.
    fn settle(self: &Arc<Self>) {
        let owed = self.lock().owed.clone();
        if owed.is_empty() {
            return;
        }
        let me = self.clone();
        crate::rt::spawn(async move {
            for w in owed {
                let _ = me.switch(w, true).await;
            }
        });
    }

    /// Whether friends see what plays here. This and the next two: false when it holds here and the
    /// server is still to hear of it.
    pub async fn set_sharing(&self, on: bool) -> Res<bool> {
        self.switch(Wish::Sharing(on), false).await
    }

    /// How friends see the user. `Off` is invisible: no song leaves this computer either.
    pub async fn set_status(&self, s: Status) -> Res<bool> {
        self.switch(Wish::Status(s), false).await
    }

    /// The line next to the status; an empty one takes it away. Shown at once, and put back if it did
    /// not arrive and is still the newest one.
    pub async fn set_note(&self, note: &str) -> Res<()> {
        let note = clean_note(note).ok_or("bad_name")?;
        let gen = self.gen.load(Ordering::SeqCst);
        let was = self.change(true, |i| std::mem::replace(&mut i.view.me.note, note.clone()));
        let p = Profile { note: Some(note.clone()), ..Profile::default() };
        let done = self.update(p).await;
        if done.is_err() {
            self.change_for(gen, true, |i| {
                if i.view.me.note == note {
                    i.view.me.note = was;
                }
            });
        }
        done
    }

    pub async fn set_photo(self: &Arc<Self>, jpeg: Vec<u8>) -> Res<()> {
        let gen = self.gen.load(Ordering::SeqCst);
        let me: Me = self.read(Method::PUT, "/v1/me/photo", jpeg.clone().into()).await?;
        if let Some(path) = self.photo(&me.face, false) {
            let _ = std::fs::create_dir_all(&self.photos);
            let _ = std::fs::write(path, jpeg);
        }
        self.change_for(gen, true, |i| i.view.me = me);
        Ok(())
    }

    pub async fn devices(&self) -> Res<Vec<Device>> {
        self.get(Method::GET, "/v1/me/devices", ()).await
    }

    /// Sign another device out. `new_code` for one that is lost: the recovery code on it would still
    /// work, so there is a new one before it hears anything.
    pub async fn end_device(&self, id: &str, new_code: bool) -> Res<()> {
        if new_code {
            self.new_recovery().await?;
        }
        self.call(Method::DELETE, &format!("/v1/me/devices/{id}"), ()).await
    }

    /// A code that signs another device in, good for two minutes.
    pub async fn device_code(&self) -> Res<String> {
        Ok(self.get::<Code>(Method::POST, "/v1/devices/code", ()).await?.code)
    }

    /// A new recovery code; the old one stops working.
    pub async fn new_recovery(&self) -> Res<String> {
        #[derive(Deserialize)]
        struct Recovery {
            recovery: String,
        }
        let r: Recovery = self.get(Method::POST, "/v1/me/recovery", ()).await?;
        let account = {
            let mut i = self.lock();
            let Some(a) = &mut i.account else { return Err("signed_out".into()) };
            a.recovery = Some(r.recovery.clone());
            a.unread = false;
            serde_json::to_string(a).unwrap_or_default()
        };
        self.db.set_setting(SETTING, &account);
        self.change(false, |_| ());
        Ok(r.recovery)
    }

    /// The user looked at the recovery code, or wants no more reminding of it.
    pub fn code_read(&self) {
        let account = {
            let mut i = self.lock();
            let Some(a) = i.account.as_mut().filter(|a| a.unread) else { return };
            a.unread = false;
            serde_json::to_string(a).unwrap_or_default()
        };
        self.db.set_setting(SETTING, &account);
        self.change(false, |_| ())
    }

    /// Sign this device out. The profile stays, for the others and for the recovery code. It happens
    /// here whether the server answers or not: false when it did not, and still lists this device.
    pub async fn sign_out(&self) -> bool {
        let gen = self.gen.load(Ordering::SeqCst);
        // When the server did that already, what is left to forget is the code.
        let told = !self.signed_in() || self.end_this().await.is_ok();
        self.leave(gen);
        told
    }

    /// The user let go of the profile that came with `gen`. The server took its time to hear it:
    /// another one that came here meanwhile stays.
    fn leave(&self, gen: u64) {
        if self.gen.load(Ordering::SeqCst) == gen || !self.signed_in() {
            self.forget_account(false);
        }
    }

    async fn end_this(&self) -> Res<()> {
        let end = async {
            match self.devices().await?.into_iter().find(|d| d.this) {
                Some(d) => self.end_device(&d.id, false).await,
                None => Ok(()),
            }
        };
        // The server knows nothing of this device any more, which is what was asked for.
        end.await.or_else(|e| if e == "signed_out" { Ok(()) } else { Err(e) })
    }

    /// Delete the profile, for everyone and for good.
    pub async fn delete(&self) -> Res<()> {
        let gen = self.gen.load(Ordering::SeqCst);
        self.call(Method::DELETE, "/v1/me", ()).await?;
        self.leave(gen);
        Ok(())
    }

    /// The profile leaves this computer. `signed_out`: it was the server that said so, and not the user.
    /// The recovery code stays then. It may be a mistake, or another device's doing, and the code can be
    /// the only way back into the profile.
    fn forget_account(&self, signed_out: bool) {
        self.gen.fetch_add(1, Ordering::SeqCst);
        let back = self.lock().account.take().and_then(|a| a.recovery).filter(|_| signed_out);
        match back.clone() {
            Some(code) => {
                let left = Account { recovery: Some(code), ..Account::default() };
                self.db.set_setting(SETTING, &serde_json::to_string(&left).unwrap_or_default());
            }
            None => self.db.delete_setting(SETTING),
        }
        self.db.delete_setting(CACHE);
        self.db.delete_setting(SEEN);
        let _ = std::fs::remove_dir_all(&self.photos);
        self.change(false, |i| {
            i.gone.clear();
            i.owed.clear();
            i.view = View { signed_out, way_back: back.is_some(), ..View::default() };
            i.back = back;
        });
    }

    // --- Friends ------------------------------------------------------------------------------

    pub async fn link(&self, new: bool) -> Res<Link> {
        self.get(Method::POST, if new { "/v1/link/new" } else { "/v1/link" }, ()).await
    }

    /// Who a code is from. Works without a profile too.
    pub async fn look(&self, code: &str) -> Res<LinkOwner> {
        self.get(Method::GET, &format!("/v1/links/{}", clean_code(code)), ()).await
    }

    pub async fn add(self: &Arc<Self>, code: &str) -> Res<Friend> {
        let path = format!("/v1/links/{}/open", clean_code(code));
        let gen = self.gen.load(Ordering::SeqCst);
        let f: Friend = self.get(Method::POST, &path, ()).await?;
        self.change_for(gen, true, |i| i.put_friend(f.clone()));
        self.fetch_photos();
        Ok(f)
    }

    pub async fn remove(&self, id: &str) -> Res<()> {
        let gen = self.gen.load(Ordering::SeqCst);
        self.call(Method::DELETE, &format!("/v1/friends/{id}"), ()).await?;
        self.change_for(gen, true, |i| i.drop_friend(id));
        Ok(())
    }

    /// Whether this one friend sees what plays here.
    pub async fn set_shows(&self, id: &str, on: bool) -> Res<bool> {
        self.switch(Wish::Shows(id.into(), on), false).await
    }

    pub async fn block(&self, id: &str) -> Res<()> {
        let gen = self.gen.load(Ordering::SeqCst);
        self.call(Method::POST, "/v1/blocks", serde_json::json!({ "id": id })).await?;
        self.change_for(gen, true, |i| i.drop_friend(id));
        Ok(())
    }

    pub async fn blocked(&self) -> Res<Vec<Blocked>> {
        self.get(Method::GET, "/v1/blocks", ()).await
    }

    pub async fn unblock(&self, id: &str) -> Res<()> {
        self.call(Method::DELETE, &format!("/v1/blocks/{id}"), ()).await
    }

    pub async fn report(&self, id: &str) -> Res<()> {
        self.call(Method::POST, "/v1/reports", serde_json::json!({ "id": id })).await
    }

    // --- Sending ------------------------------------------------------------------------------

    async fn send(&self, s: Send) -> Res<Vec<String>> {
        Ok(self.get::<Sent>(Method::POST, "/v1/send", s).await?.ids)
    }

    /// Send a song to friends. What comes back takes it back ([`Self::unsend`]).
    pub async fn send_song(&self, to: Vec<String>, track: Track) -> Res<Vec<String>> {
        self.send(Send { to, kind: ItemKind::Song, track: Some(track), ..Send::default() }).await
    }

    pub async fn unsend(&self, ids: Vec<String>) -> Res<()> {
        self.call(Method::POST, "/v1/unsend", Sent { ids }).await
    }

    /// Done with it, here and on every other device.
    pub fn dismiss(&self, ids: &[String]) {
        self.change(true, |i| {
            for id in ids {
                // Kept until the next start: an answer already on its way must not bring it back.
                i.gone.insert(id.clone());
                if let Some(tx) = &i.out {
                    let _ = tx.send(ClientMessage::Dismiss { id: id.clone() });
                }
            }
        });
    }

    /// The user looked at what waits.
    pub fn mark_seen(&self) {
        let newest = {
            let i = self.lock();
            i.view.items.iter().map(|x| x.at).max().filter(|at| *at > i.seen)
        };
        if let Some(at) = newest {
            self.db.set_setting(SEEN, &at.to_string());
            self.change(false, |i| i.seen = at);
        }
    }

    // --- Listening together -------------------------------------------------------------------

    /// Ask a friend whether you can listen along. Their app opens a room if they say yes, and ours
    /// goes in by itself ([`Self::arrived`]).
    pub async fn knock(&self, id: &str) -> Res<()> {
        self.change(false, |i| i.view.asked.insert(id.into(), now_secs() + KNOCK_SECS));
        let s = Send { to: vec![id.into()], kind: ItemKind::Knock, ..Send::default() };
        let done = self.send(s).await;
        if done.is_err() {
            self.change(false, |i| i.view.asked.remove(id));
        }
        done.map(|_| ())
    }

    /// Changed their mind, or five minutes went by.
    pub fn stop_asking(&self, id: &str) {
        self.change(false, |i| i.view.asked.remove(id));
    }

    /// Invite friends to the room this desktop is in, opening one if there is none. They come in
    /// without the host having to say yes again.
    pub async fn invite(&self, to: Vec<String>) -> Res<()> {
        let st = self.app.try_state().ok_or("internal")?;
        let opening = self.opening.lock().await;
        if !st.lt.in_room().await {
            let me = self.enter(&st.lt).await;
            let control = self.db.get_setting(FRIENDS_CONTROL_KEY).as_deref() != Some("0");
            st.lt.create_room_for_friends(me, control).await;
        }
        let deadline = Instant::now() + Duration::from_secs(20);
        let invite = loop {
            let s = st.lt.snapshot().await;
            if let Some(code) = s["roomCode"].as_str().filter(|c| !c.is_empty()) {
                break invite::make(s["serverUrl"].as_str().unwrap_or_default(), code);
            }
            if Instant::now() > deadline {
                return Err("no_room".into());
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        };
        drop(opening);
        let names: Vec<String> = {
            let i = self.lock();
            to.iter().filter_map(|id| i.view.friend(id)).map(|f| f.name.clone()).collect()
        };
        st.lt.expect(names).await;
        self.send(Send { to, kind: ItemKind::Room, invite: Some(invite), ..Send::default() })
            .await
            .map(|_| ())
    }

    /// The name to go into a room by. Friends know each other by their faces, so ours comes along
    /// unless the user picked one for rooms. A picture of their own stays here: rooms take none.
    async fn enter(&self, lt: &crate::listentogether::LtSession) -> String {
        if let Some(face) = self.room_face() {
            lt.wear_unless_picked(face).await;
        }
        self.lock().view.me.name.clone()
    }

    /// Our face as rooms know them, while there is a profile.
    pub fn room_face(&self) -> Option<listen_protocol::Face> {
        let i = self.lock();
        i.account.as_ref()?;
        let me = &i.view.me.face;
        Some(listen_protocol::Face { tint: Some(me.tint), cover: me.cover.clone(), pic: None })
    }

    /// Say yes to a knock.
    pub async fn let_in(&self, knock: &Item) -> Res<()> {
        self.invite(vec![knock.from.clone()]).await?;
        self.dismiss(std::slice::from_ref(&knock.id));
        Ok(())
    }

    /// Whether an invite is for the server this desktop is set to, or the usual one.
    pub async fn same_server(&self, room: &Item) -> bool {
        let Some(i) = room.invite.as_deref().and_then(invite::parse) else { return false };
        let Some(st) = self.app.try_state() else { return false };
        i.server.is_empty() || st.lt.snapshot().await["serverUrl"].as_str() == Some(&i.server)
    }

    /// Go into the room a friend invited us to.
    pub async fn join(&self, room: &Item) -> Res<()> {
        let st = self.app.try_state().ok_or("internal")?;
        let i = room.invite.as_deref().and_then(invite::parse).filter(|i| !i.code.is_empty());
        let i = i.ok_or("gone")?;
        if st.lt.in_room().await {
            return Err("in_room".into());
        }
        if st.lt.snapshot().await["serverUrl"].as_str() != Some(&i.server) {
            st.db.set_setting("lt_server_url", &i.server);
            st.lt.set_server_url(i.server).await;
        }
        let me = self.enter(&st.lt).await;
        st.lt.join_room(i.code, me).await;
        self.dismiss(std::slice::from_ref(&room.id));
        Ok(())
    }

    // --- Pictures -----------------------------------------------------------------------------

    /// Where a face's picture is on this computer: `there` only when it has arrived.
    pub fn photo(&self, face: &Face, there: bool) -> Option<PathBuf> {
        let id = face.photo.as_ref().filter(|id| {
            // It becomes a file name.
            let plain = |b: u8| b.is_ascii_alphanumeric() || b == b'-' || b == b'_';
            !id.is_empty() && id.len() <= 64 && id.bytes().all(plain)
        })?;
        Some(self.photos.join(format!("{id}.jpg"))).filter(|p| !there || p.exists())
    }

    /// Bring in the pictures that are missing and drop the ones nobody has any more.
    fn fetch_photos(self: &Arc<Self>) {
        if self.fetching.swap(true, Ordering::SeqCst) {
            return;
        }
        let me = self.clone();
        crate::rt::spawn(async move {
            let wanted = || -> HashMap<PathBuf, String> {
                let v = me.view();
                let faces = v.friends.iter().map(|f| &f.face).chain([&v.me.face]);
                faces.filter_map(|f| Some((me.photo(f, false)?, f.photo.clone()?))).collect()
            };
            let mut tried = HashSet::new();
            while let Some((path, id)) =
                wanted().into_iter().find(|(p, _)| !p.exists() && !tried.contains(p))
            {
                tried.insert(path.clone());
                let r = me.ask(Method::GET, &format!("/v1/photos/{id}"), "".into()).await;
                let Ok(r) = r else { continue };
                let Ok(jpeg) = r.bytes().await else { continue };
                let _ = std::fs::create_dir_all(&me.photos);
                if is_photo(&jpeg) && std::fs::write(&path, jpeg).is_ok() {
                    me.emit();
                }
            }
            let keep = wanted();
            for old in std::fs::read_dir(&me.photos).into_iter().flatten().flatten() {
                if !keep.contains_key(&old.path()) {
                    let _ = std::fs::remove_file(old.path());
                }
            }
            me.fetching.store(false, Ordering::SeqCst);
        });
    }
}

/// A friend as nobody knows more about them: no song and no status.
fn at_rest(f: Friend) -> Friend {
    Friend { now: None, last: None, status: Status::Off, note: String::new(), ..f }
}

/// Out of reach for longer than a blink: nobody can say who is there and what they play.
fn forget_presence(i: &mut Inner) {
    for f in &mut i.view.friends {
        *f = Friend { last: f.last.take(), ..at_rest(f.clone()) };
    }
}

/// What this device is called in the list of the user's own devices. Not the computer's name, which
/// is often somebody's.
fn device_name() -> &'static str {
    match std::env::consts::OS {
        "windows" => "Windows",
        "macos" => "Mac",
        _ => "Linux",
    }
}

#[cfg(test)]
mod tests;
