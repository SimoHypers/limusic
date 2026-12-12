//! Spotify Canvas: the short looping video Spotify plays behind a song, shown here behind the
//! now-playing artwork.
//!
//! Spotify only hands a canvas to a signed-in account. An anonymous token (the embed page's, or the
//! web player's logged-out one) gets `canvas: null` for every track, from `pathfinder` and from the
//! older `canvaz-cache` endpoint alike (checked 2026-12). So this is opt-in: the user pastes their
//! `sp_dc` cookie, which becomes a web-player access token the way open.spotify.com makes one
//! (`/api/token` with a TOTP), and that token asks `pathfinder`'s `canvas` query for the song.
//!
//! What Spotify rotates (the TOTP secret, the client version, the persisted-query hashes) is read
//! from the web player's bundle (`spotify::web_player`) the first time a canvas is wanted, and read
//! again when Spotify refuses what was read. The bundle in use stays in use until a new one has
//! parsed, and the bundle is about 5 MB, so fetches are spaced out ([`refetch_wait`]).
//!
//! Which Spotify track the song is: `searchSuggestions` for its title and artists, scored by the
//! matcher the Spotify import uses ([`crate::import::score`]). Only a confident match counts: no
//! canvas is better than another song's.
//!
//! Errors are short codes the UI words (`bad_cookie`, `spotify_changed`); anything else is a
//! network error, passed through as text.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::Engine;
use innertube::SongItem;
use reqwest::header::{COOKIE, USER_AGENT};
use serde_json::{json, Value};
use tauri::{AppHandle, Manager};

use crate::db::{now_secs, Db};
use crate::http;
use crate::import::{score, strip_dressing, MATCHED};
use crate::spotify::{query_hash, SourceTrack, PATHFINDER};

/// The `sp_dc` cookie. A credential: never in `UI_SETTINGS`, carried only by a credentials backup.
pub const COOKIE_KEY: &str = "spotify_sp_dc";

/// Used when the bundle no longer names a query the way [`query_hash`] reads it. Old hashes keep
/// working for a while after Spotify ships new ones.
const CANVAS_HASH: &str = "575138ab27cd5c1b3e54da54d0a7cc8d85485402de26340c2145f0f6bb5e7a9f";
const SEARCH_HASH: &str = "384b40abf8539c17d0627bc004f87b92b98bead65ff7173f68895633c66b1c06";

/// After a bundle fetch that failed on the network: when to try again. Meanwhile that failure is
/// the answer, so being offline isn't reported as Spotify having changed.
const RETRY_FAILED: Duration = Duration::from_secs(60);
/// After Spotify refused the bundle in use: when it may be fetched again.
const REFRESH_AFTER: Duration = Duration::from_secs(5 * 60);
/// After a fetch that couldn't help (a page we can't read, or the same bundle back): when to try
/// again. Spotify's format changed, and a newer bundle won't be out for a while.
const REREAD_AFTER: Duration = Duration::from_secs(30 * 60);
const TIMEOUT: Duration = Duration::from_secs(20);

// --- what the web player bundle carries --------------------------------------------------------

#[derive(Debug, PartialEq)]
struct WebPlayer {
    /// `clientVersion` from the page's `appServerConfig`, what the client token is asked for.
    version: String,
    totp_ver: u32,
    /// The HMAC key, already decoded from the bundle's form (see [`decode_secret`]).
    totp_key: Vec<u8>,
    canvas_hash: String,
    search_hash: String,
}

struct WebState {
    current: Option<Arc<WebPlayer>>,
    /// The last fetch: when, and why it failed if it did.
    fetched: Option<(Instant, Option<String>)>,
    /// The last fetch brought back the bundle already in use.
    unchanged: bool,
}

/// The bundle in use. An async lock, held across a fetch, so lookups that arrive together (two
/// windows, a fast skip at launch) share one 5 MB download instead of each starting their own.
static WEB: tokio::sync::Mutex<WebState> =
    tokio::sync::Mutex::const_new(WebState { current: None, fetched: None, unchanged: false });

/// How long after the last fetch another may start.
fn refetch_wait(failed: Option<&str>, unchanged: bool) -> Duration {
    match failed {
        Some("spotify_changed") => REREAD_AFTER,
        Some(_) => RETRY_FAILED,
        None if unchanged => REREAD_AFTER,
        None => REFRESH_AFTER,
    }
}

