//! Friends to try the app with, alone at home. Never point it at the live server.
//!
//!   cargo run -p friends-server --bin limusic-friends
//!   LIMUSIC_FRIENDS_SERVER=http://127.0.0.1:8082 <the app>, make a profile, Add friend, copy the code
//!   cargo run -p friends-server --example bots -- K7QM2-XPT9A
//!
//! Maya changes songs every 40 seconds, Leo listens and pauses, Noor is on Do Not Disturb but sends a song
//! and asks to listen along, Ava is idle, Sam is never on and left a song. They love every song they
//! are sent. With `crowd <n>` instead of a code it opens that many sockets, 1,200 at most (the limit
//! for one address), and holds them for 30 seconds to see what one costs: 11 KB of the server's
//! memory on 2026-12-28.

use std::time::Duration;

use friends_protocol::*;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio_tungstenite::tungstenite::Message;

const SONGS: [(&str, &str, &str); 8] = [
    ("dQw4w9WgXcQ", "Never Gonna Give You Up", "Rick Astley"),
    ("fJ9rUzIMcZQ", "Bohemian Rhapsody", "Queen"),
    ("djV11Xbc914", "Take On Me", "a-ha"),
    ("hTWKbfoikeg", "Smells Like Teen Spirit", "Nirvana"),
    ("FTQbiNvZqaY", "Africa", "TOTO"),
    ("btPJPFnesV4", "Eye of the Tiger", "Survivor"),
    ("60ItHLz5WEA", "Faded", "Alan Walker"),
    ("9bZkp7q19f0", "Gangnam Style", "PSY"),
];

fn song(n: usize) -> Track {
    let (id, title, artist) = SONGS[n % SONGS.len()];
    let thumbnail = format!("https://i.ytimg.com/vi/{id}/hqdefault.jpg");
    Track {
        id: id.into(),
        title: title.into(),
        artist: artist.into(),
        thumbnail: Some(thumbnail),
        duration_ms: 0,
        queued_by: None,
    }
}

type Err = Box<dyn std::error::Error + std::marker::Send + Sync>;

fn server() -> String {
    std::env::var("LIMUSIC_FRIENDS_SERVER").unwrap_or("http://127.0.0.1:8082".into())
}

async fn ask(path: &str, key: &str, body: Value) -> Result<Value, Err> {
    call(reqwest::Method::POST, path, key, body).await
}

async fn call(way: reqwest::Method, path: &str, key: &str, body: Value) -> Result<Value, Err> {
    // An address of its own each: the server allows five new profiles an hour from one.
    let ip = rand::random::<[u8; 4]>().map(|b| b.to_string()).join(".");
    let r = reqwest::Client::new()
        .request(way, format!("{}{path}", server()))
        .header("cf-connecting-ip", ip)
        .bearer_auth(key)
        .body(body.to_string())
        .send()
        .await?;
    let ok = r.status().is_success();
    let v = r.json().await.unwrap_or(Value::Null);
    if ok {
        Ok(v)
    } else {
        Err(format!("{path}: {v}").into())
    }
}

async fn person(name: &str, face: Value) -> Result<SignedIn, Err> {
    let v = ask("/v1/people", "", json!({ "name": name, "face": face, "device": "Bot" })).await?;
    Ok(serde_json::from_value(v)?)
}

/// Their status and their line.
async fn mood(who: &SignedIn, body: Value) -> Result<(), Err> {
    call(reqwest::Method::PATCH, "/v1/me", &who.key, body).await.map(|_| ())
}

