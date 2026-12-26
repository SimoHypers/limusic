//! Ecosystem sync: what linked devices share besides playback. Listening history both ways, recent
//! searches, and the look for devices that match it. It rides the link's `remote` messages
//! addressed to one device (`sync_*` actions), which the server passes on unread and keeps nothing
//! of, so two devices share while both are connected. The phone speaks the same JSON
//! (limusic-android `LinkSync.kt`, `SyncWire.kt`): the field names here are the contract.
//!
//! A device that sees another come online sends it `sync_hello` with `reply`, and the other answers
//! with its own. Each hello says what its sender shares with the recipient and the newest play it
//! already has from it. History and searches move only when both devices said yes to each other.
//! The look goes to every device that follows it (Match on there, its hello's `theme`), whatever
//! the sender's own switch: Match on one device is enough for it to take the other's look. Each
//! device sends only its own plays.
//!
//! Searches and the look live in the webview, so the UI pushes them here on every change (the
//! mirrors below) and applies what arrives from the `link-sync-searches` and `link-sync-theme`
//! events. The merge of searches is the UI's (`personal.ts`); this side gates and carries.

use std::collections::HashMap;

use innertube::models::metadata::{ArtistRun, SongItem};
use listen_protocol::ClientMessage;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::{now_ms, LinkSession};

/// Plays per `sync_plays`: about 100 KB, well under the server's 256 KiB message cap.
const PAGE: usize = 200;
/// Per linked device: `{id: {share, plays_since}}`.
const PEERS: &str = "link_sync_peers";
/// Appearance's "Match my other devices".
const MATCH_THEME: &str = "link_match_theme";
/// When the user last changed the look here (unix ms). Unset reads 0; switching Match on writes -1,
/// older than any look, so the other device's wins even when it was never changed.
const THEME_AT: &str = "link_theme_at";

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
struct Peer {
    /// None until the user answered "share with this device?".
    #[serde(default)]
    share: Option<bool>,
    /// The newest play (unix secs) received from this device.
    #[serde(default)]
    plays_since: i64,
}

/// What an online device said in its last hello.
#[derive(Debug, Clone, Copy)]
struct Heard {
    history: bool,
    searches: bool,
    theme: bool,
}

#[derive(Default)]
pub(super) struct SyncState {
    heard: HashMap<String, Heard>,
    /// Per device, the newest own play sent to it; the next push starts there.
    sent_up_to: HashMap<String, i64>,
    /// A device that speaks sync and hasn't been answered yet.
    prompt: Option<String>,
    /// The UI's recent searches (`{items, removed, cleared_at_ms}`) and look, as last pushed.
    searches: Option<Value>,
    look: Option<Value>,
}

impl LinkSession {
    fn sync(&self) -> std::sync::MutexGuard<'_, SyncState> {
        self.sync.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn peers(&self) -> HashMap<String, Peer> {
        self.db.get_setting(PEERS).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
    }

    /// Read, change, write, under the sync lock so two changes can't undo each other.
    fn update_peer(&self, id: &str, change: impl FnOnce(&mut Peer)) {
        let _held = self.sync();
        let mut all = self.peers();
        change(all.entry(id.to_string()).or_default());
        self.db.set_setting(PEERS, &serde_json::to_string(&all).unwrap_or_default());
    }

    fn sharing(&self, id: &str) -> bool {
        self.peers().get(id).and_then(|p| p.share) == Some(true)
    }

    pub(super) fn match_theme(&self) -> bool {
        self.db.get_setting(MATCH_THEME).as_deref() == Some("true")
    }

    /// When the look here was last changed, here or on the device it came from. One that arrives
    /// late (`link-sync-theme`) is known by it.
    pub fn theme_at(&self) -> i64 {
        self.db.get_setting(THEME_AT).and_then(|s| s.parse().ok()).unwrap_or(0)
    }

    /// The other devices in the room right now.
    fn online(&self) -> Vec<String> {
        let inner = self.lock();
        if !inner.joined {
            return Vec::new();
        }
        let me = inner.me();
        inner
            .room
            .users
            .iter()
            .filter(|u| u.is_connected && u.user_id != me)
            .map(|u| u.user_id.clone())
            .collect()
    }

