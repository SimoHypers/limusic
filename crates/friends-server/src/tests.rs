//! Through a real socket and real requests, as the apps do it.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use friends_protocol::*;
use futures_util::{SinkExt, StreamExt};
use reqwest::{Method, StatusCode};
use serde_json::{json, Value};
use tokio_tungstenite::tungstenite::Message;

use crate::{admin, api, live, now_secs, store, App, Config};

/// The parts of a JPEG the check reads: a start, one frame with a size, a scan, an end.
fn jpeg(w: u8, h: u8) -> Vec<u8> {
    let frame = [0xff, 0xc0, 0, 8, 8, 0, h, 0, w, 1];
    [&[0xff, 0xd8][..], &frame, &[0xff, 0xda, 0, 3, 1, 7, 0xff, 0xd9]].concat()
}

struct Server {
    app: Arc<App>,
    addr: SocketAddr,
}

async fn server_on(conn: rusqlite::Connection, max_online: usize) -> Server {
    let cfg = Config {
        bind: String::new(),
        port: 0,
        db_path: String::new(),
        max_online,
        web_origins: vec!["https://limusic.app".into()],
    };
    let app = Arc::new(App::new(cfg, conn));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let service = api::router(app.clone()).into_make_service_with_connect_info::<SocketAddr>();
    tokio::spawn(async move { axum::serve(listener, service).await });
    Server { app, addr }
}

async fn server() -> Server {
    server_on(store::init(rusqlite::Connection::open_in_memory().unwrap()).unwrap(), 100).await
}

type Ws =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

struct Sock(Ws);

impl Sock {
    async fn say(&mut self, m: ClientMessage) {
        self.0.send(Message::Text(serde_json::to_string(&m).unwrap())).await.unwrap();
    }
    /// The next message, friends coming and going aside.
    async fn next(&mut self) -> ServerMessage {
        loop {
            match self.any().await {
                ServerMessage::Presence { .. } => {}
                m => return m,
            }
        }
    }
    async fn any(&mut self) -> ServerMessage {
        let m = tokio::time::timeout(Duration::from_secs(3), self.0.next()).await;
        serde_json::from_str(m.expect("nothing came").unwrap().unwrap().to_text().unwrap()).unwrap()
    }
    /// Nothing is on its way: a ping is answered before anything else.
    async fn quiet(&mut self) {
        self.say(ClientMessage::Ping).await;
        assert_eq!(self.next().await, ServerMessage::Pong);
    }
    /// Not even a friend coming or going.
    async fn silent(&mut self) {
        self.say(ClientMessage::Ping).await;
        assert_eq!(self.any().await, ServerMessage::Pong);
    }
    /// The ids of the song a friend is told to play now, and of their last.
    async fn plays(&mut self) -> (Option<String>, Option<String>) {
        let ServerMessage::Playing { now, last, .. } = self.next().await else { panic!("no song") };
        (now.map(|s| s.track.id), last.map(|s| s.track.id))
    }
    async fn play(&mut self, id: &str) {
        self.say(ClientMessage::Song { track: track(id) }).await;
    }
}

struct Person<'a> {
    s: &'a Server,
    key: String,
    recovery: String,
    me: Me,
}

impl Server {
    async fn ask(
        &self,
        m: Method,
        path: &str,
        key: Option<&str>,
        body: Value,
    ) -> (StatusCode, Value) {
        let mut r = reqwest::Client::new().request(m, format!("http://{}{path}", self.addr));
        // Every request from an address of its own, or the limits would end the test.
        let ip = rand::random::<[u8; 4]>().map(|b| b.to_string()).join(".");
        r = r.header("cf-connecting-ip", ip);
        if let Some(k) = key {
            r = r.bearer_auth(k);
        }
        if !body.is_null() {
            r = r.body(body.to_string());
        }
        let r = r.send().await.unwrap();
        (r.status(), r.json().await.unwrap_or(Value::Null))
    }

    async fn person(&self, name: &str) -> Person<'_> {
        let (s, v) = self.ask(Method::POST, "/v1/people", None, json!({ "name": name })).await;
        assert_eq!(s, StatusCode::CREATED, "{v}");
        let a: SignedIn = serde_json::from_value(v).unwrap();
        Person { s: self, key: a.key, recovery: a.recovery.unwrap(), me: a.me }
    }

    async fn sock(&self, key: &str) -> Sock {
        let (ws, _) =
            tokio_tungstenite::connect_async(format!("ws://{}/ws", self.addr)).await.unwrap();
        let mut s = Sock(ws);
        s.say(ClientMessage::Hello {
            v: VERSION,
            key: key.into(),
            app: "test/1".into(),
            idle: false,
        })
        .await;
        s
    }
}

impl Person<'_> {
    async fn ask(&self, m: Method, path: &str, body: Value) -> (StatusCode, Value) {
        self.s.ask(m, path, Some(&self.key), body).await
    }
    async fn code(&self) -> String {
        self.ask(Method::POST, "/v1/link", Value::Null).await.1["code"].as_str().unwrap().into()
    }
    async fn open(&self, code: &str) -> (StatusCode, Value) {
        self.ask(Method::POST, &format!("/v1/links/{code}/open"), Value::Null).await
    }
    async fn befriend(&self, other: &Person<'_>) {
        assert_eq!(self.open(&other.code().await).await.0, StatusCode::OK);
    }
    /// A socket past its `state`, and that state.
    async fn come(&self) -> (Sock, Vec<Friend>, Vec<Item>) {
        let mut s = self.s.sock(&self.key).await;
        let ServerMessage::State { me, friends, items } = s.next().await else {
            panic!("no state")
        };
        assert_eq!(me.id, self.me.id);
        (s, friends, items)
    }
    async fn send(&self, to: &Person<'_>, body: Value) -> (StatusCode, Value) {
        let mut body = body;
        body["to"] = json!([to.me.id]);
        self.ask(Method::POST, "/v1/send", body).await
    }
}

