use super::*;
use crate::host::Frontend;

fn track(id: &str) -> Option<Track> {
    serde_json::from_value(serde_json::json!({ "id": id, "title": "T", "artist": "A" })).ok()
}

/// A presence with a clock of its own; each step says what went out as a short word.
struct Desk {
    p: Presence,
    now: Instant,
}

impl Desk {
    fn new() -> Desk {
        let mut p = Presence { open: true, ..Presence::default() };
        p.playing = true;
        Desk { p, now: Instant::now() }
    }
    /// Let `secs` pass, waking up exactly when the presence asks to be woken.
    fn wait(&mut self, secs: u64) -> Vec<String> {
        let end = self.now + Duration::from_secs(secs);
        let mut out = Vec::new();
        loop {
            let (m, next) = self.p.step(self.now);
            match m {
                Some(ClientMessage::Song { track }) => out.push(track.id),
                Some(ClientMessage::Stopped { forget: false }) => out.push("stop".into()),
                Some(ClientMessage::Stopped { forget: true }) => out.push("forget".into()),
                Some(ClientMessage::Idle { on }) => {
                    out.push(if on { "idle" } else { "back" }.into())
                }
                Some(m) => panic!("{m:?}"),
                None => match next.map(|n| self.now + n).filter(|t| *t <= end) {
                    Some(t) => self.now = t,
                    None => break,
                },
            }
        }
        self.now = end;
        out
    }
    fn song(&mut self, id: &str) {
        self.p.song(track(id), self.now);
    }
    fn playing(&mut self, on: bool) {
        self.p.clock(self.now);
        self.p.playing = on;
        self.p.clock(self.now);
    }
}

const NOTHING: [&str; 0] = [];

#[test]
fn a_song_counts_after_three_seconds_heard() {
    let mut d = Desk::new();
    d.song("a");
    assert_eq!(d.wait(2), NOTHING);
    assert_eq!(d.wait(1), ["a"]);
    // The same one again (repeat, a reconnect of mpv) says nothing.
    d.song("a");
    assert_eq!(d.wait(300), NOTHING);
    // Skipping through songs: what friends see stays, but not for ever.
    for _ in 0..29 {
        d.song("b");
        assert_eq!(d.wait(1), NOTHING);
        d.song("c");
        assert_eq!(d.wait(1), NOTHING);
    }
    d.song("d");
    assert_eq!(d.wait(2), ["stop"]);
    assert_eq!(d.wait(1), ["d"]);
}

#[test]
fn paused_seconds_do_not_count_and_a_long_pause_ends_it() {
    let mut d = Desk::new();
    d.song("a");
    d.wait(1);
    d.playing(false);
    assert_eq!(d.wait(590), NOTHING);
    d.playing(true);
    assert_eq!(d.wait(1), NOTHING);
    assert_eq!(d.wait(1), ["a"]);
    d.playing(false);
    assert_eq!(d.wait(59), NOTHING);
    d.playing(true);
    assert_eq!(d.wait(59), NOTHING, "back in time, and the minute starts over");
    d.playing(false);
    assert_eq!(d.wait(60), ["stop"]);
    d.playing(true);
    assert_eq!(d.wait(0), ["a"], "it was heard already");
}

#[test]
fn idle_is_ten_minutes_without_music_or_a_touch() {
    let mut d = Desk::new();
    d.song("a");
    assert_eq!(d.wait(3000), ["a"]);
    d.playing(false);
    assert_eq!(d.wait(599), ["stop"]);
    d.p.used = Some(d.now);
    assert_eq!(d.wait(599), NOTHING);
    assert_eq!(d.wait(1), ["idle"]);
    assert_eq!(d.wait(3000), NOTHING);
    d.p.connected();
    assert_eq!(d.wait(5), NOTHING, "the new socket's first message said so");
    d.p.used = Some(d.now);
    assert_eq!(d.wait(5), ["back"]);
    assert_eq!(d.wait(600), ["idle"]);
    d.playing(true);
    assert_eq!(d.wait(5), ["back", "a"]);
}

