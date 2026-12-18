//! Loopback HTTP proxy for the *audio* stream: mpv fetches its bytes from here, never straight from
//! googlevideo.
//!
//! **Why this exists.** googlevideo throttles a *streaming* download (the open-ended
//! `Range: bytes=X-`, or a plain GET, that ffmpeg sends) to roughly 2x realtime. A *bounded* range
//! (`bytes=X-Y`) is served at full speed instead: measured against the same URL, the middle of a
//! 60 MB mix came back at 32 KB/s open-ended and 9.4 MB/s for a 4 MiB bounded range, and a whole
//! 122 MB mix pulled in chunks took 51 s (~2.4 MB/s) instead of hours. So the throttle is on the *request shape*, not the client: VISIONOS throttles exactly
//! like WEB_REMIX, and the URLs carry no `n`-parameter to blame.
//!
//! ffmpeg's HTTP source cannot be told to chunk its reads. This module can: mpv opens
//! `http://127.0.0.1:<ephemeral>/<token>/a/<id>`, and the proxy answers its open-ended request by
//! fetching bounded chunks upstream and streaming them back. Seeks become new loopback requests
//! that are served at full speed (a few tens of ms for the first ~40 KB a WebM needs to restart)
//! instead of waiting ~1.3 s for the same bytes at 2x realtime, and mpv's forward cache fills in
//! seconds rather than at playback rate.
//!
//! Same shape as [`crate::videoproxy`]: loopback-only, a random per-launch token in the path so no
//! other local process can drive it, and upstream headers (User-Agent, and the cookie an upload
//! needs) attached here rather than by mpv.
//!
//! Set `LIMUSIC_NO_AUDIO_PROXY=1` to fall back to handing mpv the googlevideo URL directly.

use std::collections::{HashMap, VecDeque};
use std::convert::Infallible;
use std::io;
use std::net::{IpAddr, Ipv4Addr, TcpListener};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use http_body_util::{combinators::BoxBody, BodyExt, Empty, StreamBody};
use hyper::body::{Bytes, Frame, Incoming};
use hyper::header;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Method, Request, Response, StatusCode};
use hyper_util::rt::{TokioIo, TokioTimer};
use tokio::sync::mpsc;

/// Streamed, never buffered: only one upstream chunk lives in RAM at a time, so a two-hour mix
/// costs the same few MB as a three-minute song.
type ProxyBody = BoxBody<Bytes, io::Error>;

/// How much of the file to ask upstream for in one range request. Large enough to amortise the
/// per-request round trip and land in the "served at full speed" regime, small enough that a seek
/// abandons little work when mpv drops the connection.
const CHUNK: u64 = 4 * 1024 * 1024;

/// How long one upstream read may make no progress before the chunk is declared dead.
///
/// It has to be here: `http::client()` sets no timeout on purpose (they are per call site) and
/// reqwest's read timeout is client-wide, so nothing else bounds this. Without it a connection that
/// goes quiet without closing hangs the pump forever, and mpv is left holding a loopback socket
/// that neither errors nor delivers a byte, with no track-failed event and so no recovery: the
/// silent stall issue #188 is about, moved inside our own process.
///
/// A stall timeout, not a total one. A whole-request deadline would have to be generous enough for
/// a 4 MiB chunk on a slow connection, which is long enough to be useless as a hang guard; this
/// fires on no progress, so a slow-but-moving download is never cut off.
const STALL: Duration = Duration::from_secs(20);

/// `send()` (or one body read) with the stall guard on it.
pub(crate) async fn no_stall<F: std::future::Future<Output = T>, T>(f: F) -> Result<T, io::Error> {
    tokio::time::timeout(STALL, f).await.map_err(|_| io::Error::other("upstream stalled"))
}

/// Keep at most this many stream URLs registered. A registration is the URL plus its headers (a
/// cookie on an upload), so this is a few KB; the FIFO only has to be deeper than the current and
/// gapless-next tracks, which are always the two most recent.
const MAX_REGISTRATIONS: usize = 64;

/// `(port, token)` of the running server. Set once at startup; unset if the bind failed, which
/// just means [`register`] returns `None` and callers keep the direct URL.
static ENDPOINT: OnceLock<(u16, String)> = OnceLock::new();

static REGISTRY: OnceLock<Mutex<Registry>> = OnceLock::new();

/// What a resolved URL answers: its total length and content type. Learned from the first chunk
/// response's `Content-Range` and reused for every later connection, so a seek does not pay a
/// separate round trip just to learn the size.
#[derive(Clone)]
struct Meta {
    total: u64,
    content_type: Option<String>,
}

struct Registration {
    url: String,
    headers: HashMap<String, String>,
    meta: Mutex<Option<Meta>>,
    /// Requests from a cast device on the LAN listener.
    lan_hits: std::sync::atomic::AtomicU32,
}

struct Registry {
    map: HashMap<String, Arc<Registration>>,
    order: VecDeque<String>,
}