fn read_web_player(shell: &str, js: &str) -> Option<WebPlayer> {
    let config = regex::Regex::new(r#"<script id="appServerConfig" type="text/plain">([^<]+)<"#)
        .ok()?
        .captures(shell)?
        .get(1)?
        .as_str()
        .trim()
        .to_owned();
    let config: Value =
        serde_json::from_slice(&base64::engine::general_purpose::STANDARD.decode(config).ok()?)
            .ok()?;
    let (totp_ver, totp_key) = newest_secret(js)?;
    Some(WebPlayer {
        version: config.get("clientVersion")?.as_str()?.to_owned(),
        totp_ver,
        totp_key,
        canvas_hash: query_hash(js, "canvas").unwrap_or_else(|| CANVAS_HASH.to_owned()),
        search_hash: query_hash(js, "searchSuggestions").unwrap_or_else(|| SEARCH_HASH.to_owned()),
    })
}

/// The bundle lists its TOTP secrets as `{secret:'…',version:61}` (or `"…"`, or an array of char
/// codes), newest first. The newest one, decoded.
fn newest_secret(js: &str) -> Option<(u32, Vec<u8>)> {
    let re = regex::Regex::new(
        r#"\{secret:(?:'((?:[^'\\]|\\.)*)'|"((?:[^"\\]|\\.)*)"|\[([0-9,\s]*)\]),version:(\d+)\}"#,
    )
    .ok()?;
    re.captures_iter(js)
        .filter_map(|c| {
            let codes: Vec<u32> = match (c.get(1).or(c.get(2)), c.get(3)) {
                (Some(s), _) => js_unescape(s.as_str()).chars().map(|ch| ch as u32).collect(),
                (None, Some(list)) => list
                    .as_str()
                    .split(',')
                    .map(|n| n.trim().parse().ok())
                    .collect::<Option<_>>()?,
                _ => return None,
            };
            let version = c.get(4)?.as_str().parse().ok()?;
            (!codes.is_empty()).then(|| (version, decode_secret(&codes)))
        })
        .max_by_key(|(v, _)| *v)
}

/// What the web player does with a secret before it is a key: each char code XORed with its index
/// mod 33 plus 9, the results written out in decimal and joined, and that text's bytes are the key.
fn decode_secret(codes: &[u32]) -> Vec<u8> {
    codes
        .iter()
        .enumerate()
        .map(|(i, c)| (c ^ ((i as u32 % 33) + 9)).to_string())
        .collect::<String>()
        .into_bytes()
}

/// A JavaScript string literal's escapes, the ones a minifier writes.
fn js_unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('0') => out.push('\0'),
            Some('x') => out.extend(hex_char(&mut chars, 2)),
            Some('u') => out.extend(hex_char(&mut chars, 4)),
            Some(other) => out.push(other),
            None => {}
        }
    }
    out
}

/// The char a `\xHH` or `\uHHHH` escape names, its `n` hex digits read off `chars`.
fn hex_char(chars: &mut std::str::Chars<'_>, n: usize) -> Option<char> {
    let h: String = chars.take(n).collect();
    u32::from_str_radix(&h, 16).ok().and_then(char::from_u32)
}

/// The bundle to use. `refused` is one Spotify just turned down: it is fetched again (once, however
/// many lookups saw the refusal) and stays in use until a new one has parsed. Between fetches, a
/// lookup that needs a fetch gets the last one's failure.
async fn web_player(refused: Option<&Arc<WebPlayer>>) -> Result<Arc<WebPlayer>, String> {
    let mut st = WEB.lock().await;
    if let Some(cur) = &st.current {
        if !refused.is_some_and(|r| Arc::ptr_eq(r, cur)) {
            return Ok(cur.clone());
        }
    }
    if let Some((at, failed)) = &st.fetched {
        if at.elapsed() < refetch_wait(failed.as_deref(), st.unchanged) {
            return Err(failed.clone().unwrap_or_else(|| "spotify_changed".into()));
        }
    }
    let read = crate::spotify::web_player().await.and_then(|(shell, js)| {
        read_web_player(&shell, &js).ok_or_else(|| "spotify_changed".to_owned())
    });
    let w = match read {
        Ok(w) => w,
        Err(e) => {
            st.fetched = Some((Instant::now(), Some(e.clone())));
            return Err(e);
        }
    };
    st.fetched = Some((Instant::now(), None));
    st.unchanged = st.current.as_deref() == Some(&w);
    if st.unchanged {
        // Spotify still serves the bundle it refused: nothing to retry with.
        return Err("spotify_changed".into());
    }
    let w = Arc::new(w);
    tracing::info!(totp_ver = w.totp_ver, version = %w.version, "canvas: read the web player");
    st.current = Some(w.clone());
    Ok(w)
}