#[test]
fn what_friends_never_hear_about() {
    let mut d = Desk::new();
    d.song("a");
    d.wait(20);
    // A local file: friends see that the last song ended and nothing about this one.
    d.p.song(None, d.now);
    assert_eq!(d.wait(300), ["stop"]);

    // A private session drops the last song too, and the one on as it ends stays out.
    d.song("b");
    d.wait(20);
    d.p.set_private(true);
    assert_eq!(d.wait(5), ["forget"]);
    d.song("c");
    assert_eq!(d.wait(300), NOTHING);
    d.p.connected();
    assert_eq!(d.wait(300), ["forget"], "a new socket during it is told again");
    d.p.set_private(false);
    assert_eq!(d.wait(300), ["forget"]);
    d.song("e");
    assert_eq!(d.wait(30), ["e"]);

    // Sharing off, and on again: the song on is told once more.
    d.p.set_open(false, false);
    assert_eq!(d.wait(300), ["forget"]);
    d.p.set_open(true, false);
    assert_eq!(d.wait(1), ["e"]);

    // Invisible looks like gone, and whoever is gone leaves their last song.
    d.p.set_open(false, true);
    assert_eq!(d.wait(300), ["stop"]);
    d.p.set_open(false, true);
    assert_eq!(d.wait(300), NOTHING);
    d.p.set_open(false, false);
    assert_eq!(d.wait(300), ["forget"], "sharing went off as well");

    // Private and then invisible, before anything was sent: the last song still goes.
    d.p.set_open(true, false);
    d.p.set_private(true);
    d.p.set_open(false, true);
    assert_eq!(d.wait(300), ["forget"]);
    d.p.set_private(false);
    d.song("e");
    d.wait(30);
    d.p.set_open(true, false);
    assert_eq!(d.wait(1), ["e"]);

    // The lyric editor loops lines.
    d.p.clock(d.now);
    d.p.held = true;
    d.song("f");
    assert_eq!(d.wait(300), ["stop"]);
}

#[test]
fn only_songs_others_can_play() {
    let item =
        |id: &str| SongItem { video_id: id.into(), title: "T".into(), ..SongItem::default() };
    let ok =
        SongItem { thumbnail: Some("https://example.com/a.jpg".into()), ..item("AAAAAAAAAAA") };
    assert_eq!(track_of(&ok).unwrap().thumbnail, None);
    assert!(track_of(&item("LOCAL:/home/me/a.flac")).is_none());
    assert!(track_of(&SongItem { is_upload: true, ..item("AAAAAAAAAAA") }).is_none());
}

#[test]
fn everyone_does_not_come_back_at_once() {
    assert_eq!(pause_before(0, 0.0), Duration::ZERO);
    assert_eq!(pause_before(0, 1.0), Duration::from_secs(20));
    assert_eq!(pause_before(1, 0.5), Duration::from_secs(2));
    assert_eq!(pause_before(3, 0.0), Duration::from_secs(4));
    assert_eq!(pause_before(40, 0.5), Duration::from_secs(300));
    assert_eq!(pause_before(40, 1.0), Duration::from_secs(450));
}

struct Quiet;
impl Frontend for Quiet {
    fn emit_json(&self, _: &str, _: String) {}
}

fn session(dir: &std::path::Path, server: &str) -> Arc<FriendsSession> {
    let db = Arc::new(Db::open(&dir.join("t.db")).unwrap());
    FriendsSession::on(App::new(Quiet), db, dir, server.into())
}