fn track(id: &str) -> Track {
    serde_json::from_value(json!({ "id": id, "title": "Low Tide", "artist": "Mira Vance" }))
        .unwrap()
}

const A: &str = "AAAAAAAAAAA";
const B: &str = "BBBBBBBBBBB";

#[tokio::test]
async fn a_link_makes_friends_and_songs_arrive() {
    let s = server().await;
    let (sam, maya) = (s.person("Sam").await, s.person("  Maya ").await);
    assert_eq!(maya.me.name, "Maya");
    let (mut at_sam, friends, _) = sam.come().await;
    assert!(friends.is_empty());

    // Anyone with the code sees who it is from, in the shape people type it.
    let code = sam.code().await;
    assert_eq!(code, sam.code().await, "the live link stays the same");
    let typed = format!("{}-{}", &code[..5].to_lowercase(), &code[5..]);
    let (st, v) = s.ask(Method::GET, &format!("/v1/links/{typed}"), None, Value::Null).await;
    assert_eq!((st, v["name"].as_str()), (StatusCode::OK, Some("Sam")));

    assert_eq!(sam.open(&code).await.1["error"], "own");
    let (st, v) = maya.open(&code).await;
    assert_eq!((st, v["name"].as_str()), (StatusCode::OK, Some("Sam")));
    assert_eq!(maya.open(&code).await.1["error"], "already");

    let ServerMessage::Friend { friend } = at_sam.next().await else { panic!() };
    assert_eq!((friend.name.as_str(), friend.shows), ("Maya", true));
    let ServerMessage::Item { item } = at_sam.next().await else { panic!() };
    assert_eq!((item.kind, &item.from), (ItemKind::Friend, &maya.me.id));

    let (mut at_maya, friends, _) = maya.come().await;
    assert_eq!(friends[0].now, None);
    at_maya.play(A).await;
    let ServerMessage::Playing { id, now, last } = at_sam.next().await else { panic!() };
    assert_eq!((id, now.unwrap().track.id.as_str(), last), (maya.me.id.clone(), A, None));
    at_maya.play(A).await; // said again after a reconnect: nothing new for anybody
    at_maya.play(B).await;
    let ServerMessage::Playing { now, last, .. } = at_sam.next().await else { panic!() };
    assert_eq!((now.unwrap().track.id.as_str(), last.unwrap().track.id.as_str()), (B, A));
    at_maya.say(ClientMessage::Stopped { forget: false }).await;
    let ServerMessage::Playing { now, last, .. } = at_sam.next().await else { panic!() };
    assert_eq!((now, last.unwrap().track.id.as_str()), (None, B));
    // Both sides of a friendship see each other in a fresh state too.
    assert_eq!(sam.come().await.1[0].last.as_ref().unwrap().track.id, B);
}

#[tokio::test]
async fn a_link_runs_out_after_ten_people_and_when_replaced() {
    let s = server().await;
    let sam = s.person("Sam").await;
    let code = sam.code().await;
    for i in 0..10 {
        assert_eq!(s.person(&format!("P{i}")).await.open(&code).await.0, StatusCode::OK);
    }
    let late = s.person("Late").await;
    assert_eq!(late.open(&code).await.0, StatusCode::NOT_FOUND);
    let fresh = sam.code().await;
    assert_ne!(fresh, code);
    let (_, v) = sam.ask(Method::POST, "/v1/link/new", Value::Null).await;
    assert_eq!(late.open(&fresh).await.0, StatusCode::NOT_FOUND);
    s.app.db().execute("UPDATE links SET expires = ?1", [now_secs()]).unwrap();
    assert_eq!(late.open(v["code"].as_str().unwrap()).await.0, StatusCode::NOT_FOUND);
}

/// Whichever way someone stops being seen, their song is gone from the friend's screen at once and
/// is in no later state either.
#[tokio::test]
async fn a_full_list_takes_nobody_until_somebody_leaves() {
    let s = server().await;
    let sam = s.person("Sam").await;
    for i in 0..FRIENDS_MAX {
        s.person(&format!("P{i}")).await.befriend(&sam).await;
    }
    let late = s.person("Late").await;
    // Whoever's link it is.
    for (who, whose) in [(&late, &sam), (&sam, &late)] {
        let (st, v) = who.open(&whose.code().await).await;
        assert_eq!((st, &v["error"]), (StatusCode::CONFLICT, &json!("full")));
    }
    let first = sam.come().await.1[0].id.clone();
    sam.ask(Method::DELETE, &format!("/v1/friends/{first}"), Value::Null).await;
    late.befriend(&sam).await;
}

