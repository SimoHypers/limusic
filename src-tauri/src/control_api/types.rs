//! Shared request state and response shapes for the local control API.

use std::sync::Arc;
use std::time::Duration;

use axum::{
    extract::{FromRequest, Request as AxumRequest},
    http::{
        header::{CONTENT_TYPE, RETRY_AFTER},
        HeaderValue, StatusCode,
    },
    response::{IntoResponse, Response},
    Json,
};
use innertube::SongItem;
use listen_protocol::{RemoteAction, SharedControlFlags};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::{broadcast, Mutex, RwLock};

use super::ws::WsConnections;
use crate::integrations::hub::HubEvent;
use crate::integrations::parse::ParsedInput;
use crate::state::QueueNeighbors;

/// Hard ceiling for a detached `POST /playback/next` skip. The HTTP response still arrives at 15 s,
/// but the task may not hold the mutation lock beyond this point even if resolution or lookahead
/// never returns. The app's own skip leaves one second for its compensating restore.
pub(crate) const CONTROL_API_SKIP_HARD_TIMEOUT: Duration = Duration::from_secs(45);

/// Per-request ceiling for the control API's own song resolution. The shared InnerTube client keeps
/// its 30 s connect / 60 s total defaults for the UI; only request/add/play-next are wrapped.
pub(crate) const CONTROL_API_RESOLVE_TIMEOUT: Duration = Duration::from_secs(12);

/// The existing queue row that made a request a duplicate. `matched_by` is `video_id` only for a
/// direct `video_id`-to-`video_id` hit; any hit involving a counterpart id on either side is
/// `counterpart`. The row is identified by both its id and its twin so a client can see that an
/// audio request collided with a music video's counterpart (or vice versa).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DuplicateMatch {
    pub position: usize,
    pub video_id: String,
    pub counterpart: Option<String>,
    pub matched_by: String,
}

/// What a queue request should do with the current queue snapshot.
#[derive(Debug, Clone, PartialEq)]
pub enum RequestDecision {
    /// No match blocks the request; insert a fresh row.
    Insert,
    /// An unowned row ahead of the protection window can be moved and tagged instead of adding a
    /// second copy. The index refers to the snapshot passed to [`classify_request`].
    Claim { index: usize },
    /// A row inside the protection window matched; reject with the same payload as before.
    Reject(DuplicateMatch),
}

/// Decide how a queue request relates to the current queue. Only rows within `window` of `current`
/// protect a song from being requested again, in both directions and including the playing row.
/// Beyond that window an unowned upcoming row can be claimed; any other match is ignored.
pub fn classify_request<'a>(
    item: &SongItem,
    queue: impl IntoIterator<Item = &'a SongItem>,
    current: usize,
    window: usize,
) -> RequestDecision {
    let requested = [
        ("video_id", Some(item.video_id.as_str())),
        ("counterpart", item.counterpart.as_deref().filter(|id| !id.is_empty())),
    ];
    let queue: Vec<&SongItem> = queue.into_iter().collect();
    if queue.is_empty() {
        return RequestDecision::Insert;
    }
    let current = current.min(queue.len() - 1);
    let mut candidates: Vec<(usize, DuplicateMatch)> = Vec::new();
    for (requested_field, wanted) in requested {
        let Some(wanted) = wanted else { continue };
        for (position, row) in queue.iter().copied().enumerate() {
            let row_counterpart = row.counterpart.as_deref().filter(|id| !id.is_empty());
            if row.video_id != wanted && row_counterpart != Some(wanted) {
                continue;
            }
            // One row can answer to both ids; count it once, in the old field-then-position order.
            if candidates.iter().any(|(index, _)| *index == position) {
                continue;
            }
            let via_counterpart =
                requested_field == "counterpart" || row_counterpart == Some(wanted);
            candidates.push((
                position,
                DuplicateMatch {
                    position,
                    video_id: row.video_id.clone(),
                    counterpart: row_counterpart.map(str::to_owned),
                    matched_by: if via_counterpart { "counterpart" } else { "video_id" }.to_owned(),
                },
            ));
        }
    }

    if let Some((_, matched)) =
        candidates.iter().find(|(index, _)| index.abs_diff(current) <= window)
    {
        return RequestDecision::Reject(matched.clone());
    }
    if let Some((index, _)) = candidates.iter().find(|(index, _)| {
        *index > current.saturating_add(window)
            && queue[*index].queued_by.as_deref().unwrap_or("").trim().is_empty()
    }) {
        return RequestDecision::Claim { index: *index };
    }
    RequestDecision::Insert
}

/// The standard error envelope. `error` is a stable machine code; `message` is human-readable.
#[derive(Debug, Serialize)]
pub struct ErrorBody {
    pub error: &'static str,
    pub message: String,
    /// Present on `next_timeout`: the track that was current when the wait expired.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current: Option<Value>,
    /// Existing queue index on a `duplicate` rejection.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub position: Option<usize>,
    /// The row that matched, on a `duplicate` rejection.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub matched: Option<DuplicateMatch>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_sec: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_duration_sec: Option<u64>,
    /// Seconds a client should wait before retrying a `busy` rejection. Header only; the JSON
    /// envelope stays exactly `error`/`message` plus documented extras.
    #[serde(skip)]
    pub retry_after: Option<u64>,
    #[serde(skip)]
    status: StatusCode,
}

impl ErrorBody {
    pub fn new(status: StatusCode, error: &'static str, message: impl Into<String>) -> Self {
        Self {
            error,
            message: message.into(),
            current: None,
            position: None,
            matched: None,
            duration_sec: None,
            max_duration_sec: None,
            retry_after: None,
            status,
        }
    }

