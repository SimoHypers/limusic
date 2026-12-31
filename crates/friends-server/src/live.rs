//! Who is here and what they play. All of it in memory: a restart forgets it, and each app says
//! again what it plays when it comes back.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::ws::{Message, Utf8Bytes, WebSocket};
use friends_protocol::{
    clean_words, ClientMessage, Friend, Item, ItemKind, Me, ServerMessage, Song, Status, Track,
    KNOCK_SECS, ROOM_SECS,
};
use tokio::sync::mpsc;

use crate::{now_secs, store, App};

/// A dropped socket keeps its song and its person's status this long, so a blink of the network
/// shows nothing.
const KEEP_SECS: i64 = 90;
const KEEP_LAST_SECS: i64 = store::DAY;
/// Messages an app may be behind before its socket closes and it starts over from a fresh `state`.
const QUEUE: usize = 64;
/// More devices than anybody has: past it the oldest socket goes, so one person cannot take the room
/// everybody shares.
const SOCKETS: usize = 10;
/// Apps ping every 45 s.
const SILENCE: Duration = Duration::from_secs(150);
const HELLO: Duration = Duration::from_secs(15);

#[derive(Default)]
pub struct Live {
    people: HashMap<String, Person>,
    /// Room invites and knocks, with who they are for.
    signals: Vec<(String, Item)>,
    /// Codes that add a device: the person, and when it runs out.
    pub codes: HashMap<String, (String, i64)>,
    next: u64,
}

#[derive(Default)]
struct Person {
    socks: Vec<Sock>,
    /// What each of their devices plays, the newest song last: that one is what friends see.
    now: Vec<Now>,
    last: Option<Song>,
    /// The status they picked and their line of text.
    mood: (Status, String),
    /// When their last socket went away.
    left_at: Option<i64>,
    /// The status their friends were told last.
    told: Status,
}

impl Person {
    /// While the last socket is only just gone, what it was before.
    fn idle(&self) -> bool {
        match self.socks.is_empty() {
            true => self.told == Status::Idle,
            false => self.socks.iter().all(|s| s.idle),
        }
    }
}

/// The song a device plays.
struct Now {
    song: Song,
    sock: u64,
    /// The device, which can come back on another socket.
    session: String,
    /// When its socket went away.
    lost_at: Option<i64>,
}

struct Sock {
    id: u64,
    session: String,
    idle: bool,
    tx: mpsc::Sender<Utf8Bytes>,
}

fn text(m: &ServerMessage) -> Utf8Bytes {
    serde_json::to_string(m).unwrap_or_default().into()
}

impl Live {
    fn online(&self) -> usize {
        self.people.values().map(|p| p.socks.len()).sum()
    }

    /// Tell every device of `person`. One that cannot keep up is let go.
    pub fn tell(&mut self, person: &str, m: &ServerMessage) {
        let Some(p) = self.people.get_mut(person).filter(|p| !p.socks.is_empty()) else { return };
        let m = text(m);
        p.socks.retain(|s| s.tx.try_send(m.clone()).is_ok());
    }

    /// Close the sockets of `person`, or only those of one device, which takes what it played along.
    /// The caller announces that.
    pub fn sign_out(&mut self, person: &str, session: Option<&str>) {
        let Some(p) = self.people.get_mut(person) else { return };
        p.now.retain(|n| session.is_some_and(|id| id != n.session));
        p.last = None;
        let bye = text(&ServerMessage::Bye { reason: "signed_out".into(), retry_after_s: 0 });
        p.socks.retain(|s| {
            let stays = session.is_some_and(|id| id != s.session);
            if !stays {
                let _ = s.tx.try_send(bye.clone());
            }
            stays
        });
    }

    pub fn forget(&mut self, person: &str) {
        self.sign_out(person, None);
        self.people.remove(person);
        self.signals.retain(|(to, i)| to != person && i.from != person);
        self.codes.retain(|_, (p, _)| p != person);
    }

    /// Nothing waits between these two any more.
    pub fn part(&mut self, a: &str, b: &str) {
        self.signals.retain(|(to, i)| !((to == a && i.from == b) || (to == b && i.from == a)));
    }

    fn songs(&self, person: &str) -> (Option<Song>, Option<Song>) {
        self.people
            .get(person)
            .map(|p| (p.now.last().map(|n| n.song.clone()), p.last.clone()))
            .unwrap_or_default()
    }

    /// What friends see of `person`: nothing tells someone invisible from someone who is not here.
    fn status(&self, person: &str) -> (Status, String) {
        let here = |p: &&Person| !p.socks.is_empty() || p.left_at.is_some();
        let Some(p) = self.people.get(person).filter(here) else { return Default::default() };
        match p.mood.0 {
            Status::Off => Default::default(),
            Status::On if p.idle() => (Status::Idle, p.mood.1.clone()),
            s => (s, p.mood.1.clone()),
        }
    }