/// Bind the loopback listener and start serving. Binds synchronously so [`register`] is usable the
/// moment this returns, then hands the socket to tokio.
pub fn start() {
    let listener = match TcpListener::bind((Ipv4Addr::LOCALHOST, 0)) {
        Ok(l) => l,
        Err(e) => {
            tracing::warn!(error = %e, "audio proxy: bind failed (streams go direct)");
            return;
        }
    };
    let port = match listener.local_addr() {
        Ok(a) => a.port(),
        Err(e) => {
            tracing::warn!(error = %e, "audio proxy: local_addr failed");
            return;
        }
    };
    if let Err(e) = listener.set_nonblocking(true) {
        tracing::warn!(error = %e, "audio proxy: set_nonblocking failed");
        return;
    }
    let token = format!("{:016x}{:016x}", rand::random::<u64>(), rand::random::<u64>());
    if ENDPOINT.set((port, token)).is_err() {
        return; // already started
    }
    let _ = REGISTRY.set(Mutex::new(Registry { map: HashMap::new(), order: VecDeque::new() }));
    tracing::info!(port, "audio proxy listening on loopback");

    tauri::async_runtime::spawn(async move {
        let Ok(listener) = tokio::net::TcpListener::from_std(listener) else { return };
        loop {
            let (stream, _) = match listener.accept().await {
                Ok(v) => v,
                Err(e) => {
                    // EMFILE/ENFILE/ENOBUFS return immediately, so `continue` alone would spin.
                    tracing::warn!(error = %e, "audio proxy: accept failed");
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    continue;
                }
            };
            tauri::async_runtime::spawn(async move {
                let svc = service_fn(serve);
                let _ = http1::Builder::new()
                    // hyper 1.x panics when it arms a timeout without a timer installed.
                    .timer(TokioTimer::new())
                    .header_read_timeout(Duration::from_secs(15))
                    .serve_connection(TokioIo::new(stream), svc)
                    .await;
            });
        }
    });
}

/// Register one YouTube stream URL (with the headers it needs) and return the loopback URL mpv
/// should be handed. `None` means the direct URL must be used: the proxy never came up, the
/// kill-switch is set, or the URL is not one of YouTube's stream hosts (an RSS-feed podcast's
/// enclosure is not throttled, and may not honour ranges, #294).
pub fn register(url: &str, headers: &HashMap<String, String>) -> Option<String> {
    if !crate::orchestrator::is_youtube_stream(url)
        || std::env::var_os("LIMUSIC_NO_AUDIO_PROXY").is_some()
    {
        return None;
    }
    let (port, token) = ENDPOINT.get()?;
    let id = insert(url, headers)?;
    Some(format!("http://127.0.0.1:{port}/{token}/a/{id}"))
}

/// Add a registration and return its id, evicting the oldest past the cap.
fn insert(url: &str, headers: &HashMap<String, String>) -> Option<String> {
    let id = format!("{:016x}", rand::random::<u64>());
    let reg = Arc::new(Registration {
        url: url.to_owned(),
        headers: headers.clone(),
        meta: Mutex::new(None),
        lan_hits: Default::default(),
    });
    let mut r = REGISTRY
        .get_or_init(|| Mutex::new(Registry { map: HashMap::new(), order: VecDeque::new() }))
        .lock()
        .ok()?;
    while r.order.len() >= MAX_REGISTRATIONS {
        if let Some(old) = r.order.pop_front() {
            r.map.remove(&old);
        }
    }
    r.map.insert(id.clone(), reg);
    r.order.push_back(id.clone());
    Some(id)
}

// ---- The LAN listener, for casting (#399) ----
//
// A Cast device fetches the audio from this machine, never from YouTube directly: a stream URL
// is signed for the address that resolved it (IPv6 included, and the `proxy` setting's), and it
// needs the headers it was signed with. So while a cast runs, the same proxy also listens on the
// LAN, with its own token, answering only the device.

struct LanServerState {
    port: u16,
    token: String,
    stop_tx: tokio::sync::oneshot::Sender<()>,
}

static LAN_STATE: Mutex<Option<LanServerState>> = Mutex::new(None);

/// The device allowed to fetch. `None` while nothing casts, and for a speaker group, whose
/// leader (any member) does the fetching.
static LAN_PEER: Mutex<Option<IpAddr>> = Mutex::new(None);

