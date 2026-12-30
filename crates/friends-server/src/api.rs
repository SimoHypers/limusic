//! The HTTP half: everything a person does. What follows from it reaches the others' apps through
//! `live`. Errors are `{"error": "<code>"}`; the app has a sentence for each code.

use std::net::SocketAddr;
use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::ws::WebSocketUpgrade;
use axum::extract::{ConnectInfo, DefaultBodyLimit, FromRequestParts, Path, State};
use axum::http::request::Parts;
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, patch, post, put};
use axum::{Json, Router};
use base64::Engine as _;
use friends_protocol::{
    clean_code, clean_name, clean_note, is_photo, Code, Face, Item, ItemKind, LinkOwner, Profile,
    Send, Sent, ServerMessage, SignedIn, PHOTO_MAX_BYTES, SEND_MAX, TINTS,
};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::{live, now_secs, store, App};

const HOUR: i64 = 3600;
/// Songs one friend can have waiting for another.
const WAITING_MAX: i64 = 20;
const DEVICE_CODE_SECS: i64 = 120;

// Per address and window. A phone network or a school is one address to everybody in it, so these
// leave room for all of them, and what one person may do is counted by person.
const PROFILES: u32 = 30;
const SOCKETS: u32 = 5000;
const LINKS: u32 = 300;

pub struct Fail(StatusCode, &'static str);
type Res<T> = Result<T, Fail>;

const BAD: Fail = Fail(StatusCode::BAD_REQUEST, "bad_request");
const SLOW_DOWN: Fail = Fail(StatusCode::TOO_MANY_REQUESTS, "slow_down");
const GONE: Fail = Fail(StatusCode::NOT_FOUND, "gone");

impl From<rusqlite::Error> for Fail {
    fn from(e: rusqlite::Error) -> Fail {
        eprintln!("database: {e}");
        Fail(StatusCode::INTERNAL_SERVER_ERROR, "internal")
    }
}

impl IntoResponse for Fail {
    fn into_response(self) -> Response {
        (self.0, Json(serde_json::json!({ "error": self.1 }))).into_response()
    }
}

/// The signed-in person, from `Authorization: Bearer <key>`.
struct Who {
    id: String,
    session: String,
}

impl FromRequestParts<Arc<App>> for Who {
    type Rejection = Fail;
    async fn from_request_parts(parts: &mut Parts, app: &Arc<App>) -> Res<Who> {
        let key = parts
            .headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok()?.strip_prefix("Bearer "));
        let Some(key) = key else { return Err(Fail(StatusCode::UNAUTHORIZED, "signed_out")) };
        let who = store::session(&app.db(), key)?;
        let (id, session) = who.ok_or(Fail(StatusCode::UNAUTHORIZED, "signed_out"))?;
        if !app.allow("http", &id, 600, HOUR) {
            return Err(SLOW_DOWN);
        }
        Ok(Who { id, session })
    }
}

/// Where a request came from, scrambled. Only cloudflared can reach the port, so its header is
/// true; without it (a local run) the peer counts.
struct From_(String);

impl FromRequestParts<Arc<App>> for From_ {
    type Rejection = Fail;
    async fn from_request_parts(parts: &mut Parts, app: &Arc<App>) -> Res<From_> {
        let cf = parts.headers.get("cf-connecting-ip");
        let ip = cf
            .and_then(|v| v.to_str().ok()?.trim().parse().ok())
            .or(parts.extensions.get::<ConnectInfo<SocketAddr>>().map(|c| c.0.ip()))
            .unwrap_or(std::net::IpAddr::from([0, 0, 0, 0]));
        Ok(From_(app.scramble(ip)))
    }
}

fn read<T: DeserializeOwned>(body: &Bytes) -> Res<T> {
    serde_json::from_slice(body).map_err(|_| BAD)
}

