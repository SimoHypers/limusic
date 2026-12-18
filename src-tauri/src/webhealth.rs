//! Notices a main or mini window whose web process died or hung, says so in `limusic.log`, and
//! gives the window back (#807).
//!
//! "The window froze, music kept playing" only says this process and mpv are fine. Four different
//! failures look like that from outside, and before this none of them wrote a line:
//!
//! 1. the web process died (crash, OOM kill, fd exhaustion): `web-process-terminated`;
//! 2. it is alive with its main thread stuck: `is-web-process-responsive` goes false, which WebKit
//!    mostly checks while it waits on input, so an untouched window may only trip it on a click;
//! 3. it runs but no frame reaches the screen: the page's own frame probe (`ui/src/lib/errlog.ts`);
//! 4. this process's GTK main thread is blocked: the stamp the health thread posts every 5 s.
//!
//! 1 and 2 reload the page at the app root, at most [`Budget::MAX`] times per window in
//! [`Budget::WINDOW`], and leave a [`WebRecovery`] for the page to tell the user about: a reload is
//! a fallback and is never silent. `LIMUSIC_WEB_RECOVERY=0` keeps the logging and drops the reload
//! and the kill, so a stuck process can be captured with `ui/perf/freezedump.sh` or gdb.
//!
//! Everything here is Linux (WebKitGTK) except the recovery slot and its command, which exist on
//! every platform so the page needs no platform check. Off Linux the slot simply stays empty.

use std::sync::Mutex;

use serde::Serialize;

/// Why a window was reloaded, for the notice the page shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum RecoveryReason {
    /// The web process crashed or went over its memory limit.
    Crashed,
    /// It stopped responding and was killed here.
    Unresponsive,
}

/// The last reload, waiting for the main window's page to pick it up.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WebRecovery {
    pub reason: RecoveryReason,
    /// The window's label, `main` or `mini`.
    pub window: String,
}

/// One slot in managed state, latest wins. Filled before the page is reloaded, so the reloaded
/// page's first `take_web_recovery` cannot miss it.
#[derive(Default)]
pub struct RecoverySlot(Mutex<Option<WebRecovery>>);

impl RecoverySlot {
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub fn put(&self, r: WebRecovery) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = Some(r);
    }

    pub fn take(&self) -> Option<WebRecovery> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).take()
    }
}

#[cfg(target_os = "linux")]
pub use linux::{log_fd_limit, spawn, watch};