/// Open the LAN listener for a cast to `device`. A fresh port and token every cast. `false`
/// when it couldn't listen.
pub fn start_lan(device: IpAddr, group: bool) -> bool {
    stop_lan();
    if let Ok(mut peer) = LAN_PEER.lock() {
        *peer = (!group).then_some(device);
    }
    let listener = match TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0)) {
        Ok(l) => l,
        Err(e) => {
            tracing::warn!(error = %e, "audio proxy lan: bind failed");
            return false;
        }
    };
    let Ok(port) = listener.local_addr().map(|a| a.port()) else { return false };
    if listener.set_nonblocking(true).is_err() {
        return false;
    }
    let token = format!("{:016x}{:016x}", rand::random::<u64>(), rand::random::<u64>());
    let (stop_tx, mut stop_rx) = tokio::sync::oneshot::channel::<()>();
    let serve_token = token.clone();
    tauri::async_runtime::spawn(async move {
        let Ok(listener) = tokio::net::TcpListener::from_std(listener) else { return };
        loop {
            let (stream, peer) = tokio::select! {
                _ = &mut stop_rx => break,
                accepted = listener.accept() => match accepted {
                    Ok(v) => v,
                    Err(e) => {
                        tracing::warn!(error = %e, "audio proxy lan: accept failed");
                        tokio::time::sleep(Duration::from_millis(100)).await;
                        continue;
                    }
                },
            };
            let token = serve_token.clone();
            tauri::async_runtime::spawn(async move {
                let svc = service_fn(move |req| {
                    let token = token.clone();
                    async move {
                        Ok::<_, Infallible>(
                            handle_lan(req, peer.ip(), &token).await.unwrap_or_else(empty),
                        )
                    }
                });
                let _ = http1::Builder::new()
                    .timer(TokioTimer::new())
                    .header_read_timeout(Duration::from_secs(15))
                    .serve_connection(TokioIo::new(stream), svc)
                    .await;
            });
        }
        tracing::info!("audio proxy lan stopped");
    });
    if let Ok(mut state) = LAN_STATE.lock() {
        *state = Some(LanServerState { port, token, stop_tx });
    }
    tracing::info!(port, "audio proxy listening on the LAN for a cast");
    true
}

/// Close the LAN listener (the cast ended).
pub fn stop_lan() {
    if let Ok(mut peer) = LAN_PEER.lock() {
        *peer = None;
    }
    if let Some(state) = LAN_STATE.lock().ok().and_then(|mut s| s.take()) {
        let _ = state.stop_tx.send(());
    }
}

/// Register a stream for the cast device and return the LAN URL it should be handed.
pub fn register_lan(
    url: &str,
    headers: &HashMap<String, String>,
    device: IpAddr,
) -> Option<String> {
    if !crate::orchestrator::is_youtube_stream(url) {
        return None;
    }
    let (port, token) = {
        let state = LAN_STATE.lock().ok()?;
        let state = state.as_ref()?;
        (state.port, state.token.clone())
    };
    let host = local_address_for(device)?;
    let id = insert(url, headers)?;
    Some(format!("http://{host}:{port}/{token}/a/{id}"))
}

/// Whether the device has asked for this LAN URL yet.
pub fn lan_fetched(lan_url: &str) -> bool {
    let Some(id) = lan_url.rsplit('/').next() else { return false };
    let reg = REGISTRY.get().and_then(|r| r.lock().ok()).and_then(|r| r.map.get(id).cloned());
    reg.is_some_and(|r| r.lan_hits.load(std::sync::atomic::Ordering::Relaxed) > 0)
}

/// This machine's address as the device sees it: the one the route to it leaves from. A UDP
/// `connect` sends nothing, it only asks the routing table.
///
/// A full-tunnel VPN routes everything through itself, the device included, so its address
/// can't be reached from the LAN. When the routed address isn't on the device's network but an
/// interface is, that one is used instead.
fn local_address_for(device: IpAddr) -> Option<Ipv4Addr> {
    let IpAddr::V4(device) = device else { return None };
    let routed = std::net::UdpSocket::bind("0.0.0.0:0")
        .and_then(|s| s.connect((device, 8009)).map(|_| s))
        .and_then(|s| s.local_addr())
        .ok()
        .and_then(|a| match a.ip() {
            IpAddr::V4(ip) if !ip.is_unspecified() && !ip.is_loopback() => Some(ip),
            _ => None,
        });
    if routed.is_some_and(|ip| same_network(ip, device)) {
        return routed;
    }
    let on_lan = if_addrs::get_if_addrs().ok().and_then(|ifs| {
        ifs.into_iter().find_map(|i| match i.ip() {
            IpAddr::V4(ip) if !i.is_loopback() && same_network(ip, device) => Some(ip),
            _ => None,
        })
    });
    on_lan.or(routed)
}

/// Close enough for a home network: the first three octets match.
fn same_network(a: Ipv4Addr, b: Ipv4Addr) -> bool {
    a.octets()[..3] == b.octets()[..3]
}

fn is_private_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_private() || v4.is_link_local() || v4.is_loopback(),
        IpAddr::V6(v6) => {
            let s = v6.segments();
            v6.is_loopback() || (s[0] & 0xffc0 == 0xfe80) || (s[0] & 0xfe00 == 0xfc00)
        }
    }
}