#[tokio::test]
async fn whoever_hides_is_not_seen() {
    let s = server().await;
    let (sam, maya) = (s.person("Sam").await, s.person("Maya").await);
    maya.befriend(&sam).await;
    let (mut at_sam, ..) = sam.come().await;
    let (mut at_maya, ..) = maya.come().await;
    at_maya.play(A).await;
    at_sam.next().await;
    let hidden = |m: ServerMessage| match m {
        ServerMessage::Playing { now, last, .. } => now.is_none() && last.is_none(),
        ServerMessage::Friend { friend } => friend.now.is_none() && friend.last.is_none(),
        _ => false,
    };

    // For everyone.
    maya.ask(Method::PATCH, "/v1/me", json!({ "sharing": false })).await;
    assert!(hidden(at_sam.next().await));
    at_maya.play(B).await;
    at_maya.quiet_after_me().await;
    at_sam.quiet().await;
    let f = &sam.come().await.1[0];
    assert_eq!((&f.now, &f.last), (&None, &None));
    maya.ask(Method::PATCH, "/v1/me", json!({ "sharing": true })).await;
    let ServerMessage::Friend { friend } = at_sam.next().await else { panic!() };
    assert_eq!(friend.now.unwrap().track.id, B);

    // For Sam alone.
    let path = format!("/v1/friends/{}", sam.me.id);
    maya.ask(Method::PATCH, &path, json!({ "shows": false })).await;
    assert!(hidden(at_sam.next().await));
    at_maya.play(A).await;
    at_sam.quiet().await;
    let f = &sam.come().await.1[0];
    assert_eq!((&f.now, &f.last), (&None, &None));
    maya.ask(Method::PATCH, &path, json!({ "shows": true })).await;
    assert!(!hidden(at_sam.next().await));

    // A private session.
    at_maya.say(ClientMessage::Stopped { forget: true }).await;
    assert!(hidden(at_sam.next().await));
    let f = &sam.come().await.1[0];
    assert_eq!((&f.now, &f.last), (&None, &None));
}

/// A dot next to a name: it follows the sockets, the picked status goes over it, and invisible looks
/// like away in everything a friend is sent.
#[tokio::test]
async fn friends_see_a_status() {
    let s = server().await;
    let (sam, maya) = (s.person("Sam").await, s.person("Maya").await);
    maya.befriend(&sam).await;
    let (mut at_sam, friends, _) = sam.come().await;
    assert_eq!(friends[0].status, Status::Off);
    let shown = |m: ServerMessage| match m {
        ServerMessage::Presence { status, note, .. } => (status, note),
        ServerMessage::Friend { friend: f } => (f.status, f.note),
        m => panic!("{m:?}"),
    };
    let is = |s: Status, note: &str| (s, note.to_string());

    let (mut at_maya, ..) = maya.come().await;
    assert_eq!(shown(at_sam.any().await), is(Status::On, ""));
    let (mut phone, ..) = maya.come().await;
    at_maya.say(ClientMessage::Idle { on: true }).await;
    at_maya.quiet().await;
    at_sam.silent().await; // the phone is still in use
    phone.say(ClientMessage::Idle { on: true }).await;
    assert_eq!(shown(at_sam.any().await), is(Status::Idle, ""));
    phone.0.close(None).await.unwrap();

    let set = |v| maya.ask(Method::PATCH, "/v1/me", v);
    set(json!({ "status": "dnd", "note": " exam  week " })).await;
    assert_eq!(shown(at_sam.any().await), is(Status::Dnd, "exam week"));
    assert_eq!(set(json!({ "note": "x".repeat(81) })).await.0, StatusCode::BAD_REQUEST);

    at_maya.play(A).await;
    at_sam.next().await;
    set(json!({ "status": "off" })).await;
    let ServerMessage::Friend { friend } = at_sam.any().await else { panic!() };
    // As if they had left: what they played is the last song now.
    assert_eq!(friend.last.as_ref().unwrap().track.id, A);
    let left = Friend { id: maya.me.id.clone(), name: "Maya".into(), ..Friend::default() };
    assert_eq!(friend, Friend { shows: true, last: friend.last.clone(), ..left });
    at_maya.play(B).await;
    at_maya.quiet_after_me().await;
    at_sam.silent().await;
    assert_eq!(sam.come().await.1[0], friend);
    // Their own app still knows, and so does the next start.
    assert_eq!(set(json!({ "status": "on" })).await.1["note"], "exam week");
    let ServerMessage::Friend { friend } = at_sam.any().await else { panic!() };
    assert_eq!((friend.status, &friend.now), (Status::Idle, &None), "B was never kept");
    assert_eq!(friend.last.unwrap().track.id, A);

    // Gone, but not for a blink of the network.
    at_maya.0.close(None).await.unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    live::tick(&s.app, now_secs() + 60);
    at_sam.silent().await;
    live::tick(&s.app, now_secs() + 100);
    loop {
        if let ServerMessage::Presence { status, .. } = at_sam.any().await {
            assert_eq!(status, Status::Off);
            break;
        }
    }
}

impl Sock {
    /// Skip what tells us about ourselves, up to a pong.
    async fn quiet_after_me(&mut self) {
        self.say(ClientMessage::Ping).await;
        while self.next().await != ServerMessage::Pong {}
    }
}