    /// Online devices whose last hello said `wants`, and that this desktop shares with if `shared`.
    fn listeners(&self, wants: fn(&Heard) -> bool, shared: bool) -> Vec<String> {
        let online = self.online();
        let heard: Vec<String> = {
            let s = self.sync();
            online.into_iter().filter(|id| s.heard.get(id).is_some_and(wants)).collect()
        };
        heard.into_iter().filter(|id| !shared || self.sharing(id)).collect()
    }

    fn send_to(&self, to: &str, action: Value) {
        self.lock().send(ClientMessage::Remote { action, to: Some(to.to_string()) });
    }

    /// For the UI's snapshot: this device's answer per device, whether each one's last hello
    /// said it shares history back (absent until it said hello), and who is waiting on an answer.
    pub(super) fn sync_view(
        &self,
    ) -> (HashMap<String, Option<bool>>, HashMap<String, bool>, Option<String>) {
        let shares = self.peers().into_iter().map(|(id, p)| (id, p.share)).collect();
        let s = self.sync();
        let theirs = s.heard.iter().map(|(id, h)| (id.clone(), h.history)).collect();
        (shares, theirs, s.prompt.clone())
    }

    /// Back in the room: the others say hello again and say what they share.
    pub(super) fn sync_rejoined(&self) {
        let mut s = self.sync();
        s.heard.clear();
        s.sent_up_to.clear();
    }

    /// The link is gone: nothing is owed to its devices any more. The mirrors stay, the UI pushed
    /// them once and won't again.
    pub(super) fn sync_forget(&self, id: Option<&str>) {
        let mut s = self.sync();
        match id {
            Some(id) => {
                s.heard.remove(id);
                s.sent_up_to.remove(id);
                if s.prompt.as_deref() == Some(id) {
                    s.prompt = None;
                }
                let mut all = self.peers();
                if all.remove(id).is_some() {
                    self.db.set_setting(PEERS, &serde_json::to_string(&all).unwrap_or_default());
                }
            }
            None => {
                s.heard.clear();
                s.sent_up_to.clear();
                s.prompt = None;
                self.db.delete_setting(PEERS);
            }
        }
    }

    pub(super) fn sync_hello(&self, to: &str, reply: bool) {
        let peer = self.peers().remove(to).unwrap_or_default();
        let share = peer.share == Some(true);
        self.send_to(
            to,
            json!({
                "kind": "sync_hello",
                "v": 1,
                "reply": reply,
                "history": share,
                "searches": share,
                "theme": self.match_theme(),
                "plays_since": peer.plays_since,
            }),
        );
    }

    /// A `sync_*` action from `from`.
    pub(super) fn on_sync(&self, from: &str, a: &Value) {
        let flag = |k: &str| a.get(k).and_then(Value::as_bool).unwrap_or(false);
        let since = a.get("plays_since").and_then(Value::as_i64).unwrap_or(0);
        let share = self.peers().get(from).and_then(|p| p.share);
        let sharing = share == Some(true);
        match a.get("kind").and_then(Value::as_str).unwrap_or("") {
            "sync_hello" => {
                let h = Heard {
                    history: flag("history"),
                    searches: flag("searches"),
                    theme: flag("theme"),
                };
                {
                    let mut s = self.sync();
                    s.heard.insert(from.to_string(), h);
                    if share.is_none() && s.prompt.is_none() {
                        s.prompt = Some(from.to_string());
                    }
                }
                // Every hello: the prompt may be up, and Devices shows whether it shares back.
                self.emit_state();
                if flag("reply") {
                    self.sync_hello(from, false);
                }
                if sharing && h.history {
                    self.send_plays(from, since);
                }
                if sharing && h.searches {
                    self.send_searches(from);
                }
                if h.theme {
                    self.send_theme(from);
                }
            }
            "sync_pull" => {
                if sharing && self.sync().heard.get(from).is_some_and(|h| h.history) {
                    self.send_plays(from, since);
                }
            }
            "sync_plays" if sharing => self.receive_plays(from, a),
            "sync_searches" if sharing => {
                let _ = self.app.emit("link-sync-searches", a);
            }
            "sync_theme" if self.match_theme() => {
                let at = a.get("at_ms").and_then(Value::as_i64).unwrap_or(0);
                let newer = {
                    let mut s = self.sync();
                    let newer = at > self.theme_at();
                    if newer {
                        self.db.set_setting(THEME_AT, &at.to_string());
                        // Ours is the old look until the window has put this one on. A device that
                        // says hello in between would keep the old one under the new stamp.
                        s.look = None;
                    }
                    newer
                };
                if newer {
                    let _ = self.app.emit("link-sync-theme", a);
                }
            }
            _ => {}
        }
    }