async fn handle_lan(
    req: Request<Incoming>,
    peer: IpAddr,
    token: &str,
) -> Result<Response<ProxyBody>, StatusCode> {
    if !matches!(*req.method(), Method::GET | Method::HEAD) {
        return Err(StatusCode::METHOD_NOT_ALLOWED);
    }
    let allowed = LAN_PEER.lock().ok().and_then(|p| *p);
    if !is_private_ip(peer) || allowed.is_some_and(|a| a != peer) {
        tracing::warn!(%peer, "cast LAN request refused: not the device");
        return Err(StatusCode::FORBIDDEN);
    }
    // Audio only: the karaoke routes stay loopback.
    let Some(("a", id)) = route(req.uri().path(), token) else {
        return Err(StatusCode::NOT_FOUND);
    };
    if let Some(reg) =
        REGISTRY.get().and_then(|r| r.lock().ok()).and_then(|r| r.map.get(id).cloned())
    {
        reg.lan_hits.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    let range = req.headers().get(header::RANGE).and_then(|v| v.to_str().ok());
    tracing::debug!(%peer, ?range, "cast: the device fetched");
    serve_audio_stream(&req, id).await
}

/// Whether mpv is reading `url` through this proxy: a YouTube stream [`register`] handed out, not
/// karaoke's growing WAV or anything else.
pub fn is_stream(url: &str) -> bool {
    let Some((port, token)) = ENDPOINT.get() else { return false };
    url.strip_prefix(&format!("http://127.0.0.1:{port}"))
        .and_then(|path| id_from(path, token))
        .is_some()
}

/// `/<token>/<kind>/<id>` to `(kind, id)`, once the token matches this launch's.
fn route<'a>(path: &'a str, token: &str) -> Option<(&'a str, &'a str)> {
    let (t, rest) = path.strip_prefix('/')?.split_once('/')?;
    let (kind, id) = rest.split_once('/')?;
    (t == token && !id.is_empty()).then_some((kind, id))
}

/// `/<token>/a/<id>` to the registration id.
fn id_from<'a>(path: &'a str, token: &str) -> Option<&'a str> {
    route(path, token).filter(|(kind, _)| *kind == "a").map(|(_, id)| id)
}

/// Karaoke instrumentals still being written (`/<token>/k/<id>`): the song that is playing, served
/// while the rest of it is prepared (`karaoke::KaraokeStream`).
static GROWING: OnceLock<Mutex<HashMap<String, Arc<karaoke::stream::GrowingWav>>>> =
    OnceLock::new();

/// The loopback URL mpv plays `wav` from, or `None` if the proxy never came up.
pub fn register_growing(wav: Arc<karaoke::stream::GrowingWav>) -> Option<String> {
    let (port, token) = ENDPOINT.get()?;
    let id = format!("{:016x}", rand::random::<u64>());
    GROWING.get_or_init(Default::default).lock().ok()?.insert(id.clone(), wav);
    Some(format!("http://127.0.0.1:{port}/{token}/k/{id}"))
}

/// Forget a stream registered by [`register_growing`]. A connection already reading keeps it.
pub fn unregister_growing(url: &str) {
    if let (Some(id), Some(m)) = (url.rsplit('/').next(), GROWING.get()) {
        if let Ok(mut m) = m.lock() {
            m.remove(id);
        }
    }
}

/// Serves a growing WAV. Bytes not written yet are waited for (the separation is outrunning
/// playback, or playback would not be on it), until the job is abandoned or mpv hangs up.
async fn serve_growing(
    req: &Request<Incoming>,
    id: &str,
) -> Result<Response<ProxyBody>, StatusCode> {
    let wav = GROWING
        .get()
        .and_then(|m| m.lock().ok().and_then(|m| m.get(id).cloned()))
        .ok_or(StatusCode::NOT_FOUND)?;
    let total = wav.len();
    let want = parse_range(req.headers().get(header::RANGE).and_then(|v| v.to_str().ok()));
    let Some((start, end)) = resolve_window(want, total) else {
        let mut r = empty(StatusCode::RANGE_NOT_SATISFIABLE);
        if let Ok(v) = format!("bytes */{total}").parse() {
            r.headers_mut().insert(header::CONTENT_RANGE, v);
        }
        return Ok(r);
    };
    let ranged = !matches!(want, Want::Full);
    tracing::debug!(target: "app_lib::karaoke", start, end, total, method = %req.method(), "karaoke stream request");
    let mut builder = Response::builder()
        .status(if ranged { StatusCode::PARTIAL_CONTENT } else { StatusCode::OK }.as_u16())
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_LENGTH, end - start + 1)
        .header(header::CONTENT_TYPE, "audio/wav");
    if ranged {
        builder = builder.header(header::CONTENT_RANGE, format!("bytes {start}-{end}/{total}"));
    }
    let body = if req.method() == Method::HEAD {
        Empty::<Bytes>::new().map_err(|e| match e {}).boxed()
    } else {
        let (tx, rx) = mpsc::channel::<Result<Bytes, io::Error>>(8);
        tauri::async_runtime::spawn(async move { pump_growing(wav, start, end, tx).await });
        let stream = futures_util::stream::unfold(rx, |mut rx| async move {
            rx.recv().await.map(|item| (item.map(Frame::data), rx))
        });
        BodyExt::boxed(StreamBody::new(stream))
    };
    builder.body(body).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
}