#[tokio::test]
async fn sent_songs_wait_and_can_be_taken_back() {
    let s = server().await;
    let (sam, maya, eve) = (s.person("Sam").await, s.person("Maya").await, s.person("Eve").await);
    maya.befriend(&sam).await;
    let (_, v) = sam
        .ask(
            Method::POST,
            "/v1/send",
            json!({ "to": [maya.me.id], "kind": "song", "track": track(A) }),
        )
        .await;
    let id = v["ids"][0].as_str().unwrap().to_string();
    let (mut at_maya, _, items) = maya.come().await;
    assert_eq!((items[0].kind, items[0].track.as_ref().unwrap().id.as_str()), (ItemKind::Song, A));

    // The same song again takes the first one's place.
    sam.send(&maya, json!({ "kind": "song", "track": track(A) })).await;
    at_maya.next().await;
    assert_eq!(maya.come().await.2.len(), 1);
    let (_, v) = sam.send(&maya, json!({ "kind": "song", "track": track(B) })).await;
    at_maya.next().await;
    // Only who sent it can take it back.
    maya.ask(Method::POST, "/v1/unsend", v.clone()).await;
    assert_eq!(maya.come().await.2.len(), 2);
    sam.ask(Method::POST, "/v1/unsend", v).await;
    assert!(matches!(at_maya.next().await, ServerMessage::ItemGone { .. }));
    assert_ne!(maya.come().await.2[0].id, id);

    let bad = [
        json!({ "kind": "song" }),
        json!({ "kind": "song", "track": track("not an id") }),
        json!({ "kind": "friend" }),
        json!({ "kind": "poem" }),
    ];
    for b in bad {
        assert_eq!(sam.send(&maya, b.clone()).await.0, StatusCode::BAD_REQUEST, "{b}");
    }
    // Strangers get nothing through.
    assert_eq!(
        eve.send(&maya, json!({ "kind": "song", "track": track(A) })).await.0,
        StatusCode::NOT_FOUND
    );
    for i in 0..19 {
        let id = format!("{i:0>11}");
        assert_eq!(
            sam.send(&maya, json!({ "kind": "song", "track": track(&id) })).await.0,
            StatusCode::ACCEPTED
        );
    }
    assert_eq!(
        sam.send(&maya, json!({ "kind": "song", "track": track(B) })).await.1["error"],
        "waiting"
    );
    // To several: nobody gets what one of them has no room for.
    eve.befriend(&sam).await;
    let both = json!({ "to": [eve.me.id, maya.me.id], "kind": "song", "track": track(B) });
    assert_eq!(sam.ask(Method::POST, "/v1/send", both).await.1["error"], "waiting");
    assert!(eve.come().await.2.iter().all(|i| i.kind != ItemKind::Song));

    let mut items = maya.come().await.2;
    at_maya.quiet_after_me().await;
    let first = items.remove(0);
    at_maya.say(ClientMessage::Dismiss { id: first.id.clone() }).await;
    assert_eq!(at_maya.next().await, ServerMessage::ItemGone { id: first.id });
}

#[tokio::test]
async fn knocks_and_rooms_pass_through_and_run_out() {
    let s = server().await;
    let (sam, maya) = (s.person("Sam").await, s.person("Maya").await);
    maya.befriend(&sam).await;
    let (mut at_maya, ..) = maya.come().await;
    sam.send(&maya, json!({ "kind": "knock" })).await;
    let ServerMessage::Item { item } = at_maya.next().await else { panic!() };
    assert_eq!(item.kind, ItemKind::Knock);
    maya.send(&sam, json!({ "kind": "room", "invite": "limusic-invite-code" })).await;
    // Not there yet: it waits for them.
    let items = sam.come().await.2;
    let room = items.iter().find(|i| i.kind == ItemKind::Room).unwrap();
    assert_eq!(room.invite.as_deref(), Some("limusic-invite-code"));
    let stored: i64 = s
        .app
        .db()
        .query_row("SELECT COUNT(*) FROM items WHERE kind <> 'friend'", [], |r| r.get(0))
        .unwrap();
    assert_eq!(stored, 0, "neither is ever on disk");
    live::tick(&s.app, now_secs() + KNOCK_SECS);
    assert_eq!(at_maya.next().await, ServerMessage::ItemGone { id: item.id });
    assert!(sam.come().await.2.iter().any(|i| i.kind == ItemKind::Room));
    live::tick(&s.app, now_secs() + ROOM_SECS);
    assert!(!sam.come().await.2.iter().any(|i| i.kind == ItemKind::Room));
}

#[tokio::test]
async fn removed_and_blocked_friends_are_gone_on_both_sides() {
    let s = server().await;
    let (sam, maya) = (s.person("Sam").await, s.person("Maya").await);
    let had = sam.code().await;
    assert_eq!(maya.open(&had).await.0, StatusCode::OK);
    sam.send(&maya, json!({ "kind": "song", "track": track(A) })).await;
    sam.send(&maya, json!({ "kind": "knock" })).await;
    let (mut at_maya, _, items) = maya.come().await;
    assert_eq!(items.len(), 2);
    let (mut at_sam, ..) = sam.come().await;
    let (st, _) =
        sam.ask(Method::DELETE, &format!("/v1/friends/{}", maya.me.id), Value::Null).await;
    assert_eq!(st, StatusCode::NO_CONTENT);
    assert_eq!(at_maya.next().await, ServerMessage::FriendGone { id: sam.me.id.clone() });
    assert_eq!(at_sam.next().await, ServerMessage::FriendGone { id: maya.me.id.clone() });
    at_maya.play(A).await;
    at_sam.quiet().await;
    let (_, friends, items) = maya.come().await;
    assert!(friends.is_empty() && items.is_empty());

    // The link they came in with is no way back.
    assert_eq!(maya.open(&had).await.1["error"], "gone");
    assert!(sam.come().await.1.is_empty());

    // Back with a new link, then blocked: the next link looks dead to them.
    maya.befriend(&sam).await;
    sam.ask(Method::POST, "/v1/blocks", json!({ "id": maya.me.id })).await;
    assert!(maya.come().await.1.is_empty());
    assert_eq!(maya.open(&sam.code().await).await.1["error"], "gone");
    assert_eq!(sam.ask(Method::GET, "/v1/blocks", Value::Null).await.1[0]["name"], "Maya");
    // Asking for them back undoes it.
    sam.befriend(&maya).await;
    assert_eq!(sam.ask(Method::GET, "/v1/blocks", Value::Null).await.1, json!([]));
}