/// RFC 6238 with the web player's parameters: HMAC-SHA1, 30 s steps, 6 digits.
fn totp(key: &[u8], unix_secs: u64) -> String {
    let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, key);
    let tag = ring::hmac::sign(&key, &(unix_secs / 30).to_be_bytes());
    let h = tag.as_ref();
    let at = (h[h.len() - 1] & 0x0f) as usize;
    let n = u32::from_be_bytes([h[at], h[at + 1], h[at + 2], h[at + 3]]) & 0x7fff_ffff;
    format!("{:06}", n % 1_000_000)
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

// --- the signed-in session ---------------------------------------------------------------------

#[derive(Clone)]
struct Session {
    cookie: String,
    web: Arc<WebPlayer>,
    access: String,
    /// The anonymous `client-token` the web player sends with every `pathfinder` call. Only a
    /// request with one has been seen to work, so it is sent when it can be had.
    client: Option<String>,
    /// Unix ms, a minute before the access token's own end.
    until: u64,
}

/// The signed-in session. An async lock held across the token request, like [`WEB`]: lookups that
/// arrive together share one.
static SESSION: tokio::sync::Mutex<Option<Session>> = tokio::sync::Mutex::const_new(None);

/// A cookie as pasted: the bare value, maybe quoted, or `sp_dc=…`, or a whole `Cookie` header
/// with `sp_dc` among the others. `None` for anything that can't be one (and that would otherwise
/// go into a request header).
fn clean_cookie(raw: &str) -> Option<String> {
    let raw = raw.trim();
    let raw = raw.strip_prefix("Cookie:").unwrap_or(raw);
    let v = if raw.contains('=') {
        raw.split(';').map(str::trim).find_map(|part| part.strip_prefix("sp_dc="))?
    } else {
        raw
    };
    let v = v.trim().trim_matches('"').trim();
    let ok = !v.is_empty()
        && v.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '%' | '.'));
    ok.then(|| v.to_owned())
}

/// A session for `cookie`, on the bundle in use (a new bundle means a new token). `refused` as in
/// [`web_player`].
async fn session(cookie: &str, refused: Option<Arc<WebPlayer>>) -> Result<Session, String> {
    let web = web_player(refused.as_ref()).await?;
    let mut cached = SESSION.lock().await;
    if let Some(s) = cached.as_ref() {
        if s.cookie == cookie && now_ms() < s.until && Arc::ptr_eq(&s.web, &web) {
            return Ok(s.clone());
        }
    }
    let code = totp(&web.totp_key, now_ms() / 1000);
    let ver = web.totp_ver.to_string();
    let resp = http::client()
        .get("https://open.spotify.com/api/token")
        .query(&[
            ("reason", "init"),
            ("productType", "web-player"),
            ("totp", code.as_str()),
            ("totpServer", code.as_str()),
            ("totpVer", ver.as_str()),
        ])
        .header(USER_AGENT, http::WEB_UA)
        .header(COOKIE, format!("sp_dc={cookie}"))
        .header("Referer", "https://open.spotify.com/")
        .header("Origin", "https://open.spotify.com")
        .timeout(TIMEOUT)
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let status = resp.status();
    if matches!(status.as_u16(), 401 | 403) {
        return Err("bad_cookie".into());
    }
    if status.is_server_error() {
        return Err(format!("Spotify answered {status}"));
    }
    // Anything else that isn't a token is the TOTP refused: a secret the bundle has since rotated.
    let v: Value = resp.json().await.map_err(|_| "spotify_changed")?;
    let access = v.get("accessToken").and_then(Value::as_str).ok_or("spotify_changed")?;
    // An expired or mistyped cookie isn't an error to Spotify: it hands back a logged-out token,
    // which gets no canvas.
    if v.get("isAnonymous").and_then(Value::as_bool) != Some(false) {
        return Err("bad_cookie".into());
    }
    let until = v
        .get("accessTokenExpirationTimestampMs")
        .and_then(Value::as_u64)
        .unwrap_or(now_ms() + 30 * 60_000)
        .saturating_sub(60_000);
    let client_id = v.get("clientId").and_then(Value::as_str).unwrap_or_default();
    let client = client_token(&web.version, client_id).await;
    let s = Session { cookie: cookie.to_owned(), web, access: access.to_owned(), client, until };
    *cached = Some(s.clone());
    Ok(s)
}