/// The page as it was is there before the server answers, and holds nobody's songs.
#[test]
fn the_cache_has_friends_and_no_songs() {
    let dir = tempfile::tempdir().unwrap();
    let nowhere = "http://127.0.0.1:9";
    let song = Some(Song { track: track("AAAAAAAAAAA").unwrap(), at: 1 });
    {
        let s = session(dir.path(), nowhere);
        assert_eq!(s.view().phase, Phase::Off);
        s.lock().account = Some(Account { key: "k".into(), ..Account::default() });
        s.db.set_setting(SETTING, r#"{"key":"k"}"#);
        let maya =
            Friend { id: "m".into(), name: "Maya".into(), now: song.clone(), ..Friend::default() };
        let leo = Friend {
            id: "l".into(),
            name: "leo".into(),
            last: song,
            status: Status::On,
            note: "hey".into(),
            ..Friend::default()
        };
        s.heard(ServerMessage::State {
            me: Me::default(),
            friends: vec![maya, leo],
            items: vec![],
        });
        s.heard(ServerMessage::Item {
            item: Item {
                id: "i".into(),
                from: "m".into(),
                kind: ItemKind::Song,
                at: 5,
                ..Item::default()
            },
        });
        assert_eq!(s.view().unseen, 1);
        s.mark_seen();
        assert_eq!(s.view().unseen, 0);
    }
    let raw = Db::open(&dir.path().join("t.db")).unwrap().get_setting(CACHE).unwrap();
    assert!(!raw.contains("AAAAAAAAAAA"), "{raw}");
    let v = session(dir.path(), nowhere).view();
    // Nobody listens on that port, and the refusal may be here already.
    assert!(matches!(v.phase, Phase::Connecting | Phase::Offline));
    assert_eq!((v.friends.len(), v.items.len(), v.unseen), (2, 1, 0));
    assert!(v.friends.iter().all(|f| f.status == Status::Off && f.note.is_empty()));
    // Someone who is removed takes what they sent along.
    let s = session(dir.path(), nowhere);
    s.heard(ServerMessage::FriendGone { id: "m".into() });
    assert!(s.view().items.is_empty());
}

/// Signed out of one profile and into another while a request is on its way: what comes back is not
/// written into the new one.
#[test]
fn an_answer_for_a_profile_that_left_is_dropped() {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let dir = tempfile::tempdir().unwrap();
    crate::rt::block_on(async {
        let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let s = session(dir.path(), &format!("http://{}", server.local_addr().unwrap()));
        s.lock().account = Some(Account { key: "old".into(), ..Account::default() });
        let asks = s.clone();
        let answer = crate::rt::spawn(async move { asks.new_recovery().await });
        let (mut c, _) = server.accept().await.unwrap();
        c.read(&mut [0; 1024]).await.unwrap();
        s.forget_account(false);
        s.lock().account = Some(Account { key: "new".into(), ..Account::default() });
        let said = b"HTTP/1.1 200 OK\r\ncontent-length: 18\r\n\r\n{\"recovery\":\"OLD\"}";
        c.write_all(said).await.unwrap();
        assert_eq!(answer.await.unwrap().unwrap_err(), "signed_out");
        assert_eq!(s.recovery(), None);
    });
}

/// A server of one answer at a time: what came in, and what to say to it.
struct Fake(tokio::net::TcpListener);

impl Fake {
    async fn new() -> Fake {
        Fake(tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap())
    }
    fn url(&self) -> String {
        format!("http://{}", self.0.local_addr().unwrap())
    }
    async fn accept(&self) -> tokio::net::TcpStream {
        let next = tokio::time::timeout(Duration::from_secs(30), self.0.accept()).await;
        next.expect("nobody came").unwrap().0
    }
    /// The next connection is a request: its text, once it was answered.
    async fn http(&self, status: &str, json: &str) -> String {
        self.http_after(|| {}, status, json).await
    }
    /// The same, with something that happens before the answer.
    async fn http_after(&self, meanwhile: impl FnOnce(), status: &str, json: &str) -> String {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        let mut c = self.accept().await;
        let mut got = String::new();
        let whole = |s: &str| {
            let Some((head, body)) = s.split_once("\r\n\r\n") else { return false };
            let len = head.lines().find_map(|l| {
                let (k, v) = l.split_once(':')?;
                k.eq_ignore_ascii_case("content-length").then(|| v.trim().parse().ok())?
            });
            body.len() >= len.unwrap_or(0)
        };
        while !whole(&got) {
            let mut buf = [0; 4096];
            let n = c.read(&mut buf).await.unwrap();
            assert!(n > 0, "cut off: {got}");
            got += std::str::from_utf8(&buf[..n]).unwrap();
        }
        meanwhile();
        let head =
            format!("HTTP/1.1 {status}\r\nconnection: close\r\ncontent-length: {}", json.len());
        c.write_all(format!("{head}\r\n\r\n{json}").as_bytes()).await.unwrap();
        got
    }
    /// The next connection is an app's socket: the key it says, and the socket.
    async fn ws(&self) -> (String, tokio_tungstenite::WebSocketStream<tokio::net::TcpStream>) {
        let mut ws = tokio_tungstenite::accept_async(self.accept().await).await.unwrap();
        let hello = ws.next().await.unwrap().unwrap();
        match serde_json::from_str(hello.to_text().unwrap()).unwrap() {
            ClientMessage::Hello { key, .. } => (key, ws),
            m => panic!("{m:?}"),
        }
    }
}

async fn until(what: &str, f: impl Fn() -> bool) {
    for _ in 0..200 {
        if f() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("never: {what}");
}

fn say(m: &ServerMessage) -> Message {
    Message::Text(serde_json::to_string(m).unwrap())
}

const SAM: &str = r#"{"key":"fresh","me":{"id":"s","name":"Sam","sharing":true}}"#;

/// The server signs this device out, by mistake or not: the way back in stays until the user signs
/// out themselves.
#[test]
fn signed_out_by_the_server_keeps_the_recovery_code() {
    let dir = tempfile::tempdir().unwrap();
    crate::rt::block_on(async {
        let server = Fake::new().await;
        let row = r#"{"key":"old","recovery":"K7QM"}"#;
        Db::open(&dir.path().join("t.db")).unwrap().set_setting(SETTING, row);
        let s = session(dir.path(), &server.url());
        let (key, mut ws) = server.ws().await;
        assert_eq!(key, "old");
        let bye = ServerMessage::Bye { reason: "signed_out".into(), retry_after_s: 0 };
        ws.send(say(&bye)).await.unwrap();
        until("signed out", || s.view().signed_out).await;
        let v = s.view();
        assert_eq!((v.phase, v.way_back, s.signed_in()), (Phase::Off, true, false));

        // Still there after a restart, and after a server that knows nobody.
        let s = session(dir.path(), &server.url());
        assert!(s.view().signed_out && s.view().way_back && !s.signed_in());
        assert_eq!(s.recovery().as_deref(), Some("K7QM"));
        let no = r#"{"error":"gone"}"#;
        let (back, _) = tokio::join!(s.come_back(), server.http("404 Not Found", no));
        assert_eq!(back.unwrap_err(), "no_way_back");
        assert_eq!(s.recovery().as_deref(), Some("K7QM"));

        let (back, asked) = tokio::join!(s.come_back(), server.http("200 OK", SAM));
        back.unwrap();
        assert!(asked.starts_with("POST /v1/recover") && asked.contains("K7QM"), "{asked}");
        assert!(s.signed_in() && !s.view().signed_out);
        assert_eq!(s.view().me.name, "Sam");
        assert_eq!(server.ws().await.0, "fresh");

        // The user's own sign-out takes the code along, also when the server did the rest already.
        s.forget_account(true);
        assert!(s.db.get_setting(SETTING).unwrap().contains("K7QM"));
        assert!(s.sign_out().await);
        assert!(!s.view().way_back && s.recovery().is_none());
        assert_eq!(s.db.get_setting(SETTING), None);
    });
}

/// Whoever wants the profile off this computer does not have to wait for a server.
#[test]
fn signing_out_needs_no_server() {
    let dir = tempfile::tempdir().unwrap();
    let db = Db::open(&dir.path().join("t.db")).unwrap();
    db.set_setting(SETTING, r#"{"key":"k","recovery":"K7QM"}"#);
    drop(db);
    crate::rt::block_on(async {
        let s = session(dir.path(), "http://127.0.0.1:9");
        assert!(!s.sign_out().await, "the server still lists it");
        assert_eq!((s.view().phase, s.signed_in()), (Phase::Off, false));
        assert!(KEYS.iter().all(|k| s.db.get_setting(k).is_none()));
    });
}

/// The answer to a goodbye can come late: whoever signed in meanwhile is not signed out by it.
#[test]
fn a_late_goodbye_leaves_the_next_profile_alone() {
    let dir = tempfile::tempdir().unwrap();
    crate::rt::block_on(async {
        let s = session(dir.path(), "http://127.0.0.1:9");
        let sam = || serde_json::from_str::<SignedIn>(SAM).unwrap();
        s.sign_in(sam(), None);
        let gen = s.gen.load(Ordering::SeqCst);
        s.sign_in(SignedIn { key: "next".into(), ..sam() }, None);
        s.leave(gen);
        assert!(s.signed_in());
        // The same one, with a key of its own by now.
        let gen = s.gen.load(Ordering::SeqCst);
        s.lock().account.as_mut().unwrap().key = "own".into();
        s.leave(gen);
        assert!(!s.signed_in());
    });
}

/// Whoever made a profile here is told of the way back into it, once there is somebody to lose.
#[test]
fn a_new_profile_reminds_of_its_recovery_code_until_it_was_read() {
    let dir = tempfile::tempdir().unwrap();
    let db = Db::open(&dir.path().join("t.db")).unwrap();
    db.set_setting(SETTING, r#"{"key":"k","recovery":"K7QM","unread":true}"#);
    drop(db);
    let s = session(dir.path(), "http://127.0.0.1:9");
    assert!(!s.view().keep_code, "nobody to lose yet");
    s.change(false, |i| i.put_friend(Friend { id: "l".into(), ..Friend::default() }));
    assert!(s.view().keep_code);
    s.code_read();
    assert!(!s.view().keep_code);
    let kept: Account = serde_json::from_str(&s.db.get_setting(SETTING).unwrap()).unwrap();
    assert_eq!((kept.unread, kept.recovery.as_deref()), (false, Some("K7QM")));
}

/// Two computers on one key are one to the server: a restored backup gets a key of its own first.
#[test]
fn a_restored_backup_asks_for_its_own_key() {
    let row = r#"{"key":"theirs","recovery":"K7QM"}"#;
    let newer = r#"{"key":"theirs","recovery":"NEWR"}"#;
    assert_eq!(restored(row, Some(newer)), None, "our own, with the code it has by now");
    let bare = r#"{"key":"theirs"}"#;
    assert_eq!(restored(bare, None).as_deref(), Some(bare), "no code to ask with");
    let out = r#"{"key":"","recovery":"K7QM"}"#;
    assert_eq!(restored(out, None).as_deref(), Some(out), "the way back in, if there is nothing");
    assert_eq!(restored(out, Some(bare)), None, "it signs in to nothing, ours does");
    let old = r#"{"key":"","recovery":"OLD"}"#;
    assert_eq!(
        restored(out, Some(old)).as_deref(),
        Some(out),
        "neither signs in: the one asked for"
    );
    assert_eq!(restored("theirs", None), None, "not a profile");
    let dir = tempfile::tempdir().unwrap();
    crate::rt::block_on(async {
        let server = Fake::new().await;
        let db = Db::open(&dir.path().join("t.db")).unwrap();
        db.set_setting(SETTING, &restored(row, None).unwrap());
        let s = session(dir.path(), &server.url());
        assert!(server.http("200 OK", SAM).await.contains("K7QM"));
        assert_eq!(server.ws().await.0, "fresh");
        let kept: Account = serde_json::from_str(&s.db.get_setting(SETTING).unwrap()).unwrap();
        assert_eq!((kept.key.as_str(), kept.copied), ("fresh", false));
        assert_eq!(kept.recovery.as_deref(), Some("K7QM"));
    });
}

/// A desktop on `server` that is signed in, connected, and has what the server says about it.
async fn connected(
    dir: &std::path::Path,
    server: &Fake,
) -> (Arc<FriendsSession>, tokio_tungstenite::WebSocketStream<tokio::net::TcpStream>) {
    let db = Db::open(&dir.join("t.db")).unwrap();
    db.set_setting(SETTING, r#"{"key":"k","recovery":"K7QM"}"#);
    let s = session(dir, &server.url());
    let (_, mut ws) = server.ws().await;
    let me = Me { id: "s".into(), sharing: true, status: Status::On, ..Me::default() };
    let leo = Friend { id: "leo".into(), shows: true, ..Friend::default() };
    let state = ServerMessage::State { me, friends: vec![leo], items: vec![] };
    ws.send(say(&state)).await.unwrap();
    until("connected", || s.view().phase == Phase::On).await;
    (s, ws)
}

const BROKEN: &str = "500 Internal Server Error";

#[test]
fn off_stays_off_until_the_server_has_heard() {
    let dir = tempfile::tempdir().unwrap();
    crate::rt::block_on(async {
        let server = Fake::new().await;
        let (s, _ws) = connected(dir.path(), &server).await;
        let on = Me { id: "s".into(), sharing: true, status: Status::On, ..Me::default() };
        for (hides, field) in
            [(Wish::Sharing(false), "sharing"), (Wish::Status(Status::Off), "off")]
        {
            let (told, asked) = tokio::join!(s.switch(hides, false), server.http(BROKEN, "{}"));
            assert!(!told.unwrap(), "it holds here, and the server does not know");
            assert!(asked.starts_with("PATCH /v1/me") && asked.contains(field), "{asked}");
        }
        // Whatever the server says about it.
        s.heard(ServerMessage::Me { me: on.clone() });
        let v = s.view();
        assert_eq!((v.me.sharing, v.me.status), (false, Status::Off));
        assert!(!s.lock().presence.open);
        // An on that did not arrive goes back, and the off is still owed.
        let (told, _) = tokio::join!(s.set_sharing(true), server.http(BROKEN, "{}"));
        assert_eq!(told.unwrap_err(), "internal");
        assert!(!s.view().me.sharing && s.lock().owed.contains(&Wish::Sharing(false)));
        let (told, _) = tokio::join!(s.set_status(Status::Dnd), server.http(BROKEN, "{}"));
        assert!(told.is_err() && s.view().me.status == Status::Off);
        s.gen.fetch_add(1, Ordering::SeqCst);
        s.changed.notify_one();
    });
    // Also after a restart, before and after the server's first word, and then it hears.
    crate::rt::block_on(async {
        let server = Fake::new().await;
        let nowhere = session(dir.path(), "http://127.0.0.1:9");
        assert!(!nowhere.view().me.sharing);
        nowhere.gen.fetch_add(1, Ordering::SeqCst);
        let (s, _ws) = connected(dir.path(), &server).await;
        assert!(!s.view().me.sharing && s.view().me.status == Status::Off);
        let first = r#"{"id":"s","name":"Sam","sharing":false}"#;
        assert!(server.http("200 OK", first).await.contains(r#""sharing":false"#));
        let then = r#"{"id":"s","name":"Sam","sharing":false,"status":"off"}"#;
        assert!(server.http("200 OK", then).await.contains(r#""status":"off""#));
        until("nothing owed", || s.lock().owed.is_empty()).await;
        assert!(!s.db.get_setting(CACHE).unwrap().contains("Sharing"));
        // The user's own on is an on again.
        let me = serde_json::to_string(&s.view().me).unwrap().replace("false", "true");
        let (told, _) = tokio::join!(s.set_sharing(true), server.http("200 OK", &me));
        assert!(told.unwrap() && s.view().me.sharing);
    });
}

/// The server is who passes songs on, so while it may still pass them to that one, none leaves.
#[test]
fn one_friend_switched_off_hears_nothing_meanwhile() {
    let dir = tempfile::tempdir().unwrap();
    crate::rt::block_on(async {
        let server = Fake::new().await;
        let (s, _ws) = connected(dir.path(), &server).await;
        assert!(s.lock().presence.open);
        let (told, asked) = tokio::join!(s.set_shows("leo", false), server.http(BROKEN, "{}"));
        assert!(!told.unwrap() && asked.starts_with("PATCH /v1/friends/leo"), "{asked}");
        assert!(!s.view().friends[0].shows && !s.lock().presence.open);
        s.settle();
        server.http("204 No Content", "").await;
        until("heard", || s.lock().owed.is_empty()).await;
        assert!(!s.view().friends[0].shows && s.lock().presence.open);
        // Off, and on again before the answer to that: the newer press counts.
        let mut on = None;
        let press = || {
            let again = s.clone();
            on = Some(crate::rt::spawn(async move { again.set_shows("leo", true).await }));
            while !s.view().friends[0].shows {
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        let (_, _) =
            tokio::join!(s.set_shows("leo", false), server.http_after(press, BROKEN, "{}"));
        assert!(server.http("204 No Content", "").await.contains("true"));
        assert!(on.unwrap().await.unwrap().unwrap());
        assert!(s.view().friends[0].shows && s.lock().owed.is_empty());
    });
}

#[test]
fn a_change_that_failed_takes_only_itself_back() {
    let dir = tempfile::tempdir().unwrap();
    crate::rt::block_on(async {
        let server = Fake::new().await;
        let (s, _ws) = connected(dir.path(), &server).await;
        let me = s.view().me;
        let newer = || {
            let me = Me { name: "Sammy".into(), note: "later".into(), ..me.clone() };
            s.heard(ServerMessage::Me { me })
        };
        let (done, _) = tokio::join!(s.set_note("first"), server.http_after(newer, BROKEN, "{}"));
        assert!(done.is_err());
        assert_eq!((s.view().me.name.as_str(), s.view().me.note.as_str()), ("Sammy", "later"));
        // And nothing at all once another profile is here.
        let other = || s.forget_account(false);
        let (done, _) = tokio::join!(s.set_note("second"), server.http_after(other, BROKEN, "{}"));
        assert!(done.is_err());
        assert_eq!(s.view().me, Me::default());
    });
}

/// Two desktops and a real server on this machine:
/// `export PORT=8092 DB_PATH=/tmp/f.db; limusic-friends admin new && limusic-friends`, then
/// `LIMUSIC_FRIENDS_SERVER=http://127.0.0.1:8092 cargo test -p limusic-core --lib friends -- --ignored`.
#[test]
#[ignore]
fn two_desktops_and_a_server() {
    let server = std::env::var("LIMUSIC_FRIENDS_SERVER").unwrap();
    assert!(server.starts_with("http://127.0.0.1:"), "never the live one");
    let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (sam, maya) = (session(a.path(), &server), session(b.path(), &server));
    crate::rt::block_on(async {
        let until = |what: &'static str, f: Box<dyn Fn() -> bool>| async move {
            for _ in 0..100 {
                if f() {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            panic!("never: {what}");
        };
        let jpeg =
            std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/src/friends/face.jpg")).unwrap();
        sam.create("Sam", Face { tint: 2, ..Face::default() }, true, Some(jpeg.clone()))
            .await
            .unwrap();
        maya.create("Maya", Face::default(), true, None).await.unwrap();
        let code = sam.link(false).await.unwrap().code;
        assert_eq!(maya.look(&code).await.unwrap().name, "Sam");
        assert_eq!(maya.add(&code).await.unwrap().name, "Sam");
        assert_eq!(maya.add(&code).await.unwrap_err(), "already");
        let (s, m) = (sam.clone(), maya.clone());
        until(
            "both on, and the picture came",
            Box::new(move || {
                let (v, w) = (s.view(), m.view());
                v.phase == Phase::On
                    && v.friends.len() == 1
                    && v.unseen == 1
                    && w.friends.first().is_some_and(|f| m.photo(&f.face, true).is_some())
            }),
        )
        .await;

        // A song played for long enough, at a pretend clock.
        let id = maya.view().friends[0].id.clone();
        let song =
            SongItem { video_id: "AAAAAAAAAAA".into(), title: "T".into(), ..SongItem::default() };
        sam.song(&song);
        sam.playing(true);
        sam.presence(|p, _| p.heard = COUNTS);
        let m = maya.clone();
        until("Maya sees the song", Box::new(move || m.view().friends[0].now.is_some())).await;
        sam.set_private(true);
        let m = maya.clone();
        until(
            "and nothing in private",
            Box::new(move || {
                let f = &m.view().friends[0];
                f.now.is_none() && f.last.is_none()
            }),
        )
        .await;

        assert_eq!(maya.view().friends[0].status, Status::On);
        sam.set_note(" exam  week ").await.unwrap();
        sam.set_status(Status::Dnd).await.unwrap();
        let m = maya.clone();
        until(
            "a status and its line",
            Box::new(move || {
                let f = &m.view().friends[0];
                (f.status, f.note.as_str()) == (Status::Dnd, "exam week")
            }),
        )
        .await;
        sam.set_status(Status::Off).await.unwrap();
        let m = maya.clone();
        until("invisible", Box::new(move || m.view().friends[0].status == Status::Off)).await;
        assert_eq!(sam.view().me.note, "exam week");

        let t = track("BBBBBBBBBBB").unwrap();
        let ids = maya.send_song(vec![id], t).await.unwrap();
        let s = sam.clone();
        until("a song arrives", Box::new(move || s.view().items.len() == 2)).await;
        maya.unsend(ids).await.unwrap();
        let s = sam.clone();
        until("and is taken back", Box::new(move || s.view().items.len() == 1)).await;
        let left = sam.view().items[0].id.clone();
        sam.dismiss(&[left]);
        assert!(sam.view().items.is_empty());

        // A second device of Sam's, which then signs itself out.
        let c = tempfile::tempdir().unwrap();
        let laptop = session(c.path(), &server);
        laptop.claim(&sam.device_code().await.unwrap()).await.unwrap();
        let l = laptop.clone();
        until("the laptop knows Maya", Box::new(move || l.view().friends.len() == 1)).await;
        assert_eq!(sam.devices().await.unwrap().len(), 2);
        assert!(laptop.sign_out().await);
        assert_eq!((laptop.view().phase, sam.devices().await.unwrap().len()), (Phase::Off, 1));
        assert!(laptop.db.get_setting(SETTING).is_none());
        laptop.recover(&sam.recovery().unwrap()).await.unwrap();
        assert_eq!(laptop.view().me.name, "Sam");

        sam.delete().await.unwrap();
        let (m, l) = (maya.clone(), laptop.clone());
        until(
            "gone everywhere",
            Box::new(move || {
                m.view().friends.is_empty() && l.view().phase == Phase::Off && l.view().signed_out
            }),
        )
        .await;
        maya.delete().await.unwrap();
    });
}