async fn pump_growing(
    wav: Arc<karaoke::stream::GrowingWav>,
    start: u64,
    end: u64,
    tx: mpsc::Sender<Result<Bytes, io::Error>>,
) {
    use tokio::io::{AsyncReadExt, AsyncSeekExt};
    let mut file = match tokio::fs::File::open(wav.path()).await {
        Ok(f) => f,
        Err(e) => {
            let _ = tx.send(Err(e)).await;
            return;
        }
    };
    let mut buf = vec![0u8; 256 * 1024];
    let mut pos = start;
    let mut waited = false;
    while pos <= end {
        let ready = wav.servable_from(pos);
        if ready == 0 {
            if wav.is_abandoned() || tx.is_closed() {
                return;
            }
            if !waited {
                waited = true;
                tracing::debug!(target: "app_lib::karaoke", at = pos, "karaoke stream: waiting for bytes");
            }
            // ponytail: a 50 ms poll, not a wakeup per write. Chunks land seconds apart.
            tokio::time::sleep(Duration::from_millis(50)).await;
            continue;
        }
        let n = ready.min(buf.len() as u64).min(end - pos + 1) as usize;
        let read = async {
            file.seek(io::SeekFrom::Start(pos)).await?;
            file.read_exact(&mut buf[..n]).await
        };
        if let Err(e) = read.await {
            let _ = tx.send(Err(e)).await;
            return;
        }
        if tx.send(Ok(Bytes::copy_from_slice(&buf[..n]))).await.is_err() {
            return;
        }
        pos += n as u64;
    }
}

fn empty(status: StatusCode) -> Response<ProxyBody> {
    let mut r = Response::new(Empty::<Bytes>::new().map_err(|e| match e {}).boxed());
    *r.status_mut() = status;
    r
}

async fn serve(req: Request<Incoming>) -> Result<Response<ProxyBody>, Infallible> {
    Ok(handle(req).await.unwrap_or_else(empty))
}

async fn handle(req: Request<Incoming>) -> Result<Response<ProxyBody>, StatusCode> {
    if !matches!(*req.method(), Method::GET | Method::HEAD) {
        return Err(StatusCode::METHOD_NOT_ALLOWED);
    }
    let (_, token) = ENDPOINT.get().ok_or(StatusCode::INTERNAL_SERVER_ERROR)?;
    if let Some(("k", id)) = route(req.uri().path(), token) {
        return serve_growing(&req, id).await;
    }
    let Some(("a", id)) = route(req.uri().path(), token) else {
        return Err(StatusCode::NOT_FOUND);
    };
    serve_audio_stream(&req, id).await
}

async fn serve_audio_stream(
    req: &Request<Incoming>,
    id: &str,
) -> Result<Response<ProxyBody>, StatusCode> {
    let reg = {
        let r = REGISTRY
            .get_or_init(|| Mutex::new(Registry { map: HashMap::new(), order: VecDeque::new() }))
            .lock()
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        r.map.get(id).cloned()
    }
    .ok_or(StatusCode::NOT_FOUND)?;

    let meta = meta_for(&reg).await?;

    let want = parse_range(req.headers().get(header::RANGE).and_then(|v| v.to_str().ok()));
    let Some((start, end)) = resolve_window(want, meta.total) else {
        // The only malformed-but-well-formed case: a range that starts past the end of the file.
        let mut r = empty(StatusCode::RANGE_NOT_SATISFIABLE);
        if let Ok(v) = format!("bytes */{}", meta.total).parse() {
            r.headers_mut().insert(header::CONTENT_RANGE, v);
        }
        return Ok(r);
    };

    let ranged = !matches!(want, Want::Full);
    let status = if ranged { StatusCode::PARTIAL_CONTENT } else { StatusCode::OK };
    let len = end - start + 1;

    let mut builder = Response::builder()
        .status(status.as_u16())
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_LENGTH, len);
    if let Some(ct) = meta.content_type.as_deref() {
        builder = builder.header(header::CONTENT_TYPE, ct);
    }
    if ranged {
        builder =
            builder.header(header::CONTENT_RANGE, format!("bytes {start}-{end}/{}", meta.total));
    }

    let body = if req.method() == Method::HEAD {
        Empty::<Bytes>::new().map_err(|e| match e {}).boxed()
    } else {
        // Pull upstream in a task and hand the bytes over a bounded channel: the client body then
        // holds only the receiver (Send + Sync, which `boxed` requires), and when mpv drops the
        // connection the receiver drops, the send fails, and the task stops fetching.
        let (tx, rx) = mpsc::channel::<Result<Bytes, io::Error>>(16);
        let pump = reg.clone();
        tauri::async_runtime::spawn(async move { pump_chunks(pump, start, end, tx).await });
        let stream = futures_util::stream::unfold(rx, |mut rx| async move {
            rx.recv().await.map(|item| (item.map(Frame::data), rx))
        });
        BodyExt::boxed(StreamBody::new(stream))
    };
    builder.body(body).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
}

/// The cached [`Meta`], probing upstream once per registration if nothing has learned it yet.
async fn meta_for(reg: &Registration) -> Result<Meta, StatusCode> {
    if let Some(m) = reg.meta.lock().ok().and_then(|g| g.clone()) {
        return Ok(m);
    }
    let m = probe(reg).await?;
    if let Ok(mut g) = reg.meta.lock() {
        *g = Some(m.clone());
    }
    Ok(m)
}

