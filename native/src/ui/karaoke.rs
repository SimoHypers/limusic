//! Karaoke: its state (`player.svelte.ts`), the switch in the lyrics footer
//! (`KaraokeButton.svelte`), the panel under its chevron (`KaraokePanel.svelte`) and the setup
//! dialog (`KaraokeSetupDialog.svelte`). The engine's rules live in `limusic_core::karaoke_ctl`;
//! this keeps what its events say, one `Karaoke` entity every view reads.
//!
//! The switch is one click both ways, as the web's: vocals back for a verse and gone again is what
//! people do most. The chevron opens the panel with the queue, the quality and anything wrong.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    div, prelude::*, px, Anchor, App, Context, Entity, FontWeight, Global, Hsla, PathBuilder,
    Window,
};
use gpui_component::button::{ButtonCustomVariant, ButtonVariants as _};
use gpui_component::popover::Popover;
use gpui_component::slider::{SliderEvent, SliderState};
use gpui_component::switch::Switch;
use gpui_component::tooltip::Tooltip;
use gpui_component::{ActiveTheme as _, Disableable as _, WindowExt as _};
use limusic_core::karaoke_ctl::{self, DevicePref, ModelId};
use limusic_core::state::AppState;
use serde_json::Value;

use super::widgets::{self, button, icon};
use super::{motion, nav, toast};
use crate::i18n::{t, tf};
use crate::model::{Playback, Queue};
use crate::theme;

/// The UVR project, credited as its README asks ("providing credit to UVR and its developers").
pub(super) const UVR_URL: &str = "https://github.com/Anjok07/ultimatevocalremovergui";
/// Microsoft's permalink for the latest x64 VC++ runtime (ONNX Runtime needs >= 14.44).
pub(super) const VC_REDIST_URL: &str = "https://aka.ms/vs/17/release/vc_redist.x64.exe";
/// The quality tiers, fastest first: the engine's key (which names their strings) and how many
/// bars the pickers draw for it.
pub(super) const TIERS: [(&str, u8); 3] = [("light", 1), ("balanced", 2), ("best", 3)];
/// Tracks whose state is kept, the oldest forgotten first (the web's 10).
const KEEP: usize = 10;

fn tier_of(key: &str) -> Option<usize> {
    TIERS.iter().position(|(k, _)| *k == key)
}

fn model_id(tier: usize) -> ModelId {
    ModelId::from_key(TIERS[tier].0).unwrap_or(ModelId::DEFAULT)
}

/// "12.3 MB", or nothing while the size is not known.
pub(super) fn mb(bytes: u64) -> String {
    if bytes == 0 {
        String::new()
    } else {
        format!("{:.1} MB", bytes as f64 / 1_048_576.)
    }
}

/// Where a song stands.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Phase {
    Off,
    Preparing,
    Ready,
    Error,
    TooLong,
}

impl Phase {
    fn of(s: &str) -> Option<Phase> {
        Some(match s {
            "preparing" => Phase::Preparing,
            "ready" => Phase::Ready,
            "error" => Phase::Error,
            "too-long" => Phase::TooLong,
            _ => return None,
        })
    }
}

/// One song's state, as the engine last said.
#[derive(Clone, Debug, PartialEq)]
pub struct Track {
    pub phase: Phase,
    pub progress: Option<f64>,
    /// Its audio did not finish downloading (the engine tries again by itself).
    pub incomplete: bool,
    /// Seconds left, once the progress has moved enough to say.
    pub eta: Option<f64>,
}

/// A song karaoke holds: this one and the next two (`karaoke-queue`).
#[derive(Clone, Debug, PartialEq)]
pub struct Slot {
    pub video_id: String,
    pub phase: Option<Phase>,
    pub progress: Option<f64>,
}

/// One tier's files.
#[derive(Clone, Default, Debug)]
pub struct Model {
    pub installed: bool,
    pub downloading: bool,
    pub downloaded: u64,
    /// The download's whole size: the model, plus the runtime while that is missing.
    pub total: u64,
    /// An en.json `karaoke.download_error.*` key.
    pub error: Option<String>,
}

/// The setup dialog's question: which tier to fetch, and whether karaoke turns on once it lands.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Consent {
    pub tier: usize,
    pub enable_after: bool,
}

/// Where each preparing song's clock started: the first progress seen, and when.
struct Clock {
    at: Instant,
    progress: f64,
    last: Instant,
}

/// The estimate needs a few percent of movement before it means anything; earlier it swings
/// between one minute and twenty. A restarted job (another quality, a retry) counts from zero, and
/// so does one silent for 30 s: progress comes once a chunk, 2 to 6 s apart.
fn eta(clock: &mut Option<Clock>, progress: f64, now: Instant) -> Option<f64> {
    match clock {
        Some(c) if progress >= c.progress && now - c.last <= Duration::from_secs(30) => {
            c.last = now;
            let moved = progress - c.progress;
            (moved >= 0.03).then(|| (now - c.at).as_secs_f64() * (1. - progress) / moved)
        }
        _ => {
            *clock = Some(Clock { at: now, progress, last: now });
            None
        }
    }
}

pub struct Karaoke {
    state: Arc<AppState>,
    /// Karaoke is on (session only: it starts off every launch).
    pub on: bool,
    tracks: HashMap<String, Track>,
    /// Insertion order of `tracks`, for forgetting the oldest.
    order: Vec<String>,
    clocks: HashMap<String, Clock>,
    /// Songs whose instrumental already plays while the rest is made: for the listener the
    /// vocals are gone, so they read as ready.
    streaming: HashSet<String>,
    pub slots: Vec<Slot>,
    pub models: [Model; 3],
    /// The tier karaoke runs on.
    pub selected: usize,
    pub consent: Option<Consent>,
    /// The setup dialog is up.
    setup_open: bool,
    /// Why karaoke cannot run here (an en.json `karaoke.unavailable.*` key), from the last try.
    pub reason: Option<String>,
    /// "gpu" or "cpu", once the model loaded this session.
    pub processor: Option<String>,
    pub device: String,
    pub gpu_supported: bool,
    pub auto_supported: bool,
    pub cache_bytes: u64,
    pub cache_limit_mb: u64,
}

struct KaraokeModel(Entity<Karaoke>);
impl Global for KaraokeModel {}

pub fn init(state: &Arc<AppState>, cx: &mut App) {
    let st = state.clone();
    let model = cx.new(|cx| {
        let mut k = Karaoke {
            cache_limit_mb: karaoke_ctl::cache_limit_mb(&st),
            state: st,
            on: false,
            tracks: HashMap::new(),
            order: Vec::new(),
            clocks: HashMap::new(),
            streaming: HashSet::new(),
            slots: Vec::new(),
            models: Default::default(),
            selected: 0,
            consent: None,
            setup_open: false,
            reason: None,
            processor: None,
            device: "auto".into(),
            gpu_supported: false,
            auto_supported: false,
            cache_bytes: 0,
        };
        k.refresh(cx);
        k
    });
    cx.set_global(KaraokeModel(model));
}