#[tokio::test]
async fn a_picture_is_seen_by_friends_and_through_the_link() {
    let s = server().await;
    let (sam, maya) = (s.person("Sam").await, s.person("Maya").await);
    maya.befriend(&sam).await;
    let (mut at_maya, ..) = maya.come().await;
    let put = |bytes: Vec<u8>| {
        let r = reqwest::Client::new().put(format!("http://{}/v1/me/photo", s.addr));
        r.bearer_auth(&sam.key).body(bytes).send()
    };
    assert_eq!(put(b"GIF89a".to_vec()).await.unwrap().status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        put(vec![0; PHOTO_MAX_BYTES + 1]).await.unwrap().status(),
        StatusCode::PAYLOAD_TOO_LARGE
    );
    let jpeg = jpeg(200, 200);
    assert_eq!(put(jpeg.clone()).await.unwrap().status(), StatusCode::OK);
    let ServerMessage::Friend { friend } = at_maya.next().await else { panic!() };
    let id = friend.face.photo.unwrap();
    let url = format!("http://{}/v1/photos/{id}", s.addr);
    let got = reqwest::Client::new().get(&url).bearer_auth(&maya.key).send().await.unwrap();
    assert_eq!(got.bytes().await.unwrap(), jpeg);
    assert_eq!(reqwest::get(&url).await.unwrap().status(), StatusCode::UNAUTHORIZED);
    let link = format!("/v1/links/{}", sam.code().await);
    assert!(s.ask(Method::GET, &link, None, Value::Null).await.1["picture"].is_string());

    // A colour in its place takes the picture off the disk.
    sam.ask(Method::PATCH, "/v1/me", json!({ "face": { "tint": 3 } })).await;
    let ServerMessage::Friend { friend } = at_maya.next().await else { panic!() };
    assert_eq!(friend.face, Face { tint: 3, ..Face::default() });
    let left: i64 = s.app.db().query_row("SELECT COUNT(*) FROM photos", [], |r| r.get(0)).unwrap();
    assert_eq!(left, 0);
}

#[tokio::test]
async fn three_reports_hide_a_name_and_a_picture_until_each_changes() {
    let s = server().await;
    let rude = s.person("Rude").await;
    let cover = |n: u8| json!({ "tint": 3, "cover": format!("https://i.ytimg.com/{n}") });
    rude.ask(Method::PATCH, "/v1/me", json!({ "face": cover(1) })).await;
    let code = rude.code().await;
    let mut others = Vec::new();
    for i in 0..3 {
        let p = s.person(&format!("P{i}")).await;
        p.open(&code).await;
        others.push(p);
    }
    let named = |p: &'_ Person<'_>| p.me.name.clone();
    for p in &others {
        assert_eq!(p.come().await.1[0].name, "Rude", "{}", named(p));
        p.ask(Method::POST, "/v1/reports", json!({ "id": rude.me.id })).await;
    }
    let seen = || async {
        let f = others[0].come().await.1.remove(0);
        (f.name, f.face.cover.is_some())
    };
    assert_eq!(seen().await, ("Friend".into(), false));
    assert!(admin::act(&s.app.db(), &["reports"]).unwrap().unwrap().contains("Rude"));
    // The same again is no change, and neither is another colour.
    let same = json!({ "name": "Rude", "face": { "tint": 5, "cover": "https://i.ytimg.com/1" } });
    rude.ask(Method::PATCH, "/v1/me", same).await;
    assert_eq!(seen().await, ("Friend".into(), false));
    rude.ask(Method::PATCH, "/v1/me", json!({ "name": "Kind" })).await;
    assert_eq!(seen().await, ("Kind".into(), false));
    rude.ask(Method::PATCH, "/v1/me", json!({ "face": cover(2) })).await;
    assert_eq!(seen().await, ("Kind".into(), true));
    // One of the three again is one report, not a third.
    others[0].ask(Method::POST, "/v1/reports", json!({ "id": rude.me.id })).await;
    assert_eq!(others[0].come().await.1[0].name, "Kind");
}