/// Ask upstream for a single byte (`bytes=0-0`) just to read the total length and content type off
/// the answer. `meta_for` keeps the result, so only the first connection to a registration pays it.
async fn probe(reg: &Registration) -> Result<Meta, StatusCode> {
    let resp = upstream_get(reg, 0, 0).await?;
    let status = resp.status();
    if status == reqwest::StatusCode::PARTIAL_CONTENT {
        let total = resp
            .headers()
            .get(header::CONTENT_RANGE)
            .and_then(|v| v.to_str().ok())
            .and_then(total_from_content_range)
            .ok_or(StatusCode::BAD_GATEWAY)?;
        Ok(Meta { total, content_type: content_type(&resp) })
    } else {
        // Anything but a 206 is a dead end here, including a 200 from a server that ignored the
        // range: every byte this proxy serves comes from a bounded range (`pump_chunks` accepts
        // only 206), so taking the whole-file answer would just move the failure from this handled
        // spot to an I/O error mid-body. Only googlevideo URLs are ever registered and those
        // honour ranges, so in practice this is an expired URL (they last ~6h) or a refusal. mpv
        // errors and the app re-resolves.
        tracing::debug!(status = %status, "audio proxy: upstream refused");
        Err(StatusCode::BAD_GATEWAY)
    }
}

/// A bounded upstream range request with the registration's headers. Range and content-encoding do
/// not mix: without the explicit `identity` reqwest offers gzip/br and the server could answer 200
/// with an encoded whole file, which is exactly the throttled shape this proxy exists to avoid.
fn upstream_request(reg: &Registration, start: u64, end: u64) -> reqwest::RequestBuilder {
    let mut req = crate::http::client()
        .get(&reg.url)
        .header(header::RANGE.as_str(), format!("bytes={start}-{end}"))
        .header(header::ACCEPT_ENCODING.as_str(), "identity");
    for (k, v) in &reg.headers {
        req = req.header(k.as_str(), v.as_str());
    }
    req
}

async fn upstream_get(
    reg: &Registration,
    start: u64,
    end: u64,
) -> Result<reqwest::Response, StatusCode> {
    let sent = no_stall(upstream_request(reg, start, end).send()).await.map_err(|e| {
        tracing::debug!(error = %e, "audio proxy: upstream stalled");
        StatusCode::GATEWAY_TIMEOUT
    })?;
    sent.map_err(|e| {
        tracing::debug!(error = %e, "audio proxy: upstream failed");
        StatusCode::BAD_GATEWAY
    })
}

fn content_type(resp: &reqwest::Response) -> Option<String> {
    resp.headers().get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).map(str::to_owned)
}

fn total_from_content_range(value: &str) -> Option<u64> {
    // `bytes 0-0/122414474`, or `bytes 0-0/*` when the length is unknown.
    value.rsplit_once('/')?.1.trim().parse().ok()
}

/// The last byte to ask for in a chunk that starts at `pos`, clamped to the window's last byte.
fn chunk_end(pos: u64, end: u64) -> u64 {
    (pos + CHUNK - 1).min(end)
}

/// Walk `pos` to `end` inclusive in bounded upstream ranges, forwarding each response's bytes into
/// the channel. Ends when the window is done or the receiver is gone (a seek dropped the
/// connection), which is also what cancels the in-flight upstream request.
///
/// One log line per piece: how fast it came and how it ended. A link that downloads slower than it
/// plays (#956) shows up here as pieces under the bitrate (itag 774 is ~32 KiB/s, 251 ~18) long
/// before anything fails.
async fn pump_chunks(
    reg: Arc<Registration>,
    start: u64,
    end: u64,
    tx: mpsc::Sender<Result<Bytes, io::Error>>,
) {
    let mut pos = start;
    while pos <= end {
        let last = chunk_end(pos, end);
        let began = Instant::now();
        let (mut bytes, mut ttfb_ms) = (0u64, None);
        let ended = pump_piece(&reg, pos, last, &tx, &mut bytes, &mut ttfb_ms).await;
        let secs = began.elapsed().as_secs_f64();
        tracing::debug!(
            at = pos,
            bytes,
            of = last - pos + 1,
            ms = (secs * 1000.0) as u64,
            ttfb_ms,
            kib_s = (bytes as f64 / 1024.0 / secs.max(0.001)) as u64,
            ended = ?ended,
            "audio proxy: piece"
        );
        if ended != Ended::Done {
            return;
        }
        pos = last + 1;
    }
}

/// How one upstream piece ended, for its log line.
#[derive(Debug, PartialEq, Eq)]
enum Ended {
    Done,
    /// [`STALL`] passed with no progress, waiting for the answer or for the next bytes.
    Stalled,
    Upstream(String),
    /// mpv hung up: a seek, a track change, or the app closing.
    ClientGone,
}