pub fn model(cx: &App) -> Entity<Karaoke> {
    cx.global::<KaraokeModel>().0.clone()
}

/// What the lyrics buttons' dot says: nothing while karaoke is off, the primary while it is on,
/// the destructive colour when the song playing could not be prepared.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Dot {
    Off,
    On,
    Failed,
}

pub fn dot(now: Option<&str>, cx: &App) -> Dot {
    let Some(k) = cx.try_global::<KaraokeModel>().map(|m| m.0.read(cx)) else { return Dot::Off };
    match k.status(now).0 {
        Phase::Off => Dot::Off,
        Phase::Error => Dot::Failed,
        _ => Dot::On,
    }
}

/// The dot itself, over the top right of a lyrics button (`size-1.5`, `right-1 top-1`).
pub fn dot_el(dot: Dot, cx: &App) -> Option<impl IntoElement> {
    let colour = match dot {
        Dot::Off => return None,
        Dot::On => cx.theme().primary,
        Dot::Failed => cx.theme().danger,
    };
    Some(div().absolute().top_1().right_1().size(px(6.)).rounded_full().bg(colour))
}

/// The engine's events about karaoke.
pub fn on_event(name: &str, v: &Value, cx: &mut App) {
    if !name.starts_with("karaoke") {
        return;
    }
    let Some(m) = cx.try_global::<KaraokeModel>().map(|m| m.0.clone()) else { return };
    m.update(cx, |k, cx| k.apply(name, v, cx));
}

impl Karaoke {
    /// This song's state: `(phase, progress, incomplete)`.
    pub fn status(&self, video_id: Option<&str>) -> (Phase, Option<f64>, bool) {
        if !self.on {
            return (Phase::Off, None, false);
        }
        let Some(id) = video_id else { return (Phase::Preparing, None, false) };
        let entry = self.tracks.get(id);
        if self.streaming.contains(id) && entry.is_none_or(|e| e.phase == Phase::Preparing) {
            return (Phase::Ready, None, false);
        }
        match entry {
            Some(e) => (e.phase, e.progress, e.incomplete),
            None => (Phase::Preparing, None, false),
        }
    }

    pub fn track(&self, video_id: &str) -> Option<&Track> {
        self.tracks.get(video_id)
    }

    pub fn downloading(&self) -> bool {
        self.models.iter().any(|m| m.downloading)
    }

    fn forget_songs(&mut self) {
        self.tracks.clear();
        self.order.clear();
        self.clocks.clear();
        self.streaming.clear();
        self.slots.clear();
    }

    fn apply(&mut self, name: &str, v: &Value, cx: &mut Context<Self>) {
        match name {
            "karaoke" => {
                self.on = v.as_bool() == Some(true);
                if !self.on {
                    self.forget_songs();
                }
            }
            "karaoke-queue" => {
                self.slots = v["slots"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|s| {
                        Some(Slot {
                            video_id: s["videoId"].as_str()?.to_owned(),
                            phase: s["state"].as_str().and_then(Phase::of),
                            progress: s["progress"].as_f64(),
                        })
                    })
                    .collect();
            }
            "karaoke-streaming" => {
                let Some(id) = v["videoId"].as_str() else { return };
                if v["on"].as_bool() == Some(true) {
                    self.streaming.insert(id.to_owned());
                } else {
                    self.streaming.remove(id);
                }
            }
            "karaoke-status" => self.on_status(v, cx),
            "karaoke-model" => self.on_model(v, cx),
            _ => return,
        }
        cx.notify();
    }

    fn on_status(&mut self, v: &Value, cx: &mut Context<Self>) {
        let state = v["state"].as_str().unwrap_or_default();
        let id = v["videoId"].as_str().filter(|id| !id.is_empty());
        // Karaoke itself stopped, for no song in particular: learn why.
        if state == "error" && id.is_none() {
            self.refresh(cx);
        }
        if state == "needs-model" {
            let tier = v["model"].as_str().and_then(tier_of).unwrap_or(self.selected);
            if self.models[tier].installed {
                // It is there after all (installed meanwhile): read the files again.
                self.refresh(cx);
            } else {
                self.ask(tier, true, cx);
            }
            return;
        }
        let (Some(id), Some(phase)) = (id, Phase::of(state)) else { return };
        let progress = v["progress"].as_f64();
        let mut clock = self.clocks.remove(id);
        let eta = match (phase, progress) {
            (Phase::Preparing, Some(p)) => eta(&mut clock, p, Instant::now()),
            _ => None,
        };
        if phase == Phase::Preparing {
            if let Some(c) = clock {
                self.clocks.insert(id.to_owned(), c);
            }
        }
        if !self.tracks.contains_key(id) {
            if self.order.len() >= KEEP {
                let old = self.order.remove(0);
                self.tracks.remove(&old);
                self.clocks.remove(&old);
            }
            self.order.push(id.to_owned());
        }
        let incomplete = v["code"].as_str() == Some("incomplete_download");
        self.tracks.insert(id.to_owned(), Track { phase, progress, incomplete, eta });
    }

    fn on_model(&mut self, v: &Value, cx: &mut Context<Self>) {
        let tier = v["model"]
            .as_str()
            .and_then(tier_of)
            .unwrap_or_else(|| self.consent.map_or(self.selected, |c| c.tier));
        match v["state"].as_str().unwrap_or_default() {
            "downloading" => {
                let m = &mut self.models[tier];
                m.downloading = true;
                m.downloaded = v["downloaded"].as_u64().unwrap_or(0);
                m.total = v["total"].as_u64().unwrap_or(m.total);
                m.error = None;
            }
            "ready" => {
                let m = &mut self.models[tier];
                m.installed = true;
                m.downloading = false;
                m.error = None;
                let enable = self.consent.is_some_and(|c| c.enable_after);
                self.consent = None;
                // Its refresh also shows every other tier's download smaller: the runtime came with it.
                self.select(tier, enable, cx);
            }
            "error" => {
                let m = &mut self.models[tier];
                m.downloading = false;
                m.error = Some(v["code"].as_str().unwrap_or("failed").to_owned());
            }
            "cancelled" => {
                let m = &mut self.models[tier];
                *m = Model { total: m.total, ..Model::default() };
                self.consent = None;
            }
            "deleted" => self.refresh(cx),
            _ => {}
        }
    }