    /// The shared mutation lock stayed busy for the full 10 s wait. `Retry-After` is set by
    /// [`IntoResponse`] so callers can back off without parsing the envelope.
    pub fn busy() -> Self {
        let mut error = Self::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "busy",
            "another control request is still mutating the player; retry after 10 seconds",
        );
        error.retry_after = Some(10);
        error
    }

    /// The eight-socket cap was reached. The WebSocket upgrade is refused with this JSON envelope
    /// instead of accepting a connection that could not be served fairly.
    pub fn too_many_clients() -> Self {
        Self::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "too_many_clients",
            "the control API already has eight WebSocket clients",
        )
    }

    pub fn unauthorized() -> Self {
        Self::new(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "a valid Authorization: Bearer <token> header is required",
        )
    }

    /// Same stable code, but with the room's actual blocker when the client can be told. A guest on
    /// a base relay, for example, needs to hear that the relay is unsupported rather than just
    /// "the host controls playback".
    pub fn listen_together_guest_with(reason: Option<String>) -> Self {
        let message = match reason {
            Some(reason) => format!("the Listen Together host controls playback: {reason}"),
            None => "the Listen Together host controls playback".to_string(),
        };
        Self::new(StatusCode::CONFLICT, "listen_together_guest", message)
    }

    pub fn remote_linked() -> Self {
        Self::new(StatusCode::CONFLICT, "remote_linked", "another linked device is the player")
    }

    /// The host accepted a forwarded shared-control request but did not answer within the 15 s
    /// correlation window, or the room changed while it was in flight. The action may still have
    /// been applied; clients should re-read `/status` before retrying.
    pub fn shared_control_failed(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_GATEWAY, "shared_control_failed", message)
    }

    /// The 15 s wait ended before the queue fact changed. The skip may still finish (or be rolled
    /// back at the 45 s hard ceiling), so this does not by itself prove failure. Clients should
    /// allow at least 20 s before assuming the request was lost.
    pub fn next_timeout(current: Option<Value>) -> Self {
        let mut error = Self::new(
            StatusCode::GATEWAY_TIMEOUT,
            "next_timeout",
            "the next track did not become current; the skip may still have completed; allow at least 20 s before retrying",
        );
        error.current = current;
        error
    }

    pub fn queue_changed() -> Self {
        Self::new(
            StatusCode::CONFLICT,
            "queue_changed",
            "the queue row changed before the request was applied",
        )
    }

    pub fn duplicate(matched: DuplicateMatch) -> Self {
        let mut error = Self::new(
            StatusCode::CONFLICT,
            "duplicate",
            "that song is already in the queue (counterparts count as the same song)",
        );
        error.position = Some(matched.position);
        error.matched = Some(matched);
        error
    }

    pub fn not_found() -> Self {
        Self::new(StatusCode::NOT_FOUND, "not_found", "no matching song was found")
    }

    pub fn resolve_failed(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_GATEWAY, "resolve_failed", message)
    }

    pub fn resolve_timeout() -> Self {
        Self::new(
            StatusCode::GATEWAY_TIMEOUT,
            "resolve_timeout",
            "song resolution did not finish within 12 s",
        )
    }

    pub fn duration_unknown() -> Self {
        Self::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "duration_unknown",
            "the track has no known duration; set allow_unknown_duration to accept it",
        )
    }

    pub fn too_long(duration_sec: u64, max_duration_sec: u64) -> Self {
        let mut error = Self::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "too_long",
            "the track is longer than max_duration_sec",
        );
        error.duration_sec = Some(duration_sec);
        error.max_duration_sec = Some(max_duration_sec);
        error
    }

    pub fn explicit_content() -> Self {
        Self::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "explicit_content",
            "the resolved track is explicit and reject_explicit is set",
        )
    }

    pub fn playback_error(message: impl Into<String>) -> Self {
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, "playback_error", message)
    }

    pub fn invalid_input(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, "invalid_input", message)
    }

    pub fn unsupported_media_type() -> Self {
        Self::new(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "unsupported_media_type",
            "request bodies must use application/json",
        )
    }

    pub fn route_not_found() -> Self {
        Self::new(StatusCode::NOT_FOUND, "not_found", "no such API route")
    }

    pub fn method_not_allowed() -> Self {
        Self::new(StatusCode::METHOD_NOT_ALLOWED, "method_not_allowed", "method not allowed")
    }
}

impl IntoResponse for ErrorBody {
    fn into_response(self) -> Response {
        let retry_after = self.retry_after;
        let mut response = (self.status, Json(self)).into_response();
        if let Some(secs) = retry_after {
            if let Ok(value) = HeaderValue::from_str(&secs.to_string()) {
                response.headers_mut().insert(RETRY_AFTER, value);
            }
        }
        response
    }
}

/// JSON body extractor that puts every failure in the API's error envelope. `serde_path_to_error`
/// names the offending field, so a missing or mistyped field gets a useful 400 `invalid_input`
/// instead of axum's plain-text 422. A non-JSON `Content-Type` gets 415.
#[derive(Debug, Clone, Copy)]
pub struct ApiJson<T>(pub T);

impl<S, T> FromRequest<S> for ApiJson<T>
where
    S: Send + Sync,
    T: DeserializeOwned,
{
    type Rejection = ErrorBody;

    fn from_request(
        req: AxumRequest,
        _state: &S,
    ) -> impl std::future::Future<Output = Result<Self, Self::Rejection>> + Send {
        async move {
            let is_json =
                req.headers().get(CONTENT_TYPE).and_then(|value| value.to_str().ok()).is_some_and(
                    |value| value.to_ascii_lowercase().starts_with("application/json"),
                );
            if !is_json {
                return Err(ErrorBody::unsupported_media_type());
            }
            let bytes = axum::body::to_bytes(req.into_body(), 1024 * 1024)
                .await
                .map_err(|_| ErrorBody::invalid_input("could not read the JSON body"))?;
            let value = serde_path_to_error::deserialize::<_, T>(
                &mut serde_json::Deserializer::from_slice(&bytes),
            )
            .map_err(|error| {
                let path = error.path().to_string();
                let field = path.trim_start_matches('.').split('.').next().unwrap_or("body");
                ErrorBody::invalid_input(format!(
                    "invalid field '{}': {}",
                    if field.is_empty() { "body" } else { field },
                    error.inner()
                ))
            })?;
            Ok(Self(value))
        }
    }
}

