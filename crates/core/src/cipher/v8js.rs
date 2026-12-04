//! The cipher's [`JsEngine`] on V8 (deno_core), no webview: player.js runs in a bare isolate on a
//! V8 thread of its own. The Tauri app still defaults to its hidden webview (`LIMUSIC_CIPHER=v8`
//! picks this one); a front-end without webviews has only this.
//!
//! Threading follows `potoken::botguard`: `JsRuntime` is `!Send`, so it lives on one process-wide
//! thread started by [`crate::v8thread`] and is driven over a channel. That thread holds at most
//! one isolate, because V8 asserts isolates on a thread are dropped in reverse creation order.
//! Commands run in the order they are sent, which is the ordering [`JsContext`] promises.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use deno_core::{serde_v8, v8, JsRuntime, PollEventLoopOptions, RuntimeOptions};
use futures_util::future::BoxFuture;
use serde_json::Value;
use tokio::sync::{mpsc, oneshot};

use super::{JsContext, JsEngine};

/// The browser globals player.js reads while it loads. Without `document`, `navigator`,
/// `location.hostname` or `XMLHttpRequest.prototype` its IIFE throws partway through (measured on
/// 21c1f4b5 and e7620c75) and never reaches the exports spliced into its end. Their values do not
/// matter to sig or `n`; the rest of `location` is there so a player reading `href` next year
/// still loads. `window` is the global object, as on the webview's harness page, so the
/// `window._cipherSigFunc` the deobfuscator calls is the same name on both engines.
const HARNESS_JS: &str = "globalThis.window=globalThis;globalThis.self=globalThis;\
var _yt_player={};\
globalThis.document={};\
globalThis.navigator={userAgent:'Mozilla/5.0'};\
globalThis.location={href:'https://www.youtube.com/',protocol:'https:',host:'www.youtube.com',\
hostname:'www.youtube.com',origin:'https://www.youtube.com',pathname:'/',search:'',hash:''};\
globalThis.XMLHttpRequest=function(){};XMLHttpRequest.prototype={};";

enum Cmd {
    /// Build a fresh isolate over [`HARNESS_JS`], replacing whatever is live.
    Create { reply: oneshot::Sender<Result<(u64, v8::IsolateHandle), String>> },
    /// Run a script in isolate `generation`. With a `reply`, send back the JSON of its value,
    /// after awaiting it when `wait` is set; without one, log a failure and move on.
    Run { generation: u64, js: String, wait: bool, reply: Option<oneshot::Sender<Reply>> },
    /// Free isolate `generation`, if it is still the live one.
    Destroy { generation: u64 },
}

type Reply = Result<Value, String>;

/// The generation of the isolate the thread holds, 0 for none. Two resolves at once can each
/// build one, and the second build drops the first's isolate; this is how its context finds out.
static LIVE: AtomicU64 = AtomicU64::new(0);