    /// Read again what is downloaded, where karaoke runs and how big its cache is.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let st = self.state.clone();
        nav::fetch(
            cx,
            async move {
                let mut models = Vec::new();
                for (key, _) in TIERS {
                    let id = ModelId::from_key(key).unwrap_or(ModelId::DEFAULT);
                    models.push(karaoke_ctl::model_status(&st, id).await.ok());
                }
                (models, karaoke_ctl::status(&st).await)
            },
            |k, (models, status), cx| {
                for (m, s) in k.models.iter_mut().zip(models) {
                    if let Some(s) = s {
                        m.installed = s.installed;
                        m.downloading = m.downloading && s.downloading;
                        m.total = s.size_bytes;
                    }
                }
                if let Ok(s) = status {
                    k.apply_status(&s);
                }
                cx.notify();
            },
        );
    }

    fn apply_status(&mut self, s: &karaoke_ctl::EngineStatus) {
        self.reason =
            (s.availability == "unavailable").then(|| s.reason.unwrap_or("load_failed").into());
        self.processor = s.processor.map(str::to_owned);
        self.device = s.device.to_owned();
        self.gpu_supported = s.gpu_supported;
        self.auto_supported = s.auto_supported;
        self.cache_bytes = s.cache_bytes;
        if let Some(tier) = tier_of(s.model) {
            self.selected = tier;
        }
    }

    /// Open the setup dialog on `tier`.
    fn ask(&mut self, tier: usize, enable_after: bool, cx: &mut Context<Self>) {
        self.consent = Some(Consent { tier, enable_after });
        if !self.setup_open {
            self.setup_open = true;
            let me = cx.entity();
            cx.defer(move |cx| open_setup(me, cx));
        }
        cx.notify();
    }

    /// Open setup on `tier`, to fetch it without turning karaoke on (Settings' Download).
    pub fn setup(&mut self, tier: usize, cx: &mut Context<Self>) {
        self.ask(tier, false, cx);
    }

    /// Karaoke on or off. On without the tier downloaded opens setup instead.
    pub fn toggle(&mut self, cx: &mut Context<Self>) {
        let next = !self.on;
        if next && !self.models[self.selected].installed {
            self.ask(self.selected, true, cx);
            return;
        }
        self.set_on(next, cx);
    }

    fn set_on(&mut self, next: bool, cx: &mut Context<Self>) {
        let previous = self.on;
        self.on = next;
        if !next {
            self.forget_songs();
        } else {
            self.reason = None;
        }
        cx.notify();
        let st = self.state.clone();
        nav::fetch(
            cx,
            async move { karaoke_ctl::set_enabled(&st, next).await },
            move |k, r, cx| {
                if let Err(e) = r {
                    k.on = previous;
                    let key = format!("karaoke.unavailable.{e}");
                    let msg = t(&key);
                    toast::error(cx, if msg == key { t("karaoke.error.failed") } else { msg });
                    // Picks up the reason, so the panel says it instead of failing again.
                    k.refresh(cx);
                    cx.notify();
                }
            },
        );
    }

    /// Switch tier. One not downloaded opens setup for it; once it lands, karaoke stays as it was.
    pub fn choose(&mut self, tier: usize, cx: &mut Context<Self>) {
        if tier == self.selected {
            return;
        }
        if !self.models[tier].installed {
            self.ask(tier, self.on, cx);
            return;
        }
        self.select(tier, false, cx);
    }

    /// Run on `tier` (downloaded), turning karaoke on after if `enable`.
    fn select(&mut self, tier: usize, enable: bool, cx: &mut Context<Self>) {
        let previous = self.selected;
        self.selected = tier;
        cx.notify();
        let st = self.state.clone();
        nav::fetch(
            cx,
            async move { karaoke_ctl::set_model(&st, model_id(tier)).await },
            move |k, r, cx| {
                match r {
                    Ok(_) if enable && !k.on => k.set_on(true, cx),
                    Ok(_) => {}
                    Err(_) => {
                        k.selected = previous;
                        toast::error(cx, t("karaoke.error.failed"));
                    }
                }
                // Only once the engine stored the pick: a status read sooner carries the old tier back.
                k.refresh(cx);
                cx.notify();
            },
        );
    }

    /// Fetch `tier`, or, already downloaded, run on it (and turn on if setup was asked to).
    pub fn download(&mut self, tier: usize, cx: &mut Context<Self>) {
        if self.models[tier].installed {
            let enable = self.consent.take().is_some_and(|c| c.enable_after);
            self.select(tier, enable, cx);
            return;
        }
        // The engine fetches one at a time, and refuses a second without a word.
        if self.downloading() {
            return;
        }
        // Shown at once, before the first progress lands: no dead click.
        let m = &mut self.models[tier];
        m.error = None;
        m.downloading = true;
        m.downloaded = 0;
        cx.notify();
        if let Err(e) = karaoke_ctl::download(&self.state, model_id(tier)) {
            self.models[tier].downloading = false;
            toast::error(cx, e);
        }
    }

    pub fn cancel(&mut self, cx: &mut Context<Self>) {
        self.consent = None;
        cx.notify();
        let _ = karaoke_ctl::cancel_download(&self.state);
    }

    /// Close setup without fetching anything.
    pub fn dismiss(&mut self, cx: &mut Context<Self>) {
        if self.consent.take().is_some() {
            cx.notify();
        }
    }

    /// The model karaoke runs on cannot go; any other can, on or off.
    pub fn in_use(&self, tier: usize) -> bool {
        karaoke_ctl::in_use(self.on, model_id(self.selected), model_id(tier))
    }

    pub fn delete(&mut self, tier: usize, cx: &mut Context<Self>) {
        let st = self.state.clone();
        nav::fetch(
            cx,
            async move { karaoke_ctl::delete(&st, model_id(tier)).await },
            |k, r, cx| {
                match r {
                    Ok(()) => toast::success(cx, t("karaoke.settings.deleted")),
                    Err(e) if e == "in_use" => {
                        toast::error(cx, t("karaoke.settings.delete_in_use"))
                    }
                    Err(_) => toast::error(cx, t("karaoke.settings.delete_failed")),
                }
                k.refresh(cx);
            },
        );
    }

    /// Prepare again the songs that failed.
    pub fn retry(&mut self, cx: &mut Context<Self>) {
        let st = self.state.clone();
        nav::fetch(cx, async move { karaoke_ctl::retry_failed(&st).await }, |_, (), _| {});
    }

    pub fn set_device(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(pref) = DevicePref::from_key(key) else { return };
        let previous = std::mem::replace(&mut self.device, key.to_owned());
        cx.notify();
        if karaoke_ctl::set_device(&self.state, pref).is_err() {
            self.device = previous;
            toast::error(cx, t("karaoke.settings.device_failed"));
        }
        self.refresh(cx);
    }

    pub fn set_cache_limit(&mut self, mb: u64, cx: &mut Context<Self>) {
        let (st, previous) = (self.state.clone(), self.cache_limit_mb);
        self.cache_limit_mb = mb;
        cx.notify();
        nav::fetch(
            cx,
            async move { karaoke_ctl::set_cache_limit_mb(&st, mb).await },
            move |k, r, cx| {
                match r {
                    Ok(kept) => k.cache_limit_mb = kept,
                    Err(e) => {
                        k.cache_limit_mb = previous;
                        toast::error(cx, e);
                    }
                }
                k.refresh(cx);
            },
        );
    }

    pub fn clear_cache(&mut self, cx: &mut Context<Self>) {
        let st = self.state.clone();
        nav::fetch(cx, async move { karaoke_ctl::clear_cache(&st).await }, |k, r, cx| {
            match r {
                Ok(()) => toast::success(cx, t("karaoke.settings.cleared")),
                Err(e) => toast::error(cx, e),
            }
            k.refresh(cx);
        });
    }

    /// Hear `percent` of the vocals. `save` keeps it, for the end of a drag.
    pub fn set_vocals(&mut self, percent: u8, save: bool, cx: &mut Context<Self>) {
        self.state.set_karaoke_vocals(percent, save);
        cx.notify();
    }

    /// What karaoke does to a song that is ready, now that some of the vocals can stay: `gone` or,
    /// with the level, `some`.
    fn ready_line(&self, gone: &str, some: &str) -> String {
        match self.state.karaoke_vocals() {
            0 => t(gone),
            pct => tf(some, &[("pct", &pct.to_string())]),
        }
    }
}