/// Query extractor that keeps malformed query strings in the error envelope too.
#[derive(Debug, Clone, Copy)]
pub struct ApiQuery<T>(pub T);

impl<S, T> FromRequest<S> for ApiQuery<T>
where
    S: Send + Sync,
    T: DeserializeOwned,
{
    type Rejection = ErrorBody;

    fn from_request(
        req: AxumRequest,
        _state: &S,
    ) -> impl std::future::Future<Output = Result<Self, Self::Rejection>> + Send {
        async move {
            let query = req.uri().query().unwrap_or("");
            let value = serde_urlencoded::from_str(query)
                .map_err(|_| ErrorBody::invalid_input("invalid query string"))?;
            Ok(Self(value))
        }
    }
}

/// Parse a `SongItem.duration` string (`m:ss` / `h:m:ss`) into whole seconds. `None` means the
/// metadata gave no usable length, which is the `duration_unknown` case.
pub fn duration_secs(text: Option<&str>) -> Option<u64> {
    let text = text?.trim();
    if text.is_empty() {
        return None;
    }
    let mut total = 0u64;
    let mut parts = 0;
    for part in text.split(':') {
        parts += 1;
        if parts > 3 {
            return None;
        }
        total = total.checked_mul(60)?.checked_add(part.parse::<u64>().ok()?)?;
    }
    Some(total)
}

/// Per-artist names that link to an artist page. Separator runs (`", "`, `" & "`) have no id and
/// are skipped; when the row carries no linked runs the display string is the only safe array.
pub fn artist_list(item: &SongItem) -> Vec<String> {
    let linked: Vec<String> = item
        .artist_runs
        .iter()
        .filter(|run| run.id.as_deref().is_some_and(|id| !id.is_empty()))
        .map(|run| run.text.clone())
        .collect();
    if linked.is_empty() {
        vec![item.artists.clone()]
    } else {
        linked
    }
}

/// The stable, slim track shape exposed by the control API. Optional metadata may be `null` — a
/// URL-resolved row often has no album or thumbnail — but library tokens, play count, rating and
/// added_at are never exposed. `duration_sec` is parsed from `duration` for convenience.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ApiTrack {
    pub video_id: String,
    pub title: String,
    pub artists: Option<String>,
    pub artist_list: Vec<String>,
    pub album: Option<String>,
    pub album_id: Option<String>,
    pub duration: Option<String>,
    pub duration_sec: Option<u64>,
    pub thumbnail: Option<String>,
    pub explicit: bool,
    pub is_video: bool,
    pub live: bool,
    pub queued_by: Option<String>,
    /// Room participant that forwarded the row when `queued_by` is a bot's requester.
    pub submitted_by: Option<String>,
    pub queued: bool,
    pub queued_end: bool,
}

impl ApiTrack {
    pub fn from_song_item(item: &SongItem, live: bool) -> Self {
        Self {
            video_id: item.video_id.clone(),
            title: item.title.clone(),
            artists: Some(item.artists.clone()),
            artist_list: artist_list(item),
            album: item.album.clone(),
            album_id: item.album_id.clone(),
            duration: item.duration.clone(),
            duration_sec: duration_secs(item.duration.as_deref()),
            thumbnail: item.thumbnail.clone(),
            explicit: item.explicit,
            is_video: item.is_video,
            live,
            queued_by: item.queued_by.clone(),
            submitted_by: item.submitted_by.clone(),
            queued: item.queued,
            queued_end: item.queued_end,
        }
    }

    /// Accepts both the app's snake_case `SongItem` rows and older `videoId` shaped snapshots from
    /// tests and remote-device payloads. Missing fields stay `null`/empty rather than failing.
    pub fn from_value(value: &Value) -> Self {
        if let Ok(item) = serde_json::from_value::<SongItem>(value.clone()) {
            let live = value.get("live").and_then(Value::as_bool).unwrap_or(false);
            return Self::from_song_item(&item, live);
        }
        let get = |snake: &str, camel: &str| field(value, snake, camel);
        let duration = get("duration", "duration").and_then(Value::as_str).map(str::to_owned);
        let artists = get("artists", "artists").and_then(Value::as_str).map(str::to_owned);
        let artist_list = get("artist_list", "artistList")
            .and_then(Value::as_array)
            .map(|rows| rows.iter().filter_map(Value::as_str).map(str::to_owned).collect())
            .unwrap_or_else(|| artists.clone().into_iter().collect());
        Self {
            video_id: get("video_id", "videoId").and_then(Value::as_str).unwrap_or_default().into(),
            title: get("title", "title").and_then(Value::as_str).unwrap_or_default().into(),
            artists,
            artist_list,
            album: get("album", "album").and_then(Value::as_str).map(str::to_owned),
            album_id: get("album_id", "albumId").and_then(Value::as_str).map(str::to_owned),
            duration_sec: get("duration_sec", "durationSec")
                .and_then(Value::as_u64)
                .or_else(|| duration_secs(duration.as_deref())),
            duration,
            thumbnail: get("thumbnail", "thumbnail").and_then(Value::as_str).map(str::to_owned),
            explicit: get("explicit", "explicit").and_then(Value::as_bool).unwrap_or(false),
            is_video: get("is_video", "isVideo").and_then(Value::as_bool).unwrap_or(false),
            live: get("live", "live").and_then(Value::as_bool).unwrap_or(false),
            queued_by: get("queued_by", "queuedBy").and_then(Value::as_str).map(str::to_owned),
            submitted_by: get("submitted_by", "submittedBy")
                .and_then(Value::as_str)
                .map(str::to_owned),
            queued: get("queued", "queued").and_then(Value::as_bool).unwrap_or(false),
            queued_end: get("queued_end", "queuedEnd").and_then(Value::as_bool).unwrap_or(false),
        }
    }
    /// Build the track from the authoritative queue row rather than the slim `now-playing` event.
    /// That event omits fields such as `album_id`, `explicit` and the queue flags, so deriving a
    /// track from it makes WebSocket events disagree with `/queue`. `now` only supplies transport
    /// facts (live, duration, artwork) when the row does not carry them.
    pub fn from_queue_snapshot(queue: &Value, now: Option<&Value>) -> Option<Self> {
        let index = queue.get("currentIndex").and_then(Value::as_u64)? as usize;
        let row = queue.get("items").and_then(Value::as_array)?.get(index)?;
        let mut track = Self::from_value(row);
        if let Some(now) = now {
            if track.album.is_none() {
                track.album =
                    field(now, "album", "album").and_then(Value::as_str).map(str::to_owned);
            }
            if track.album_id.is_none() {
                track.album_id =
                    field(now, "album_id", "albumId").and_then(Value::as_str).map(str::to_owned);
            }
            if track.thumbnail.is_none() {
                track.thumbnail =
                    field(now, "thumbnail", "thumbnail").and_then(Value::as_str).map(str::to_owned);
            }
            if track.duration.is_none() {
                track.duration =
                    field(now, "duration", "duration").and_then(Value::as_str).map(str::to_owned);
            }
            if track.duration_sec.is_none() {
                track.duration_sec =
                    field(now, "duration_sec", "durationSec").and_then(Value::as_u64);
            }
            if let Some(live) = now.get("live").and_then(Value::as_bool) {
                track.live = live;
            }
        }
        Some(track)
    }
}