pub fn router(app: Arc<App>) -> Router {
    Router::new()
        .route("/healthz", get(|| async { "ok" }))
        .route("/v1/people", post(create))
        .route("/v1/me", patch(update).delete(delete_me))
        .route("/v1/me/devices", get(devices))
        .route("/v1/me/devices/{id}", delete(end_device))
        .route("/v1/me/recovery", post(recovery))
        .route("/v1/recover", post(recover))
        .route("/v1/devices/code", post(device_code))
        .route("/v1/devices/claim", post(claim))
        .route("/v1/link", post(link))
        .route("/v1/link/new", post(new_link))
        .route("/v1/links/{code}", get(link_owner))
        .route("/v1/links/{code}/open", post(open_link))
        .route("/v1/friends/{id}", patch(shows).delete(unfriend))
        .route("/v1/blocks", get(blocks).post(block))
        .route("/v1/blocks/{id}", delete(unblock))
        .route("/v1/send", post(send))
        .route("/v1/unsend", post(unsend))
        .route("/v1/reports", post(report))
        .route("/v1/photos/{id}", get(photo))
        .route("/ws", get(socket))
        .layer(DefaultBodyLimit::max(8 * 1024))
        .route("/v1/me/photo", put(set_photo).layer(DefaultBodyLimit::max(PHOTO_MAX_BYTES)))
        .with_state(app)
}

async fn socket(State(app): State<Arc<App>>, from: From_, ws: WebSocketUpgrade) -> Res<Response> {
    if !app.allow("socket", &from.0, SOCKETS, HOUR) {
        return Err(SLOW_DOWN);
    }
    // The library's own buffers are 128 KB a socket, which at thousands of quiet ones is all the
    // memory there is.
    let ws = ws.max_message_size(8 * 1024).read_buffer_size(4096).write_buffer_size(0);
    Ok(ws.on_upgrade(move |ws| live::socket(app, ws)))
}

// --- People -----------------------------------------------------------------------------------

fn device_name(d: Option<String>) -> String {
    let d: String = d.unwrap_or_default().chars().filter(|c| !c.is_control()).take(40).collect();
    let d = d.trim();
    if d.is_empty() {
        "Limusic".into()
    } else {
        d.into()
    }
}

fn face(f: Face) -> Face {
    Face { tint: f.tint % TINTS, cover: f.cover, photo: None }
}

const BAD_NAME: Fail = Fail(StatusCode::BAD_REQUEST, "bad_name");

async fn create(State(app): State<Arc<App>>, from: From_, body: Bytes) -> Res<Response> {
    let p: Profile = read(&body)?;
    let name = p.name.as_deref().and_then(clean_name).ok_or(BAD_NAME)?;
    if !app.allow("create", &from.0, PROFILES, store::DAY) {
        return Err(SLOW_DOWN);
    }
    let face = face(p.face.unwrap_or_default());
    let (me, key, recovery) =
        store::new_person(&mut app.db(), &name, &face, &device_name(p.device), now_secs())?;
    let body = SignedIn { key, recovery: Some(recovery), me };
    Ok((StatusCode::CREATED, Json(body)).into_response())
}

/// `me` changed: tell their other devices, and their friends who they are now.
fn tell_changed(app: &App, id: &str) -> Res<friends_protocol::Me> {
    let db = app.db();
    let mut theirs = Vec::new();
    for f in store::friend_ids(&db, id)? {
        if let Some(row) = store::friend(&db, &f, id)? {
            theirs.push((f, row));
        }
    }
    let (me, mood) = (store::me(&db, id)?, store::mood(&db, id)?);
    let mut live = app.live();
    drop(db);
    live.set_mood(id, mood, now_secs());
    live.tell(id, &ServerMessage::Me { me: me.clone() });
    for (to, row) in theirs {
        let friend = live.as_seen(row);
        live.tell(&to, &ServerMessage::Friend { friend });
    }
    Ok(me)
}

async fn update(State(app): State<Arc<App>>, who: Who, body: Bytes) -> Res<Response> {
    let p: Profile = read(&body)?;
    let name = p.name.as_deref().map(|n| clean_name(n).ok_or(BAD_NAME)).transpose()?;
    if (name.is_some() || p.face.is_some()) && !app.allow("rename", &who.id, 30, store::DAY) {
        return Err(SLOW_DOWN);
    }
    let note = p.note.as_deref().map(|n| clean_note(n).ok_or(BAD_NAME)).transpose()?;
    if (note.is_some() || p.status.is_some()) && !app.allow("status", &who.id, 60, 3600) {
        return Err(SLOW_DOWN);
    }
    {
        let db = app.db();
        if let Some(n) = &note {
            store::set_note(&db, &who.id, n)?;
        }
        if let Some(s) = p.status {
            store::set_status(&db, &who.id, s)?;
        }
        if let Some(n) = &name {
            store::set_name(&db, &who.id, n)?;
        }
        if let Some(f) = p.face {
            store::set_face(&db, &who.id, &face(f))?;
        }
        if let Some(on) = p.sharing {
            store::set_sharing(&db, &who.id, on)?;
        }
    }
    Ok(Json(tell_changed(&app, &who.id)?).into_response())
}