#[tokio::test]
async fn other_devices_and_the_recovery_code() {
    let s = server().await;
    let sam = s.person("Sam").await;
    let (mut desk, ..) = sam.come().await;
    let (_, v) = sam.ask(Method::POST, "/v1/devices/code", Value::Null).await;
    let claim = json!({ "code": v["code"], "device": "Phone" });
    let (st, v) = s.ask(Method::POST, "/v1/devices/claim", None, claim.clone()).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        s.ask(Method::POST, "/v1/devices/claim", None, claim).await.0,
        StatusCode::NOT_FOUND
    );
    let phone = v["key"].as_str().unwrap().to_string();
    let mut at_phone = s.sock(&phone).await;
    at_phone.next().await;

    // The newest song counts, and the device that lost it cannot stop it.
    let maya = s.person("Maya").await;
    maya.befriend(&sam).await;
    let (mut at_maya, ..) = maya.come().await;
    desk.play(A).await;
    at_maya.next().await;
    desk.play(B).await;
    assert_eq!(at_maya.plays().await, (Some(B.into()), Some(A.into())));
    at_phone.play(B).await;
    assert_eq!(at_maya.plays().await, (Some(B.into()), Some(A.into())));
    desk.say(ClientMessage::Stopped { forget: false }).await;
    desk.quiet_after_me().await;
    at_maya.quiet().await;
    // Nor does it by turning private, which drops the last song.
    desk.say(ClientMessage::Stopped { forget: true }).await;
    assert_eq!(at_maya.plays().await, (Some(B.into()), None));

    let (_, list) = sam.ask(Method::GET, "/v1/me/devices", Value::Null).await;
    let list: Vec<Device> = serde_json::from_value(list).unwrap();
    let other = list.iter().find(|d| !d.this).unwrap();
    assert_eq!((list.len(), other.name.as_str()), (2, "Phone"));
    at_phone.quiet_after_me().await;
    sam.ask(Method::DELETE, &format!("/v1/me/devices/{}", other.id), Value::Null).await;
    assert!(
        matches!(at_phone.next().await, ServerMessage::Bye { reason, .. } if reason == "signed_out")
    );
    let ServerMessage::Playing { now, last, .. } = at_maya.next().await else { panic!() };
    assert_eq!((now, last), (None, None), "its song goes with it");
    let mut again = s.sock(&phone).await;
    assert!(
        matches!(again.next().await, ServerMessage::Bye { reason, .. } if reason == "signed_out")
    );

    let recover = |c: String| s.ask(Method::POST, "/v1/recover", None, json!({ "code": c }));
    assert_eq!(recover(sam.recovery.to_lowercase()).await.1["me"]["id"], sam.me.id.as_str());
    let (_, v) = sam.ask(Method::POST, "/v1/me/recovery", Value::Null).await;
    assert_eq!(recover(sam.recovery.clone()).await.0, StatusCode::NOT_FOUND);
    assert_eq!(recover(v["recovery"].as_str().unwrap().into()).await.0, StatusCode::OK);
}

#[tokio::test]
async fn deleting_a_profile_leaves_no_row_anywhere() {
    let s = server().await;
    let (sam, maya, leo) = (s.person("Sam").await, s.person("Maya").await, s.person("Leo").await);
    maya.befriend(&sam).await;
    leo.befriend(&sam).await;
    sam.code().await;
    for (a, b) in [(&sam, &maya), (&maya, &sam)] {
        a.send(b, json!({ "kind": "song", "track": track(A) })).await;
        a.send(b, json!({ "kind": "knock" })).await;
        a.ask(Method::POST, "/v1/reports", json!({ "id": b.me.id })).await;
    }
    sam.ask(Method::POST, "/v1/blocks", json!({ "id": leo.me.id })).await;
    store::set_photo(&mut s.app.db(), &sam.me.id, &jpeg(9, 9)).unwrap();
    let (mut at_maya, ..) = maya.come().await;
    let (mut at_sam, ..) = sam.come().await;
    assert_eq!(sam.ask(Method::DELETE, "/v1/me", Value::Null).await.0, StatusCode::NO_CONTENT);
    assert_eq!(at_maya.next().await, ServerMessage::FriendGone { id: sam.me.id.clone() });
    assert!(matches!(at_sam.next().await, ServerMessage::Bye { .. }));

    let db = s.app.db();
    let tables: Vec<String> = db
        .prepare("SELECT name FROM sqlite_master WHERE type = 'table'")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(tables.len(), 8);
    for t in tables {
        let mut q = db.prepare(&format!("SELECT * FROM {t}")).unwrap();
        let n = q.column_count();
        let mut rows = q.query([]).unwrap();
        while let Some(r) = rows.next().unwrap() {
            for i in 0..n {
                let cell: rusqlite::types::Value = r.get(i).unwrap();
                assert_ne!(cell, rusqlite::types::Value::Text(sam.me.id.clone()), "still in {t}");
            }
        }
    }
    assert_eq!(db.query_row("SELECT COUNT(*) FROM people", [], |r| r.get::<_, i64>(0)).unwrap(), 2);
}

/// Everything the database can hold about somebody. A new column also goes on the site's privacy page
/// (`website/src/privacy/Privacy.tsx`).
#[test]
fn the_database_holds_what_the_privacy_page_says() {
    let db = store::init(rusqlite::Connection::open_in_memory().unwrap()).unwrap();
    let columns = |t: &str| -> String {
        db.prepare(&format!("SELECT * FROM {t}")).unwrap().column_names().join(" ")
    };
    let people = "id name tint cover photo sharing hidden recovery seen_day status note";
    assert_eq!(columns("people"), people);
    assert_eq!(columns("sessions"), "hash id person device seen_day");
    assert_eq!(columns("friends"), "person friend shows");
    assert_eq!(columns("blocks"), "person blocked");
    assert_eq!(columns("links"), "code person expires left_");
    assert_eq!(columns("items"), "id person sender kind video track at");
    assert_eq!(columns("photos"), "person id jpeg");
    assert_eq!(columns("reports"), "person reporter name live at");
}