fn field<'a>(value: &'a Value, snake: &str, camel: &str) -> Option<&'a Value> {
    value.get(snake).or_else(|| value.get(camel))
}

/// `GET /api/v1/status`. The full playback snapshot plus device context; never the bearer token.
///
/// `now` mirrors the UI's `now-playing` object and carries `queued_by` when the current row was
/// attributed. `paused` is the transport's paused flag. `position` and `duration` are **seconds**.
/// `volume` is an integer 0–100. `speed` is mpv's playback rate, `semitones` its pitch shift, and
/// `reverb` the full effect settings object. `live` is present only for a remote broadcast.
/// `linked` and `remote_linked` report another device driving this one; `listen_together_role` is
/// `"none"`, `"host"`, or `"guest"`.
#[derive(Debug, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct StatusResponse {
    pub now: Value,
    pub paused: bool,
    /// Playback position in seconds.
    pub position: f64,
    /// Track length in seconds; `0.0` until mpv reports one.
    pub duration: f64,
    pub volume: i64,
    pub speed: f64,
    pub semitones: i32,
    pub reverb: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub live: Option<bool>,
    pub linked: bool,
    pub remote_linked: bool,
    pub listen_together_role: String,
}

impl StatusResponse {
    pub fn from_snapshot(mut snap: Value, remote_linked: bool, role: String) -> Self {
        if let Some(object) = snap.as_object_mut() {
            object.insert("linked".into(), serde_json::json!(remote_linked));
            object.insert("remote_linked".into(), serde_json::json!(remote_linked));
            object.insert("listen_together_role".into(), serde_json::json!(role));
        }
        serde_json::from_value(snap).unwrap_or_default()
    }
}

/// `GET /api/v1/now-playing`. The current track and the few facts a player bar needs.
///
/// `now` is the shared [`ApiTrack`] projection of the live queue row, so it carries `album_id` and
/// the queue flags even though the slim `now-playing` event does not. `position` and `duration` are
/// **seconds**; `live` is always present here (default `false`).
#[derive(Debug, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct NowPlayingResponse {
    pub now: ApiTrack,
    pub paused: bool,
    /// Playback position in seconds.
    pub position: f64,
    /// Track length in seconds.
    pub duration: f64,
    pub live: bool,
}

impl NowPlayingResponse {
    pub fn from_snapshot(snap: &Value, track: ApiTrack) -> Self {
        let value = serde_json::json!({
            "now": track,
            "paused": snap.get("paused").cloned().unwrap_or(serde_json::json!(true)),
            "position": snap.get("position").cloned().unwrap_or(serde_json::json!(0.0)),
            "duration": snap.get("duration").cloned().unwrap_or(serde_json::json!(0.0)),
            "live": snap.get("live").cloned().unwrap_or(serde_json::json!(false)),
        });
        serde_json::from_value(value).unwrap_or_default()
    }
}

/// `GET /api/v1/queue`. A defined projection of the displayed queue, not the raw snapshot.
///
/// Items, `next` and `previous` are [`ApiTrack`] values. `current_index`, `next_index` and
/// `previous_index` are zero-based indices into the full queue; `total` is its length before any
/// `limit`/`offset` slicing. `offset` is the zero-based full-queue index the returned `items`
/// window starts at; it is 0 when no window was requested. `next_is_autoplay_fetch` is true only
/// when `next` is absent because a repeat-off tail would fetch autoplay. No field here has a time
/// unit except `duration_sec` on a track, which is seconds.
#[derive(Debug, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct QueueResponse {
    pub items: Vec<ApiTrack>,
    /// Zero-based index of the playing row in the full queue.
    pub current_index: usize,
    pub shuffle: bool,
    pub repeat: String,
    pub autoplay: bool,
    pub next: Option<ApiTrack>,
    pub previous: Option<ApiTrack>,
    pub next_index: Option<usize>,
    pub previous_index: Option<usize>,
    pub next_is_autoplay_fetch: bool,
    pub total: usize,
    /// Full-queue index where the returned `items` window starts.
    pub offset: usize,
}