/// The cipher's V8 thread, started on first use and kept for the life of the process.
fn host() -> &'static mpsc::UnboundedSender<Cmd> {
    static HOST: OnceLock<mpsc::UnboundedSender<Cmd>> = OnceLock::new();
    HOST.get_or_init(|| {
        let (tx, mut rx) = mpsc::unbounded_channel::<Cmd>();
        // If the thread cannot start, `rx` drops with it and every send fails, which `create`
        // reports as an error: the deobfuscator then degrades like a webview that would not build.
        crate::v8thread::spawn("cipher-v8", move || {
            let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_all().build() else {
                return;
            };
            rt.block_on(async move {
                let mut generation = 0_u64;
                let mut live: Option<(u64, JsRuntime)> = None;
                while let Some(cmd) = rx.recv().await {
                    match cmd {
                        Cmd::Create { reply } => {
                            LIVE.store(0, Ordering::SeqCst);
                            drop(live.take()); // never two isolates at once (module docs)
                            generation += 1;
                            match new_runtime() {
                                Ok(mut js) => {
                                    let handle = js.v8_isolate().thread_safe_handle();
                                    live = Some((generation, js));
                                    LIVE.store(generation, Ordering::SeqCst);
                                    // A failed send: the caller gave up, so the isolate drops here.
                                    if reply.send(Ok((generation, handle))).is_err() {
                                        LIVE.store(0, Ordering::SeqCst);
                                        live = None;
                                    }
                                }
                                Err(e) => {
                                    let _ = reply.send(Err(e));
                                }
                            }
                        }
                        Cmd::Run { generation: g, js, wait, reply } => {
                            let Some((_, rt)) =
                                live.as_mut().filter(|(live_gen, _)| *live_gen == g)
                            else {
                                if let Some(reply) = reply {
                                    let _ = reply.send(Err("cipher isolate is gone".into()));
                                }
                                continue;
                            };
                            match reply {
                                Some(reply) => {
                                    let _ = reply.send(run(rt, js, wait).await);
                                }
                                None => {
                                    if let Err(e) = rt.execute_script("<cipher>", js) {
                                        tracing::warn!(error = %e, "cipher script threw (v8)");
                                    }
                                }
                            }
                        }
                        Cmd::Destroy { generation: g } => {
                            if live.as_ref().is_some_and(|(live_gen, _)| *live_gen == g) {
                                LIVE.store(0, Ordering::SeqCst);
                                live = None;
                            }
                        }
                    }
                }
            });
        });
        tx
    })
}

fn new_runtime() -> Result<JsRuntime, String> {
    let mut js = JsRuntime::try_new(RuntimeOptions::default()).map_err(|e| e.to_string())?;
    js.execute_script("<harness>", HARNESS_JS).map_err(|e| e.to_string())?;
    Ok(js)
}

async fn run(rt: &mut JsRuntime, js: String, wait: bool) -> Reply {
    let mut value = rt.execute_script("<cipher>", js).map_err(|e| e.to_string())?;
    if wait {
        let resolved = rt.resolve(value);
        value = rt
            .with_event_loop_promise(resolved, PollEventLoopOptions::default())
            .await
            .map_err(|e| e.to_string())?;
    }
    let scope = &mut rt.handle_scope();
    let local = v8::Local::new(scope, value);
    serde_v8::from_v8::<Value>(scope, local).map_err(|e| e.to_string())
}

/// The cipher's [`JsEngine`] on V8.
// shortcut: one isolate per process, so a second `create` replaces the first whatever its label;
// the deobfuscator only ever holds one. Keep a stack of isolates if a second user appears.
pub struct V8Js;

impl JsEngine for V8Js {
    fn create<'a>(&'a self, _label: &'a str) -> BoxFuture<'a, Result<Arc<dyn JsContext>, String>> {
        Box::pin(async move {
            let (reply, rx) = oneshot::channel();
            host().send(Cmd::Create { reply }).map_err(|_| "cipher V8 thread unavailable")?;
            let (generation, isolate) = rx.await.map_err(|_| "cipher V8 thread stopped")??;
            Ok(Arc::new(V8Context { generation, isolate, alive: Arc::new(AtomicBool::new(true)) })
                as Arc<dyn JsContext>)
        })
    }
}

struct V8Context {
    generation: u64,
    isolate: v8::IsolateHandle,
    /// False once destroyed or timed out. Replaced reads through [`LIVE`].
    alive: Arc<AtomicBool>,
}