    // --- plays ----------------------------------------------------------------------------------

    fn send_plays(&self, to: &str, since: i64) {
        let rows = self.db.own_listens_since(since, PAGE);
        let last = rows.last().map_or(since, |r| r.0);
        self.sync().sent_up_to.insert(to.to_string(), last);
        if rows.is_empty() {
            return;
        }
        let plays: Vec<Value> =
            rows.iter().filter_map(|(at, secs, json)| play_to_wire(*at, *secs, json)).collect();
        self.send_to(
            to,
            json!({ "kind": "sync_plays", "more": rows.len() == PAGE, "plays": plays }),
        );
    }

    fn receive_plays(&self, from: &str, a: &Value) {
        let plays: Vec<_> = a
            .get("plays")
            .and_then(Value::as_array)
            .map(|ps| ps.iter().filter_map(play_from_wire).collect())
            .unwrap_or_default();
        let Some(newest) = plays.iter().map(|p| p.1).max() else { return };
        if !self.db.save_received_listens(from, &plays) {
            return;
        }
        let mut advanced = false;
        self.update_peer(from, |p| {
            advanced = newest > p.plays_since;
            p.plays_since = p.plays_since.max(newest);
        });
        // Only a page that moved the cursor asks for the next. Each hello starts a page, so a share
        // switch flipped on and off during the first sync would otherwise run the whole history
        // through the relay once per flip; a page another run already brought stops here.
        if advanced && a.get("more").and_then(Value::as_bool).unwrap_or(false) {
            self.send_to(from, json!({ "kind": "sync_pull", "plays_since": newest }));
        }
    }

    /// A play of ours was just counted: the one before it is final now, so both go out to every
    /// device that shares history and has had a page from us.
    pub fn sync_play_counted(&self) {
        for id in self.listeners(|h| h.history, true) {
            let since = self.sync().sent_up_to.get(&id).copied();
            if let Some(since) = since {
                self.send_plays(&id, since);
            }
        }
    }

    // --- consent and switches -------------------------------------------------------------------

    /// The answer to "share with this device?", from the prompt or its switch on Devices.
    pub fn sync_set_sharing(&self, id: &str, on: bool) {
        self.update_peer(id, |p| p.share = Some(on));
        {
            let mut s = self.sync();
            if s.prompt.as_deref() == Some(id) {
                s.prompt = None;
            }
        }
        if self.online().iter().any(|o| o == id) {
            self.sync_hello(id, on);
        }
        self.emit_state();
    }

    pub fn sync_set_match_theme(&self, on: bool) {
        self.db.set_setting(MATCH_THEME, if on { "true" } else { "false" });
        // Switched on, the other device's look wins: this one counts as the oldest.
        if on {
            self.db.set_setting(THEME_AT, "-1");
        }
        for id in self.online() {
            self.sync_hello(&id, on);
        }
        self.emit_state();
    }

    // --- searches and the look, mirrored from the UI ----------------------------------------------

    pub fn sync_searches_changed(&self, state: Value) {
        let Value::Object(mut m) = state else { return };
        m.insert("kind".into(), "sync_searches".into());
        let msg = Value::Object(m);
        self.sync().searches = Some(msg.clone());
        for id in self.listeners(|h| h.searches, true) {
            self.send_to(&id, msg.clone());
        }
    }

    fn send_searches(&self, to: &str) {
        let msg = self.sync().searches.clone();
        if let Some(msg) = msg {
            self.send_to(to, msg);
        }
    }

