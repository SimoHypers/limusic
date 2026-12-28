//! Who is here and what they play. All of it in memory: a restart forgets it, and each app says
//! again what it plays when it comes back.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::ws::{Message, Utf8Bytes, WebSocket};
use friends_protocol::{
    ClientMessage, Friend, Item, ItemKind, Me, ServerMessage, Song, Track, KNOCK_SECS, ROOM_SECS,
};
use tokio::sync::mpsc;

use crate::{now_secs, store, App};

/// A dropped socket keeps its song this long, so a blink of the network shows nothing.
const KEEP_SONG_SECS: i64 = 90;
const KEEP_LAST_SECS: i64 = store::DAY;
/// Messages an app may be behind before its socket closes and it starts over from a fresh `state`.
const QUEUE: usize = 64;
/// Apps ping every 50 s.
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
    /// The song, and the socket that said so.
    now: Option<(Song, u64)>,
    last: Option<Song>,
    /// When the socket behind `now` went away.
    lost_at: Option<i64>,
}

struct Sock {
    id: u64,
    session: String,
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

    /// Close the sockets of `person`, or only those of one device.
    pub fn sign_out(&mut self, person: &str, session: Option<&str>) {
        let Some(p) = self.people.get_mut(person) else { return };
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
            .map(|p| (p.now.as_ref().map(|(s, _)| s.clone()), p.last.clone()))
            .unwrap_or_default()
    }

    /// `friend` with their songs, if the reader may see them.
    pub fn with_songs(&self, (mut f, visible): (Friend, bool)) -> Friend {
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

    /// What plays ended: it becomes the last song. False when nothing played.
    fn stop(&mut self, person: &str, now: i64) -> bool {
        let Some(p) = self.people.get_mut(person) else { return false };
        let Some((song, _)) = p.now.take() else { return false };
        p.last = Some(Song { at: now, ..song });
        p.lost_at = None;
        true
    }
}

fn signal_ends(i: &Item) -> i64 {
    i.at + if i.kind == ItemKind::Knock { KNOCK_SECS } else { ROOM_SECS }
}

/// Tell whoever may see it what `person` plays now.
pub fn announce(app: &App, person: &str) {
    let watchers = store::watchers(&app.db(), person).unwrap_or_default();
    let mut live = app.live();
    let (now, last) = live.songs(person);
    let m = ServerMessage::Playing { id: person.into(), now, last };
    for w in &watchers {
        live.tell(w, &m);
    }
}

/// Every 15 seconds: songs whose app went away, invites that ran out, last songs of yesterday.
pub fn tick(app: &App, now: i64) {
    let mut ended = Vec::new();
    {
        let mut live = app.live();
        let lost: Vec<String> = live
            .people
            .iter()
            .filter(|(_, p)| p.lost_at.is_some_and(|t| t + KEEP_SONG_SECS <= now))
            .map(|(id, _)| id.clone())
            .collect();
        for id in lost {
            if live.stop(&id, now) {
                ended.push(id);
            }
        }
        for (id, p) in &mut live.people {
            if p.last.as_ref().is_some_and(|l| l.at + KEEP_LAST_SECS <= now) {
                p.last = None;
                if p.now.is_none() {
                    ended.push(id.clone());
                }
            }
        }
        live.people.retain(|_, p| !p.socks.is_empty() || p.now.is_some() || p.last.is_some());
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
}

/// A track as it may be passed on: a YouTube id and texts of a sane length.
pub fn clean_track(mut t: Track) -> Option<Track> {
    let id = t.id.len() == 11
        && t.id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    if !id || t.title.trim().is_empty() || t.title.len() > 400 || t.artist.len() > 400 {
        return None;
    }
    t.thumbnail = t.thumbnail.filter(|u| u.len() <= 512);
    t.duration_ms = t.duration_ms.clamp(0, 86_400_000);
    t.queued_by = None;
    Some(t)
}

fn state(app: &App, me: Me) -> rusqlite::Result<ServerMessage> {
    let (friends, mut items) = {
        let db = app.db();
        (store::friends(&db, &me.id)?, store::items(&db, &me.id, now_secs())?)
    };
    let live = app.live();
    items.extend(live.signals_for(&me.id).cloned());
    items.sort_by_key(|i| std::cmp::Reverse(i.at));
    let friends = friends.into_iter().map(|f| live.with_songs(f)).collect();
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
    let Ok(ClientMessage::Hello { key, .. }) = serde_json::from_str(&t) else { return };
    let Some((person, session, mut rx, sock)) = join(&app, &mut ws, &key).await else { return };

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
                heard_message(&app, &person, sock, m);
            }
        }
    }
    let mut live = app.live();
    if let Some(p) = live.people.get_mut(&person) {
        p.socks.retain(|s| s.id != sock);
        if p.now.as_ref().is_some_and(|(_, s)| *s == sock) {
            p.lost_at = Some(now_secs());
        }
    }
}

type Joined = (String, String, mpsc::Receiver<Utf8Bytes>, u64);

async fn join(app: &App, ws: &mut WebSocket, key: &str) -> Option<Joined> {
    let who = {
        let db = app.db();
        store::session(&db, key).ok()?.and_then(|(person, session)| {
            let _ = store::seen(&db, &person, &session, now_secs());
            Some((store::me(&db, &person).ok()?, session))
        })
    };
    let Some((me, session)) = who else {
        let _ = ws.send(Message::Text(text(&bye("signed_out", 0)))).await;
        return None;
    };
    let person = me.id.clone();
    let (tx, rx) = mpsc::channel(QUEUE);
    let sock = {
        let mut live = app.live();
        if live.online() >= app.cfg.max_online {
            None
        } else {
            live.next += 1;
            let id = live.next;
            let p = live.people.entry(person.clone()).or_default();
            p.socks.push(Sock { id, session: session.clone(), tx: tx.clone() });
            Some(id)
        }
    };
    let Some(sock) = sock else {
        let _ = ws.send(Message::Text(text(&bye("full", 300)))).await;
        return None;
    };
    // After the socket is on the list, so nothing that happens in between is missed. Whatever was
    // queued before it is in it too, and says the same.
    let state = state(app, me).ok()?;
    let _ = tx.try_send(text(&state));
    Some((person, session, rx, sock))
}

fn heard_message(app: &App, person: &str, sock: u64, m: ClientMessage) {
    match m {
        ClientMessage::Song { track } => {
            let Some(track) = clean_track(track) else { return };
            {
                let mut live = app.live();
                let Some(p) = live.people.get_mut(person) else { return };
                p.lost_at = None;
                // The same song again is a socket that came back.
                if p.now.as_ref().is_some_and(|(s, _)| s.track.id == track.id) {
                    p.now = p.now.take().map(|(s, _)| (s, sock));
                    return;
                }
                p.last = p.now.take().map(|(s, _)| Song { at: now_secs(), ..s });
                p.now = Some((Song { track, at: now_secs() }, sock));
            }
            announce(app, person);
        }
        ClientMessage::Stopped { forget } => {
            let changed = {
                let mut live = app.live();
                // Another device of theirs took over since: this one has nothing to stop.
                let ours = live
                    .people
                    .get(person)
                    .is_some_and(|p| p.now.as_ref().is_none_or(|(_, s)| *s == sock));
                let stopped = (ours || forget) && live.stop(person, now_secs());
                let had =
                    forget && live.people.get_mut(person).is_some_and(|p| p.last.take().is_some());
                stopped || had
            };
            if changed {
                announce(app, person);
            }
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