impl V8Context {
    async fn call(&self, js: String, wait: bool, timeout: Duration) -> Reply {
        if !self.exists() {
            return Err("cipher isolate is gone".into());
        }
        let (reply, rx) = oneshot::channel();
        let cmd = Cmd::Run { generation: self.generation, js, wait, reply: Some(reply) };
        host().send(cmd).map_err(|_| "cipher V8 thread gone")?;
        // A script that never returns would hold the thread, and every isolate after this one,
        // for good. The watchdog is a task of its own so it still fires when the caller gives up
        // first (a skipped track). It kills the script and the isolate; `exists()` then reads
        // false and the deobfuscator rebuilds.
        let (isolate, generation, alive) =
            (self.isolate.clone(), self.generation, self.alive.clone());
        let watchdog = tokio::spawn(async move {
            match tokio::time::timeout(timeout, rx).await {
                Ok(r) => r.map_err(|_| "cipher V8 thread gone".to_owned())?,
                Err(_) => {
                    alive.store(false, Ordering::Relaxed);
                    isolate.terminate_execution();
                    let _ = host().send(Cmd::Destroy { generation });
                    Err(format!("timed out after {timeout:?}"))
                }
            }
        });
        watchdog.await.map_err(|e| e.to_string())?
    }
}

impl JsContext for V8Context {
    fn exists(&self) -> bool {
        self.alive.load(Ordering::Relaxed) && LIVE.load(Ordering::SeqCst) == self.generation
    }

    fn eval(&self, js: &str) -> Result<(), String> {
        if !self.exists() {
            return Err("cipher isolate is gone".into());
        }
        let cmd =
            Cmd::Run { generation: self.generation, js: js.to_owned(), wait: false, reply: None };
        host().send(cmd).map_err(|_| "cipher V8 thread gone".into())
    }

    fn eval_json(&self, js: String, timeout: Duration) -> BoxFuture<'_, Result<Value, String>> {
        Box::pin(self.call(js, false, timeout))
    }

    fn call_async<'a>(
        &'a self,
        expr: &'a str,
        timeout: Duration,
    ) -> BoxFuture<'a, Result<Value, String>> {
        Box::pin(self.call(expr.to_owned(), true, timeout))
    }

    fn destroy(&self) -> Result<(), String> {
        if self.alive.swap(false, Ordering::Relaxed) {
            let _ = host().send(Cmd::Destroy { generation: self.generation });
        }
        Ok(())
    }
}