async fn set_photo(State(app): State<Arc<App>>, who: Who, body: Bytes) -> Res<Response> {
    if !is_photo(&body) {
        return Err(Fail(StatusCode::BAD_REQUEST, "bad_photo"));
    }
    if !app.allow("photo", &who.id, 20, store::DAY) {
        return Err(SLOW_DOWN);
    }
    store::set_photo(&mut app.db(), &who.id, &body)?;
    Ok(Json(tell_changed(&app, &who.id)?).into_response())
}

/// Only for signed-in apps: this is not a place to host pictures.
async fn photo(State(app): State<Arc<App>>, _who: Who, Path(id): Path<String>) -> Res<Response> {
    let jpeg = store::photo(&app.db(), &id)?.ok_or(GONE)?;
    let headers = [
        (header::CONTENT_TYPE, HeaderValue::from_static("image/jpeg")),
        (header::CACHE_CONTROL, HeaderValue::from_static("private, max-age=31536000, immutable")),
    ];
    Ok((headers, jpeg).into_response())
}

async fn delete_me(State(app): State<Arc<App>>, who: Who) -> Res<StatusCode> {
    remove_person(&app, &who.id)?;
    Ok(StatusCode::NO_CONTENT)
}

fn remove_person(app: &App, id: &str) -> Res<()> {
    let friends = {
        let db = app.db();
        let friends = store::friend_ids(&db, id)?;
        store::delete_person(&db, id)?;
        friends
    };
    let mut live = app.live();
    live.forget(id);
    for f in friends {
        live.tell(&f, &ServerMessage::FriendGone { id: id.into() });
    }
    Ok(())
}

async fn devices(State(app): State<Arc<App>>, who: Who) -> Res<Response> {
    Ok(Json(store::devices(&app.db(), &who.id, &who.session)?).into_response())
}

async fn end_device(
    State(app): State<Arc<App>>,
    who: Who,
    Path(id): Path<String>,
) -> Res<StatusCode> {
    if !store::end_session(&app.db(), &who.id, &id)? {
        return Err(GONE);
    }
    app.live().sign_out(&who.id, Some(&id));
    live::announce(&app, &who.id);
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Serialize, Deserialize)]
struct Recovery {
    recovery: String,
}

async fn recovery(State(app): State<Arc<App>>, who: Who) -> Res<Json<Recovery>> {
    Ok(Json(Recovery { recovery: store::new_recovery(&app.db(), &who.id)? }))
}

fn sign_in(app: &App, person: &str, device: Option<String>) -> Res<Response> {
    let db = app.db();
    let key = store::new_session(&db, person, &device_name(device), now_secs())?;
    Ok(Json(SignedIn { key, recovery: None, me: store::me(&db, person)? }).into_response())
}

async fn recover(State(app): State<Arc<App>>, from: From_, body: Bytes) -> Res<Response> {
    let c: Code = read(&body)?;
    if !app.allow("recover", &from.0, 10, HOUR) {
        return Err(SLOW_DOWN);
    }
    let person = store::recover(&app.db(), &clean_code(&c.code))?.ok_or(GONE)?;
    sign_in(&app, &person, c.device)
}

async fn device_code(State(app): State<Arc<App>>, who: Who) -> Res<Response> {
    let code = store::new_code(8);
    let mut live = app.live();
    live.codes.retain(|_, (p, _)| *p != who.id);
    live.codes.insert(code.clone(), (who.id, now_secs() + DEVICE_CODE_SECS));
    let body = serde_json::json!({ "code": code, "expires_in": DEVICE_CODE_SECS });
    Ok(Json(body).into_response())
}

async fn claim(State(app): State<Arc<App>>, from: From_, body: Bytes) -> Res<Response> {
    let c: Code = read(&body)?;
    if !app.allow("claim", &from.0, 10, HOUR) {
        return Err(SLOW_DOWN);
    }
    let found = app.live().codes.remove(&clean_code(&c.code));
    let (person, _) = found.filter(|(_, end)| *end > now_secs()).ok_or(GONE)?;
    sign_in(&app, &person, c.device)
}

// --- Links and friends ------------------------------------------------------------------------

async fn link(State(app): State<Arc<App>>, who: Who) -> Res<Response> {
    Ok(Json(store::link(&app.db(), &who.id, false, now_secs())?).into_response())
}