async fn client_token(version: &str, client_id: &str) -> Option<String> {
    let device: String = (0..16).map(|_| format!("{:02x}", rand::random::<u8>())).collect();
    let body = json!({ "client_data": {
        "client_version": version,
        "client_id": client_id,
        "js_sdk_data": {
            "device_brand": "unknown", "device_model": "unknown", "os": "windows",
            "os_version": "NT 10.0", "device_id": device, "device_type": "computer",
        },
    }});
    let resp = http::client()
        .post("https://clienttoken.spotify.com/v1/clienttoken")
        .header(USER_AGENT, http::WEB_UA)
        .header("Accept", "application/json")
        .json(&body)
        .timeout(TIMEOUT)
        .send()
        .await
        .ok()?;
    let v: Value = resp.json().await.ok()?;
    Some(v.pointer("/granted_token/token")?.as_str()?.to_owned())
}

async fn pathfinder(s: &Session, op: &str, hash: &str, variables: Value) -> Result<Value, String> {
    let body = json!({
        "operationName": op,
        "variables": variables,
        "extensions": { "persistedQuery": { "version": 1, "sha256Hash": hash } },
    });
    let mut req = http::client()
        .post(PATHFINDER)
        .bearer_auth(&s.access)
        .header(USER_AGENT, http::WEB_UA)
        .header("app-platform", "WebPlayer")
        .header("spotify-app-version", &s.web.version)
        .header("Origin", "https://open.spotify.com")
        .header("Referer", "https://open.spotify.com/")
        .json(&body)
        .timeout(TIMEOUT);
    if let Some(c) = &s.client {
        req = req.header("client-token", c);
    }
    let resp = req.send().await.map_err(|e| e.to_string())?;
    let status = resp.status();
    if status == reqwest::StatusCode::UNAUTHORIZED {
        // Signed out from elsewhere before the token's own end. A fresh session will say whether
        // the cookie still works.
        *SESSION.lock().await = None;
        return Err("expired".into());
    }
    if !status.is_success() {
        return Err(format!("Spotify answered {status}"));
    }
    let v: Value = resp.json().await.map_err(|_| "spotify_changed")?;
    // A hash Spotify no longer knows comes back as `errors` and no `data`.
    if v.get("data").map_or(true, Value::is_null) {
        return Err("spotify_changed".into());
    }
    Ok(v)
}

// --- the song -> its canvas --------------------------------------------------------------------

/// A `searchSuggestions` track row, in the import's terms.
fn suggestion(d: &Value) -> Option<SourceTrack> {
    (d.get("__typename")?.as_str()? == "Track").then_some(())?;
    Some(SourceTrack {
        id: Some(d.get("id")?.as_str()?.to_owned()),
        title: d.get("name")?.as_str()?.to_owned(),
        artists: d
            .pointer("/artists/items")?
            .as_array()?
            .iter()
            .filter_map(|a| a.pointer("/profile/name")?.as_str().map(str::to_owned))
            .collect(),
        album: d.pointer("/albumOfTrack/name").and_then(Value::as_str).map(str::to_owned),
        duration_ms: d.pointer("/duration/totalMilliseconds").and_then(Value::as_u64),
        explicit: d
            .pointer("/contentRating/label")
            .and_then(Value::as_str)
            .map(|l| l == "EXPLICIT"),
    })
}