impl Drop for V8Context {
    fn drop(&mut self) {
        let _ = self.destroy();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: Duration = Duration::from_secs(5);
    /// The tests share the process's one cipher isolate, and a `create` replaces it.
    static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    /// The deobfuscator's whole protocol against a saved player.js, on V8, with outputs that
    /// WebKitGTK (the engine the Tauri app deciphers with today) gave for the same player and
    /// inputs. A rotation never invalidates this: it pins one player, not the current one.
    ///
    /// The player is YouTube's file, 3 MB, so it is not in the repo. The app saves the ones it
    /// fetches under its data dir's `cipher_cache/` and drops them as players rotate, so keep a
    /// copy of `player_21c1f4b5.js` somewhere and point this at it:
    ///
    ///   LIMUSIC_PLAYER_JS=/path/to/player_21c1f4b5.js \
    ///     cargo test -p limusic-core deciphers_a_saved_player -- --ignored
    #[tokio::test]
    #[ignore = "needs a saved player.js (LIMUSIC_PLAYER_JS)"]
    async fn deciphers_a_saved_player_like_webkit() {
        let _serial = SERIAL.lock().await;
        let path = std::env::var("LIMUSIC_PLAYER_JS").expect("set LIMUSIC_PLAYER_JS");
        let player = &std::fs::read_to_string(path).expect("read LIMUSIC_PLAYER_JS");
        let cfg = super::super::config::PlayerConfig {
            sts: Some(20787),
            sig_expr: "Kl(32,7392,INPUT)".into(),
            n_class: "nn".into(),
        };
        let cx = V8Js.create("test").await.unwrap();
        let injected = super::super::extractor::build_injection(player, Some(&cfg));
        super::super::CipherDeobfuscator::load_player(&*cx, &injected).await.unwrap();
        for probe in ["__n_ok", "__sig_ok"] {
            let ok = cx.eval_json(format!("window.{probe}?true:false"), T).await.unwrap();
            assert_eq!(ok, Value::Bool(true), "{probe}");
        }

        let call =
            |f: &str, arg: &str| format!("String(window.{f}({}))", super::super::js_string(arg));
        for (input, want) in [
            ("grut12Abc_-", "I94slGTJB"),
            ("Q8bU7lKD2Xn_4jYw", "AKNXmLPVoUTUR9"),
            ("0123456789abcdefgh", "qb9yD3SXFQG2tQGj"),
        ] {
            let got = cx.eval_json(call("_nTransformFunc", input), T).await.unwrap();
            assert_eq!(got, Value::String(want.into()), "n({input})");
        }
        for (input, want) in [
            (
                "AOq0QJ8wRQIhAKt3uN5qD7Xb2_rWjVv1xYz0kLm9nOp4QrStUvWxYz012345AiB6cDeFgHiJkLmNoPqRsTuVwXyZ0123456789abcdefgh==",
                "0QJ8wRQIhAKt3uN5qD7Xb2_rWjVv1xYz0kLm9nOp4QrStUvWxYz012345AiB6cDeFgHiJkLmNoPqRsTuVwXyZ01234567=9abcdefgh=",
            ),
            (
                "ZZq0QJ8wRgIhAMn4pQ7rSt9uVwXyZ0aBcDeFgHiJkLmNoPqRsTuVwXy1AiEAz9yXwVuTsRqPoNmLkJiHgFeDcBa0123456789_-AbCdEfGh",
                "0QJ8wRgIhAMn4pQ7rSt9uVwXyZ0aBcDeFgHiJkLmNoPqRsTuVwXy1AiEAz9yXwVuTsRqPoNmLkJiHgFeDcBa01234567h9_-AbCdEfG",
            ),
        ] {
            let got = cx.eval_json(call("_cipherSigFunc", input), T).await.unwrap();
            assert_eq!(got, Value::String(want.into()), "sig({input})");
        }
        cx.destroy().unwrap();
        assert!(!cx.exists());
    }

    /// A runaway script must not take the thread with it: the call times out, the isolate is
    /// terminated, and the next context works.
    #[tokio::test]
    async fn a_hung_script_is_terminated_and_the_next_context_works() {
        let _serial = SERIAL.lock().await;
        let cx = V8Js.create("test").await.unwrap();
        let err = cx.eval_json("while(true){}".into(), Duration::from_millis(300)).await;
        assert!(err.is_err());
        assert!(!cx.exists(), "a timed-out context must read as gone so it gets rebuilt");

        // The caller gives up before the deadline and drops the context: the watchdog still has
        // to free the thread, or the next create waits forever.
        let cx = V8Js.create("test").await.unwrap();
        let hung = cx.eval_json("while(true){}".into(), Duration::from_millis(300));
        assert!(tokio::time::timeout(Duration::from_millis(50), hung).await.is_err());
        drop(cx);
        let next = tokio::time::timeout(T, V8Js.create("test")).await;
        assert!(next.is_ok_and(|r| r.is_ok()), "the thread stayed stuck behind a dropped call");

        let cx = V8Js.create("test").await.unwrap();
        assert_eq!(cx.eval_json("6*7".into(), T).await.unwrap(), serde_json::json!(42));
        assert_eq!(cx.eval_json("undefined".into(), T).await.unwrap(), Value::Null);
        let awaited = cx.call_async("Promise.resolve({a:[1,'b']})", T).await.unwrap();
        assert_eq!(awaited, serde_json::json!({ "a": [1, "b"] }));
    }

    /// Two builds racing: the second drops the first's isolate, and the first must know it.
    #[tokio::test]
    async fn a_replaced_context_reads_as_gone() {
        let _serial = SERIAL.lock().await;
        let a = V8Js.create("test").await.unwrap();
        let b = V8Js.create("test").await.unwrap();
        assert!(!a.exists());
        assert!(a.eval("1").is_err());
        assert!(b.exists());
        drop(a); // its destroy must not take b's isolate with it
        assert_eq!(b.eval_json("1+1".into(), T).await.unwrap(), serde_json::json!(2));
    }
}

/// Live: one anonymous WEB_REMIX resolve with V8 doing the deciphering and every other client
/// off, so nothing else can answer for it, then the URL read the way the app reads it. Hits live
/// YouTube (visitorData, BotGuard, player.js, one `/player`, two range reads), so `#[ignore]`d.
///
///   cargo test -p limusic-core v8_cipher_stream_plays -- --ignored --nocapture
#[cfg(test)]
mod live {
    use std::collections::HashSet;
    use std::sync::Arc;