    /// The caller tells their friends. Somebody who turns invisible looks like somebody who left: what
    /// they played ends, and stays their last song.
    pub fn set_mood(&mut self, person: &str, mood: (Status, String), now: i64) {
        if mood.0 == Status::Off {
            self.stop(person, now, |_| true);
        }
        let Some(p) = self.people.get_mut(person) else { return };
        p.mood = mood;
        let status = self.status(person).0;
        if let Some(p) = self.people.get_mut(person) {
            p.told = status;
        }
    }

    /// `friend` with their status, and with their songs if the reader may see them.
    pub fn as_seen(&self, (mut f, visible): (Friend, bool)) -> Friend {
        (f.status, f.note) = self.status(&f.id);
        if visible {
            (f.now, f.last) = self.songs(&f.id);
        }
        f
    }

    /// Keep a room invite or a knock for `to` until it runs out. A newer one takes its place.
    pub fn signal(&mut self, to: &str, item: Item) {
        self.signals.retain(|(t, i)| !(t == to && i.from == item.from && i.kind == item.kind));
        self.tell(to, &ServerMessage::Item { item: item.clone() });
        self.signals.push((to.into(), item));
    }

    /// Take away the signal `id` that waits for `to`, or that `from` sent. Returns who had it.
    pub fn drop_signal(
        &mut self,
        id: &str,
        to: Option<&str>,
        from: Option<&str>,
    ) -> Option<String> {
        let i = self.signals.iter().position(|(t, i)| {
            i.id == id && to.is_none_or(|x| x == t) && from.is_none_or(|x| x == i.from)
        })?;
        let (to, _) = self.signals.remove(i);
        self.tell(&to, &ServerMessage::ItemGone { id: id.into() });
        Some(to)
    }

    fn signals_for(&self, person: &str) -> impl Iterator<Item = &Item> {
        let me = person.to_string();
        self.signals.iter().filter(move |(t, _)| *t == me).map(|(_, i)| i)
    }

    /// The songs that `ends` picks are over. The one friends saw becomes the last one; false when they
    /// saw none of them.
    fn stop(&mut self, person: &str, now: i64, ends: impl Fn(&Now) -> bool) -> bool {
        let Some(p) = self.people.get_mut(person) else { return false };
        let seen = p.now.last().is_some_and(&ends);
        let (mut over, on) = std::mem::take(&mut p.now).into_iter().partition::<Vec<_>, _>(ends);
        p.now = on;
        if let Some(n) = over.pop().filter(|_| seen) {
            p.last = Some(Song { at: now, ..n.song });
        }
        seen
    }
}

fn signal_ends(i: &Item) -> i64 {
    i.at + if i.kind == ItemKind::Knock { KNOCK_SECS } else { ROOM_SECS }
}

/// Tell whoever may see it what `person` plays now. Here and wherever else who may see something is
/// read: the database stays locked until `live` is, or somebody hidden from in between is told after.
pub fn announce(app: &App, person: &str) {
    let db = app.db();
    let watchers = store::watchers(&db, person).unwrap_or_default();
    let mut live = app.live();
    drop(db);
    let (now, last) = live.songs(person);
    let m = ServerMessage::Playing { id: person.into(), now, last };
    for w in &watchers {
        live.tell(w, &m);
    }
}

/// Tell friends when `person` appears another way than they were told last.
fn appear(app: &App, person: &str) {
    let db = app.db();
    let friends = store::friend_ids(&db, person).unwrap_or_default();
    let mut live = app.live();
    drop(db);
    let (status, note) = live.status(person);
    let Some(p) = live.people.get_mut(person) else { return };
    if std::mem::replace(&mut p.told, status) == status {
        return;
    }
    let m = ServerMessage::Presence { id: person.into(), status, note };
    for f in &friends {
        live.tell(f, &m);
    }
}