/// Come online, and hand each message to `heard` while `beats` says what to play and when.
async fn live(who: SignedIn, idle: bool, beats: Vec<(u64, Option<Track>)>) -> Result<(), Err> {
    let url = server().replacen("http", "ws", 1) + "/ws";
    let (ws, _) = tokio_tungstenite::connect_async(url).await?;
    let (mut say, mut hear) = ws.split();
    let line = |m: ClientMessage| Message::Text(serde_json::to_string(&m).unwrap());
    say.send(line(ClientMessage::Hello {
        v: VERSION,
        key: who.key.clone(),
        app: "bot".into(),
        idle,
    }))
    .await?;
    let mut n = 0;
    let next = tokio::time::sleep(Duration::from_secs(2));
    tokio::pin!(next);
    let mut ping = tokio::time::interval(Duration::from_secs(50));
    loop {
        tokio::select! {
            () = &mut next, if !beats.is_empty() => {
                let (secs, track) = beats[n % beats.len()].clone();
                n += 1;
                next.as_mut().reset(tokio::time::Instant::now() + Duration::from_secs(secs));
                say.send(line(match track {
                    Some(track) => ClientMessage::Song { track },
                    None => ClientMessage::Stopped { forget: false },
                })).await?;
            }
            _ = ping.tick() => say.send(line(ClientMessage::Ping)).await?,
            m = hear.next() => {
                let Some(Ok(m)) = m else { return Err("the server closed the socket".into()) };
                let Ok(ServerMessage::Item { item }) = serde_json::from_str(m.to_text()?) else { continue };
                println!("{} got {:?}", who.me.name, item.kind);
                if item.kind == ItemKind::Song {
                    tokio::time::sleep(Duration::from_secs(3)).await;
                    let body = json!({ "to": [item.from], "kind": "react", "track": item.track, "mark": "fire" });
                    ask("/v1/send", &who.key, body).await?;
                }
            }
        }
    }
}

async fn crowd(n: usize) -> Result<(), Err> {
    let mut all = Vec::new();
    for i in 0..n {
        all.push(tokio::spawn(live(person(&format!("P{i}"), json!({})).await?, false, Vec::new())));
        if i % 500 == 499 {
            println!("{}", i + 1);
        }
    }
    println!("{n} online");
    tokio::time::sleep(Duration::from_secs(30)).await;
    println!("{} still there", all.iter().filter(|t| !t.is_finished()).count());
    Ok(())
}

#[tokio::main]
async fn main() -> Result<(), Err> {
    let host = server();
    if !["http://127.0.0.1:", "http://localhost:"].iter().any(|h| host.starts_with(h)) {
        return Err("only against a server on this machine".into());
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["crowd", n] => return crowd(n.parse()?).await,
        [code] => clean_code(code.rsplit('#').next().unwrap_or(code)),
        _ => return Err("usage: bots <your friend code> | bots crowd <n>".into()),
    };

    let cover = song(6).thumbnail;
    let maya = person("Maya", json!({ "tint": 1 })).await?;
    let leo = person("Leo", json!({ "tint": 4 })).await?;
    let noor = person("Noor", json!({ "tint": 6, "cover": cover })).await?;
    let sam = person("Sam", json!({ "tint": 2 })).await?;
    let ava = person("Ava", json!({ "tint": 0 })).await?;
    mood(&maya, json!({ "note": "this one is on repeat all week" })).await?;
    mood(&noor, json!({ "status": "dnd", "note": "studying, back at 8" })).await?;
    let mut you = String::new();
    for p in [&maya, &leo, &noor, &ava, &sam] {
        let v = ask(&format!("/v1/links/{code}/open"), &p.key, Value::Null).await?;
        you = v["id"].as_str().unwrap_or_default().to_string();
    }
    let left = json!({ "to": [&you], "kind": "song", "track": song(2) });
    ask("/v1/send", &sam.key, left).await?;
    println!("Maya, Leo, Noor, Ava and Sam are your friends. Ctrl+C sends them home.");

    let key = noor.key.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(10)).await;
        let _ =
            ask("/v1/send", &key, json!({ "to": [you], "kind": "song", "track": song(3) })).await;
        tokio::time::sleep(Duration::from_secs(20)).await;
        let _ = ask("/v1/send", &key, json!({ "to": [you], "kind": "knock" })).await;
    });
    tokio::try_join!(
        live(maya, false, (0..8).map(|n| (40, Some(song(n)))).collect()),
        live(leo, false, vec![(60, Some(song(1))), (45, None), (60, Some(song(4)))]),
        live(noor, false, vec![(600, Some(song(5)))]),
        live(ava, true, Vec::new()),
    )?;
    Ok(())
}