    use innertube::{AudioQuality, Clients, InnerTube, Session, STREAM_FALLBACK_ORDER};

    use super::V8Js;
    use crate::cipher::{CipherDeobfuscator, PlayerConfigStore};
    use crate::orchestrator::Orchestrator;
    use crate::potoken::PoTokenGenerator;

    #[tokio::test]
    #[ignore = "hits live YouTube"]
    async fn v8_cipher_stream_plays() {
        let video_id = std::env::var("LIMUSIC_VIDEO_ID").unwrap_or_else(|_| "PtHEr7siapo".into());
        let dir = std::env::temp_dir().join(format!("limusic-v8-cipher-{}", std::process::id()));
        let vd = InnerTube::new(Session::default(), None).unwrap().fetch_visitor_data().await;
        let session =
            Session { visitor_data: Some(vd.expect("visitorData")), ..Session::default() };
        let it = InnerTube::new(session, None).unwrap();

        let config = Arc::new(PlayerConfigStore::new(&dir));
        config.refresh_rate_limited().await; // the registries, so today's player has a config
        let cipher = Arc::new(CipherDeobfuscator::new(Arc::new(V8Js), &dir, config));
        let db = Arc::new(crate::db::Db::open(std::path::Path::new(":memory:")).unwrap());
        let orch =
            Orchestrator::new(it, Clients::bundled(), cipher, Arc::new(PoTokenGenerator::new(db)));
        let off: HashSet<String> = STREAM_FALLBACK_ORDER.iter().map(|s| s.to_string()).collect();
        let data = orch.resolve(&video_id, false, AudioQuality::High, &off).await.expect("resolve");
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(
            data.stream_client, "WEB_REMIX",
            "answered by the net, not the deciphered client"
        );

        // The opening and the tail, as the orchestrator validates a direct client's URL: a wrong
        // signature or `n` answers 403, or serves the opening only.
        let clen = data.stream_url.split(['?', '&']).find_map(|kv| kv.strip_prefix("clen="));
        let clen: u64 = clen.and_then(|n| n.parse().ok()).expect("clen");
        let http = reqwest::Client::new();
        for range in ["bytes=0-1023".to_owned(), format!("bytes={}-{}", clen - 256, clen - 1)] {
            let mut req = http.get(&data.stream_url).header("Range", &range);
            for (k, v) in &data.headers {
                req = req.header(k, v);
            }
            let status = req.send().await.expect("range read").status();
            println!("{range}: {status}");
            assert_eq!(status, reqwest::StatusCode::PARTIAL_CONTENT, "{range}");
        }

        // And four seconds of it decoded by mpv, when the mpv binary is around.
        let mut mpv = std::process::Command::new("mpv");
        mpv.args(["--no-config", "--no-video", "--ao=null", "--length=4", "--really-quiet"]);
        if let Some(ua) = data.headers.get("User-Agent") {
            mpv.arg(format!("--user-agent={ua}"));
        }
        match mpv.arg(&data.stream_url).status() {
            Ok(s) => assert!(s.success(), "mpv could not play the deciphered stream: {s}"),
            Err(e) => println!("mpv not run: {e}"),
        }
    }
}