impl QueueResponse {
    pub fn from_snapshot(mut snap: Value, neighbors: QueueNeighbors) -> Self {
        let current_index = snap.get("currentIndex").and_then(Value::as_u64).unwrap_or(0) as usize;
        let raw_items = snap.get("items").and_then(Value::as_array).cloned().unwrap_or_default();
        let items: Vec<ApiTrack> = raw_items.iter().map(ApiTrack::from_value).collect();
        let track = |index: Option<usize>| -> Option<ApiTrack> {
            index.and_then(|i| items.get(i)).cloned()
        };
        let total = items.len();
        if let Some(object) = snap.as_object_mut() {
            object.insert("items".into(), serde_json::to_value(&items).unwrap_or(Value::Null));
            object.insert("current_index".into(), serde_json::json!(current_index));
            object.insert(
                "next".into(),
                serde_json::to_value(track(neighbors.next)).unwrap_or(Value::Null),
            );
            object.insert(
                "previous".into(),
                serde_json::to_value(track(neighbors.previous)).unwrap_or(Value::Null),
            );
            object.insert("next_index".into(), serde_json::json!(neighbors.next));
            object.insert("previous_index".into(), serde_json::json!(neighbors.previous));
            object.insert(
                "next_is_autoplay_fetch".into(),
                serde_json::json!(neighbors.next_is_autoplay_fetch),
            );
            object.insert("total".into(), serde_json::json!(total));
            object.insert("offset".into(), serde_json::json!(0));
        }
        serde_json::from_value(snap).unwrap_or_default()
    }

    /// Slice only the page of rows; `total` and the navigation fields still describe the full
    /// queue and `offset` reports the full-queue start index that was used. With no parameters the
    /// items are unchanged and `offset` is 0.
    pub fn page(mut self, limit: Option<usize>, offset: Option<usize>) -> Self {
        let start = offset.unwrap_or(0).min(self.items.len());
        self.offset = start;
        if limit.is_some() || offset.is_some() {
            let end =
                limit.map_or(self.items.len(), |n| start.saturating_add(n).min(self.items.len()));
            self.items = self.items[start..end.max(start)].to_vec();
        }
        self
    }
}

/// Flattened payload of `hello` and `resync`. Every duration and position is seconds; `current`,
/// `next` and `previous` are slim [`ApiTrack`] values, so no webview-only queue fields leak.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WsSnapshot {
    /// The track playing when the snapshot was read, including `queued_by` when known.
    pub current: ApiTrack,
    /// Effective playback position in seconds, not a raw mpv tick.
    pub position_sec: f64,
    /// Track length in seconds; `0.0` until mpv reports one.
    pub duration_sec: f64,
    /// True when the transport is not paused.
    pub playing: bool,
    /// Integer volume 0–100.
    pub volume: i64,
    pub shuffle: bool,
    /// `"off"`, `"all"` or `"one"`, matching `QueueResponse`.
    pub repeat: String,
    /// Zero-based index of the playing row in the full queue.
    pub current_index: usize,
    /// Number of rows in the full queue.
    pub total: usize,
    pub next: Option<ApiTrack>,
    pub previous: Option<ApiTrack>,
    /// True when Skip will fetch autoplay rather than step to a queued row.
    pub next_is_autoplay_fetch: bool,
    /// `"none"`, `"host"` or `"guest"`.
    pub listen_together_role: String,
}

/// Every frame sent on `GET /api/v1/ws` is one of these tagged JSON messages. Incoming frames are
/// ignored: this is a read-only event stream, and all mutations still go through the HTTP API.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum WsMessage {
    /// First frame after a successful upgrade.
    Hello {
        #[serde(flatten)]
        snapshot: WsSnapshot,
    },
    /// A fresh full snapshot after the hub subscriber lagged. Nothing was inferred from the gap.
    Resync {
        #[serde(flatten)]
        snapshot: WsSnapshot,
    },
    /// The current row changed. Position and duration are included only when the UI supplied them.
    NowPlaying {
        current: ApiTrack,
        #[serde(skip_serializing_if = "Option::is_none")]
        position_sec: Option<f64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        duration_sec: Option<f64>,
    },
    /// Transport state changed; `state` is the UI word and `playing` is its boolean projection.
    PlaybackState {
        playing: bool,
        state: String,
    },
    /// Queue rows changed, without sending the rows. Clients refetch `/api/v1/queue`.
    QueueChanged {
        current_index: Option<usize>,
        total: usize,
    },
    ShuffleChanged {
        shuffle: bool,
    },
    RepeatChanged {
        repeat: String,
    },
    Volume {
        volume: i64,
    },
    /// A player failure. `video_id` is omitted when the emitting event did not name a track.
    PlaybackError {
        message: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        video_id: Option<String>,
    },
    /// Per-connection ~1 Hz position update, emitted only while playing and read from the
    /// authoritative snapshot, never from the hub.
    Position {
        position_sec: f64,
    },
}

/// Build the full hello/resync projection from authoritative snapshots.
pub async fn ws_snapshot(shared: &ApiShared) -> WsSnapshot {
    let snap = shared.context.playback_snapshot().await;
    let queue = QueueResponse::from_snapshot(
        shared.context.queue_snapshot().await,
        shared.context.queue_neighbors().await,
    );
    WsSnapshot {
        current: shared.context.current_api_track().await.unwrap_or_default(),
        position_sec: snap.get("position").and_then(Value::as_f64).unwrap_or(0.0),
        duration_sec: snap.get("duration").and_then(Value::as_f64).unwrap_or(0.0),
        playing: !snap.get("paused").and_then(Value::as_bool).unwrap_or(false),
        volume: snap.get("volume").and_then(Value::as_i64).unwrap_or(0),
        shuffle: queue.shuffle,
        repeat: queue.repeat,
        current_index: queue.current_index,
        total: queue.total,
        next: queue.next,
        previous: queue.previous,
        next_is_autoplay_fetch: queue.next_is_autoplay_fetch,
        listen_together_role: shared.context.listen_together_role().await,
    }
}