/// The Spotify track `song` is, when one of the suggestions is it beyond doubt.
fn best_match(results: &Value, song: &SongItem) -> Option<String> {
    results
        .pointer("/data/searchV2/topResultsV2/itemsV2")?
        .as_array()?
        .iter()
        .filter_map(|i| suggestion(i.pointer("/item/data")?))
        .map(|t| (score(&t, song), t))
        .filter(|(s, _)| *s >= MATCHED)
        .max_by(|a, b| a.0.total_cmp(&b.0))
        .and_then(|(_, t)| t.id)
}

async fn lookup(
    cookie: &str,
    song: &SongItem,
    refused: Option<Arc<WebPlayer>>,
) -> Result<Option<String>, String> {
    let s = session(cookie, refused).await?;
    let query = format!("{} {}", strip_dressing(&song.title).0, song.artists);
    let results = pathfinder(
        &s,
        "searchSuggestions",
        &s.web.search_hash,
        json!({
            "query": query, "limit": 10, "numberOfTopResults": 10, "offset": 0,
            "includeAuthors": false, "includeEpisodeContentRatingsV2": false,
            "includeArtistHasConcertsField": false, "includeAudiobooks": false,
            "includePreReleases": false,
        }),
    )
    .await?;
    let Some(id) = best_match(&results, song) else {
        return Ok(None);
    };
    let v = pathfinder(
        &s,
        "canvas",
        &s.web.canvas_hash,
        json!({ "trackUri": format!("spotify:track:{id}") }),
    )
    .await?;
    Ok(v.pointer("/data/trackUnion/canvas/url").and_then(Value::as_str).map(str::to_owned))
}

/// Run `f`, and once more when Spotify refused what was read from its bundle (with that bundle
/// marked refused, so it is fetched again) or the session ended. `f` is given the refused bundle.
async fn with_retry<T, F, Fut>(f: F) -> Result<T, String>
where
    F: Fn(Option<Arc<WebPlayer>>) -> Fut,
    Fut: std::future::Future<Output = Result<T, String>>,
{
    let before = WEB.lock().await.current.clone();
    match f(None).await {
        Err(e) if e == "spotify_changed" => f(before).await,
        Err(e) if e == "expired" => f(None).await,
        r => r,
    }
}

// --- the cache -----------------------------------------------------------------------------------
//
// Two tiers, so a canvas seen once is there at once the next time, across launches: the answer per
// song in `canvas_cache` (SQLite), and the video in `canvas-cache/` beside the database, played from
// disk through the asset protocol. The first play streams from Spotify's CDN while the file
// downloads. "Clear caches" empties both.

/// How long "this song has no canvas" holds before Spotify is asked again: an artist can add one.
const MISS_TTL: i64 = 7 * 86_400;
/// The videos' disk budget. A canvas is 1-5 MB; the least recently played go first.
const VIDEO_BUDGET: u64 = 300 * 1024 * 1024;

static VIDEO_DIR: OnceLock<Option<PathBuf>> = OnceLock::new();
/// Downloads in flight, by file name, so a song replayed mid-download doesn't start a second one.
static DOWNLOADING: Mutex<Option<HashSet<String>>> = Mutex::new(None);

/// `canvas-cache/` in the app's data dir, made and opened to the asset protocol on first use.
fn video_dir(app: &AppHandle) -> Option<&'static Path> {
    VIDEO_DIR
        .get_or_init(|| {
            let dir = app.path().app_data_dir().ok()?.join("canvas-cache");
            std::fs::create_dir_all(&dir).ok()?;
            app.asset_protocol_scope().allow_directory(&dir, false).ok()?;
            Some(dir)
        })
        .as_deref()
}

/// The CDN's own file name (`<hex>.cnvs.mp4`), when it's one that is safe to write as given.
fn file_name(url: &str) -> Option<&str> {
    let url = url.strip_prefix("https://canvaz.scdn.co/")?;
    let name = url.rsplit('/').next()?;
    let ok = name.ends_with(".mp4")
        && !name.starts_with('.')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'));
    ok.then_some(name)
}