#[cfg(target_os = "linux")]
mod linux {
    use std::cell::{Cell, RefCell};
    use std::collections::{HashMap, VecDeque};
    use std::fmt::Write as _;
    use std::rc::Rc;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Arc, LazyLock};
    use std::time::{Duration, Instant};

    use gtk::glib::{self, prelude::*};
    use tauri::{AppHandle, Emitter, Manager};
    use webkit2gtk::{WebProcessTerminationReason, WebView, WebViewExt};

    use super::{RecoveryReason, RecoverySlot, WebRecovery};

    /// The first health line, then one every [`HEALTH_EVERY`].
    const HEALTH_FIRST: Duration = Duration::from_secs(120);
    const HEALTH_EVERY: Duration = Duration::from_secs(15 * 60);
    /// How often the health thread wakes, and posts a stamp to the GTK main thread.
    const TICK: Duration = Duration::from_secs(5);
    /// A stamp that has not run for this long is a stalled GTK main thread.
    const STALL: Duration = Duration::from_secs(10);
    /// How long a web process may stay unresponsive before it is killed and the page reloaded.
    const HUNG: Duration = Duration::from_secs(15);
    /// A WebKit process holding more fds than this gets its fds bucketed by kind in the line.
    const MANY_FDS: usize = 1000;
    /// How far up the parent chain a WebKit process may sit from us (bwrap goes in between).
    const MAX_HOPS: usize = 4;

    fn uptime_min() -> u64 {
        crate::uptime().map_or(0, |d| d.as_secs() / 60)
    }

    /// Off with `LIMUSIC_WEB_RECOVERY=0`: no reload, no kill, the logging stays.
    fn recovery_enabled() -> bool {
        std::env::var("LIMUSIC_WEB_RECOVERY").as_deref() != Ok("0")
    }

    /// Logs the open-file limit once. `raise_fd_limit` runs before logging exists, so its own
    /// line never reaches the file, and a freeze from fd exhaustion is judged against this.
    pub fn log_fd_limit() {
        let mut lim = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
        // SAFETY: takes a pointer to a live, fully initialised `rlimit`.
        if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut lim) } == 0 {
            tracing::info!(soft = lim.rlim_cur, hard = lim.rlim_max, "open-file limit");
        }
    }

    // --- The health thread -----------------------------------------------------------------------

    /// When the last stamp ran on the GTK main thread, in ms since [`EPOCH`].
    static RAN_MS: AtomicU64 = AtomicU64::new(0);
    static EPOCH: LazyLock<Instant> = LazyLock::new(Instant::now);

    fn now_ms() -> u64 {
        EPOCH.elapsed().as_millis() as u64
    }

    /// Starts the health thread: a plain std thread, so it still logs while the GTK main thread
    /// or the async runtime is stuck. Health lines at 2 min and then every 15; a stamp posted to
    /// the GTK main thread every 5 s, and a warning when one has waited over 10 s. `Instant` is
    /// monotonic and stops across a suspend, so a resume does not read as a stall.
    pub fn spawn(app: AppHandle) {
        let res = std::thread::Builder::new().name("webhealth".into()).spawn(move || {
            let _ = *EPOCH;
            let mut next_health = Instant::now() + HEALTH_FIRST;
            // When the stamp waiting to run was posted, in ms since EPOCH.
            let mut posted: Option<u64> = None;
            let mut stalled = false;
            loop {
                std::thread::sleep(TICK);
                let now = now_ms();
                if let Some(at) = posted {
                    let ran = RAN_MS.load(Ordering::Relaxed);
                    if ran >= at {
                        if stalled {
                            let secs = (ran - at) / 1000;
                            tracing::info!(secs, "gtk main thread running again");
                            stalled = false;
                        }
                        posted = None;
                    } else if !stalled && now - at > STALL.as_millis() as u64 {
                        stalled = true;
                        let secs = (now - at) / 1000;
                        tracing::warn!(secs, "gtk main thread stalled");
                        log_health();
                    }
                }
                // One stamp in flight at a time, so a long stall does not queue hundreds.
                if posted.is_none() {
                    posted = Some(now);
                    let _ = app.run_on_main_thread(|| RAN_MS.store(now_ms(), Ordering::Relaxed));
                }
                if Instant::now() >= next_health {
                    next_health = Instant::now() + HEALTH_EVERY;
                    log_health();
                }
            }
        });
        if let Err(e) = res {
            tracing::warn!(error = %e, "webhealth: could not start the health thread");
        }
    }

    /// A health line from a short-lived thread, for callers on the GTK main thread: reading /proc
    /// for every process is not long, but it is not that thread's job.
    fn log_health_soon() {
        let _ = std::thread::Builder::new().name("webhealth-line".into()).spawn(log_health);
    }

    /// `webhealth uptime_min=.. app_rss_mb=.. app_fds=.. webkit=[web <pid> rss_mb=.. ..; net ..]`
    fn log_health() {
        let me = std::process::id();
        let app = read_status(me).unwrap_or_default();
        let procs = webkit_procs(me);
        tracing::info!("{}", health_line(uptime_min(), app.rss_kb, count_fds(me), procs));
    }

    // --- /proc ----------------------------------------------------------------------------------

    /// What a health line needs from `/proc/<pid>/stat`.
    #[derive(Debug, PartialEq, Eq)]
    pub(super) struct Stat {
        pub comm: String,
        pub ppid: u32,
        /// utime + stime, in clock ticks.
        pub cpu_ticks: u64,
    }

    /// Parses `/proc/<pid>/stat`. The comm sits in parentheses and may hold anything, spaces and
    /// parentheses included, so it runs to the *last* `)` and the numbered fields start after it.
    pub(super) fn parse_stat(text: &str) -> Option<Stat> {
        let open = text.find('(')?;
        let close = text.rfind(')')?;
        let comm = text.get(open + 1..close)?.to_owned();
        // Field 3 (state) is the first after the comm: ppid is field 4, utime 14, stime 15.
        let rest: Vec<&str> = text.get(close + 1..)?.split_whitespace().collect();
        let field = |n: usize| rest.get(n - 3).and_then(|v| v.parse::<u64>().ok());
        Some(Stat {
            comm,
            ppid: u32::try_from(field(4)?).ok()?,
            cpu_ticks: field(14)? + field(15)?,
        })
    }

    #[derive(Debug, Default, PartialEq, Eq)]
    pub(super) struct Status {
        pub rss_kb: u64,
        pub threads: u32,
    }

    /// Parses `VmRSS` and `Threads` out of `/proc/<pid>/status`. A zombie has no `VmRSS`: 0.
    pub(super) fn parse_status(text: &str) -> Status {
        let mut s = Status::default();
        for line in text.lines() {
            let num = |v: &str| v.split_whitespace().next().and_then(|n| n.parse::<u64>().ok());
            if let Some(v) = line.strip_prefix("VmRSS:") {
                s.rss_kb = num(v).unwrap_or(0);
            } else if let Some(v) = line.strip_prefix("Threads:") {
                s.threads = num(v).and_then(|n| u32::try_from(n).ok()).unwrap_or(0);
            }
        }
        s
    }

    /// `web`, `net` or `gpu` from a WebKit process's comm (15 chars at most, so cut short).
    pub(super) fn kind_label(comm: &str) -> &'static str {
        if comm.starts_with("WebKitWebProces") {
            "web"
        } else if comm.starts_with("WebKitNetworkP") {
            "net"
        } else if comm.starts_with("WebKitGPUProces") {
            "gpu"
        } else {
            "other"
        }
    }

    fn kind_rank(kind: &str) -> u8 {
        match kind {
            "web" => 0,
            "net" => 1,
            "gpu" => 2,
            _ => 3,
        }
    }

    /// An fd's `readlink` target with its number taken off, so fds of one kind share a bucket:
    /// `socket:[4711]` is `socket:`, `/dev/dri/renderD128` is `/dev/dri/renderD`, and
    /// `anon_inode:sync_file` stays as it is (as `ui/perf/freezedump.sh` buckets them). A bracket
    /// that holds a name rather than an inode (`anon_inode:[eventfd]`) is the kind, so it stays.
    pub(super) fn fd_kind(target: &str) -> &str {
        let inode = target
            .strip_suffix(']')
            .and_then(|t| t.rfind('[').map(|i| (i, &t[i + 1..])))
            .filter(|(_, n)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
        let t = inode.map_or(target, |(i, _)| &target[..i]);
        t.trim_end_matches(|c: char| c.is_ascii_digit())
    }

    /// The `n` biggest buckets, `kind:count` joined by commas, biggest first.
    pub(super) fn top_fd_kinds<'a>(targets: impl IntoIterator<Item = &'a str>, n: usize) -> String {
        let mut counts: HashMap<&str, usize> = HashMap::new();
        for t in targets {
            *counts.entry(fd_kind(t)).or_default() += 1;
        }
        let mut counts: Vec<_> = counts.into_iter().collect();
        counts.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
        counts.iter().take(n).map(|(k, c)| format!("{k}:{c}")).collect::<Vec<_>>().join(",")
    }

    /// Whether `pid`'s parent chain reaches `root` within [`MAX_HOPS`].
    pub(super) fn descends_from(pid: u32, root: u32, parents: &HashMap<u32, u32>) -> bool {
        let mut p = pid;
        for _ in 0..MAX_HOPS {
            match parents.get(&p) {
                Some(&parent) if parent == root => return true,
                Some(&parent) if parent > 1 => p = parent,
                _ => return false,
            }
        }
        false
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub(super) struct WebProc {
        pub kind: &'static str,
        pub pid: u32,
        pub rss_kb: u64,
        pub fds: usize,
        pub threads: u32,
        pub cpu_s: u64,
        pub fd_kinds: Option<String>,
    }

    /// The health line. WebKit processes grouped `web`, `net`, `gpu`, biggest RSS first within a
    /// kind: WebKitGTK 4.1 gives no pid per view, and the main window's is almost always the
    /// biggest `web`.
    pub(super) fn health_line(
        uptime_min: u64,
        app_rss_kb: u64,
        app_fds: usize,
        mut procs: Vec<WebProc>,
    ) -> String {
        procs.sort_by(|a, b| {
            kind_rank(a.kind).cmp(&kind_rank(b.kind)).then(b.rss_kb.cmp(&a.rss_kb))
        });
        let mut out = format!(
            "webhealth uptime_min={uptime_min} app_rss_mb={} app_fds={app_fds} webkit=[",
            app_rss_kb / 1024
        );
        for (i, p) in procs.iter().enumerate() {
            if i > 0 {
                out.push_str("; ");
            }
            let _ = write!(
                out,
                "{} {} rss_mb={} fds={} thr={} cpu_s={}",
                p.kind,
                p.pid,
                p.rss_kb / 1024,
                p.fds,
                p.threads,
                p.cpu_s
            );
            if let Some(k) = &p.fd_kinds {
                let _ = write!(out, " fd_kinds={k}");
            }
        }
        out.push(']');
        out
    }

    fn read_status(pid: u32) -> Option<Status> {
        std::fs::read_to_string(format!("/proc/{pid}/status")).ok().map(|t| parse_status(&t))
    }

    fn count_fds(pid: u32) -> usize {
        std::fs::read_dir(format!("/proc/{pid}/fd")).map_or(0, |d| d.count())
    }

    fn clk_tck() -> u64 {
        // SAFETY: no arguments, returns a constant.
        let t = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
        if t > 0 {
            t as u64
        } else {
            100
        }
    }

    /// Every WebKit process under us, read from /proc.
    fn webkit_procs(me: u32) -> Vec<WebProc> {
        let Ok(dir) = std::fs::read_dir("/proc") else { return Vec::new() };
        let mut parents = HashMap::new();
        let mut webkit = Vec::new();
        for entry in dir.flatten() {
            let Some(pid) = entry.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) else {
                continue;
            };
            let Some(stat) = std::fs::read_to_string(entry.path().join("stat"))
                .ok()
                .and_then(|t| parse_stat(&t))
            else {
                continue;
            };
            parents.insert(pid, stat.ppid);
            if stat.comm.starts_with("WebKit") {
                webkit.push((pid, stat));
            }
        }
        let tck = clk_tck();
        webkit
            .into_iter()
            .filter(|(pid, _)| descends_from(*pid, me, &parents))
            .map(|(pid, stat)| {
                let status = read_status(pid).unwrap_or_default();
                let fds = count_fds(pid);
                let fd_kinds = (fds > MANY_FDS).then(|| {
                    let targets: Vec<String> = std::fs::read_dir(format!("/proc/{pid}/fd"))
                        .map(|d| {
                            d.flatten()
                                .filter_map(|e| std::fs::read_link(e.path()).ok())
                                .map(|p| p.to_string_lossy().into_owned())
                                .collect()
                        })
                        .unwrap_or_default();
                    top_fd_kinds(targets.iter().map(String::as_str), 3)
                });
                WebProc {
                    kind: kind_label(&stat.comm),
                    pid,
                    rss_kb: status.rss_kb,
                    fds,
                    threads: status.threads,
                    cpu_s: stat.cpu_ticks / tck,
                    fd_kinds,
                }
            })
            .collect()
    }

    // --- Recovery -------------------------------------------------------------------------------

    /// What a reload request gets from a window's [`Budget`].
    #[derive(Debug, PartialEq, Eq)]
    pub(super) enum Take {
        Allowed,
        /// Over budget. `first` is true once per spell, for the one warning.
        Spent {
            first: bool,
        },
    }

    /// At most [`Budget::MAX`] reloads per window in any [`Budget::WINDOW`]: a page that crashes
    /// its web process on load would otherwise reload forever.
    #[derive(Default)]
    pub(super) struct Budget {
        reloads: VecDeque<Instant>,
        warned: bool,
    }

    impl Budget {
        pub const MAX: usize = 3;
        pub const WINDOW: Duration = Duration::from_secs(10 * 60);

        pub fn take(&mut self, now: Instant) -> Take {
            while self.reloads.front().is_some_and(|t| now.duration_since(*t) >= Self::WINDOW) {
                self.reloads.pop_front();
            }
            if self.reloads.len() < Self::MAX {
                self.reloads.push_back(now);
                self.warned = false;
                return Take::Allowed;
            }
            let first = !self.warned;
            self.warned = true;
            Take::Spent { first }
        }
    }

    thread_local! {
        /// Per window label, on the GTK main thread, so a mini player opened again keeps its count.
        static BUDGETS: RefCell<HashMap<String, Budget>> = RefCell::new(HashMap::new());
    }

    fn budget_allows(label: &str) -> bool {
        let take = BUDGETS
            .with(|b| b.borrow_mut().entry(label.to_owned()).or_default().take(Instant::now()));
        match take {
            Take::Allowed => true,
            Take::Spent { first } => {
                if first {
                    tracing::warn!(
                        window = %label,
                        "webkit: recovery budget spent ({} reloads in {} min), leaving the window alone",
                        Budget::MAX,
                        Budget::WINDOW.as_secs() / 60
                    );
                }
                false
            }
        }
    }

    /// `scheme://host[:port]/` of a page URI: the app's root, which is Home.
    pub(super) fn app_root(uri: &str) -> Option<String> {
        let (scheme, rest) = uri.split_once("://")?;
        let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
        (!scheme.is_empty() && !host.is_empty()).then(|| format!("{scheme}://{host}/"))
    }

    /// One watched window. Held by its view's signal handlers, and holds no view itself.
    struct Watch {
        app: AppHandle,
        label: String,
        /// This module asked WebKit for the kill, so the `TerminatedByApi` that follows is ours
        /// and not #728's.
        killing: Cell<bool>,
        /// When the web process stopped responding, while it has not answered since.
        since: Cell<Option<Instant>>,
        /// The pending [`HUNG`] check.
        check: RefCell<Option<glib::SourceId>>,
    }

    impl Watch {
        fn cancel_check(&self) {
            if let Some(id) = self.check.take() {
                id.remove();
            }
        }
    }

    /// Watches a main or mini window's web process. Called once per webview, from `tune_webview`.
    pub fn watch(win: &tauri::WebviewWindow) {
        let (app, label) = (win.app_handle().clone(), win.label().to_owned());
        let res = win.with_webview(move |wv| {
            let w = Rc::new(Watch {
                app,
                label,
                killing: Cell::new(false),
                since: Cell::new(None),
                check: RefCell::new(None),
            });
            let view = wv.inner();
            let on_end = w.clone();
            view.connect_web_process_terminated(move |view, reason| {
                terminated(&on_end, view, reason)
            });
            view.connect_is_web_process_responsive_notify(move |view| responsive_changed(&w, view));
        });
        if let Err(e) = res {
            tracing::warn!(error = %e, "webhealth: could not watch the webview");
        }
    }

    fn terminated(w: &Watch, view: &WebView, reason: WebProcessTerminationReason) {
        let ours = w.killing.replace(false);
        let (label, recovery) = match reason {
            WebProcessTerminationReason::Crashed => ("crashed", RecoveryReason::Crashed),
            WebProcessTerminationReason::ExceededMemoryLimit => {
                ("memory-limit", RecoveryReason::Crashed)
            }
            WebProcessTerminationReason::TerminatedByApi => ("api", RecoveryReason::Unresponsive),
            _ => ("unknown", RecoveryReason::Crashed),
        };
        // A kill someone else asked for (#728's page rebuild) is theirs to answer.
        if reason == WebProcessTerminationReason::TerminatedByApi && !ours {
            return;
        }
        w.cancel_check();
        w.since.set(None);
        tracing::warn!(
            window = %w.label,
            reason = label,
            uptime_min = uptime_min(),
            "webkit: web process terminated"
        );
        log_health_soon();
        if !recovery_enabled() {
            tracing::warn!(window = %w.label, "webkit: LIMUSIC_WEB_RECOVERY=0, not reloading");
            return;
        }
        // Our own kill was counted when it was decided on.
        if ours || budget_allows(&w.label) {
            reload(w, view, recovery);
        }
    }

    fn responsive_changed(w: &Rc<Watch>, view: &WebView) {
        if view.is_web_process_responsive() {
            w.cancel_check();
            if let Some(t) = w.since.take() {
                let secs = t.elapsed().as_secs();
                tracing::info!(window = %w.label, secs, "webkit: web process responding again");
            }
            return;
        }
        if w.since.get().is_some() {
            return;
        }
        w.since.set(Some(Instant::now()));
        tracing::warn!(window = %w.label, "webkit: web process stopped responding");
        log_health_soon();
        w.cancel_check();
        let (w2, weak) = (w.clone(), view.downgrade());
        let id = glib::timeout_add_local_once(HUNG, move || {
            w2.check.take(); // fired: nothing left to remove
            if let Some(view) = weak.upgrade() {
                still_hung(&w2, &view);
            }
        });
        *w.check.borrow_mut() = Some(id);
    }

    fn still_hung(w: &Watch, view: &WebView) {
        let Some(since) = w.since.get() else { return };
        if view.is_web_process_responsive() {
            return;
        }
        let secs = since.elapsed().as_secs();
        tracing::warn!(window = %w.label, secs, "webkit: web process still not responding");
        if !recovery_enabled() {
            tracing::warn!(window = %w.label, "webkit: LIMUSIC_WEB_RECOVERY=0, leaving it hung");
            return;
        }
        if !budget_allows(&w.label) {
            return;
        }
        w.since.set(None);
        w.killing.set(true);
        tracing::warn!(window = %w.label, "webkit: killing the web process to reload the page");
        // `terminated` gets the TerminatedByApi and reloads.
        view.terminate_web_process();
    }

    /// Loads the app root in a view whose web process is gone. The notice goes into the slot
    /// first, so the reloaded page finds it on boot, then the load, then the event for a main
    /// window that is still alive (a mini player recovery).
    fn reload(w: &Watch, view: &WebView, reason: RecoveryReason) {
        let Some(root) = view.uri().as_deref().and_then(app_root) else {
            tracing::warn!(window = %w.label, "webkit: no URI to reload the page with");
            return;
        };
        if let Some(slot) = w.app.try_state::<RecoverySlot>() {
            slot.put(WebRecovery { reason, window: w.label.clone() });
        }
        if w.label == "main" {
            hide_native_video(&w.app);
        }
        view.load_uri(&root);
        let _ = w.app.emit_to("main", "web-recovered", ());
        tracing::info!(window = %w.label, ?reason, %root, "webkit: page reloaded");
    }

    /// Takes the native video picture down the way the page does when it closes the view, so it
    /// does not sit under the new page until `IDLE_GRACE`.
    fn hide_native_video(app: &AppHandle) {
        let Some(state) = app.try_state::<Arc<crate::state::AppState>>() else { return };
        let (app, state) = (app.clone(), state.inner().clone());
        tauri::async_runtime::spawn(async move {
            crate::nativevideo::set_rect(&app, state, None, None).await;
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn taking_the_slot_empties_it_and_the_latest_wins() {
        let slot = RecoverySlot::default();
        assert_eq!(slot.take(), None);
        slot.put(WebRecovery { reason: RecoveryReason::Crashed, window: "mini".into() });
        slot.put(WebRecovery { reason: RecoveryReason::Unresponsive, window: "main".into() });
        assert_eq!(
            slot.take(),
            Some(WebRecovery { reason: RecoveryReason::Unresponsive, window: "main".into() })
        );
        assert_eq!(slot.take(), None);
    }

    #[test]
    fn recovery_serializes_the_way_the_page_reads_it() {
        let r = WebRecovery { reason: RecoveryReason::Crashed, window: "main".into() };
        assert_eq!(serde_json::to_string(&r).unwrap(), r#"{"reason":"crashed","window":"main"}"#);
        let r = WebRecovery { reason: RecoveryReason::Unresponsive, window: "mini".into() };
        assert!(serde_json::to_string(&r).unwrap().contains(r#""reason":"unresponsive""#));
    }

    #[cfg(target_os = "linux")]
    mod linux {
        use std::collections::HashMap;
        use std::time::{Duration, Instant};

        use super::super::linux::*;

        #[test]
        fn stat_parses_after_the_last_paren() {
            let text = "4242 (Web (Content) )) x) S 4100 4242 4100 0 -1 4194560 1 2 3 4 \
                        1500 334 0 0 20 0 31 0 900 1000 2000 \n";
            let s = parse_stat(text).unwrap();
            assert_eq!(s.comm, "Web (Content) )) x");
            assert_eq!(s.ppid, 4100);
            assert_eq!(s.cpu_ticks, 1834);

            let plain = "77 (WebKitWebProces) S 70 77 70 0 -1 0 0 0 0 0 250 50 0 0 20 0 9 0 1 2 3";
            let s = parse_stat(plain).unwrap();
            assert_eq!((s.comm.as_str(), s.ppid, s.cpu_ticks), ("WebKitWebProces", 70, 300));

            assert_eq!(parse_stat("12 (cut short) S 1"), None);
            assert_eq!(parse_stat("garbage"), None);
        }

        #[test]
        fn status_reads_rss_and_threads() {
            let text = "Name:\tWebKitWebProces\nState:\tS (sleeping)\nVmRSS:\t  831488 kB\n\
                        RssAnon:\t 500000 kB\nThreads:\t31\n";
            assert_eq!(parse_status(text), Status { rss_kb: 831_488, threads: 31 });
            // A zombie: no VmRSS.
            assert_eq!(parse_status("Name:\tx\nThreads:\t1\n"), Status { rss_kb: 0, threads: 1 });
        }

        #[test]
        fn kinds_come_from_the_cut_short_comm() {
            assert_eq!(kind_label("WebKitWebProces"), "web");
            assert_eq!(kind_label("WebKitNetworkPr"), "net");
            assert_eq!(kind_label("WebKitGPUProces"), "gpu");
            assert_eq!(kind_label("WebKitSomething"), "other");
        }

        #[test]
        fn fd_kinds_drop_numbers_and_inodes() {
            assert_eq!(fd_kind("socket:[4711]"), "socket:");
            assert_eq!(fd_kind("pipe:[99]"), "pipe:");
            assert_eq!(fd_kind("anon_inode:sync_file"), "anon_inode:sync_file");
            assert_eq!(fd_kind("/dev/dri/renderD128"), "/dev/dri/renderD");
            assert_eq!(fd_kind("anon_inode:[eventfd]"), "anon_inode:[eventfd]");

            let mut targets = vec!["anon_inode:sync_file"; 5];
            targets.extend(["socket:[1]", "socket:[2]", "/dev/dri/renderD128", "pipe:[3]"]);
            targets.extend(["pipe:[4]", "pipe:[5]"]);
            assert_eq!(top_fd_kinds(targets, 3), "anon_inode:sync_file:5,pipe::3,socket::2");
        }

        #[test]
        fn descendants_are_found_within_four_hops() {
            // me=100 -> bwrap 200 -> bwrap 201 -> web 300; elsewhere: 1 -> 50 -> 400.
            let parents = HashMap::from([
                (200, 100),
                (201, 200),
                (300, 201),
                (301, 300),
                (302, 301),
                (400, 50),
                (50, 1),
                (100, 1),
            ]);
            assert!(descends_from(200, 100, &parents));
            assert!(descends_from(300, 100, &parents));
            assert!(descends_from(301, 100, &parents)); // four hops
            assert!(!descends_from(302, 100, &parents)); // five
            assert!(!descends_from(400, 100, &parents));
            assert!(!descends_from(999, 100, &parents));
        }

        #[test]
        fn health_line_groups_by_kind_biggest_first() {
            let p = |kind, pid, rss_kb, fd_kinds: Option<&str>| WebProc {
                kind,
                pid,
                rss_kb,
                fds: 10,
                threads: 3,
                cpu_s: 7,
                fd_kinds: fd_kinds.map(Into::into),
            };
            let line = health_line(
                135,
                301 * 1024,
                92,
                vec![
                    p("net", 5, 40 * 1024, None),
                    p("web", 6, 90 * 1024, None),
                    p("web", 7, 812 * 1024, Some("anon_inode:sync_file:4631")),
                ],
            );
            assert_eq!(
                line,
                "webhealth uptime_min=135 app_rss_mb=301 app_fds=92 webkit=[\
                 web 7 rss_mb=812 fds=10 thr=3 cpu_s=7 fd_kinds=anon_inode:sync_file:4631; \
                 web 6 rss_mb=90 fds=10 thr=3 cpu_s=7; net 5 rss_mb=40 fds=10 thr=3 cpu_s=7]"
            );
            assert!(health_line(0, 0, 0, vec![]).ends_with("webkit=[]"));
        }

        #[test]
        fn budget_allows_three_reloads_in_ten_minutes() {
            let t0 = Instant::now();
            let at = |s: u64| t0 + Duration::from_secs(s);
            let mut b = Budget::default();
            assert_eq!(b.take(at(0)), Take::Allowed);
            assert_eq!(b.take(at(60)), Take::Allowed);
            assert_eq!(b.take(at(120)), Take::Allowed);
            assert_eq!(b.take(at(180)), Take::Spent { first: true });
            assert_eq!(b.take(at(240)), Take::Spent { first: false });
            // The first reload ages out at 10 min, so one more fits, and the warning is re-armed.
            assert_eq!(b.take(at(600)), Take::Allowed);
            assert_eq!(b.take(at(601)), Take::Spent { first: true });
            assert_eq!(b.take(at(660)), Take::Allowed);
        }

        #[test]
        fn the_app_root_keeps_scheme_host_and_port() {
            assert_eq!(
                app_root("tauri://localhost/playlist/PLx?y=1").as_deref(),
                Some("tauri://localhost/")
            );
            assert_eq!(
                app_root("http://localhost:1420/library#top").as_deref(),
                Some("http://localhost:1420/")
            );
            assert_eq!(
                app_root("http://127.0.0.1:1420").as_deref(),
                Some("http://127.0.0.1:1420/")
            );
            assert_eq!(app_root("about:blank"), None);
        }
    }
}