#[tokio::test]
async fn a_restart_keeps_friends_and_forgets_songs() {
    let dir = std::env::temp_dir().join(format!("limusic-friends-{}", store::new_id()));
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("f.db").to_string_lossy().into_owned();
    let (key, copy) = {
        let s = server_on(store::create(&path).unwrap(), 100).await;
        let (sam, maya) = (s.person("Sam").await, s.person("Maya").await);
        maya.befriend(&sam).await;
        maya.send(&sam, json!({ "kind": "song", "track": track(A) })).await;
        let (mut at_maya, ..) = maya.come().await;
        at_maya.play(A).await;
        at_maya.quiet_after_me().await;
        assert!(sam.come().await.1[0].now.is_some());
        // The backup has the friends and nothing that waits.
        let copy = dir.join("copy.db").to_string_lossy().into_owned();
        // One that died half way left everything in its file. It is not taken for a backup.
        let part = format!("{copy}.part");
        std::fs::write(&part, "Low Tide").unwrap();
        assert!(store::backup(&s.app.db(), &format!("{copy}/no/such/folder")).is_err());
        store::backup(&s.app.db(), &copy).unwrap();
        assert!(!std::path::Path::new(&part).exists());
        (sam.key.clone(), copy)
    };
    for (file, waiting) in [(&path, 2), (&copy, 0)] {
        let s = server_on(store::open(file).unwrap(), 100).await;
        let ServerMessage::State { friends, items, .. } = s.sock(&key).await.next().await else {
            panic!()
        };
        assert_eq!((friends[0].name.as_str(), &friends[0].now), ("Maya", &None));
        assert_eq!(items.len(), waiting);
    }
    // What people play was never written down.
    let bytes = std::fs::read(&copy).unwrap();
    assert!(!bytes.windows(8).any(|w| w == b"Low Tide"));
    std::fs::remove_dir_all(dir).unwrap();
}

/// One profile on two devices, both playing. Each ends its own song only, and the other one's shows again.
#[tokio::test]
async fn a_song_ends_where_it_plays_and_the_other_device_shows_again() {
    let s = server().await;
    let (sam, maya) = (s.person("Sam").await, s.person("Maya").await);
    maya.befriend(&sam).await;
    let (mut desk, ..) = sam.come().await;
    let (_, v) = sam.ask(Method::POST, "/v1/devices/code", Value::Null).await;
    let claim = json!({ "code": v["code"], "device": "Phone" });
    let (_, v) = s.ask(Method::POST, "/v1/devices/claim", None, claim).await;
    let phone_key = v["key"].as_str().unwrap().to_string();
    let mut phone = s.sock(&phone_key).await;
    phone.next().await;
    let (mut at_maya, ..) = maya.come().await;

    phone.play(A).await;
    assert_eq!(at_maya.plays().await.0.as_deref(), Some(A));
    desk.play(B).await;
    assert_eq!(at_maya.plays().await.0.as_deref(), Some(B));
    // The phone comes back on another socket: nothing new started there.
    drop(phone);
    tokio::time::sleep(Duration::from_millis(100)).await;
    let mut phone = s.sock(&phone_key).await;
    phone.next().await;
    phone.play(A).await;
    phone.quiet_after_me().await;
    at_maya.quiet().await;
    live::tick(&s.app, now_secs() + 600);
    at_maya.quiet().await;

    desk.say(ClientMessage::Stopped { forget: false }).await;
    assert_eq!(at_maya.plays().await, (Some(A.into()), Some(B.into())), "the phone still plays");

    // The same song on both is still two of them.
    desk.play(A).await;
    assert_eq!(at_maya.plays().await.0.as_deref(), Some(A));
    desk.say(ClientMessage::Stopped { forget: false }).await;
    assert_eq!(at_maya.plays().await.0.as_deref(), Some(A));
    phone.say(ClientMessage::Stopped { forget: false }).await;
    assert_eq!(at_maya.plays().await, (None, Some(A.into())));

    // One that ends behind the other changes nothing a friend is told.
    phone.play(A).await;
    at_maya.plays().await;
    desk.play(B).await;
    assert_eq!(at_maya.plays().await, (Some(B.into()), Some(A.into())));
    phone.say(ClientMessage::Stopped { forget: false }).await;
    phone.quiet_after_me().await;
    at_maya.quiet().await;
    desk.say(ClientMessage::Stopped { forget: false }).await;
    assert_eq!(at_maya.plays().await, (None, Some(B.into())));

    // A device that is lost takes only its own along.
    phone.play(A).await;
    at_maya.plays().await;
    desk.play(B).await;
    at_maya.plays().await;
    drop(desk);
    tokio::time::sleep(Duration::from_millis(100)).await;
    live::tick(&s.app, now_secs() + 91);
    assert_eq!(at_maya.plays().await.0.as_deref(), Some(A));
}

#[tokio::test]
async fn a_blink_of_the_network_shows_nothing_and_a_long_one_ends_the_song() {
    let s = server().await;
    let (sam, maya) = (s.person("Sam").await, s.person("Maya").await);
    maya.befriend(&sam).await;
    let (mut at_sam, ..) = sam.come().await;
    let (mut at_maya, ..) = maya.come().await;
    at_maya.play(A).await;
    at_sam.next().await;
    drop(at_maya);
    tokio::time::sleep(Duration::from_millis(100)).await;
    live::tick(&s.app, now_secs() + 60);
    let (mut at_maya, ..) = maya.come().await;
    at_maya.play(A).await;
    at_maya.quiet_after_me().await;
    live::tick(&s.app, now_secs() + 600);
    at_sam.quiet().await;
    drop(at_maya);
    tokio::time::sleep(Duration::from_millis(100)).await;
    live::tick(&s.app, now_secs() + 91);
    let ServerMessage::Playing { now, last, .. } = at_sam.next().await else { panic!() };
    assert!(now.is_none() && last.is_some());
    live::tick(&s.app, now_secs() + 2 * store::DAY);
    let ServerMessage::Playing { now, last, .. } = at_sam.next().await else { panic!() };
    assert!(now.is_none() && last.is_none(), "after a day only the name is left");
}