/// Optional paging for `GET /api/v1/queue`. `from=current` is shorthand for
/// `offset=current_index`; an explicit `offset` still wins when both are supplied. Any other
/// `from` value is rejected with 400 `invalid_input`.
#[derive(Debug, Deserialize)]
pub struct QueueQuery {
    #[serde(default)]
    pub limit: Option<usize>,
    #[serde(default)]
    pub offset: Option<usize>,
    #[serde(default)]
    pub from: Option<String>,
}

/// `POST /api/v1/playback/seek` body. `position_sec` is seconds from the start of the track;
/// `position` remains accepted as a serde alias for older clients.
#[derive(Debug, Deserialize)]
pub struct SeekRequest {
    #[serde(alias = "position")]
    pub position_sec: f64,
}

/// `POST /api/v1/playback/volume` body. `volume` is an integer 0–100.
#[derive(Debug, Deserialize)]
pub struct VolumeRequest {
    pub volume: i64,
}

/// `POST /api/v1/queue/remove` body. `index` is zero-based in the displayed queue. When
/// `video_id` is supplied, the row must still match or the request is refused with `queue_changed`.
#[derive(Debug, Deserialize)]
pub struct RemoveRequest {
    pub index: usize,
    #[serde(default)]
    pub video_id: Option<String>,
}

/// Final transport state returned by Play, Pause and Toggle. `playing` is the state after the
/// command; `ok` is always true on success.
#[derive(Debug, Serialize)]
pub struct PlaybackStateResponse {
    pub ok: bool,
    pub playing: bool,
}

/// Result of Next. `current` is the queue row that became current after the skip.
#[derive(Debug, Serialize)]
pub struct NextResponse {
    pub ok: bool,
    pub current: ApiTrack,
}

/// Result of Previous. `restarted` is true when the three-second rewind rule fired instead of
/// stepping to another row; `current` is the row current after the action. The read-only queue
/// `previous` field is independent of this rule.
#[derive(Debug, Serialize)]
pub struct PreviousResponse {
    pub ok: bool,
    pub restarted: bool,
    pub current: ApiTrack,
}

/// Effective seek target in seconds, echoed after validation.
#[derive(Debug, Serialize)]
pub struct SeekResponse {
    pub ok: bool,
    /// Effective playback position in seconds.
    pub position_sec: f64,
}

/// Applied volume, an integer 0–100.
#[derive(Debug, Serialize)]
pub struct VolumeResponse {
    pub ok: bool,
    pub volume: i64,
}

/// Generic success body for queue edits.
#[derive(Debug, Serialize)]
pub struct OkResponse {
    pub ok: bool,
}

/// Body for `POST /api/v1/queue/request`. `input` may be a YouTube URL, an 11-character video id,
/// or a text query. `requested_by` is stored as `SongItem.queued_by`; in a shared room the
/// forwarding client is also kept as `submitted_by`. See [`ResolveError`] and the
/// response contract on [`QueueRequestResponse`].
#[derive(Debug, Deserialize)]
pub struct QueueRequest {
    pub input: String,
    #[serde(default)]
    pub requested_by: Option<String>,
    /// Maximum accepted track length in whole seconds. Applies to the version that will actually
    /// play: the queued `video_id`'s own duration, never its counterpart's. No extra `/player`
    /// lookup is made; unknown durations fail closed unless `allow_unknown_duration` is set.
    #[serde(default)]
    pub max_duration_sec: Option<u64>,
    /// Skip this request's duplicate rejection. The app's global `prevent_duplicates` setting still
    /// applies inside the queue insertion.
    #[serde(default)]
    pub allow_duplicates: bool,
    /// Insert at the FIFO Play-next block instead of before autoplay filler at the tail. Omitted on
    /// `/queue/request` means true; the thin `/queue/add` variant sets false explicitly.
    #[serde(default)]
    pub play_next: Option<bool>,
    /// Accept a track whose duration is missing or unparseable when `max_duration_sec` is set.
    #[serde(default)]
    pub allow_unknown_duration: bool,
    /// Refuse explicit tracks with 422 `explicit_content`.
    #[serde(default)]
    pub reject_explicit: bool,
}

/// Thin variant body for `/queue/add` and `/queue/play-next`; all other options take their defaults.
#[derive(Debug, Deserialize)]
pub struct SimpleQueueRequest {
    pub input: String,
    #[serde(default)]
    pub requested_by: Option<String>,
}

/// Success body for all three queue-request endpoints. `position` is the final zero-based queue
/// index of the inserted row, including 0 when an empty queue starts playback. `item` is the slim
/// [`ApiTrack`] actually queued, so `is_video` and `duration_sec` describe the exact version that
/// will play without a second lookup.
#[derive(Debug, Serialize)]
pub struct QueueRequestResponse {
    pub ok: bool,
    pub position: usize,
    pub item: ApiTrack,
}

/// Resolution failures that are not plain parser errors. Parser errors are mapped directly from
/// [`crate::integrations::parse::ParseError`] in the handler.
#[derive(Debug, Clone)]
pub enum ResolveError {
    NotFound,
    ResolveFailed(String),
    /// A live broadcast has no normal duration.
    LiveStream,
}