/// Every 15 seconds: people and songs whose app went away, invites that ran out, last songs of yesterday.
pub fn tick(app: &App, now: i64) {
    let (mut ended, mut left) = (Vec::new(), Vec::new());
    {
        let mut live = app.live();
        let lost = |n: &Now| n.lost_at.is_some_and(|t| t + KEEP_SECS <= now);
        let whose: Vec<String> = live
            .people
            .iter()
            .filter(|(_, p)| p.now.iter().any(lost))
            .map(|(id, _)| id.clone())
            .collect();
        for id in whose {
            if live.stop(&id, now, lost) {
                ended.push(id);
            }
        }
        for (id, p) in &mut live.people {
            if p.left_at.is_some_and(|t| t + KEEP_SECS <= now) {
                p.left_at = None;
                left.push(id.clone());
            }
            if p.last.as_ref().is_some_and(|l| l.at + KEEP_LAST_SECS <= now) {
                p.last = None;
                if p.now.is_empty() {
                    ended.push(id.clone());
                }
            }
        }
        live.people.retain(|_, p| {
            let seen = p.told != Status::Off || !p.now.is_empty() || p.last.is_some();
            seen || !p.socks.is_empty()
        });
        let over: Vec<String> = live
            .signals
            .iter()
            .filter(|(_, i)| signal_ends(i) <= now)
            .map(|(_, i)| i.id.clone())
            .collect();
        for id in over {
            live.drop_signal(&id, None, None);
        }
        live.codes.retain(|_, (_, end)| *end > now);
    }
    for id in ended {
        announce(app, &id);
    }
    for id in left {
        appear(app, &id);
    }
}

/// The longest title and artist passed on, in bytes. What is over it is cut off.
const WORDS_MAX: usize = 400;

/// A track as it may be passed on: a YouTube id and texts that draw as one line.
pub fn clean_track(mut t: Track) -> Option<Track> {
    let id = t.id.len() == 11
        && t.id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    t.title = clean_words(&t.title, WORDS_MAX);
    t.artist = clean_words(&t.artist, WORDS_MAX);
    if !id || t.title.is_empty() {
        return None;
    }
    t.thumbnail = t.thumbnail.filter(|u| u.len() <= 512);
    t.duration_ms = t.duration_ms.clamp(0, 86_400_000);
    t.queued_by = None;
    Some(t)
}

fn state(app: &App, me: Me) -> rusqlite::Result<ServerMessage> {
    let db = app.db();
    let friends = store::friends(&db, &me.id)?;
    let mut items = store::items(&db, &me.id, now_secs())?;
    let live = app.live();
    drop(db);
    items.extend(live.signals_for(&me.id).cloned());
    items.sort_by_key(|i| std::cmp::Reverse(i.at));
    let friends = friends.into_iter().map(|f| live.as_seen(f)).collect();
    Ok(ServerMessage::State { me, friends, items })
}

fn bye(reason: &str, retry_after_s: u64) -> ServerMessage {
    ServerMessage::Bye { reason: reason.into(), retry_after_s }
}

/// One app's socket, from `hello` to the end. One task holds both directions: at thousands of
/// sockets a second task each is memory for nothing.
pub async fn socket(app: Arc<App>, mut ws: WebSocket) {
    let hello = tokio::time::timeout(HELLO, ws.recv()).await;
    let Ok(Some(Ok(Message::Text(t)))) = hello else { return };
    let Ok(ClientMessage::Hello { key, idle, .. }) = serde_json::from_str(&t) else { return };
    let joined = join(&app, &mut ws, &key, idle).await;
    let Some((person, session, mut rx, sock)) = joined else { return };
    appear(&app, &person);

    let mut heard = tokio::time::Instant::now();
    loop {
        tokio::select! {
            out = rx.recv() => {
                let Some(m) = out else { break };
                // A reader that stopped reading: its queue fills and `tell` lets it go.
                let sent = tokio::time::timeout(Duration::from_secs(20), ws.send(Message::Text(m)));
                if !matches!(sent.await, Ok(Ok(()))) {
                    break;
                }
            }
            m = tokio::time::timeout_at(heard + SILENCE, ws.recv()) => {
                let Ok(Some(Ok(m))) = m else { break };
                heard = tokio::time::Instant::now();
                let Message::Text(t) = m else { continue };
                // Something this server does not understand is skipped, not punished.
                let Ok(m) = serde_json::from_str::<ClientMessage>(&t) else { continue };
                if !app.allow("ws", &session, 600, 60) {
                    break;
                }
                heard_message(&app, &person, &session, sock, m);
            }
        }
    }
    gone(&app, &person, sock);
    // The device that is left may be the idle one.
    appear(&app, &person);
}

/// A socket ended.
fn gone(app: &App, person: &str, sock: u64) {
    let mut live = app.live();
    let Some(p) = live.people.get_mut(person) else { return };
    p.socks.retain(|s| s.id != sock);
    if p.socks.is_empty() {
        p.left_at = Some(now_secs());
    }
    for n in p.now.iter_mut().filter(|n| n.sock == sock) {
        n.lost_at = Some(now_secs());
    }
}

type Joined = (String, String, mpsc::Receiver<Utf8Bytes>, u64);