/// What the page plays: the file when it's on disk, else the URL, with a download started so the
/// next play is local.
fn playable(app: &AppHandle, url: &str) -> String {
    let (Some(dir), Some(name)) = (video_dir(app), file_name(url)) else {
        return url.to_owned();
    };
    let path = dir.join(name);
    if path.is_file() {
        // Played again: the last file eviction reaches.
        if let Ok(f) = std::fs::File::options().write(true).open(&path) {
            let _ = f.set_modified(SystemTime::now());
        }
        return path.to_string_lossy().into_owned();
    }
    let fresh =
        DOWNLOADING.lock().unwrap().get_or_insert_with(HashSet::new).insert(name.to_owned());
    if fresh {
        let (url, name) = (url.to_owned(), name.to_owned());
        tauri::async_runtime::spawn(async move {
            if let Err(e) = download(&url, dir, &name).await {
                tracing::warn!(error = %e, "canvas: download failed");
            }
            if let Some(set) = DOWNLOADING.lock().unwrap().as_mut() {
                set.remove(&name);
            }
        });
    }
    url.to_owned()
}

async fn download(url: &str, dir: &Path, name: &str) -> Result<(), String> {
    let resp = http::client()
        .get(url)
        .header(USER_AGENT, http::WEB_UA)
        .timeout(Duration::from_secs(60))
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|e| e.to_string())?;
    let bytes = resp.bytes().await.map_err(|e| e.to_string())?;
    // Written aside and renamed, so a half-written file is never taken for the video, and removed
    // again if either step fails.
    let part = dir.join(format!("{name}.part"));
    let written =
        std::fs::write(&part, &bytes).and_then(|()| std::fs::rename(&part, dir.join(name)));
    if let Err(e) = written {
        let _ = std::fs::remove_file(&part);
        return Err(e.to_string());
    }
    prune(dir, VIDEO_BUDGET);
    Ok(())
}

/// Delete the least recently played videos until the folder fits `budget`. A download in progress
/// (`*.part`) is left alone, except by a clear (`budget` 0), which also takes a stray one.
fn prune(dir: &Path, budget: u64) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut files: Vec<(SystemTime, u64, PathBuf)> = entries
        .flatten()
        .filter(|e| budget == 0 || e.path().extension().map_or(true, |x| x != "part"))
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            m.is_file().then(|| (m.modified().unwrap_or(UNIX_EPOCH), m.len(), e.path()))
        })
        .collect();
    let mut total: u64 = files.iter().map(|(_, len, _)| len).sum();
    files.sort_by_key(|(at, _, _)| *at);
    for (_, len, path) in files {
        if total <= budget {
            break;
        }
        if std::fs::remove_file(&path).is_ok() {
            total -= len;
        }
    }
}

/// "Clear caches": the answers and the videos.
pub fn clear(app: &AppHandle, db: &Db) -> Result<(), String> {
    db.clear_canvas_cache().map_err(|e| e.to_string())?;
    if let Some(dir) = video_dir(app) {
        prune(dir, 0);
    }
    Ok(())
}

/// The canvas for `song`, when the user connected Spotify and the song has one: a file path or a
/// URL for the page's `<video>`.
pub async fn find(app: &AppHandle, db: &Db, song: &SongItem) -> Result<Option<String>, String> {
    let Some(cookie) = db.get_setting(COOKIE_KEY).filter(|c| !c.is_empty()) else {
        return Ok(None);
    };
    let now = now_secs();
    let url = match db.get_canvas(&song.video_id, now, MISS_TTL) {
        Some(hit) => hit,
        None => {
            let url = with_retry(|refused| lookup(&cookie, song, refused)).await?;
            db.put_canvas(&song.video_id, url.as_deref(), now);
            url
        }
    };
    Ok(url.map(|u| playable(app, &u)))
}

pub fn connected(db: &Db) -> bool {
    db.get_setting(COOKIE_KEY).is_some_and(|c| !c.is_empty())
}

/// Check the cookie signs in, and keep it. Fails, keeping nothing, when it can't be saved.
pub async fn connect(db: &Db, raw: &str) -> Result<(), String> {
    let cookie = clean_cookie(raw).ok_or("bad_cookie")?;
    *SESSION.lock().await = None;
    with_retry(|refused| session(&cookie, refused)).await?;
    db.try_set_setting(COOKIE_KEY, &cookie).map_err(|e| e.to_string())
}