/// Everything handlers need from the app. Implemented by `AppState` in production and by a small
/// mock in tests, which keeps router tests independent of a Tauri handle.
#[async_trait::async_trait]
pub trait ControlApiContext: Send + Sync + 'static {
    /// Same shape the UI's `playback-snapshot` event uses: `now`, `paused`, `position`,
    /// `duration`, `volume`, `speed`, `semitones`, `reverb`, and optional `live`.
    async fn playback_snapshot(&self) -> serde_json::Value;

    /// Same shape the UI's `queue-changed` event uses, including `items[].queued_by`.
    async fn queue_snapshot(&self) -> serde_json::Value;

    /// Current track projected from the live queue row, so every consumer sees the same album and
    /// queue metadata. The slim `now-playing` event is used only for transport facts and fallback.
    async fn current_api_track(&self) -> Option<ApiTrack> {
        let now = self.playback_snapshot().await;
        ApiTrack::from_queue_snapshot(&self.queue_snapshot().await, now.get("now"))
    }

    /// Read-only next/previous indices, computed from the same snapshot shape.
    async fn queue_neighbors(&self) -> QueueNeighbors;

    /// True when another linked device is the player and local mutations must be refused.
    fn remote_linked(&self) -> bool;

    /// `"none"`, `"host"`, or `"guest"`, matching the UI's Listen Together status.
    async fn listen_together_role(&self) -> String;

    /// Internal mirror of UI events. WS clients subscribe per connection; continuous position
    /// ticks are deliberately absent and are polled from the snapshot instead.
    fn ui_events(&self) -> broadcast::Sender<HubEvent>;

    /// True when a Listen Together guest session owns playback policy.
    async fn is_guest(&self) -> bool;

    /// True when this guest may forward mutations to an opted-in shared-control host. Defaults to false so a
    /// context without a room (including every test double) stays suggestion-only.
    async fn shared_control_allowed(&self) -> bool {
        false
    }

    /// Why this room cannot forward, surfaced in the guest's `listen_together_guest` message.
    async fn shared_control_reason(&self) -> Option<String> {
        None
    }

    /// Forward one mutation to the host and wait for its correlated answer, including the queue
    /// flags the host applied. A timeout does not prove the action failed; callers tell clients to
    /// re-read `/status` before retrying.
    async fn forward_shared_control(
        &self,
        _action: RemoteAction,
    ) -> Result<SharedControlFlags, String> {
        Err("shared control is not available".into())
    }

    /// Idempotent Play; starts a restored queue when mpv is idle. Returns the resulting state.
    async fn play(self: Arc<Self>) -> bool;

    /// Idempotent Pause; shared with the Tauri pause command. Returns the resulting state.
    async fn pause(self: Arc<Self>) -> bool;

    /// Toggle transport state and report the final state.
    async fn toggle(self: Arc<Self>) -> bool;

    /// Skip and return the new current queue item, or `None` on timeout/failure. A timeout does
    /// not guarantee the skip failed; callers should re-read `/status` before retrying.
    async fn next(self: Arc<Self>) -> Option<Value>;

    /// Step back; returns whether the current track was rewound.
    async fn previous(self: Arc<Self>) -> bool;

    /// Apply a validated seek and return the effective position in seconds.
    async fn seek(self: Arc<Self>, position: f64) -> Result<f64, String>;

    /// Apply a validated volume, an integer 0–100.
    async fn set_volume(self: Arc<Self>, volume: i64) -> Result<(), String>;

    /// Number of rows in the displayed queue, for index validation.
    async fn queue_len(self: Arc<Self>) -> usize;

    /// Remove an upcoming queue row through the existing app path.
    async fn remove_at(self: Arc<Self>, index: usize);

    /// Clear manually queued rows through the existing app path.
    async fn clear_queued(self: Arc<Self>);

    /// Resolve a parsed input to one fully-described song, including duration.
    async fn resolve_input(&self, parsed: &ParsedInput) -> Result<SongItem, ResolveError>;

    /// Apply the windowed request policy and insert under one queue lock. `Ok` is the final index
    /// and the row as it exists afterwards (a claim returns the moved row); `Err` names an existing
    /// row inside the protection window, including a counterpart match. `allow_duplicates` skips
    /// only the API-level policy.
    async fn insert_request(
        self: Arc<Self>,
        item: SongItem,
        next: bool,
        allow_duplicates: bool,
    ) -> Result<(usize, SongItem), DuplicateMatch>;
}

#[async_trait::async_trait]
impl ControlApiContext for crate::state::AppState {
    async fn playback_snapshot(&self) -> serde_json::Value {
        crate::state::AppState::playback_snapshot(self).await
    }

    async fn queue_snapshot(&self) -> serde_json::Value {
        crate::state::AppState::queue_snapshot(self).await
    }

    async fn queue_neighbors(&self) -> QueueNeighbors {
        self.queue_navigation().await
    }

    fn remote_linked(&self) -> bool {
        crate::state::AppState::remote_linked(self)
    }

    async fn listen_together_role(&self) -> String {
        self.lt_role().await
    }

    fn ui_events(&self) -> broadcast::Sender<HubEvent> {
        self.ui_events.clone()
    }

    async fn is_guest(&self) -> bool {
        self.lt.is_guest().await
    }

    async fn shared_control_allowed(&self) -> bool {
        self.lt.shared_control_allowed().await
    }

    async fn shared_control_reason(&self) -> Option<String> {
        self.lt.shared_control_reason().await
    }

    async fn forward_shared_control(
        &self,
        action: RemoteAction,
    ) -> Result<SharedControlFlags, String> {
        self.lt.forward_shared_control(action).await
    }

    async fn play(self: Arc<Self>) -> bool {
        self.play_playback().await
    }

    async fn pause(self: Arc<Self>) -> bool {
        self.pause_playback().await
    }

    async fn toggle(self: Arc<Self>) -> bool {
        self.resume_or_toggle().await
    }

    async fn next(self: Arc<Self>) -> Option<Value> {
        self.next_with_current().await
    }

    async fn previous(self: Arc<Self>) -> bool {
        self.previous_with_restart().await
    }

    async fn seek(self: Arc<Self>, position: f64) -> Result<f64, String> {
        self.user_seek(position).await?;
        Ok(position.max(0.0))
    }

    async fn set_volume(self: Arc<Self>, volume: i64) -> Result<(), String> {
        self.set_volume_with_effects(volume)
    }

    async fn queue_len(self: Arc<Self>) -> usize {
        crate::state::AppState::queue_len(self.as_ref()).await
    }

    async fn remove_at(self: Arc<Self>, index: usize) {
        self.remove_from_queue(index).await;
    }

    async fn clear_queued(self: Arc<Self>) {
        crate::state::AppState::clear_queued(&self).await;
    }