/// Fetch `pos..=last` and forward it, counting what arrived. An error is passed on to mpv, which
/// reconnects or fails the track.
async fn pump_piece(
    reg: &Registration,
    pos: u64,
    last: u64,
    tx: &mpsc::Sender<Result<Bytes, io::Error>>,
    bytes: &mut u64,
    ttfb_ms: &mut Option<u64>,
) -> Ended {
    let began = Instant::now();
    let resp = match no_stall(upstream_request(reg, pos, last).send()).await {
        Ok(Ok(r)) if r.status() == reqwest::StatusCode::PARTIAL_CONTENT => r,
        Ok(Ok(r)) => {
            let e = format!("audio proxy: upstream status {}", r.status());
            let _ = tx.send(Err(io::Error::other(e.clone()))).await;
            return Ended::Upstream(e);
        }
        Ok(Err(e)) => {
            let ended = Ended::Upstream(e.to_string());
            let _ = tx.send(Err(io::Error::other(e))).await;
            return ended;
        }
        Err(e) => {
            let _ = tx.send(Err(e)).await;
            return Ended::Stalled;
        }
    };
    *ttfb_ms = Some(began.elapsed().as_millis() as u64);
    let mut body = resp.bytes_stream();
    loop {
        let (item, ended) = match no_stall(body.next()).await {
            Ok(Some(Ok(b))) => {
                *bytes += b.len() as u64;
                (Ok(b), None)
            }
            Ok(Some(Err(e))) => {
                let ended = Ended::Upstream(e.to_string());
                (Err(io::Error::other(e)), Some(ended))
            }
            Ok(None) => return Ended::Done,
            Err(e) => (Err(e), Some(Ended::Stalled)),
        };
        if tx.send(item).await.is_err() {
            return Ended::ClientGone; // stop pulling and drop the connection upstream
        }
        if let Some(ended) = ended {
            return ended;
        }
    }
}

/// What the client asked for, once parsed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Want {
    /// No `Range` header, or one this proxy does not understand: the whole file.
    Full,
    /// `bytes=X-`
    From(u64),
    /// `bytes=X-Y`
    Bounded(u64, u64),
    /// `bytes=-N` (the last N bytes)
    Suffix(u64),
}

fn parse_range(value: Option<&str>) -> Want {
    let Some(v) = value else { return Want::Full };
    let Some(spec) = v.strip_prefix("bytes=") else { return Want::Full };
    // A multi-range request is legal but nothing here (or in ffmpeg) sends one; take the first.
    let spec = spec.split(',').next().unwrap_or(spec).trim();
    let Some((a, b)) = spec.split_once('-') else { return Want::Full };
    let (a, b) = (a.trim(), b.trim());
    if a.is_empty() {
        return match b.parse() {
            Ok(n) => Want::Suffix(n),
            Err(_) => Want::Full,
        };
    }
    let Ok(start) = a.parse() else { return Want::Full };
    if b.is_empty() {
        Want::From(start)
    } else {
        match b.parse::<u64>() {
            Ok(end) if end >= start => Want::Bounded(start, end),
            _ => Want::Full,
        }
    }
}