/// Whose key it is, with this socket on their list. `None` only when nobody has the key. One step under the database's
/// lock: a new status or a sign-out is in what is read here, or it finds the socket there.
fn enter(
    app: &App,
    key: &str,
    idle: bool,
    tx: &mpsc::Sender<Utf8Bytes>,
) -> rusqlite::Result<Option<(Me, String, u64)>> {
    let db = app.db();
    let Some((person, session)) = store::session(&db, key)? else { return Ok(None) };
    let _ = store::seen(&db, &person, &session, now_secs());
    let (me, mood) = (store::me(&db, &person)?, store::mood(&db, &person)?);
    let mut live = app.live();
    drop(db);
    live.next += 1;
    let id = live.next;
    let p = live.people.entry(person).or_default();
    if p.socks.len() >= SOCKETS {
        p.socks.remove(0);
    }
    p.socks.push(Sock { id, session: session.clone(), idle, tx: tx.clone() });
    p.left_at = None;
    p.mood = mood;
    Ok(Some((me, session, id)))
}

async fn join(app: &App, ws: &mut WebSocket, key: &str, idle: bool) -> Option<Joined> {
    // Before the key: switched off means that nobody is told anything about theirs.
    if app.live().online() >= app.cfg.max_online {
        let _ = ws.send(Message::Text(text(&bye("full", 300)))).await;
        return None;
    }
    let (tx, rx) = mpsc::channel(QUEUE);
    let (me, session, sock) = match enter(app, key, idle, &tx) {
        Ok(Some(who)) => who,
        Ok(None) => {
            let _ = ws.send(Message::Text(text(&bye("signed_out", 0)))).await;
            return None;
        }
        // Not a word: the app takes it for a lost connection and tries again.
        Err(e) => {
            eprintln!("database: {e}");
            return None;
        }
    };
    let person = me.id.clone();
    // After the socket is on the list, so nothing that happens in between is missed. Whatever was
    // queued before it is in it too, and says the same.
    let Ok(state) = state(app, me) else {
        gone(app, &person, sock);
        return None;
    };
    let _ = tx.try_send(text(&state));
    Some((person, session, rx, sock))
}

fn heard_message(app: &App, person: &str, session: &str, sock: u64, m: ClientMessage) {
    match m {
        ClientMessage::Song { track } => {
            let Some(track) = clean_track(track) else { return };
            // Each one goes to all of their friends. An app says one after 3 seconds of it.
            if !app.allow("song", person, 30, 60) {
                return;
            }
            {
                let mut live = app.live();
                let Some(p) = live.people.get_mut(person) else { return };
                // The apps say nothing while they are invisible. If one does, it is not kept.
                if p.mood.0 == Status::Off {
                    return;
                }
                let mine = |n: &Now| n.session == session;
                // The same song again is a socket that came back.
                let same = p.now.iter_mut().find(|n| mine(n) && n.song.track.id == track.id);
                if let Some(n) = same {
                    (n.sock, n.lost_at) = (sock, None);
                    return;
                }
                let (at, session) = (now_secs(), session.to_owned());
                live.stop(person, at, mine);
                let Some(p) = live.people.get_mut(person) else { return };
                p.now.push(Now { song: Song { track, at }, sock, session, lost_at: None });
            }
            announce(app, person);
        }
        ClientMessage::Stopped { forget } => {
            let changed = {
                let mut live = app.live();
                // Only what this device plays. Another one of theirs may go on.
                let stopped = live.stop(person, now_secs(), |n| n.session == session);
                let had =
                    forget && live.people.get_mut(person).is_some_and(|p| p.last.take().is_some());
                stopped || had
            };
            if changed {
                announce(app, person);
            }
        }
        ClientMessage::Idle { on } => {
            // As with songs.
            if !app.allow("idle", person, 30, 60) {
                return;
            }
            let mut live = app.live();
            let socks = live.people.get_mut(person).into_iter().flat_map(|p| &mut p.socks);
            for s in socks.filter(|s| s.id == sock) {
                s.idle = on;
            }
            drop(live);
            appear(app, person);
        }
        ClientMessage::Dismiss { id } => {
            if app.live().drop_signal(&id, Some(person), None).is_some() {
                return;
            }
            if store::dismiss(&app.db(), person, &id).unwrap_or(false) {
                app.live().tell(person, &ServerMessage::ItemGone { id });
            }
        }
        ClientMessage::Ping => {
            let live = app.live();
            let mut socks = live.people.get(person).into_iter().flat_map(|p| &p.socks);
            if let Some(s) = socks.find(|s| s.id == sock) {
                let _ = s.tx.try_send(text(&ServerMessage::Pong));
            }
        }
        ClientMessage::Hello { .. } | ClientMessage::Unknown => {}
    }
}
