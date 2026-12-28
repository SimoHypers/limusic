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
fn a_song_counts_after_twenty_seconds_heard() {
    let mut d = Desk::new();
    d.song("a");
    assert_eq!(d.wait(19), NOTHING);
    assert_eq!(d.wait(1), ["a"]);
    // The same one again (repeat, a reconnect of mpv) says nothing.
    d.song("a");
    assert_eq!(d.wait(300), NOTHING);
    // Skipping through songs: what friends see stays, but not for ever.
    for id in ["b", "c", "d", "e"] {
        d.song(id);
        assert_eq!(d.wait(14), NOTHING);
    }
    d.song("f");
    assert_eq!(d.wait(10), ["stop"]);
    assert_eq!(d.wait(10), ["f"]);
}

#[test]
fn paused_seconds_do_not_count_and_a_long_pause_ends_it() {
    let mut d = Desk::new();
    d.song("a");
    d.wait(15);
    d.playing(false);
    assert_eq!(d.wait(590), NOTHING);
    d.playing(true);
    assert_eq!(d.wait(4), NOTHING);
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
    d.p.set_open(false);
    assert_eq!(d.wait(300), ["forget"]);
    d.p.set_open(true);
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
        s.lock().account = Some(Account { key: "k".into(), recovery: None });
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
        s.lock().account = Some(Account { key: "old".into(), recovery: None });
        let asks = s.clone();
        let answer = crate::rt::spawn(async move { asks.new_recovery().await });
        let (mut c, _) = server.accept().await.unwrap();
        c.read(&mut [0; 1024]).await.unwrap();
        s.forget_account(false);
        s.lock().account = Some(Account { key: "new".into(), recovery: None });
        let said = b"HTTP/1.1 200 OK\r\ncontent-length: 18\r\n\r\n{\"recovery\":\"OLD\"}";
        c.write_all(said).await.unwrap();
        assert_eq!(answer.await.unwrap().unwrap_err(), "signed_out");
        assert_eq!(s.recovery(), None);
    });
}

/// Two desktops and a real server on this machine:
/// `PORT=8092 DB_PATH=/tmp/f.db limusic-friends`, then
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
        laptop.sign_out().await.unwrap();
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