#[tokio::test]
async fn full_unknown_messages_and_the_yearly_sweep() {
    let s =
        server_on(store::init(rusqlite::Connection::open_in_memory().unwrap()).unwrap(), 1).await;
    let sam = s.person("Sam").await;
    let (mut at_sam, ..) = sam.come().await;
    at_sam.0.send(Message::Text(r#"{"type":"dance","x":1}"#.into())).await.unwrap();
    at_sam.0.send(Message::Text("not json".into())).await.unwrap();
    at_sam.quiet().await;
    let ServerMessage::Bye { reason, retry_after_s } = s.sock(&sam.key).await.next().await else {
        panic!()
    };
    assert_eq!((reason.as_str(), retry_after_s), ("full", 300));
    // One person cannot take the room everybody has: the oldest socket makes way.
    let s = server().await;
    let sam = s.person("Sam").await;
    let mut socks = Vec::new();
    for _ in 0..11 {
        socks.push(sam.come().await.0);
    }
    assert!(!matches!(socks[0].0.next().await, Some(Ok(Message::Text(_)))));
    socks[1].quiet().await;
    store::sweep(&mut s.app.db(), now_secs() + 364 * store::DAY).unwrap();
    assert_eq!(sam.ask(Method::GET, "/v1/me/devices", Value::Null).await.0, StatusCode::OK);
    store::sweep(&mut s.app.db(), now_secs() + 367 * store::DAY).unwrap();
    assert_eq!(
        sam.ask(Method::GET, "/v1/me/devices", Value::Null).await.0,
        StatusCode::UNAUTHORIZED
    );
}

/// An app that hears `signed_out` forgets its key, so nothing but a key nobody has may cause it.
#[tokio::test]
async fn a_server_in_trouble_signs_nobody_out() {
    let empty = || store::init(rusqlite::Connection::open_in_memory().unwrap()).unwrap();
    // Switched off, and on a database that knows nobody.
    let s = server_on(empty(), 0).await;
    let said = s.sock("a key from the right database").await.next().await;
    assert!(matches!(said, ServerMessage::Bye { reason, .. } if reason == "full"));

    let s = server_on(empty(), 100).await;
    let sam = s.person("Sam").await;
    s.app.db().execute_batch("ALTER TABLE people RENAME COLUMN note TO broken").unwrap();
    let mut at_sam = s.sock(&sam.key).await;
    let end = tokio::time::timeout(Duration::from_secs(3), at_sam.0.next()).await.unwrap();
    assert!(!matches!(end, Some(Ok(Message::Text(_)))), "not a word: {end:?}");
    s.app.db().execute_batch("ALTER TABLE people RENAME COLUMN broken TO note").unwrap();
    sam.come().await;
}

#[test]
fn the_server_starts_on_no_database_but_its_own() {
    let dir = std::env::temp_dir().join(format!("limusic-friends-{}", store::new_id()));
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("f.db").to_string_lossy().into_owned();
    assert!(store::open(&path).is_err());
    assert!(!dir.join("f.db").exists(), "and leaves no empty one behind");
    std::fs::write(&path, "").unwrap();
    assert!(store::open(&path).is_err());
    let mut made = store::create(&path).unwrap();
    store::new_person(&mut made, "Sam", &Face::default(), "PC", now_secs()).unwrap();
    for again in [store::create(&path).unwrap(), store::open(&path).unwrap()] {
        let n: i64 = again.query_row("SELECT COUNT(*) FROM people", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 1);
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn limits_hold_and_other_sites_cannot_read_links() {
    let s = server().await;
    let ask = |ip: &'static str, origin: &'static str, code: String| {
        let r = reqwest::Client::new().get(format!("http://{}/v1/links/{code}", s.addr));
        r.header("cf-connecting-ip", ip).header("origin", origin).send()
    };
    let code = s.person("Sam").await.code().await;
    let ours = ask("9.9.9.9", "https://limusic.app", code.clone()).await.unwrap();
    assert_eq!(ours.headers()["access-control-allow-origin"], "https://limusic.app");
    let theirs = ask("9.9.9.9", "https://evil.example", code).await.unwrap();
    assert!(!theirs.headers().contains_key("access-control-allow-origin"));
    let mut last = StatusCode::OK;
    for _ in 0..300 {
        last = ask("2001:db8::1", "x", "0000000000".into()).await.unwrap().status();
    }
    assert_eq!(last, StatusCode::NOT_FOUND);
    let next = ask("2001:db8::2", "x", "0000000000".into()).await.unwrap().status();
    assert_eq!(next, StatusCode::TOO_MANY_REQUESTS, "one subscriber has the whole /64");
}

/// Every song goes to all friends, so one app gone wrong must not flood them. What a title may not
/// hold is left out of it, and the song still goes.
#[tokio::test]
async fn songs_come_in_a_sane_number_and_size() {
    let s = server().await;
    let (sam, maya) = (s.person("Sam").await, s.person("Maya").await);
    maya.befriend(&sam).await;
    let (mut at_sam, ..) = sam.come().await;
    let (mut at_maya, ..) = maya.come().await;
    let title = format!("Low\n\u{202e}{}", "x".repeat(600));
    at_maya.say(ClientMessage::Song { track: Track { title, ..track(A) } }).await;
    let ServerMessage::Playing { now, .. } = at_sam.next().await else { panic!() };
    assert_eq!(now.unwrap().track.title, format!("Low {}", "x".repeat(396)));
    for i in 0..40 {
        at_maya.play(&format!("{i:0>11}")).await;
    }
    at_maya.quiet_after_me().await;
    at_sam.say(ClientMessage::Ping).await;
    let mut heard = 0;
    while at_sam.next().await != ServerMessage::Pong {
        heard += 1;
    }
    assert_eq!(heard, 29);
}