    async fn resolve_input(&self, parsed: &ParsedInput) -> Result<SongItem, ResolveError> {
        self.resolve_control_input(parsed).await
    }

    async fn insert_request(
        self: Arc<Self>,
        item: SongItem,
        next: bool,
        allow_duplicates: bool,
    ) -> Result<(usize, SongItem), DuplicateMatch> {
        self.insert_queued_checked(item, next, None, allow_duplicates).await
    }
}

/// Router state. The token lives behind a shared lock so regeneration is visible to in-flight
/// requests without restarting the server; the server is still restarted to drop old WS clients.
pub struct ApiShared {
    pub token: Arc<RwLock<String>>,
    pub context: Arc<dyn ControlApiContext>,
    /// Serializes current-track/queue mutations so chat-driven callers see each other's results.
    pub mutation: Arc<Mutex<()>>,
    /// Mirror of UI events, subscribed to once per WebSocket connection.
    pub hub: broadcast::Sender<HubEvent>,
    /// Shared socket cap and the close signal used by token regeneration, disable, rebind and exit.
    pub ws: Arc<WsConnections>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use innertube::models::metadata::ArtistRun;

    fn row(id: &str, queued_by: Option<&str>) -> SongItem {
        SongItem {
            video_id: id.to_owned(),
            queued_by: queued_by.map(str::to_owned),
            ..Default::default()
        }
    }

    #[test]
    fn request_decision_uses_an_absolute_window() {
        let queue: Vec<SongItem> = (0..12).map(|i| row(&i.to_string(), None)).collect();
        let request = |id: &str| row(id, None);

        for (id, position) in [("3", 3), ("5", 5), ("7", 7)] {
            assert_eq!(
                classify_request(&request(id), &queue, 5, 2),
                RequestDecision::Reject(DuplicateMatch {
                    position,
                    video_id: id.to_owned(),
                    counterpart: None,
                    matched_by: "video_id".to_owned(),
                })
            );
        }
        assert_eq!(
            classify_request(&request("8"), &queue, 5, 2),
            RequestDecision::Claim { index: 8 }
        );
        assert_eq!(classify_request(&request("2"), &queue, 5, 2), RequestDecision::Insert);
    }

    #[test]
    fn request_decision_ignores_ownership_outside_the_window() {
        let queue = vec![
            row("current", None),
            row("near", Some("alice")),
            row("spacer", None),
            row("far-owned", Some("alice")),
            row("far-free", None),
        ];
        let request = |id: &str| row(id, None);

        assert_eq!(
            classify_request(&request("near"), &queue, 0, 1),
            RequestDecision::Reject(DuplicateMatch {
                position: 1,
                video_id: "near".to_owned(),
                counterpart: None,
                matched_by: "video_id".to_owned(),
            })
        );
        assert_eq!(classify_request(&request("far-owned"), &queue, 0, 1), RequestDecision::Insert);
        assert_eq!(
            classify_request(&request("far-free"), &queue, 0, 1),
            RequestDecision::Claim { index: 4 }
        );
    }

    #[test]
    fn request_decision_counts_counterparts_as_the_same_song() {
        let queue = vec![
            row("current", None),
            SongItem {
                video_id: "music-video".to_owned(),
                counterpart: Some("audio".to_owned()),
                ..Default::default()
            },
        ];
        let request = row("audio", None);

        assert_eq!(
            classify_request(&request, &queue, 0, 1),
            RequestDecision::Reject(DuplicateMatch {
                position: 1,
                video_id: "music-video".to_owned(),
                counterpart: Some("audio".to_owned()),
                matched_by: "counterpart".to_owned(),
            })
        );
        assert_eq!(classify_request(&request, &queue, 0, 0), RequestDecision::Claim { index: 1 });
    }

    #[test]
    fn duration_and_artist_helpers_cover_display_metadata() {
        assert_eq!(duration_secs(Some("3:04")), Some(184));
        assert_eq!(duration_secs(Some("1:02:03")), Some(3723));
        assert_eq!(duration_secs(Some("nope")), None);
        assert_eq!(duration_secs(None), None);

        let item = SongItem {
            artists: "A & B".into(),
            artist_runs: vec![
                ArtistRun { text: "A".into(), id: Some("a".into()) },
                ArtistRun { text: " & ".into(), id: None },
                ArtistRun { text: "B".into(), id: Some("b".into()) },
            ],
            ..Default::default()
        };
        assert_eq!(artist_list(&item), vec!["A", "B"]);
        assert_eq!(artist_list(&SongItem::default()), vec![""]);
    }

    #[test]
    fn current_track_comes_from_the_queue_row_not_the_slim_event() {
        let queue = serde_json::json!({
            "currentIndex": 0,
            "items": [{
                "video_id": "abc",
                "title": "Mr. Brightside",
                "artists": "The Killers",
                "artist_list": ["The Killers"],
                "album": "Hot Fuss",
                "album_id": "MPREb_LU3E5vWgwfG",
                "duration": "3:43",
                "explicit": false,
                "queued_by": "friend",
                "queued": true,
                "queued_end": false
            }]
        });
        // The UI event is deliberately slim: it used to be the only source, losing album_id.
        let now = serde_json::json!({
            "videoId": "abc",
            "album": null,
            "albumId": null,
            "duration_sec": 223,
            "live": false
        });
        let track = ApiTrack::from_queue_snapshot(&queue, now.get("now")).unwrap();
        assert_eq!(track.video_id, "abc");
        assert_eq!(track.album.as_deref(), Some("Hot Fuss"));
        assert_eq!(track.album_id.as_deref(), Some("MPREb_LU3E5vWgwfG"));
        assert_eq!(track.artist_list, vec!["The Killers"]);
        assert_eq!(track.duration_sec, Some(223));
        assert_eq!(track.queued_by.as_deref(), Some("friend"));
        assert!(track.queued);
        assert!(!track.queued_end);
    }
}