/// The line under the song playing in the panel, while it is not ready.
fn now_line(phase: Phase, pct: u32, eta: Option<f64>, started: bool, incomplete: bool) -> String {
    match phase {
        Phase::TooLong => t("karaoke.panel.now_too_long"),
        Phase::Error if incomplete => t("karaoke.error.incomplete_download"),
        Phase::Error => t("karaoke.error.failed"),
        _ if !started => t("karaoke.panel.now_starting"),
        _ => {
            let pct = pct.to_string();
            match eta {
                None => tf("karaoke.panel.now_progress", &[("pct", &pct)]),
                Some(s) if s < 45. => tf("karaoke.panel.now_progress_soon", &[("pct", &pct)]),
                Some(s) => {
                    let min = ((s / 60.).round() as u64).max(1).to_string();
                    tf("karaoke.panel.now_progress_eta", &[("pct", &pct), ("min", &min)])
                }
            }
        }
    }
}

/// One to three bars: a tier's place on the speed-for-quality trade.
pub(super) fn bars(level: u8, step: f32, lit: bool, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    let on = if lit { theme.primary } else { theme.muted_foreground.opacity(0.6) };
    div().flex().items_end().gap(px(2.)).h(px(step * 4.)).children((1..=3u8).map(|n| {
        div().w(px(3.)).h(px(step + step * n as f32)).rounded_full().bg(if n <= level {
            on
        } else {
            theme.muted_foreground.opacity(0.2)
        })
    }))
}

/// A thin progress bar (`h-1` / `h-1.5`).
pub(super) fn progress_bar(share: f64, h: f32, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    div().w_full().h(px(h)).rounded_full().bg(theme.muted).overflow_hidden().child(
        div()
            .h_full()
            .rounded_full()
            .bg(theme.primary)
            .w(gpui::relative(share.clamp(0., 1.) as f32)),
    )
}

/// The setup dialog over the main window, while `model.consent` holds.
fn open_setup(model: Entity<Karaoke>, cx: &mut App) {
    let Some(w) = cx.try_global::<super::Main>().and_then(|m| m.window) else {
        model.update(cx, |k, _| k.setup_open = false);
        return;
    };
    // Untyped: a typed handle's update holds the kit root, which the dialog reads.
    let w = gpui::AnyWindowHandle::from(w);
    let _ = w.update(cx, |_, window, cx| {
        let view = cx.new(|cx| Setup::new(model.clone(), window, cx));
        window.open_dialog(cx, move |dialog, window, cx| {
            // A download in flight ends with Cancel, not with a click past the dialog.
            let busy = view.read(cx).model.read(cx).downloading();
            widgets::dialog(dialog, window, cx)
                .w(px(448.))
                .p_0()
                .overlay_closable(!busy)
                .keyboard(!busy)
                .close_button(!busy)
                .child(view.clone())
        });
    });
}

struct Setup {
    model: Entity<Karaoke>,
    /// What the dialog last drew its frame for: a change redraws the window, which builds it.
    busy: bool,
    _subs: Vec<gpui::Subscription>,
}

impl Setup {
    fn new(model: Entity<Karaoke>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let watch = cx.observe_in(&model, window, |this, model, window, cx| {
            let k = model.read(cx);
            if k.consent.is_none() {
                window.close_dialog(cx);
                return;
            }
            let busy = k.downloading();
            if busy != this.busy {
                this.busy = busy;
                window.refresh();
            }
            cx.notify();
        });
        // However it closes (Not now, Esc, a click outside, the download landing), it is gone.
        let gone = cx.on_release(|this, cx| {
            this.model.update(cx, |k, cx| {
                k.setup_open = false;
                k.dismiss(cx);
            })
        });
        Setup { model, busy: false, _subs: vec![watch, gone] }
    }
}

/// "Downloaded from GitHub ...", the runtime line for this system, and the credit.
fn small_print() -> String {
    let runtime = if cfg!(windows) {
        format!("{} {}", t("karaoke.consent.runtime_windows"), t("karaoke.consent.directml"))
    } else if cfg!(target_os = "linux") {
        t("karaoke.consent.runtime_linux")
    } else {
        t("karaoke.consent.runtime")
    };
    format!("{} {} {}", t("karaoke.consent.source"), runtime, t("karaoke.consent.credit"))
}

impl Render for Setup {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let k = self.model.read(cx);
        let Some(consent) = k.consent else { return div().into_any_element() };
        let tier = consent.tier;
        let m = k.models[tier].clone();
        let downloading = k.downloading();
        let models = k.models.clone();
        let theme = cx.theme();
        let (muted, primary, border) = (theme.muted_foreground, theme.primary, theme.border);
        let model = self.model.clone();
        let name = |key: &str| t(&format!("karaoke.settings.model_{key}"));