/// The inclusive window to serve for `want`, or `None` when the request cannot be satisfied.
fn resolve_window(want: Want, total: u64) -> Option<(u64, u64)> {
    if total == 0 {
        return None;
    }
    match want {
        Want::Full => Some((0, total - 1)),
        Want::From(s) => (s < total).then_some((s, total - 1)),
        Want::Bounded(s, e) => (s < total).then(|| (s, e.min(total - 1))),
        Want::Suffix(n) => (n > 0).then(|| (total.saturating_sub(n), total - 1)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_right_token_and_kind_route() {
        assert_eq!(id_from("/abc/a/deadbeef", "abc"), Some("deadbeef"));
        assert_eq!(id_from("/wrong/a/deadbeef", "abc"), None);
        assert_eq!(id_from("/abc/x/deadbeef", "abc"), None);
        assert_eq!(id_from("/abc/a/", "abc"), None);
        assert_eq!(id_from("/abc/a", "abc"), None);
        assert_eq!(route("/abc/k/beef", "abc"), Some(("k", "beef")));
        assert_eq!(id_from("/abc/k/beef", "abc"), None, "a stream id is not an audio one");
    }

    #[test]
    fn ranges_parse_the_ways_ffmpeg_sends_them() {
        assert_eq!(parse_range(None), Want::Full);
        assert_eq!(parse_range(Some("bytes=0-")), Want::From(0));
        assert_eq!(parse_range(Some("bytes=1234-")), Want::From(1234));
        assert_eq!(parse_range(Some("bytes=10-19")), Want::Bounded(10, 19));
        assert_eq!(parse_range(Some("bytes=0-0")), Want::Bounded(0, 0));
        assert_eq!(parse_range(Some("bytes=-500")), Want::Suffix(500));
        // Anything unusable is treated as no range, per the spec's ignore-unknown rule.
        assert_eq!(parse_range(Some("items=0-")), Want::Full);
        assert_eq!(parse_range(Some("bytes=oops")), Want::Full);
        assert_eq!(parse_range(Some("bytes=19-10")), Want::Full);
    }

    #[test]
    fn windows_clamp_and_reject() {
        assert_eq!(resolve_window(Want::Full, 1000), Some((0, 999)));
        assert_eq!(resolve_window(Want::From(0), 1000), Some((0, 999)));
        assert_eq!(resolve_window(Want::From(500), 1000), Some((500, 999)));
        assert_eq!(resolve_window(Want::Bounded(0, 5000), 1000), Some((0, 999)));
        assert_eq!(resolve_window(Want::Suffix(100), 1000), Some((900, 999)));
        assert_eq!(resolve_window(Want::From(1000), 1000), None);
        assert_eq!(resolve_window(Want::Suffix(0), 1000), None);
        assert_eq!(resolve_window(Want::Full, 0), None);
    }

    /// The chunks have to tile the window exactly: no gap to stall on, no overlap to duplicate.
    #[test]
    fn chunks_tile_the_window() {
        assert_eq!(chunk_end(0, 10 * 1024 * 1024), CHUNK - 1);
        assert_eq!(chunk_end(CHUNK, 10 * 1024 * 1024), 2 * CHUNK - 1);
        // Last chunk is clamped to the window's inclusive last byte, not one before it.
        assert_eq!(chunk_end(8 * 1024 * 1024, 10 * 1024 * 1024), 10 * 1024 * 1024);
        assert_eq!(chunk_end(0, 99), 99);

        let mut pos = 0u64;
        let end = 9 * 1024 * 1024 + 123;
        let mut seen = 0u64;
        while pos <= end {
            let last = chunk_end(pos, end);
            assert!(last <= end);
            seen += last - pos + 1;
            pos = last + 1;
        }
        assert_eq!(pos, end + 1);
        assert_eq!(seen, end + 1);
    }

    /// A loopback upstream answering every request with `head`, then `body`.
    fn upstream(head: &'static str, body: Vec<u8>) -> Registration {
        use std::io::{Read, Write};
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let url = format!("http://{}/videoplayback", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for mut conn in listener.incoming().flatten() {
                let _ = conn.read(&mut [0u8; 4096]); // the request, whole on loopback
                let len = body.len();
                let _ = conn.write_all(
                    format!("{head}Content-Length: {len}\r\nConnection: close\r\n\r\n").as_bytes(),
                );
                let _ = conn.write_all(&body);
            }
        });
        Registration {
            url,
            headers: HashMap::new(),
            meta: Mutex::new(None),
            lan_hits: Default::default(),
        }
    }

    /// Each piece's log line says how it ended (#956), so these are the cases a report has to tell
    /// apart. A stall takes [`STALL`] to show and is not waited out here.
    #[tokio::test]
    async fn a_piece_says_how_it_ended() {
        let ok = upstream(
            "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-9/10\r\n",
            vec![7; 10],
        );
        let (tx, mut rx) = mpsc::channel(16);
        let (mut bytes, mut ttfb_ms) = (0, None);
        assert_eq!(pump_piece(&ok, 0, 9, &tx, &mut bytes, &mut ttfb_ms).await, Ended::Done);
        assert_eq!(bytes, 10);
        assert!(ttfb_ms.is_some());
        let mut got = 0;
        while let Ok(item) = rx.try_recv() {
            got += item.unwrap().len();
        }
        assert_eq!(got, 10, "every byte reached mpv");

        // mpv hung up, a seek or a skip: stop pulling.
        drop(rx);
        assert_eq!(pump_piece(&ok, 0, 9, &tx, &mut 0, &mut None).await, Ended::ClientGone);

        let refused = upstream("HTTP/1.1 403 Forbidden\r\n", Vec::new());
        let (tx, mut rx) = mpsc::channel(16);
        let ended = pump_piece(&refused, 0, 9, &tx, &mut 0, &mut None).await;
        assert!(matches!(&ended, Ended::Upstream(e) if e.contains("403")), "{ended:?}");
        assert!(rx.recv().await.unwrap().is_err(), "mpv hears it, to reconnect or fail the track");
    }

    #[test]
    fn total_is_read_from_content_range() {
        assert_eq!(total_from_content_range("bytes 0-0/122414474"), Some(122414474));
        assert_eq!(total_from_content_range("bytes 0-0/*"), None);
        assert_eq!(total_from_content_range("nonsense"), None);
    }

    #[test]
    fn test_is_private_ip() {
        assert!(is_private_ip("127.0.0.1".parse().unwrap()));
        assert!(is_private_ip("::1".parse().unwrap()));
        assert!(is_private_ip("10.0.0.1".parse().unwrap()));
        assert!(is_private_ip("172.16.0.1".parse().unwrap()));
        assert!(is_private_ip("192.168.1.1".parse().unwrap()));
        assert!(is_private_ip("169.254.1.1".parse().unwrap()));
        assert!(is_private_ip("fe80::1".parse().unwrap()));
        assert!(!is_private_ip("8.8.8.8".parse().unwrap()));
        assert!(!is_private_ip("1.1.1.1".parse().unwrap()));
    }

    #[test]
    fn a_vpn_address_is_not_on_the_devices_network() {
        let ip = |s: &str| s.parse::<Ipv4Addr>().unwrap();
        assert!(same_network(ip("192.168.1.10"), ip("192.168.1.42")));
        assert!(!same_network(ip("10.8.0.2"), ip("192.168.1.42")));
    }
}