    /// The look as the UI shows it now. `user`: the user changed it here, so it is stamped and
    /// sent. Otherwise (startup, or one applied from another device) it is only kept, except the
    /// first one, for a device whose hello came before the UI was up.
    pub fn sync_look_changed(&self, look: Value, user: bool) {
        if !look.is_object() {
            return;
        }
        // The look and its stamp change under one lock, so `send_theme` never pairs one with the
        // other's neighbour.
        let first = {
            let mut s = self.sync();
            if user {
                // Past the look it replaces: a device whose clock runs ahead would turn this one down.
                let at = now_ms().max(self.theme_at().saturating_add(1));
                self.db.set_setting(THEME_AT, &at.to_string());
            }
            s.look.replace(look).is_none()
        };
        if user || first {
            for id in self.listeners(|h| h.theme, false) {
                self.send_theme(&id);
            }
        }
    }

    fn send_theme(&self, to: &str) {
        let (look, at) = {
            let s = self.sync();
            (s.look.clone(), self.theme_at())
        };
        let Some(Value::Object(mut m)) = look else { return };
        m.insert("kind".into(), "sync_theme".into());
        m.insert("at_ms".into(), at.into());
        self.send_to(to, Value::Object(m));
    }
}

/// A YouTube video id as the wire may carry one: never a local file's path.
fn video_id_ok(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// One of our plays as the wire carries it. The artists are the linked ones, or the plain credit.
fn play_to_wire(played_at: i64, secs: i64, song_json: &str) -> Option<Value> {
    let s: SongItem = serde_json::from_str(song_json).ok()?;
    if !video_id_ok(&s.video_id) {
        return None;
    }
    let linked: Vec<Value> = s
        .artist_runs
        .iter()
        .filter_map(|r| Some(json!({ "name": r.text.trim(), "id": r.id.as_ref()? })))
        .collect();
    let artists = if !linked.is_empty() {
        linked
    } else if s.artists.trim().is_empty() {
        Vec::new()
    } else {
        let mut a = json!({ "name": s.artists.trim() });
        if let Some(id) = &s.artist_id {
            a["id"] = id.as_str().into();
        }
        vec![a]
    };
    let mut song = json!({
        "id": s.video_id,
        "title": s.title,
        "artists": artists,
        "duration_s": crate::state::parse_duration_ms(s.duration.as_deref()) / 1000,
        "video": s.is_video,
    });
    if let Some(name) = s.album.as_deref().filter(|a| !a.trim().is_empty()) {
        song["album"] = json!({ "name": name });
        if let Some(id) = s.album_id.as_deref().filter(|a| !a.is_empty()) {
            song["album"]["id"] = id.into();
        }
    }
    if let Some(t) = s.thumbnail {
        song["thumbnail"] = t.into();
    }
    Some(json!({ "played_at": played_at, "secs": secs, "song": song }))
}

/// A play from another device as `(video_id, played_at, secs, song_json)`, or None when it carries
/// no YouTube id or start time.
fn play_from_wire(p: &Value) -> Option<(String, i64, i64, String)> {
    let song = p.get("song")?;
    let id = song.get("id")?.as_str()?.trim();
    let played_at = p.get("played_at")?.as_i64().filter(|t| *t > 0)?;
    if !video_id_ok(id) {
        return None;
    }
    let str_of = |v: &Value, k: &str| {
        v.get(k).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned)
    };
    let credits: Vec<(String, Option<String>)> = song
        .get("artists")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|a| Some((str_of(a, "name")?, str_of(a, "id"))))
        .collect();
    let mut runs = Vec::new();
    for (i, (name, id)) in credits.iter().enumerate() {
        if i > 0 {
            runs.push(ArtistRun { text: ", ".into(), id: None });
        }
        runs.push(ArtistRun { text: name.clone(), id: id.clone() });
    }
    let album = song.get("album");
    let duration = song.get("duration_s").and_then(Value::as_i64).filter(|d| *d > 0);
    let item = SongItem {
        video_id: id.to_string(),
        title: str_of(song, "title").unwrap_or_default(),
        artists: credits.iter().map(|c| c.0.as_str()).collect::<Vec<_>>().join(", "),
        artist_id: credits.iter().find_map(|c| c.1.clone()),
        artist_runs: runs,
        album: album.and_then(|a| str_of(a, "name")),
        album_id: album.and_then(|a| str_of(a, "id")),
        duration: duration.map(|d| format!("{}:{:02}", d / 60, d % 60)),
        thumbnail: str_of(song, "thumbnail").filter(|t| listen_protocol::google_image(t)),
        is_video: song.get("video").and_then(Value::as_bool).unwrap_or(false),
        ..Default::default()
    };
    let secs = p.get("secs").and_then(Value::as_i64).unwrap_or(0).max(0);
    Some((item.video_id.clone(), played_at, secs, serde_json::to_string(&item).ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The contract line from the phone's plan, as the phone sends it.
    const PHONE_PLAYS: &str = r#"{"kind":"sync_plays","more":true,"plays":[{"played_at":1765100123,"secs":187,"song":{"id":"dQw4w9WgXcQ","title":"Song","artists":[{"name":"One","id":"UCone"},{"name":"Two"}],"album":{"name":"Album","id":"MPREb_x"},"duration_s":213,"thumbnail":"https://lh3.googleusercontent.com/a","video":false}}]}"#;

    #[test]
    fn a_phone_play_becomes_a_song_and_goes_back_the_same() {
        let msg: Value = serde_json::from_str(PHONE_PLAYS).unwrap();
        let (id, at, secs, json) = play_from_wire(&msg["plays"][0]).unwrap();
        assert_eq!((id.as_str(), at, secs), ("dQw4w9WgXcQ", 1765100123, 187));
        let s: SongItem = serde_json::from_str(&json).unwrap();
        assert_eq!(s.artists, "One, Two");
        assert_eq!(s.artist_id.as_deref(), Some("UCone"));
        assert_eq!(s.artist_runs.len(), 3, "names with a separator between");
        assert_eq!((s.album.as_deref(), s.album_id.as_deref()), (Some("Album"), Some("MPREb_x")));
        assert_eq!(s.duration.as_deref(), Some("3:33"));
        assert!(!s.is_video);

        let back = play_to_wire(at, secs, &json).unwrap();
        assert_eq!(back["played_at"], 1765100123);
        assert_eq!(back["secs"], 187);
        assert_eq!(back["song"]["id"], "dQw4w9WgXcQ");
        assert_eq!(back["song"]["duration_s"], 213);
        assert_eq!(back["song"]["album"], json!({ "name": "Album", "id": "MPREb_x" }));
        assert_eq!(
            back["song"]["artists"],
            json!([{ "name": "One", "id": "UCone" }]),
            "linked ones"
        );
        assert_eq!(back["song"]["thumbnail"], "https://lh3.googleusercontent.com/a");
        assert_eq!(back["song"]["video"], false);
    }

    #[test]
    fn files_and_junk_never_cross() {
        let play = |id: &str, at: i64| json!({ "played_at": at, "secs": 1, "song": { "id": id } });
        assert!(play_from_wire(&play("LOCAL:/home/me/a.mp3", 5)).is_none());
        assert!(play_from_wire(&play("", 5)).is_none());
        assert!(play_from_wire(&play("dQw4w9WgXcQ", 0)).is_none(), "no start time");
        assert!(play_from_wire(&json!({ "played_at": 5 })).is_none());
        let bare = play_from_wire(&play("dQw4w9WgXcQ", 5)).unwrap();
        let s: SongItem = serde_json::from_str(&bare.3).unwrap();
        assert_eq!((s.artists.as_str(), s.duration), ("", None));

        let file = r#"{"video_id":"LOCAL:/home/me/a.mp3","title":"a","artists":"me"}"#;
        assert!(play_to_wire(1, 1, file).is_none());
        // A plain credit with no links goes as one name.
        let plain =
            r#"{"video_id":"dQw4w9WgXcQ","title":"a","artists":"Me & You","artist_id":"UCme"}"#;
        assert_eq!(
            play_to_wire(1, 1, plain).unwrap()["song"]["artists"],
            json!([{ "name": "Me & You", "id": "UCme" }])
        );
    }

    /// A link in a room with `others`, all of them online and matching the look, what it emits and
    /// what it sends.
    #[allow(clippy::type_complexity)]
    fn matching(
        others: &[&str],
    ) -> (
        std::sync::Arc<LinkSession>,
        std::sync::Arc<std::sync::Mutex<Vec<String>>>,
        tokio::sync::mpsc::UnboundedReceiver<ClientMessage>,
    ) {
        struct Window(std::sync::Arc<std::sync::Mutex<Vec<String>>>);
        impl crate::host::Frontend for Window {
            fn emit_json(&self, event: &str, _: String) {
                self.0.lock().unwrap().push(event.into());
            }
        }
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let db =
            std::sync::Arc::new(crate::db::Db::open(std::path::Path::new(":memory:")).unwrap());
        db.set_setting(MATCH_THEME, "true");
        let (link, _) = LinkSession::new(crate::host::App::new(Window(seen.clone())), db);
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        {
            let mut inner = link.lock();
            inner.joined = true;
            inner.outbound = Some(tx);
            let user = |id: &&str| {
                serde_json::from_value(json!({
                    "user_id": id, "username": id, "is_host": false, "is_connected": true,
                }))
                .unwrap()
            };
            inner.room.users = others.iter().map(user).collect();
        }
        for id in others {
            let heard = Heard { history: false, searches: false, theme: true };
            link.sync().heard.insert(id.to_string(), heard);
        }
        (link, seen, rx)
    }

    fn sent(
        rx: &mut tokio::sync::mpsc::UnboundedReceiver<ClientMessage>,
    ) -> Vec<(String, String, i64)> {
        std::iter::from_fn(|| rx.try_recv().ok())
            .filter_map(|m| match m {
                ClientMessage::Remote { action, to } if action["kind"] == "sync_theme" => Some((
                    to.unwrap(),
                    action["theme"].as_str().unwrap().into(),
                    action["at_ms"].as_i64().unwrap(),
                )),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn the_newest_look_wins_and_goes_on_under_its_own_time() {
        let (link, seen, mut rx) = matching(&["phone", "pc"]);
        link.sync_look_changed(json!({ "theme": "default" }), false);
        sent(&mut rx);
        let look =
            |theme: &str, at: i64| json!({ "kind": "sync_theme", "theme": theme, "at_ms": at });

        link.on_sync("phone", &look("neon", 50));
        link.on_sync("pc", &look("breeze", 40));
        link.on_sync("phone", &look("neon", 50));
        let themes = seen.lock().unwrap().iter().filter(|e| *e == "link-sync-theme").count();
        assert_eq!((themes, link.theme_at()), (1, 50), "an older look and a repeat change nothing");

        // Before the window has it on, a device that asks gets nothing rather than the old look.
        link.on_sync("pc", &json!({ "kind": "sync_hello", "theme": true }));
        assert!(sent(&mut rx).is_empty());
        link.sync_look_changed(json!({ "theme": "neon" }), false);
        let out = sent(&mut rx);
        assert_eq!(out.len(), 2);
        assert!(out.iter().all(|(_, theme, at)| theme == "neon" && *at == 50), "{out:?}");
        // The same look again, not by hand: kept, not sent.
        link.sync_look_changed(json!({ "theme": "neon" }), false);
        assert!(sent(&mut rx).is_empty());
    }

    #[test]
    fn a_change_here_beats_a_clock_that_runs_ahead() {
        let (link, _, mut rx) = matching(&["phone"]);
        let ahead = now_ms() + 3_600_000;
        link.on_sync("phone", &json!({ "kind": "sync_theme", "theme": "neon", "at_ms": ahead }));
        link.sync_look_changed(json!({ "theme": "breeze" }), true);
        assert_eq!(sent(&mut rx), [("phone".into(), "breeze".into(), ahead + 1)]);
    }

    #[test]
    fn the_hello_shape() {
        // The phone reads these keys by name (LinkSync.onSync); pinned like its MessageCodecTest.
        let line = r#"{"kind":"sync_hello","v":1,"reply":true,"history":true,"searches":true,"theme":false,"plays_since":1765100000}"#;
        let a: Value = serde_json::from_str(line).unwrap();
        for k in ["reply", "history", "searches"] {
            assert_eq!(a[k], true, "{k}");
        }
        assert_eq!(a["plays_since"].as_i64(), Some(1765100000));
        let peer: Peer = serde_json::from_str(r#"{"share":null,"plays_since":3}"#).unwrap();
        assert_eq!((peer.share, peer.plays_since), (None, 3));
    }
}