async fn new_link(State(app): State<Arc<App>>, who: Who) -> Res<Response> {
    if !app.allow("new_link", &who.id, 20, store::DAY) {
        return Err(SLOW_DOWN);
    }
    Ok(Json(store::link(&app.db(), &who.id, true, now_secs())?).into_response())
}

/// Who a link is from: for the app before it asks, and for the page on our site.
async fn link_owner(
    State(app): State<Arc<App>>,
    from: From_,
    headers: HeaderMap,
    Path(code): Path<String>,
) -> Response {
    let answer = || -> Res<Response> {
        if !app.allow("link", &from.0, LINKS, HOUR) {
            return Err(SLOW_DOWN);
        }
        let db = app.db();
        let (_, name, face) =
            store::link_owner(&db, &clean_code(&code), now_secs())?.ok_or(GONE)?;
        let jpeg = face.photo.as_deref().map(|p| store::photo(&db, p)).transpose()?.flatten();
        let picture = jpeg.map(|j| base64::prelude::BASE64_STANDARD.encode(j));
        Ok(Json(LinkOwner { name, face, picture }).into_response())
    };
    let mut r = answer().unwrap_or_else(IntoResponse::into_response);
    let origin = headers
        .get(header::ORIGIN)
        .filter(|o| o.to_str().is_ok_and(|o| app.cfg.web_origins.iter().any(|w| w == o)));
    if let Some(o) = origin {
        r.headers_mut().insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, o.clone());
    }
    r.headers_mut().insert(header::VARY, HeaderValue::from_static("origin"));
    r.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

async fn open_link(
    State(app): State<Arc<App>>,
    from: From_,
    who: Who,
    Path(code): Path<String>,
) -> Res<Response> {
    if !app.allow("link", &from.0, LINKS, HOUR) {
        return Err(SLOW_DOWN);
    }
    let conflict = |code| Err(Fail(StatusCode::CONFLICT, code));
    let mut db = app.db();
    let (owner, item) = match store::open_link(&mut db, &clean_code(&code), &who.id, now_secs())? {
        store::Opened::Friends { owner, item } => (owner, item),
        store::Opened::Gone => return Err(GONE),
        store::Opened::Own => return conflict("own"),
        store::Opened::Already => return conflict("already"),
        store::Opened::Full => return conflict("full"),
    };
    let mine = store::friend(&db, &who.id, &owner)?.ok_or(GONE)?;
    let theirs = store::friend(&db, &owner, &who.id)?.ok_or(GONE)?;
    let mut live = app.live();
    drop(db);
    let friend = live.as_seen(mine);
    let them = live.as_seen(theirs);
    live.tell(&who.id, &ServerMessage::Friend { friend: friend.clone() });
    live.tell(&owner, &ServerMessage::Friend { friend: them });
    live.tell(&owner, &ServerMessage::Item { item });
    Ok(Json(friend).into_response())
}

#[derive(Deserialize)]
struct Shows {
    shows: bool,
}

async fn shows(
    State(app): State<Arc<App>>,
    who: Who,
    Path(id): Path<String>,
    body: Bytes,
) -> Res<StatusCode> {
    let s: Shows = read(&body)?;
    let db = app.db();
    if !store::set_shows(&db, &who.id, &id, s.shows)? {
        return Err(GONE);
    }
    // Our own other devices are told that it changed, the friend's only what they may see now.
    let (ours, theirs) = (store::friend(&db, &who.id, &id)?, store::friend(&db, &id, &who.id)?);
    let mut live = app.live();
    drop(db);
    if let Some(row) = ours {
        let friend = live.as_seen(row);
        live.tell(&who.id, &ServerMessage::Friend { friend });
    }
    if let Some(row) = theirs {
        let f = live.as_seen(row);
        live.tell(&id, &ServerMessage::Playing { id: who.id, now: f.now, last: f.last });
    }
    Ok(StatusCode::NO_CONTENT)
}

fn part(app: &App, a: &str, b: &str) -> Res<bool> {
    let were = store::unfriend(&mut app.db(), a, b)?;
    let mut live = app.live();
    live.part(a, b);
    if were {
        live.tell(a, &ServerMessage::FriendGone { id: b.into() });
        live.tell(b, &ServerMessage::FriendGone { id: a.into() });
    }
    Ok(were)
}

async fn unfriend(
    State(app): State<Arc<App>>,
    who: Who,
    Path(id): Path<String>,
) -> Res<StatusCode> {
    if part(&app, &who.id, &id)? {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(GONE)
    }
}