        let options = TIERS.iter().enumerate().map(|(i, &(key, level))| {
            let lit = i == tier;
            let model = model.clone();
            let (have, size) = (models[i].installed, mb(models[i].total));
            motion::hovered(motion::key("karaoke-tier", key), move |h, _, cx| {
                let side = if have {
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .text_color(primary)
                        .child(icon("Tick02Icon").size(px(14.)).text_color(primary))
                        .child(t("karaoke.setup.downloaded"))
                } else {
                    div().child(size)
                };
                let theme = cx.theme();
                let edge = if lit {
                    theme.primary
                } else {
                    motion::mix(theme.border, theme.foreground.opacity(0.25), h.t)
                };
                let model = model.clone();
                let el = div()
                    .id(motion::key("karaoke-tier", key))
                    .flex()
                    .items_center()
                    .gap_3()
                    .rounded(theme::radius_xl())
                    .border_1()
                    .border_color(edge)
                    .when(lit, |d| d.bg(theme.primary.opacity(0.08)))
                    .px(px(14.))
                    .py_3()
                    .when(!downloading, |d| {
                        d.cursor_pointer().on_click(move |_, _, cx| {
                            model.update(cx, |k, cx| {
                                if let Some(c) = k.consent.as_mut() {
                                    c.tier = i;
                                }
                                cx.notify();
                            })
                        })
                    })
                    .child(
                        div()
                            .size_4()
                            .flex_none()
                            .flex()
                            .items_end()
                            .child(bars(level, 4., lit, cx)),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(name(key)))
                            .child(
                                div()
                                    .mt(px(2.))
                                    .text_xs()
                                    .line_height(gpui::relative(1.6))
                                    .text_color(theme.muted_foreground)
                                    .child(t(&format!("karaoke.settings.model_{key}_desc"))),
                            ),
                    )
                    .child(
                        div().flex_none().text_xs().text_color(theme.muted_foreground).child(side),
                    );
                h.track(el).into_any_element()
            })
        });

        let point = |name: &'static str, key: &str| {
            div()
                .flex()
                .gap(px(10.))
                .child(icon(name).size_4().flex_none().mt(px(1.)).text_color(muted))
                .child(div().min_w_0().child(t(key)))
        };

        let footer = if m.downloading {
            let share = if m.total > 0 { m.downloaded as f64 / m.total as f64 } else { 0. };
            let done = format!("{:.1}", m.downloaded.min(m.total) as f64 / 1_048_576.);
            let total = format!("{:.1}", m.total as f64 / 1_048_576.);
            let model = model.clone();
            div()
                .flex()
                .items_center()
                .gap_3()
                .child(
                    div().min_w_0().flex_1().child(progress_bar(share, 6., cx)).child(
                        div().mt(px(6.)).text_xs().text_color(muted).child(tf(
                            "karaoke.setup.progress",
                            &[("done", &done), ("total", &total)],
                        )),
                    ),
                )
                .child(
                    button("karaoke-cancel")
                        .outline()
                        .label(t("karaoke.cancel"))
                        .px_3()
                        .on_click(move |_, _, cx| model.update(cx, |k, cx| k.cancel(cx))),
                )
                .into_any_element()
        } else {
            let (later, act) = (model.clone(), model.clone());
            let label = if m.installed {
                tf("karaoke.setup.use", &[("name", &name(TIERS[tier].0))])
            } else if m.error.is_some() {
                t("karaoke.retry")
            } else if m.total > 0 {
                tf("karaoke.setup.download", &[("size", &mb(m.total))])
            } else {
                t("karaoke.download")
            };
            div()
                .flex()
                .items_center()
                .gap_3()
                .child(div().flex_1())
                .child(
                    button("karaoke-later")
                        .custom(widgets::ghost(theme.foreground, cx))
                        .label(t("karaoke.not_now"))
                        .px_3()
                        .on_click(move |_, _, cx| later.update(cx, |k, cx| k.dismiss(cx))),
                )
                .child(
                    button("karaoke-get")
                        .primary()
                        .px_3()
                        .when(!m.installed, |b| {
                            b.icon(gpui_component::Icon::new(super::tracks::Hi("Download04Icon")))
                        })
                        .label(label)
                        // The engine fetches one tier at a time.
                        .disabled(downloading && !m.installed)
                        .on_click(move |_, _, cx| act.update(cx, |k, cx| k.download(tier, cx))),
                )
                .into_any_element()
        };

        let max_h = super::page_size(window).height * 0.85;
        div()
            .max_h(max_h)
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap_3()
                    .px_6()
                    .pt_6()
                    .pb_4()
                    .pr(px(56.))
                    .child(
                        div()
                            .size_10()
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(theme::radius_xl())
                            .bg(primary.opacity(0.1))
                            .child(icon("MicVocalIcon").size_5().text_color(primary)),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .font_family(theme::heading())
                                    .text_base()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(t("karaoke.setup.title"))
                                    .child(experimental(cx)),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .line_height(gpui::relative(1.6))
                                    .text_color(muted)
                                    .child(t("karaoke.setup.desc")),
                            ),
                    ),
            )
            .child(
                div()
                    .id("karaoke-setup-body")
                    .min_h_0()
                    .flex_1()
                    .overflow_y_scroll()
                    .px_6()
                    .pb_5()
                    .child(label(t("karaoke.panel.quality"), cx))
                    .child(div().flex().flex_col().gap_2().children(options))
                    .child(
                        div()
                            .mt_5()
                            .flex()
                            .flex_col()
                            .gap(px(10.))
                            .text_xs()
                            .line_height(gpui::relative(1.6))
                            .text_color(muted)
                            .child(point("ComputerIcon", "karaoke.setup.local"))
                            .child(point("Download04Icon", "karaoke.consent.redownload"))
                            .child(point("HardDriveIcon", "karaoke.setup.cache")),
                    )
                    .child(
                        div()
                            .mt_5()
                            .text_size(px(11.))
                            .line_height(gpui::relative(1.6))
                            .text_color(muted.opacity(0.8))
                            .child(small_print())
                            .child(credit_link()),
                    )
                    .when_some(m.error.clone(), |d, code| {
                        let danger = cx.theme().danger;
                        d.child(
                            div()
                                .mt_4()
                                .rounded(theme::radius_lg())
                                .border_1()
                                .border_color(danger.opacity(0.4))
                                .bg(danger.opacity(0.1))
                                .px_3()
                                .py(px(10.))
                                .text_xs()
                                .text_color(danger)
                                .child(t(&format!("karaoke.download_error.{code}"))),
                        )
                    }),
            )
            .child(div().border_t_1().border_color(border).px_6().py_4().child(footer))
            .into_any_element()
    }
}

/// "Ultimate Vocal Remover", a link in the small print.
fn credit_link() -> impl IntoElement {
    motion::hovered("karaoke-credit", move |h, _, cx| {
        let theme = cx.theme();
        let el = div()
            .id("karaoke-credit")
            .mt_1()
            .cursor_pointer()
            .underline()
            .text_color(motion::mix(theme.foreground, theme.primary, h.t))
            .on_click(|_, _, cx| cx.open_url(UVR_URL))
            .child(t("karaoke.consent.credit_link"));
        h.track(el).into_any_element()
    })
}