/// Forget the cookie. Only reports done once its row is gone: a failed delete would otherwise
/// come back connected on the next launch.
pub async fn disconnect(db: &Db) -> Result<(), String> {
    db.try_delete_setting(COOKIE_KEY).map_err(|e| e.to_string())?;
    *SESSION.lock().await = None;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn totp_matches_rfc6238() {
        // RFC 6238 appendix B, SHA1, last six digits.
        let key = b"12345678901234567890";
        assert_eq!(totp(key, 59), "287082");
        assert_eq!(totp(key, 1_111_111_109), "081804");
        assert_eq!(totp(key, 2_000_000_000), "279037");
    }

    #[test]
    fn reads_the_newest_secret() {
        let js = r#"let eB=[{secret:',7/*F("rLJ2',version:61},{secret:'OmE{ZA.J^":0FG\\Uz',version:60},{secret:[99,111],version:12}].map(e=>e)"#;
        let (ver, key) = newest_secret(js).unwrap();
        assert_eq!(ver, 61);
        let codes: Vec<u32> = ",7/*F(\"rLJ2".chars().map(|c| c as u32).collect();
        assert_eq!(key, decode_secret(&codes));
        // The escape is undone before decoding: `\\U` is one backslash.
        let js = r#"{secret:'a\\b',version:3}"#;
        assert_eq!(newest_secret(js).unwrap().1, decode_secret(&[97, 92, 98]));
    }

    #[test]
    fn spaces_bundle_fetches_by_what_went_wrong() {
        // Offline: soon, so the canvas comes back with the network.
        assert_eq!(refetch_wait(Some("error sending request"), false), RETRY_FAILED);
        // Spotify refused the bundle in use: a fresh one may fix it.
        assert_eq!(refetch_wait(None, false), REFRESH_AFTER);
        // A page we can't read, or the same bundle back: not soon.
        assert_eq!(refetch_wait(Some("spotify_changed"), false), REREAD_AFTER);
        assert_eq!(refetch_wait(None, true), REREAD_AFTER);
    }

    #[test]
    fn prune_leaves_a_download_in_progress() {
        let dir = std::env::temp_dir().join(format!("limusic-canvas-part-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::File::create(dir.join("a.mp4")).unwrap().set_len(10).unwrap();
        std::fs::File::create(dir.join("b.mp4.part")).unwrap().set_len(10).unwrap();
        prune(&dir, 1);
        assert!(!dir.join("a.mp4").exists());
        assert!(dir.join("b.mp4.part").exists());
        prune(&dir, 0);
        assert!(!dir.join("b.mp4.part").exists());
        std::fs::remove_dir(&dir).unwrap();
    }

    #[test]
    fn names_only_canvas_files() {
        let u = "https://canvaz.scdn.co/upload/licensor/3ZBq/video/433daede.cnvs.mp4";
        assert_eq!(file_name(u), Some("433daede.cnvs.mp4"));
        assert_eq!(file_name("https://evil.example/x.cnvs.mp4"), None);
        assert_eq!(file_name("https://canvaz.scdn.co/a/..\\x.mp4"), None);
        assert_eq!(file_name("https://canvaz.scdn.co/a/b.mp4?x=1"), None);
    }

    #[test]
    fn prunes_the_least_recently_played() {
        let dir = std::env::temp_dir().join(format!("limusic-canvas-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for (i, name) in ["old.mp4", "mid.mp4", "new.mp4"].iter().enumerate() {
            let f = std::fs::File::create(dir.join(name)).unwrap();
            f.set_len(10).unwrap();
            f.set_modified(UNIX_EPOCH + Duration::from_secs(1_000 + i as u64)).unwrap();
        }
        prune(&dir, 20);
        assert!(!dir.join("old.mp4").exists());
        assert!(dir.join("mid.mp4").exists() && dir.join("new.mp4").exists());
        prune(&dir, 0);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        std::fs::remove_dir(&dir).unwrap();
    }

    #[test]
    fn decodes_like_the_web_player() {
        // 99 ^ 9 = 106, 111 ^ 10 = 101
        assert_eq!(decode_secret(&[99, 111]), b"106101".to_vec());
    }

    #[test]
    fn cleans_a_pasted_cookie() {
        assert_eq!(clean_cookie(" sp_dc=AQB-x_y1; ").as_deref(), Some("AQB-x_y1"));
        assert_eq!(clean_cookie("\"AQB\"").as_deref(), Some("AQB"));
        // A whole Cookie header, sp_dc among the others.
        assert_eq!(clean_cookie("sp_t=abc; sp_dc=AQB_x; sp_key=1").as_deref(), Some("AQB_x"));
        assert_eq!(clean_cookie("Cookie: sp_t=abc; sp_dc=AQB").as_deref(), Some("AQB"));
        assert_eq!(clean_cookie("sp_t=abc; other=1"), None);
        assert_eq!(clean_cookie("AQB\r\nX-Evil: 1"), None);
        assert_eq!(clean_cookie("  "), None);
    }

    fn song(title: &str, artists: &str, duration: &str) -> SongItem {
        SongItem {
            video_id: "v".into(),
            title: title.into(),
            artists: artists.into(),
            duration: Some(duration.into()),
            ..Default::default()
        }
    }

    fn results(tracks: Value) -> Value {
        let items: Vec<Value> =
            tracks.as_array().unwrap().iter().map(|t| json!({ "item": { "data": t } })).collect();
        json!({ "data": { "searchV2": { "topResultsV2": { "itemsV2": items } } } })
    }

    fn track(id: &str, name: &str, artist: &str, ms: u64) -> Value {
        json!({
            "__typename": "Track", "id": id, "name": name,
            "artists": { "items": [{ "profile": { "name": artist } }] },
            "duration": { "totalMilliseconds": ms },
            "contentRating": { "label": "NONE" },
        })
    }

    #[test]
    fn matches_only_the_same_song() {
        let r = results(json!([
            { "__typename": "SearchAutoCompleteEntity", "text": "fortnight" },
            track("live", "Fortnight (Live)", "Taylor Swift", 229_000),
            track("cover", "Fortnight", "Someone Else", 229_000),
            track("right", "Fortnight (feat. Post Malone)", "Taylor Swift", 228_965),
        ]));
        let s = song("Fortnight (feat. Post Malone)", "Taylor Swift & Post Malone", "3:49");
        assert_eq!(best_match(&r, &s).as_deref(), Some("right"));
        let s = song("Something Else Entirely", "Nobody", "2:00");
        assert_eq!(best_match(&r, &s), None);
    }

    /// Against Spotify. With `SP_DC` set, the whole path for a track known to have a canvas: its
    /// metadata off the embed page stands in for the YouTube song, and the test needs the canvas
    /// URL back. Without it, only that the bundle reads and its TOTP is accepted (a logged-out
    /// token gets no canvas, so there is nothing further to check).
    /// `SP_DC=… cargo test -p limusic-app --lib canvas::tests::live -- --ignored --nocapture`
    #[tokio::test]
    #[ignore]
    async fn live() {
        let web = web_player(None).await.expect("web player");
        println!("version {} totp v{}", web.version, web.totp_ver);
        let Ok(cookie) = std::env::var("SP_DC") else {
            let code = totp(&web.totp_key, now_ms() / 1000);
            let ver = web.totp_ver.to_string();
            let resp = http::client()
                .get("https://open.spotify.com/api/token")
                .query(&[
                    ("reason", "init"),
                    ("productType", "web-player"),
                    ("totp", code.as_str()),
                    ("totpServer", code.as_str()),
                    ("totpVer", ver.as_str()),
                ])
                .header(USER_AGENT, http::WEB_UA)
                .send()
                .await
                .unwrap();
            let v: Value = resp.json().await.unwrap();
            assert!(v.get("accessToken").is_some(), "TOTP refused: {v}");
            println!("token only: no SP_DC, so no canvas to ask for");
            return;
        };
        let cookie = clean_cookie(&cookie).expect("cookie");
        // A track with a canvas (checked 2026-12-12).
        let t = crate::spotify::read_track("5mjYQaktjmjcMKcUIcqz4s").await.expect("track");
        let secs = t.duration_ms.unwrap_or(0) / 1000;
        let s = SongItem {
            video_id: "live".into(),
            title: t.title.clone(),
            artists: t.artists.join(", "),
            duration: Some(format!("{}:{:02}", secs / 60, secs % 60)),
            ..Default::default()
        };
        let url = with_retry(|refused| lookup(&cookie, &s, refused)).await;
        println!("{} - {}: {url:?}", t.title, s.artists);
        let url = url.expect("lookup").expect("a canvas for a track that has one");
        assert!(url.starts_with("https://canvaz.scdn.co/"), "{url}");
    }
}