#[derive(Deserialize)]
struct Id {
    id: String,
}

async fn blocks(State(app): State<Arc<App>>, who: Who) -> Res<Response> {
    Ok(Json(store::blocks(&app.db(), &who.id)?).into_response())
}

/// Only a friend can be blocked: nobody else's id is ever seen.
async fn block(State(app): State<Arc<App>>, who: Who, body: Bytes) -> Res<StatusCode> {
    let b: Id = read(&body)?;
    if store::friend(&app.db(), &who.id, &b.id)?.is_none() {
        return Err(GONE);
    }
    store::block(&app.db(), &who.id, &b.id)?;
    part(&app, &who.id, &b.id)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn unblock(State(app): State<Arc<App>>, who: Who, Path(id): Path<String>) -> Res<StatusCode> {
    store::unblock(&app.db(), &who.id, &id)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn report(State(app): State<Arc<App>>, who: Who, body: Bytes) -> Res<StatusCode> {
    let r: Id = read(&body)?;
    if store::friend(&app.db(), &who.id, &r.id)?.is_none() {
        return Err(GONE);
    }
    let hid = store::report(&app.db(), &r.id, &who.id, now_secs())?;
    if hid {
        tell_changed(&app, &r.id)?;
    }
    Ok(StatusCode::ACCEPTED)
}

// --- Sending ----------------------------------------------------------------------------------

async fn send(State(app): State<Arc<App>>, who: Who, body: Bytes) -> Res<Response> {
    let s: Send = read(&body)?;
    if s.to.is_empty() || s.to.len() > SEND_MAX {
        return Err(BAD);
    }
    let track = s.track.map(|t| live::clean_track(t).ok_or(BAD)).transpose()?;
    let now = now_secs();
    let mut item = Item { from: who.id.clone(), kind: s.kind, at: now, ..Item::default() };
    let (what, max) = match s.kind {
        ItemKind::Song => {
            item.track = Some(track.ok_or(BAD)?);
            ("send", 60)
        }
        ItemKind::Room => {
            item.track = track;
            let ok = |i: &String| {
                (8..=600).contains(&i.len()) && i.bytes().all(|b| b.is_ascii_graphic())
            };
            item.invite = Some(s.invite.filter(ok).ok_or(BAD)?);
            ("room", 60)
        }
        ItemKind::Knock => ("room", 60),
        ItemKind::Friend | ItemKind::Unknown => return Err(BAD),
    };
    // Everybody gets it or nobody does: an answer that is an error names nothing to take back.
    // The database stays locked to the end: somebody who blocks them meanwhile gets nothing after.
    let mut all = Vec::new();
    let db = app.db();
    for to in &s.to {
        if store::friend(&db, &who.id, to)?.is_none() {
            continue;
        }
        if s.kind == ItemKind::Song && store::waiting_songs(&db, to, &who.id)? >= WAITING_MAX {
            return Err(Fail(StatusCode::TOO_MANY_REQUESTS, "waiting"));
        }
        all.push(to);
    }
    if !all.iter().all(|_| app.allow(what, &who.id, max, store::DAY)) {
        return Err(SLOW_DOWN);
    }
    let mut ids = Vec::new();
    for to in all {
        let mut item = item.clone();
        if matches!(s.kind, ItemKind::Room | ItemKind::Knock) {
            item.id = store::new_id();
        } else {
            item = store::put_item(&db, to, item)?;
        }
        ids.push(item.id.clone());
        let mut live = app.live();
        match s.kind {
            ItemKind::Room | ItemKind::Knock => live.signal(to, item),
            _ => live.tell(to, &ServerMessage::Item { item }),
        }
    }
    if ids.is_empty() {
        return Err(GONE);
    }
    Ok((StatusCode::ACCEPTED, Json(Sent { ids })).into_response())
}

/// Take back what was just sent. What was seen already is gone, and that is fine.
async fn unsend(State(app): State<Arc<App>>, who: Who, body: Bytes) -> Res<StatusCode> {
    let s: Sent = read(&body)?;
    for id in s.ids.iter().take(SEND_MAX) {
        if app.live().drop_signal(id, None, Some(&who.id)).is_some() {
            continue;
        }
        let had = store::unsend(&app.db(), &who.id, id)?;
        if let Some(to) = had {
            app.live().tell(&to, &ServerMessage::ItemGone { id: id.clone() });
        }
    }
    Ok(StatusCode::NO_CONTENT)
}