/// A small uppercase label over a block (`LABEL` in the setup dialog).
fn label(text: String, cx: &App) -> impl IntoElement {
    div()
        .mb_2()
        .px_1()
        .text_size(px(11.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(cx.theme().muted_foreground)
        .child(text.to_uppercase())
}

/// The Experimental pill, with what it means on hover.
fn experimental(cx: &App) -> impl IntoElement {
    div()
        .id("karaoke-experimental")
        .child(super::settings::badge(t("settings.themes.experimental"), cx))
        .tooltip(|window, cx| Tooltip::new(t("karaoke.experimental_tooltip")).build(window, cx))
}

/// The switch in the lyrics footer, and its panel.
pub struct Switcher {
    model: Entity<Karaoke>,
    playback: Entity<Playback>,
    panel: Entity<Panel>,
    open: bool,
    _subs: Vec<gpui::Subscription>,
}

impl Switcher {
    pub fn new(playback: Entity<Playback>, queue: Entity<Queue>, cx: &mut Context<Self>) -> Self {
        let model = model(cx);
        let me = cx.entity().downgrade();
        let panel = cx.new(|cx| Panel::new(model.clone(), playback.clone(), queue, me, cx));
        let subs = vec![
            cx.observe(&model, |_, _, cx| cx.notify()),
            cx.observe(&playback, |_, _, cx| cx.notify()),
        ];
        Switcher { model, playback, panel, open: false, _subs: subs }
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if self.open {
            self.open = false;
            cx.notify();
        }
    }
}

/// The ring around the icon while this song is being prepared, filling with its progress.
fn ring(progress: Option<f64>, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    let (track, fill) = (theme.muted, theme.primary);
    let share = progress.unwrap_or(0.).clamp(0., 1.) as f32;
    gpui::canvas(
        |_, _, _| {},
        move |b, _, window, _| {
            let c = b.center();
            let r = b.size.width.min(b.size.height) / 2. - px(0.75);
            let arc = |from: f32, to: f32, colour: Hsla, window: &mut Window| {
                if to <= from {
                    return;
                }
                let n = ((to - from) * 48.).ceil().max(2.) as usize;
                let mut path = PathBuilder::stroke(px(1.5));
                for i in 0..=n {
                    let a = std::f32::consts::TAU * (from + (to - from) * i as f32 / n as f32)
                        - std::f32::consts::FRAC_PI_2;
                    let p = gpui::point(c.x + r * a.cos(), c.y + r * a.sin());
                    if i == 0 {
                        path.move_to(p)
                    } else {
                        path.line_to(p)
                    }
                }
                if let Ok(path) = path.build() {
                    window.paint_path(path, colour);
                }
            };
            arc(share, 1., track, window);
            arc(0., share, fill, window);
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

impl Render for Switcher {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let k = self.model.read(cx);
        let now = self.playback.read(cx).now.as_ref().map(|s| s.video_id.clone());
        let (phase, progress, _) = k.status(now.as_deref());
        let on = k.on;
        let unavailable = !on && k.reason.is_some();
        let theme = cx.theme();
        let tone = match phase {
            Phase::Error => theme.danger,
            Phase::TooLong => theme.primary.opacity(0.5),
            _ if on => theme.primary,
            _ if unavailable => theme.muted_foreground.opacity(0.5),
            _ => theme.muted_foreground,
        };
        let tip = match phase {
            Phase::Off => t("player.karaoke"),
            Phase::Error => t("karaoke.button.failed"),
            Phase::TooLong => t("karaoke.button.too_long"),
            Phase::Preparing => t("karaoke.button.preparing"),
            Phase::Ready => k.ready_line("karaoke.button.ready", "karaoke.button.ready_level"),
        };
        let wash = theme.foreground.opacity(0.1);
        let hover = if on || unavailable { tone } else { theme.foreground };
        let variant = ButtonCustomVariant::new(cx)
            .color(theme.transparent)
            .foreground(tone)
            .hover(wash)
            .active(wash);
        let glyph = if phase == Phase::Preparing {
            div()
                .relative()
                .size(px(18.))
                .flex()
                .items_center()
                .justify_center()
                .child(ring(progress, cx))
                .child(icon("MicVocalIcon").size_3().text_color(theme.primary))
                .into_any_element()
        } else {
            icon("MicVocalIcon").size(px(14.)).text_color(tone).into_any_element()
        };
        let model = self.model.clone();
        let toggle = button("karaoke-toggle")
            .custom(variant)
            .h(px(20.))
            .px_2()
            .flex_none()
            .tooltip(tip)
            .child(glyph)
            .on_click(move |_, _, cx| model.update(cx, |k, cx| k.toggle(cx)));
        let open = self.open;
        let chevron = button("karaoke-more")
            .custom(
                ButtonCustomVariant::new(cx)
                    .color(theme.transparent)
                    .foreground(if open { theme.foreground } else { theme.muted_foreground })
                    .hover(theme.transparent)
                    .active(theme.transparent),
            )
            .w(px(16.))
            .h(px(24.))
            .p_0()
            .ml(px(-4.))
            .tooltip(t("karaoke.button.options"))
            .child(icon("ArrowUp01Icon").size_3().flex_none().text_color(if open {
                theme.foreground
            } else {
                hover.opacity(0.9)
            }));
        let me = cx.entity().downgrade();
        let panel = self.panel.clone();
        let popover = Popover::new("karaoke-panel")
            .anchor(Anchor::BottomRight)
            .offset(px(10.))
            .open(open)
            .on_open_change(move |open, _, cx| {
                let _ = me.update(cx, |s, cx| {
                    s.open = *open;
                    cx.notify();
                });
            })
            .trigger(chevron)
            .p_0()
            .w(px(320.))
            .rounded(theme::radius_xl())
            .content(move |_, _, _| panel.clone().into_any_element());
        div().flex().flex_none().items_center().child(toggle).child(popover)
    }
}

/// What karaoke is doing: the song playing and the next two, and the quality.
pub struct Panel {
    model: Entity<Karaoke>,
    playback: Entity<Playback>,
    queue: Entity<Queue>,
    switcher: gpui::WeakEntity<Switcher>,
    vocals: Entity<SliderState>,
    _subs: Vec<gpui::Subscription>,
}

impl Panel {
    fn new(
        model: Entity<Karaoke>,
        playback: Entity<Playback>,
        queue: Entity<Queue>,
        switcher: gpui::WeakEntity<Switcher>,
        cx: &mut Context<Self>,
    ) -> Self {
        let vocals = cx.new(|_| SliderState::new().min(0.).max(100.).step(1.));
        let subs = vec![
            cx.observe(&model, |_, _, cx| cx.notify()),
            cx.observe(&queue, |_, _, cx| cx.notify()),
            cx.subscribe(&vocals, |this, _, ev: &SliderEvent, cx| {
                let (SliderEvent::Change(v) | SliderEvent::Release(v)) = ev;
                let (pct, end) = (v.start() as u8, matches!(ev, SliderEvent::Release(_)));
                this.model.update(cx, |k, cx| k.set_vocals(pct, end, cx));
            }),
        ];
        Panel { model, playback, queue, switcher, vocals, _subs: subs }
    }

    fn close(&self, cx: &mut App) {
        let _ = self.switcher.update(cx, |s, cx| s.close(cx));
    }
}

impl Render for Panel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Another view's panel, or a restored backup, may have moved it.
        let vocals = self.model.read(cx).state.karaoke_vocals();
        if self.vocals.read(cx).value().start() != f32::from(vocals) {
            self.vocals.update(cx, |s, cx| s.set_value(f32::from(vocals), window, cx));
        }
        let k = self.model.read(cx);
        let now = self.playback.read(cx).now.clone();
        let (phase, progress, incomplete) = k.status(now.as_ref().map(|s| s.video_id.as_str()));
        let on = k.on;
        let reason = if on { None } else { k.reason.clone() };
        let selected = k.selected;
        let installed: Vec<bool> = k.models.iter().map(|m| m.installed).collect();
        let sizes: Vec<u64> = k.models.iter().map(|m| m.total).collect();
        let eta = now.as_ref().and_then(|s| k.track(&s.video_id)).and_then(|t| t.eta);
        let queue = self.queue.read(cx);
        let up_next: Vec<_> = k
            .slots
            .iter()
            .filter(|s| now.as_ref().is_none_or(|n| n.video_id != s.video_id))
            .filter_map(|s| {
                queue
                    .items
                    .iter()
                    .find(|i| i.video_id == s.video_id)
                    .map(|i| (s.clone(), i.clone()))
            })
            .collect();
        let theme = cx.theme();
        let (muted, primary, danger, border) =
            (theme.muted_foreground, theme.primary, theme.danger, theme.border);
        let model = self.model.clone();
        let me = cx.entity().downgrade();
        let section = || div().border_t_1().border_color(border).px_4().py_3();
        let small = |id: &'static str, label: String| {
            button(id).outline().label(label).h(px(28.)).px_3().text_xs()
        };

        let header = {
            let model = model.clone();
            let me = me.clone();
            div()
                .flex()
                .items_start()
                .gap_3()
                .px_4()
                .pt(px(14.))
                .pb_3()
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .font_family(theme::heading())
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(div().min_w_0().child(t("karaoke.panel.title")))
                                .child(experimental(cx)),
                        )
                        .child(
                            div()
                                .mt(px(2.))
                                .text_xs()
                                .line_height(gpui::relative(1.6))
                                .text_color(muted)
                                .child(t("karaoke.panel.hint")),
                        ),
                )
                .child(div().mt(px(2.)).child(Switch::new("karaoke-switch").checked(on).on_change(
                    move |_, _, cx| {
                        // Not set up yet: turning on opens setup, which should not sit behind this.
                        let k = model.read(cx);
                        if !k.on && !k.models[k.selected].installed {
                            let _ = me.update(cx, |p, cx| p.close(cx));
                        }
                        model.update(cx, |k, cx| k.toggle(cx));
                    },
                )))
        };

        let status = if let Some(reason) = reason.clone() {
            let model = model.clone();
            let retry = reason != "proxy" && reason != "not_installed";
            Some(
                section()
                    .child(
                        div()
                            .flex()
                            .gap(px(10.))
                            .rounded(theme::radius_lg())
                            .bg(theme.muted.opacity(0.6))
                            .p_3()
                            .child(
                                icon("Alert02Icon")
                                    .size_4()
                                    .flex_none()
                                    .mt(px(1.))
                                    .text_color(muted),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .text_xs()
                                            .line_height(gpui::relative(1.6))
                                            .child(t(&format!("karaoke.unavailable.{reason}"))),
                                    )
                                    .when(retry, |d| {
                                        d.child(
                                            div()
                                                .mt(px(10.))
                                                .flex()
                                                .flex_wrap()
                                                .gap_2()
                                                .when(reason == "vc_runtime", |d| {
                                                    d.child(
                                                        small(
                                                            "karaoke-vc",
                                                            t("karaoke.settings.get_vc_redist"),
                                                        )
                                                        .on_click(|_, _, cx| {
                                                            cx.open_url(VC_REDIST_URL)
                                                        }),
                                                    )
                                                })
                                                // Turning on again is the check: it retries the load.
                                                .child(
                                                    small(
                                                        "karaoke-again",
                                                        t("karaoke.panel.try_again"),
                                                    )
                                                    .on_click(move |_, _, cx| {
                                                        model.update(cx, |k, cx| k.toggle(cx))
                                                    }),
                                                ),
                                        )
                                    }),
                            ),
                    )
                    .into_any_element(),
            )
        } else if !on {
            Some(
                section()
                    .text_xs()
                    .line_height(gpui::relative(1.6))
                    .text_color(muted)
                    .child(t("karaoke.panel.off"))
                    .into_any_element(),
            )
        } else {
            None
        };

        let playing = now.filter(|_| on).map(|song| {
            let pct = (progress.unwrap_or(0.) * 100.).round() as u32;
            let line = match phase {
                Phase::Ready => {
                    k.ready_line("karaoke.panel.now_ready", "karaoke.panel.now_ready_level")
                }
                _ => now_line(phase, pct, eta, progress.is_some(), incomplete),
            };
            let tone = match phase {
                Phase::Ready => primary,
                Phase::Error => danger,
                _ => muted,
            };
            let model = model.clone();
            section()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .child(widgets::cover(&song, 40., theme::radius_md(), 96, cx))
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .child(
                                    div()
                                        .truncate()
                                        .text_sm()
                                        .font_weight(FontWeight::MEDIUM)
                                        .child(song.title.clone()),
                                )
                                .child(div().truncate().text_xs().text_color(tone).child(line)),
                        )
                        .when(phase == Phase::Ready, |d| {
                            d.child(icon("Tick02Icon").size_4().flex_none().text_color(primary))
                        }),
                )
                .when(phase == Phase::Preparing, |d| {
                    // Progress lands every 250 ms: no tween, it would only lag behind it.
                    d.child(div().mt_3().child(progress_bar(progress.unwrap_or(0.), 4., cx))).child(
                        div()
                            .mt_2()
                            .text_xs()
                            .line_height(gpui::relative(1.6))
                            .text_color(muted)
                            .child(t("karaoke.panel.now_swap")),
                    )
                })
                .when(phase == Phase::Error, |d| {
                    d.child(
                        div().mt_3().child(
                            small("karaoke-retry", t("karaoke.panel.try_again"))
                                .on_click(move |_, _, cx| model.update(cx, |k, cx| k.retry(cx))),
                        ),
                    )
                })
                .into_any_element()
        });

        let level = on.then(|| {
            section()
                .flex()
                .items_center()
                .gap_3()
                .text_xs()
                .child(
                    div()
                        .flex_none()
                        .max_w(px(120.))
                        .truncate()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(muted)
                        .child(t("karaoke.panel.vocals")),
                )
                .child(widgets::slider("karaoke-vocals", &self.vocals, false, true, cx))
                .child(div().flex_none().w_8().text_right().child(format!("{vocals}%")))
                .into_any_element()
        });

        let next = on.then(|| {
            let rows = up_next.into_iter().map(|(slot, song)| {
                let state = match slot.phase {
                    Some(Phase::Ready) => div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .text_color(primary)
                        .child(icon("Tick02Icon").size(px(14.)).text_color(primary))
                        .child(t("karaoke.panel.slot_ready"))
                        .into_any_element(),
                    Some(Phase::Preparing) => {
                        let p = slot.progress.unwrap_or(0.);
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(div().w_10().child(progress_bar(p, 4., cx)))
                            .child(
                                div()
                                    .w_8()
                                    .text_right()
                                    .text_color(muted)
                                    .child(format!("{}%", (p * 100.).round() as u32)),
                            )
                            .into_any_element()
                    }
                    Some(Phase::Error) => div()
                        .text_color(danger)
                        .child(t("karaoke.panel.slot_failed"))
                        .into_any_element(),
                    _ => div()
                        .text_color(muted)
                        .child(t("karaoke.panel.slot_waiting"))
                        .into_any_element(),
                };
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(widgets::cover(&song, 32., theme::radius_md(), 96, cx))
                    .child(div().min_w_0().flex_1().truncate().text_xs().child(song.title.clone()))
                    .child(div().flex_none().text_xs().child(state))
            });
            let rows: Vec<_> = rows.collect();
            section()
                .child(
                    div()
                        .mb_2()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(muted)
                        .child(t("karaoke.panel.up_next")),
                )
                .map(|d| {
                    if rows.is_empty() {
                        d.child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .child(t("karaoke.panel.up_next_empty")),
                        )
                    } else {
                        d.child(div().flex().flex_col().gap_2().children(rows))
                    }
                })
                .into_any_element()
        });

        let quality = reason.is_none().then(|| {
            let cards = TIERS.iter().enumerate().map(|(i, &(key, level))| {
                let lit = i == selected;
                let model = model.clone();
                let me = me.clone();
                let ready = installed[i];
                let size = mb(sizes[i]);
                motion::hovered(motion::key("karaoke-quality", key), move |h, _, cx| {
                    let theme = cx.theme();
                    let edge = if lit {
                        theme.primary
                    } else {
                        motion::mix(theme.border, theme.foreground.opacity(0.25), h.t)
                    };
                    let (model, me) = (model.clone(), me.clone());
                    let el = div()
                        .id(motion::key("karaoke-quality", key))
                        .flex()
                        .flex_col()
                        .items_start()
                        .gap(px(6.))
                        .rounded(theme::radius_lg())
                        .border_1()
                        .border_color(edge)
                        .when(lit, |d| d.bg(theme.primary.opacity(0.08)))
                        .px(px(10.))
                        .py_2()
                        .cursor_pointer()
                        .on_click(move |_, _, cx| {
                            if !ready {
                                let _ = me.update(cx, |p, cx| p.close(cx));
                            }
                            model.update(cx, |k, cx| k.choose(i, cx));
                        })
                        .child(bars(level, 3., lit, cx))
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .child(t(&format!("karaoke.settings.model_{key}"))),
                        )
                        .when(!ready, |d| {
                            d.child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .text_size(px(11.))
                                    .text_color(theme.muted_foreground)
                                    .child(
                                        icon("Download04Icon")
                                            .size_3()
                                            .text_color(theme.muted_foreground),
                                    )
                                    .child(size.clone()),
                            )
                        });
                    h.track(el).into_any_element()
                })
            });
            section()
                .child(
                    div()
                        .mb_2()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(muted)
                        .child(t("karaoke.panel.quality")),
                )
                .child(div().grid().grid_cols(3).gap(px(6.)).children(cards))
                .child(
                    div()
                        .mt_2()
                        .text_xs()
                        .line_height(gpui::relative(1.6))
                        .text_color(muted)
                        .child(t(&format!("karaoke.settings.model_{}_desc", TIERS[selected].0))),
                )
                .into_any_element()
        });

        let settings = motion::hovered("karaoke-settings", move |h, _, cx| {
            let theme = cx.theme();
            let me = me.clone();
            let el = div()
                .id("karaoke-settings")
                .flex()
                .items_center()
                .gap_3()
                .rounded(theme::radius_lg())
                .px(px(10.))
                .py_2()
                .cursor_pointer()
                .bg(theme.foreground.opacity(0.1 * h.t))
                .text_sm()
                .text_color(motion::mix(theme.muted_foreground, theme.foreground, h.t))
                .on_click(move |_, window, cx| {
                    let _ = me.update(cx, |p, cx| p.close(cx));
                    super::open_karaoke_settings(window, cx);
                })
                .child(icon("Settings02Icon").size_4().text_color(motion::mix(
                    theme.muted_foreground,
                    theme.foreground,
                    h.t,
                )))
                .child(t("karaoke.panel.settings"));
            h.track(el).into_any_element()
        });

        // A short window scrolls the middle; the switch and the way to Settings stay in reach.
        let max_h = (super::page_size(window).height - px(120.)).max(px(240.));
        div()
            .w_full()
            .max_h(max_h)
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(header)
            .child(
                div()
                    .id("karaoke-panel-body")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .children(status)
                    .children(playing)
                    .children(level)
                    .children(next)
                    .children(quality),
            )
            .child(div().border_t_1().border_color(border).p(px(6.)).child(settings))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eta_waits_for_movement_and_restarts() {
        let t0 = Instant::now();
        let mut c = None;
        assert_eq!(eta(&mut c, 0.10, t0), None);
        // Under 3% moved: no estimate yet.
        assert_eq!(eta(&mut c, 0.12, t0 + Duration::from_secs(2)), None);
        // 10% in 10 s, 80% left: 80 s.
        let e = eta(&mut c, 0.20, t0 + Duration::from_secs(10)).unwrap();
        assert!((e - 80.).abs() < 0.01, "{e}");
        // Going backwards is a restarted job.
        assert_eq!(eta(&mut c, 0.05, t0 + Duration::from_secs(12)), None);
        // So is 30 s of silence.
        assert_eq!(eta(&mut c, 0.30, t0 + Duration::from_secs(50)), None);
    }

    #[test]
    fn the_now_line_reads_the_phase() {
        assert_eq!(
            now_line(Phase::Preparing, 0, None, false, false),
            t("karaoke.panel.now_starting")
        );
        assert_eq!(
            now_line(Phase::Error, 0, None, false, true),
            t("karaoke.error.incomplete_download")
        );
        assert!(now_line(Phase::Preparing, 40, Some(600.), true, false).contains("10"));
    }

    #[test]
    fn tiers_are_the_engines() {
        for (key, _) in TIERS {
            assert_eq!(ModelId::from_key(key).map(|m| m.key()), Some(key));
        }
    }
}
