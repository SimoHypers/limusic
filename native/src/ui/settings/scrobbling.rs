//! Settings ▸ Scrobbling (`ScrobbleSettings.svelte`): the Last.fm and ListenBrainz accounts, when a
//! play counts, rules that rewrite every track and fixes for single ones, beside a preview of what
//! the profile will show. The options are one JSON blob (`lastfm_config`) the scrobbler in core
//! reads; the preview is core's own `resolve`, so it cannot disagree with what is sent.

use std::hash::{DefaultHasher, Hash, Hasher};

use gpui::{
    div, img, prelude::*, px, relative, Anchor, AnyElement, App, Context, Div, Entity, FontWeight,
    Global, SharedString, Subscription, Window,
};
use gpui_component::button::ButtonVariants as _;
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::popover::Popover;
use gpui_component::slider::{SliderEvent, SliderState};
use gpui_component::tab::{Tab as KitTab, TabBar};
use gpui_component::tooltip::Tooltip;
use gpui_component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _};
use innertube::SongItem;
use limusic_core::lastfm::{self, Resolved, ScrobbleConfig};
use limusic_core::listenbrainz;
use limusic_core::state::AppState;
use serde_json::{json, Value};

use super::super::tracks::Hi;
use super::super::{covers, motion, nav, toast, widgets};
use super::rows::{self, Row, Section};
use super::{Settings, Tab};
use crate::i18n::{t, tf};
use crate::theme;

const CONFIG_KEY: &str = "lastfm_config";
const PRIMARY_KEY: &str = "lastfm_primary_artist";
const STRICT_KEY: &str = "lastfm_primary_strict";
const LB_SETTINGS: &str = "https://listenbrainz.org/settings/";
const METABRAINZ_PROFILE: &str = "https://metabrainz.org/profile";
/// Edits listed before "Show all": an import can bring hundreds.
const EDITS_SHOWN: usize = 5;
/// And how many more each press brings: every row drawn is built on every frame.
const EDITS_MORE: usize = 100;
/// Rules listed before "Show all": each has two fields, and Pano allows 300.
const RULES_SHOWN: usize = 20;
const FIELDS: [&str; 3] = ["title", "artist", "album"];
const EDIT_ORDER: [&str; 3] = ["artist", "title", "album"];

/// The ready-made rules under Add rule, as `PRESETS` in `ui/src/lib/scrobble.ts` has them:
/// `(id, field, find, replace)`, the id naming `settings.scrobbling.preset_<id>`.
const PRESETS: &[(&str, &str, &str, &str)] = &[
    (
        "video_tags",
        "title",
        r"\s*[(\[](?:official\s+)?(?:music\s+|lyrics?\s+)?(?:video|audio|lyrics?|visuali[sz]er|hd|hq|4k)[)\]]",
        "",
    ),
    ("remastered", "title", r"^(.+) [(\[/-][^()\[\]]*?re-?mastere?d?[^)\[\]]*?(?:[)\]/-]|$)", "$1"),
    (
        "explicit",
        "title",
        r"^(.*) (?:- |\(|\[|/)(?:explicit|clean)(?: .*?version| edit(?:ed)?)?[)\]]?$",
        "$1",
    ),
    ("topic", "artist", r"\s+-\s+topic$", ""),
    ("vevo", "artist", "vevo$", ""),
];

/// Connections in flight, and ListenBrainz refusing listens. Kept for the app, not the dialog, so
/// Settings opened again still shows them. Who is connected is read from the database each draw.
#[derive(Default)]
pub(in crate::ui) struct Accounts {
    lastfm_connecting: bool,
    lb_connecting: bool,
    lb_problem: Option<String>,
}

impl Global for Accounts {}

/// The engine's word on either account (`watchLastfm`, `watchListenBrainz`): the state, and the
/// toast saying what happened. Settings redraws through its observer.
pub(in crate::ui) fn on_event(name: &str, v: &Value, cx: &mut App) {
    if !matches!(name, "lastfm-state" | "listenbrainz-state" | "listenbrainz-problem") {
        return;
    }
    // ListenBrainz refusing listens can arrive before Settings ever opened.
    cx.default_global::<Accounts>();
    let user = v["username"].as_str().unwrap_or("").to_owned();
    let error = v["error"].as_str().map(str::to_owned);
    let connected = v["connected"].as_bool() == Some(true);
    let msg = cx.update_global::<Accounts, _>(|a, _| match name {
        "lastfm-state" => {
            let was = std::mem::take(&mut a.lastfm_connecting);
            Some(match (error, connected) {
                (Some(e), _) => Err(e),
                (None, true) => Ok(tf("integrations.lastfm_scrobbling_as", &[("user", &user)])),
                (None, false) if !was => Ok(t("integrations.lastfm_disconnected")),
                _ => return None,
            })
        }
        "listenbrainz-state" => {
            let was = std::mem::take(&mut a.lb_connecting);
            a.lb_problem = None;
            Some(match (error, connected) {
                (Some(e), _) => Err(e),
                (None, true) => {
                    Ok(tf("integrations.listenbrainz_connected_as", &[("user", &user)]))
                }
                (None, false) if !was => Ok(t("integrations.listenbrainz_disconnected")),
                _ => return None,
            })
        }
        _ => {
            // One toast when refusing starts (the card keeps saying it), none per track.
            a.lb_problem = v.as_str().map(str::to_owned);
            a.lb_problem.as_deref().map(|p| Err(problem_text(p)))
        }
    });
    match msg {
        Some(Ok(m)) => toast::success(cx, m),
        Some(Err(e)) => toast::error(cx, e),
        None => {}
    }
}

/// Why ListenBrainz refuses listens, while it does.
pub(in crate::ui) fn listenbrainz_problem(cx: &App) -> Option<String> {
    cx.try_global::<Accounts>()?.lb_problem.as_deref().map(problem_text)
}

fn problem_text(p: &str) -> String {
    if p == "email" {
        t("settings.scrobbling.lb_problem_email")
    } else {
        t("settings.scrobbling.lb_problem_rejected")
    }
}

/// `{ connected, username }` from core, as the name when connected.
fn user(status: Value) -> Option<String> {
    (status["connected"].as_bool() == Some(true))
        .then(|| status["username"].as_str().unwrap_or("").to_owned())
}

/// The config with every field filled: core's defaults under what is stored.
fn load(state: &AppState) -> Value {
    let cfg = ScrobbleConfig::parse(&state.db.get_setting(CONFIG_KEY).unwrap_or_default());
    serde_json::to_value(cfg).unwrap_or_default()
}

/// One rule's find and replace fields.
pub(super) struct RuleFields {
    find: Entity<InputState>,
    replace: Entity<InputState>,
    _subs: [Subscription; 2],
}

/// Which track the preview shows.
#[derive(Clone, Copy, PartialEq)]
enum Source {
    /// Pinned while its edit is open.
    Picked,
    Live,
    /// Nothing playing: a video upload with the artist in its title, which shows off the options.
    Sample,
}

/// The tab's state that outlives a draw: the config being edited, its fields and sliders, the
/// account profiles and the track editor.
pub(super) struct Scrobbling {
    /// Changed through `scrob_set` only, which counts the change for the preview.
    pub(super) cfg: Value,
    rev: u64,
    percent: Entity<SliderState>,
    minutes: Entity<SliderState>,
    pub(super) rules: Vec<RuleFields>,
    lb_token: Entity<InputState>,
    lb_url: Entity<InputState>,
    lb_custom: bool,
    /// The user each profile was asked for, and its answer.
    lastfm_for: Option<String>,
    lastfm_profile: Option<Value>,
    lb_for: Option<String>,
    lb_profile: Option<listenbrainz::Profile>,
    picked: Option<SongItem>,
    editing: bool,
    /// The editor's artist, title and album (`EDIT_ORDER`), and its skip switch.
    draft: [Entity<InputState>; 3],
    skip: bool,
    edits_shown: usize,
    all_rules: bool,
    /// The last preview: a hash of what it read, the config it parsed, what core resolved.
    preview: Option<(u64, ScrobbleConfig, Resolved)>,
    /// What the bar and status drew last, so a playback tick redraws only when they move.
    drawn: u64,
}

impl Scrobbling {
    pub fn new(
        state: &AppState,
        window: &mut Window,
        cx: &mut Context<Settings>,
    ) -> (Self, Vec<Subscription>) {
        cx.default_global::<Accounts>();
        let cfg = load(state);
        let slider =
            |key: &'static str, min: f32, max: f32, step: f32, cx: &mut Context<Settings>| {
                let v = cfg[key].as_f64().unwrap_or(0.) as f32;
                let s = cx.new(|_| {
                    SliderState::new().min(min).max(max).step(step).default_value(v.clamp(min, max))
                });
                let sub = cx.subscribe(&s, move |this: &mut Settings, _, ev: &SliderEvent, cx| {
                    let (v, save) = match ev {
                        SliderEvent::Change(v) => (v.start(), false),
                        SliderEvent::Release(v) => (v.start(), true),
                    };
                    this.scrob_set(|c| c[key] = json!(v.round() as u32), save, cx);
                });
                (s, sub)
            };
        let (percent, p_sub) = slider("percent", 10., 100., 5., cx);
        let (minutes, m_sub) = slider("minutes", 0., 10., 1., cx);
        let lb_token = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder(t("settings.scrobbling.lb_token_placeholder"))
        });
        let lb_url = cx
            .new(|cx| InputState::new(window, cx).placeholder("https://listenbrainz.example.com"));
        let draft = [(); 3].map(|_| cx.new(|cx| InputState::new(window, cx)));
        let mut subs = vec![p_sub, m_sub];
        for input in [&lb_token, &lb_url] {
            subs.push(cx.subscribe(
                input,
                |this: &mut Settings, input, ev: &InputEvent, cx| match ev {
                    InputEvent::Change => cx.notify(),
                    InputEvent::PressEnter { .. } if input == this.scrob.lb_token => {
                        this.connect_lb(cx)
                    }
                    _ => {}
                },
            ));
        }
        subs.push(cx.observe_global_in::<Accounts>(window, |this, window, cx| {
            // Connected: the token is spent. Kept while it validates, so a wrong address doesn't
            // mean pasting it again.
            if user(listenbrainz::status(&this.state)).is_some() {
                this.scrob.lb_token.update(cx, |s, cx| s.set_value("", window, cx));
            }
            this.scrob_profiles(cx);
            cx.notify();
        }));
        let playback = cx.global::<nav::Ui>().playback.clone();
        let follow = |this: &mut super::Settings, cx: &mut Context<super::Settings>| {
            if this.tab == Tab::Scrobbling {
                let drawn = this.scrob_drawn(cx);
                if drawn != this.scrob.drawn {
                    this.scrob.drawn = drawn;
                    cx.notify();
                }
            }
        };
        subs.push(cx.observe(&playback, move |this, _, cx| follow(this, cx)));
        subs.push(crate::model::on_tick(&playback, cx, move |this, cx| {
            follow(this, cx);
            // The Discord card's elapsed time.
            if this.tab == Tab::Discord {
                cx.notify();
            }
        }));
        let this = Scrobbling {
            cfg,
            rev: 0,
            percent,
            minutes,
            rules: Vec::new(),
            lb_token,
            lb_url,
            lb_custom: false,
            lastfm_for: None,
            lastfm_profile: None,
            lb_for: None,
            lb_profile: None,
            picked: None,
            editing: false,
            draft,
            skip: false,
            edits_shown: EDITS_SHOWN,
            all_rules: false,
            preview: None,
            drawn: 0,
        };
        (this, subs)
    }

    /// Whether one of the tab's fields has the keyboard.
    pub fn typing(&self, window: &Window, cx: &App) -> bool {
        let rules = self.rules.iter().flat_map(|r| [&r.find, &r.replace]);
        [&self.lb_token, &self.lb_url]
            .into_iter()
            .chain(self.draft.iter())
            .chain(rules)
            .any(|s| gpui::Focusable::focus_handle(s.read(cx), cx).is_focused(window))
    }
}

impl Settings {
    /// Change the config: the preview at once, the scrobbler with `save` (a slider saves on its
    /// release, not on every step of the drag).
    pub(super) fn scrob_set(
        &mut self,
        f: impl FnOnce(&mut Value),
        save: bool,
        cx: &mut Context<Self>,
    ) {
        f(&mut self.scrob.cfg);
        self.scrob.rev += 1;
        if save {
            let st = &self.state;
            st.db.set_setting(CONFIG_KEY, &self.scrob.cfg.to_string());
            st.lastfm.set_config(ScrobbleConfig::load(&st.db));
        }
        cx.notify();
    }

    /// The tab opened: its rule fields from the config, the profiles of who is connected.
    pub(super) fn scrob_opened(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.scrob.rules.is_empty() {
            let rules = self.scrob.cfg["rules"].as_array().cloned().unwrap_or_default();
            self.scrob.rules = rules
                .iter()
                .map(|r| self.rule_fields(r["find"].as_str(), r["replace"].as_str(), window, cx))
                .collect();
        }
        self.scrob_profiles(cx);
    }

    /// Fetch each account's profile once per user: on opening, and after a connect.
    fn scrob_profiles(&mut self, cx: &mut Context<Self>) {
        let lastfm = user(lastfm::status(&self.state));
        if lastfm != self.scrob.lastfm_for {
            self.scrob.lastfm_for = lastfm.clone();
            self.scrob.lastfm_profile = None;
            if let Some(name) = lastfm {
                let st = self.state.clone();
                nav::fetch(cx, async move { lastfm::profile(&st).await }, move |this, p, cx| {
                    if this.scrob.lastfm_for.as_deref() == Some(&name) {
                        this.scrob.lastfm_profile = p.and_then(|p| serde_json::to_value(p).ok());
                        cx.notify();
                    }
                });
            }
        }
        let lb = user(listenbrainz::status(&self.state));
        if lb != self.scrob.lb_for {
            self.scrob.lb_for = lb.clone();
            self.scrob.lb_profile = None;
            if let Some(name) = lb {
                let st = self.state.clone();
                nav::fetch(
                    cx,
                    async move { listenbrainz::profile(&st).await },
                    move |this, p, cx| {
                        if this.scrob.lb_for.as_deref() == Some(&name) {
                            this.scrob.lb_profile = p;
                            cx.notify();
                        }
                    },
                );
            }
        }
    }

    fn rule_fields(
        &self,
        find: Option<&str>,
        replace: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> RuleFields {
        let field =
            |value: Option<&str>, hint: &str, window: &mut Window, cx: &mut Context<Self>| {
                let hint = t(hint);
                let value = value.unwrap_or("").to_owned();
                cx.new(|cx| {
                    let mut s = InputState::new(window, cx).placeholder(hint);
                    s.set_value(value, window, cx);
                    s
                })
            };
        let find = field(find, "settings.scrobbling.find_placeholder", window, cx);
        let replace = field(replace, "settings.scrobbling.replace_placeholder", window, cx);
        let sub = |input: &Entity<InputState>, key: &'static str, cx: &mut Context<Self>| {
            cx.subscribe(input, move |this: &mut Self, input, ev: &InputEvent, cx| {
                if !matches!(ev, InputEvent::Change) {
                    return;
                }
                let ix = this.scrob.rules.iter().position(|r| {
                    if key == "find" {
                        r.find == input
                    } else {
                        r.replace == input
                    }
                });
                let Some(ix) = ix else { return };
                let value = input.read(cx).value().to_string();
                this.scrob_set(|c| c["rules"][ix][key] = json!(value), true, cx);
            })
        };
        let subs = [sub(&find, "find", cx), sub(&replace, "replace", cx)];
        RuleFields { find, replace, _subs: subs }
    }

    fn add_rule(&mut self, preset: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        self.open_select = None;
        let (field, find, replace) =
            preset.map(|i| PRESETS[i]).map_or(("title", "", ""), |(_, f, a, b)| (f, a, b));
        let fields = self.rule_fields(Some(find), Some(replace), window, cx);
        self.scrob.rules.push(fields);
        // It lands at the end of the list.
        self.scrob.all_rules |= self.scrob.rules.len() > RULES_SHOWN;
        let rule = json!({ "enabled": true, "field": field, "find": find, "replace": replace });
        self.scrob_set(
            |c| match c["rules"].as_array_mut() {
                Some(rules) => rules.push(rule),
                None => c["rules"] = json!([rule]),
            },
            true,
            cx,
        );
    }

    fn remove_rule(&mut self, ix: usize, cx: &mut Context<Self>) {
        if ix < self.scrob.rules.len() {
            self.scrob.rules.remove(ix);
        }
        self.scrob_set(
            |c| {
                if let Some(rules) = c["rules"].as_array_mut().filter(|r| ix < r.len()) {
                    rules.remove(ix);
                }
            },
            true,
            cx,
        );
    }

    fn remove_edit(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.scrob_set(
            |c| {
                if let Some(edits) = c["edits"].as_array_mut().filter(|e| ix < e.len()) {
                    edits.remove(ix);
                }
            },
            true,
            cx,
        );
        self.close_editor(cx);
    }

    fn connect_lastfm(&self, cx: &mut Context<Self>) {
        cx.update_global::<Accounts, _>(|a, _| a.lastfm_connecting = true);
        let st = self.state.clone();
        account_job(
            cx,
            async move { lastfm::connect(st).await },
            Some("integrations.lastfm_approve_in_browser"),
            |a| a.lastfm_connecting = false,
        );
    }

    fn lb_ready(&self, cx: &App) -> bool {
        let filled = |s: &Entity<InputState>| !s.read(cx).value().trim().is_empty();
        filled(&self.scrob.lb_token)
            && (!self.scrob.lb_custom || filled(&self.scrob.lb_url))
            && !cx.global::<Accounts>().lb_connecting
    }

    /// The button and the token field's Enter both come here, so both get the checks.
    fn connect_lb(&mut self, cx: &mut Context<Self>) {
        if !self.lb_ready(cx) {
            return;
        }
        let token = self.scrob.lb_token.read(cx).value().trim().to_owned();
        let url = if self.scrob.lb_custom {
            self.scrob.lb_url.read(cx).value().trim().to_owned()
        } else {
            String::new()
        };
        cx.update_global::<Accounts, _>(|a, _| a.lb_connecting = true);
        let st = self.state.clone();
        account_job(cx, async move { listenbrainz::connect(st, token, url).await }, None, |a| {
            a.lb_connecting = false
        });
    }

    /// The track the preview shows, and why that one.
    fn scrob_track(&self, cx: &App) -> (SongItem, Source) {
        if let Some(s) = &self.scrob.picked {
            return (s.clone(), Source::Picked);
        }
        match &cx.global::<nav::Ui>().playback.read(cx).now {
            Some(s) => (s.clone(), Source::Live),
            None => (
                SongItem {
                    title: "Nova Sky - Higher Ground (Official Video)".into(),
                    artists: "NovaSkyVEVO".into(),
                    is_video: true,
                    ..Default::default()
                },
                Source::Sample,
            ),
        }
    }

    /// What `song` scrobbles as under the unsaved config, from core's `resolve`, kept until either
    /// changes (a rule's pattern compiles on every call).
    fn scrob_resolve(&mut self, song: &SongItem) {
        let (primary, strict) = (self.on(PRIMARY_KEY, false), self.on(STRICT_KEY, false));
        let mut h = DefaultHasher::new();
        // The config by its count of changes: with an import's edits it is megabytes.
        (self.scrob.rev, primary, strict).hash(&mut h);
        (&song.video_id, &song.title, &song.artists, &song.album, song.is_video).hash(&mut h);
        let key = h.finish();
        if self.scrob.preview.as_ref().is_some_and(|p| p.0 == key) {
            return;
        }
        let mut cfg = self.scrob.cfg.clone();
        cfg["primary_artist"] = json!(primary);
        cfg["primary_strict"] = json!(strict);
        let cfg: ScrobbleConfig = serde_json::from_value(cfg).unwrap_or_default();
        let resolved = lastfm::resolve(&lastfm::Track::from(song), &cfg);
        self.scrob.preview = Some((key, cfg, resolved));
    }

    /// Where the bar and the status stand: the playing track, the bar's fill to a pixel or so, and
    /// whether the scrobble point has passed.
    fn scrob_drawn(&self, cx: &App) -> u64 {
        let pb = cx.global::<nav::Ui>().playback.read(cx);
        let at = self.scrob.preview.as_ref().and_then(|p| lastfm::scrobble_at(pb.duration, &p.1));
        let fill = if pb.duration > 0. { (pb.position / pb.duration * 320.) as i64 } else { -1 };
        let mut h = DefaultHasher::new();
        let id = pb.now.as_ref().map(|s| s.video_id.as_str());
        (id, pb.duration as i64, fill, at.is_some_and(|at| self.state.lastfm.heard() >= at))
            .hash(&mut h);
        h.finish()
    }

    fn open_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (song, _) = self.scrob_track(cx);
        self.scrob_resolve(&song);
        let r = self.scrob.preview.as_ref().map(|p| &p.2);
        // From what it scrobbles as now, so a fix starts from the rules' output.
        let values = [
            r.map_or(song.artists.clone(), |r| r.artist.clone()),
            r.map_or(song.title.clone(), |r| r.title.clone()),
            r.map_or(song.album.clone().unwrap_or_default(), |r| r.album.clone()),
        ];
        self.scrob.skip = r.is_some_and(|r| r.skip == Some("edit"));
        for (input, v) in self.scrob.draft.clone().iter().zip(values) {
            input.update(cx, |s, cx| s.set_value(v, window, cx));
        }
        // Pinned: the next song starting must not move the edit onto a track never opened.
        self.scrob.picked = Some(song);
        self.scrob.editing = true;
        cx.notify();
    }

    /// The editor on `song`, from its menu: the fields under what the services get now, the first
    /// one ready to type in.
    pub(in crate::ui) fn edit_scrobble(
        &mut self,
        song: SongItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.scrob.picked = Some(song);
        self.open_editor(window, cx);
        self.scrob.draft[0].clone().update(cx, |s, cx| s.focus(window, cx));
    }

    /// The in-app edit for the shown track, if any.
    fn own_edit(&self, song: &SongItem) -> Option<usize> {
        if song.video_id.is_empty() {
            return None;
        }
        self.scrob.cfg["edits"].as_array()?.iter().position(|e| e["key"] == song.video_id.as_str())
    }

    fn save_edit(&mut self, cx: &mut Context<Self>) {
        let (song, _) = self.scrob_track(cx);
        let v = |i: usize| self.scrob.draft[i].read(cx).value().trim().to_owned();
        let edit = json!({
            "key": song.video_id,
            "from_artist": song.artists,
            "from_title": song.title,
            "from_album": song.album.clone().unwrap_or_default(),
            "artist": v(0),
            "title": v(1),
            "album": v(2),
            "skip": self.scrob.skip,
        });
        let own = self.own_edit(&song);
        self.scrob_set(
            |c| match (own, c["edits"].as_array_mut()) {
                (Some(i), Some(edits)) => edits[i] = edit,
                (None, Some(edits)) => edits.insert(0, edit),
                _ => c["edits"] = json!([edit]),
            },
            true,
            cx,
        );
        self.close_editor(cx);
    }

    /// Pinned only for the edit: the song playing goes back to following playback.
    fn close_editor(&mut self, cx: &mut Context<Self>) {
        self.scrob.editing = false;
        let live =
            cx.global::<nav::Ui>().playback.read(cx).now.as_ref().map(|s| s.video_id.clone());
        if self.scrob.picked.as_ref().is_some_and(|p| Some(&p.video_id) == live.as_ref()) {
            self.scrob.picked = None;
        }
        cx.notify();
    }

    fn cfg_on(&self, key: &str) -> bool {
        self.scrob.cfg[key].as_bool().unwrap_or(false)
    }

    fn cfg_switch(&self, key: &'static str, cx: &Context<Self>) -> gpui_component::switch::Switch {
        let view = cx.entity().downgrade();
        rows::switch(
            SharedString::from(format!("scrob-{key}")),
            self.cfg_on(key),
            move |on, _, cx| {
                let _ =
                    view.update(cx, |this, cx| this.scrob_set(|c| c[key] = json!(on), true, cx));
            },
        )
    }

    pub(super) fn scrobbling(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Section> {
        // The rule errors below read the resolved preview, which the aside would only refresh after.
        let (song, _) = self.scrob_track(cx);
        self.scrob_resolve(&song);
        let accounts = div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(rows::place(
                "integrations.lastfm_scrobble_to".into(),
                self.lastfm_card(cx),
                &self.places,
                &self.scroll,
            ))
            .child(rows::place(
                "settings.scrobbling.lb_token_placeholder".into(),
                self.lb_card(cx),
                &self.places,
                &self.scroll,
            ));
        let row = |key: &str| {
            Row::new(SharedString::from(format!("settings.scrobbling.{key}")))
                .hint(&format!("settings.scrobbling.{key}_hint"))
                .wide_desc()
        };
        let reload = |st: &std::sync::Arc<AppState>, _: bool, _: &mut App| {
            st.lastfm.set_config(ScrobbleConfig::load(&st.db))
        };
        let primary = self.on(PRIMARY_KEY, false);
        let mut metadata = vec![
            row("split_titles").control(self.cfg_switch("split_video_titles", cx)),
            Row::new("settings.playback.lastfm_primary_artist")
                .hint("settings.playback.lastfm_primary_artist_hint")
                .wide_desc()
                .control(self.flag(PRIMARY_KEY, false, cx, reload)),
        ];
        if primary {
            metadata.push(
                Row::new("settings.playback.lastfm_primary_strict")
                    .hint("settings.playback.lastfm_primary_strict_hint")
                    .wide_desc()
                    .control(self.flag(STRICT_KEY, false, cx, reload)),
            );
        }
        let percent = self.scrob.cfg["percent"].as_u64().unwrap_or(50).to_string();
        let minutes = self.scrob.cfg["minutes"].as_u64().unwrap_or(0);
        let minutes = if minutes > 0 {
            tf("settings.scrobbling.minutes_value", &[("n", &minutes.to_string())])
        } else {
            t("settings.scrobbling.minutes_off")
        };
        // The preview holds the editor, and this window has no room for it at the side.
        let editor = (self.scrob.editing && super::narrow(window)).then(|| {
            let card = div().p_4().rounded(theme::radius_xl()).border_1();
            Section::bare(card.border_color(cx.theme().border).child(self.preview_card(cx)))
        });
        let mut sections: Vec<Section> = editor.into_iter().collect();
        sections.extend([
            Section::plain(vec![
                row("enable").control(self.cfg_switch("enabled", cx)),
                row("now_playing").control(self.cfg_switch("now_playing", cx)),
            ])
            .above(accounts),
            Section::new(
                "settings.scrobbling.section_timing",
                vec![
                    row("percent").control(self.slider(
                        "scrob-percent",
                        &self.scrob.percent,
                        tf("settings.scrobbling.percent_value", &[("n", &percent)]),
                        cx,
                    )),
                    row("minutes").control(self.slider(
                        "scrob-minutes",
                        &self.scrob.minutes,
                        minutes,
                        cx,
                    )),
                ],
            ),
            Section::new("settings.scrobbling.section_metadata", metadata),
            Section::bare(rows::place(
                "settings.scrobbling.section_rules".into(),
                self.rules_block(cx),
                &self.places,
                &self.scroll,
            )),
            Section::bare(rows::place(
                "settings.scrobbling.section_edits".into(),
                self.edits_block(cx),
                &self.places,
                &self.scroll,
            )),
        ]);
        sections
    }

    /// A slider with its value at the right, `w-44` (the web's `percentSlider`).
    fn slider(
        &self,
        id: &'static str,
        state: &Entity<SliderState>,
        value: String,
        cx: &App,
    ) -> Div {
        let theme = cx.theme();
        div()
            .w(px(176.))
            .flex()
            .items_center()
            .gap_3()
            .child(widgets::slider(id, state, false, true, cx))
            .child(
                div()
                    .w(px(40.))
                    .flex_none()
                    .text_right()
                    .text_xs()
                    .font_family(theme.mono_font_family.clone())
                    .text_color(theme.muted_foreground)
                    .child(value),
            )
    }

    /// The round picture at an account card's left: the avatar, an initial, or the service's mark.
    fn avatar(&self, image: Option<String>, initial: Option<char>, icon: &str, cx: &App) -> Div {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let inner = match (image, initial) {
            (Some(url), _) => img(covers::net(url)).size_full().rounded_full().into_any_element(),
            (None, Some(c)) => div()
                .text_base()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(muted)
                .child(c.to_uppercase().to_string())
                .into_any_element(),
            (None, None) => widgets::icon(icon).size_5().text_color(muted).into_any_element(),
        };
        div()
            .size(px(44.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .overflow_hidden()
            .rounded_full()
            .bg(theme.muted)
            .border_1()
            .border_color(theme.border)
            .child(inner)
    }

    /// The connected name, opening the profile when there is one.
    fn profile_link(
        &self,
        id: &'static str,
        name: String,
        url: Option<String>,
        tip: String,
        cx: &App,
    ) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let name = div().truncate().text_sm().font_weight(FontWeight::SEMIBOLD).child(name);
        let Some(url) = url else { return name.into_any_element() };
        div()
            .id(id)
            .max_w_full()
            .flex()
            .items_center()
            .gap(px(6.))
            .cursor_pointer()
            .hover(|s| s.underline())
            .child(name)
            .child(widgets::icon("LinkSquare02Icon").size(px(13.)).flex_none().text_color(muted))
            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            .on_click(move |_, _, cx| cx.open_url(&url))
            .into_any_element()
    }

    /// The counts under an account (`grid-cols-3 divide-x`).
    fn stats(&self, stats: Vec<(String, u64)>, cx: &App) -> Div {
        let theme = cx.theme();
        let rule = theme.border.opacity(0.6);
        div().flex().border_t_1().border_color(rule).children(stats.into_iter().enumerate().map(
            |(i, (label, n))| {
                div()
                    .flex_1()
                    .min_w_0()
                    .px_4()
                    .py(px(10.))
                    .when(i > 0, |d| d.border_l_1().border_color(rule))
                    .child(
                        div()
                            .truncate()
                            .text_size(px(10.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.muted_foreground)
                            .child(label.to_uppercase()),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_base()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(n.to_string()),
                    )
            },
        ))
    }

    fn account_shell(&self, head: Vec<AnyElement>, under: Vec<AnyElement>, cx: &App) -> Div {
        let theme = cx.theme();
        div()
            .overflow_hidden()
            .rounded(theme::radius_xl())
            .border_1()
            .border_color(theme.border)
            .bg(theme::extra(cx).card)
            .child(div().flex().items_center().gap(px(14.)).p_4().children(head))
            .children(under)
    }

    fn line(text: String, cx: &App) -> Div {
        div().truncate().text_xs().text_color(cx.theme().muted_foreground).child(text)
    }

    fn lastfm_card(&self, cx: &mut Context<Self>) -> Div {
        let name = user(lastfm::status(&self.state));
        let connecting = cx.global::<Accounts>().lastfm_connecting;
        let profile = self.scrob.lastfm_profile.clone().filter(|_| name.is_some());
        let s = |k: &str| profile.as_ref().and_then(|p| p[k].as_str()).map(str::to_owned);
        let image = s("image");
        let avatar =
            self.avatar(image, name.as_ref().and_then(|n| n.chars().next()), "LastFmIcon", cx);
        let danger = cx.theme().danger;
        let muted = cx.theme().muted_foreground;
        let view = cx.entity().downgrade();
        let text = match &name {
            Some(n) => {
                let since = profile
                    .as_ref()
                    .and_then(|p| p["since"].as_i64())
                    .filter(|s| *s > 0)
                    .and_then(|s| chrono::DateTime::from_timestamp(s, 0))
                    .map(|d| {
                        let lang =
                            crate::i18n::current(self.state.db.get_setting("locale").as_deref());
                        super::super::stats::Dates::new(lang).month_long(d.date_naive())
                    });
                let sub = match since {
                    Some(d) => tf("settings.scrobbling.since", &[("date", &d)]),
                    None => tf("integrations.lastfm_scrobbling_as", &[("user", n)]),
                };
                div()
                    .child(self.profile_link(
                        "lastfm-name",
                        n.clone(),
                        s("url"),
                        t("settings.scrobbling.open_profile"),
                        cx,
                    ))
                    .child(Self::line(sub, cx))
            }
            None => div()
                .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child("Last.fm"))
                .child(Self::line(
                    t(if connecting {
                        "settings.scrobbling.account_connecting"
                    } else {
                        "settings.scrobbling.account_disconnected"
                    }),
                    cx,
                )),
        };
        let st = self.state.clone();
        let button = if name.is_some() || connecting {
            // Disconnect, or cancel the browser authorization still waiting.
            let (label, colour) = if name.is_some() {
                (t("integrations.disconnect"), danger)
            } else {
                (t("common.cancel"), muted)
            };
            widgets::button("lastfm-account")
                .custom(widgets::ghost(colour, cx))
                .px_3()
                .loading(connecting && name.is_none())
                .label(label)
                .on_click(move |_, _, _| lastfm::disconnect(&st))
        } else {
            widgets::button("lastfm-account")
                .primary()
                .px_3()
                .label(t("settings.scrobbling.connect"))
                .on_click(move |_, _, cx| {
                    let _ = view.update(cx, |this, cx| this.connect_lastfm(cx));
                })
        };
        let stats = match (&name, &profile) {
            (Some(_), Some(p)) => {
                let n = |k: &str| p[k].as_u64().unwrap_or(0);
                vec![self
                    .stats(
                        vec![
                            (t("settings.scrobbling.stat_scrobbles"), n("scrobbles")),
                            (t("settings.scrobbling.stat_artists"), n("artists")),
                            (t("settings.scrobbling.stat_tracks"), n("tracks")),
                        ],
                        cx,
                    )
                    .into_any_element()]
            }
            _ => Vec::new(),
        };
        self.account_shell(
            vec![
                avatar.into_any_element(),
                text.flex_1().min_w_0().into_any_element(),
                button.into_any_element(),
            ],
            stats,
            cx,
        )
    }

    fn lb_card(&self, cx: &mut Context<Self>) -> Div {
        let name = user(listenbrainz::status(&self.state));
        let acc = cx.global::<Accounts>();
        let (connecting, problem) = (acc.lb_connecting, acc.lb_problem.clone());
        let theme = cx.theme();
        let (danger, fg) = (theme.danger, theme.foreground);
        let avatar =
            self.avatar(None, name.as_ref().and_then(|n| n.chars().next()), "MusicNote01Icon", cx);
        let text = match &name {
            Some(n) => {
                let url = self.scrob.lb_profile.as_ref().map(|p| p.url.clone());
                let link = self.profile_link(
                    "lb-name",
                    n.clone(),
                    url,
                    t("settings.scrobbling.lb_open_profile"),
                    cx,
                );
                let sub = match &problem {
                    Some(p) => div().text_xs().text_color(danger).child(problem_text(p)).when(
                        p == "email",
                        |d| {
                            d.child(
                                div()
                                    .id("lb-verify")
                                    .cursor_pointer()
                                    .underline()
                                    .hover(move |s| s.text_color(fg))
                                    .child(t("settings.scrobbling.lb_verify_email"))
                                    .on_click(|_, _, cx| cx.open_url(METABRAINZ_PROFILE)),
                            )
                        },
                    ),
                    None => {
                        Self::line(tf("integrations.listenbrainz_connected_as", &[("user", n)]), cx)
                    }
                };
                div().child(link).child(sub)
            }
            None => div()
                .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child("ListenBrainz"))
                .child(Self::line(
                    t(if connecting {
                        "settings.scrobbling.lb_validating"
                    } else {
                        "settings.scrobbling.lb_disconnected"
                    }),
                    cx,
                )),
        };
        let mut head = vec![avatar.into_any_element(), text.flex_1().min_w_0().into_any_element()];
        let mut under = Vec::new();
        if name.is_some() {
            let st = self.state.clone();
            head.push(
                widgets::button("lb-disconnect")
                    .custom(widgets::ghost(danger, cx))
                    .px_3()
                    .label(t("integrations.disconnect"))
                    .on_click(move |_, _, _| listenbrainz::disconnect(&st))
                    .into_any_element(),
            );
            if let Some(p) = &self.scrob.lb_profile {
                under.push(
                    self.stats(vec![(t("settings.scrobbling.stat_listens"), p.listens)], cx)
                        .into_any_element(),
                );
            }
        } else {
            under.push(self.lb_connect(connecting, cx).into_any_element());
        }
        self.account_shell(head, under, cx)
    }

    /// Token sign-in: where to find the token, an own server's address, the field and Connect.
    fn lb_connect(&self, connecting: bool, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let (muted, rule) = (theme.muted_foreground, theme.border.opacity(0.6));
        let mono = theme.mono_font_family.clone();
        let view = cx.entity().downgrade();
        let custom = rows::switch("lb-custom", self.scrob.lb_custom, {
            let view = view.clone();
            move |on, _, cx| {
                let _ = view.update(cx, |this, cx| {
                    this.scrob.lb_custom = on;
                    cx.notify();
                });
            }
        });
        let ready = self.lb_ready(cx);
        let connect = widgets::button("lb-connect")
            .primary()
            .px_3()
            .loading(connecting)
            .label(t("settings.scrobbling.connect"))
            .disabled(!ready)
            .on_click(move |_, _, cx| {
                let _ = view.update(cx, |this, cx| this.connect_lb(cx));
            });
        div()
            .border_t_1()
            .border_color(rule)
            .px_4()
            .py_3()
            .child(
                div()
                    .mb_2()
                    .text_xs()
                    .line_height(px(19.5))
                    .text_color(muted)
                    .child(t("settings.scrobbling.lb_token_hint")),
            )
            .child(
                div().mb(px(10.)).flex().child(
                    widgets::button("lb-settings")
                        .secondary()
                        .px_3()
                        .icon(Icon::new(Hi("LinkSquare02Icon")))
                        .label(t("settings.scrobbling.lb_open_settings"))
                        .on_click(|_, _, cx| cx.open_url(LB_SETTINGS)),
                ),
            )
            .child(
                div()
                    .mb_2()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .text_xs()
                    .child(div().min_w_0().child(t("settings.scrobbling.lb_custom_instance")))
                    .child(div().flex_none().child(custom)),
            )
            .when(self.scrob.lb_custom, |d| {
                d.child(
                    div().mb_2().child(
                        Input::new(&self.scrob.lb_url)
                            .rounded(theme::radius_4xl())
                            .font_family(mono.clone())
                            .text_xs(),
                    ),
                )
            })
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        div().flex_1().min_w_0().child(
                            Input::new(&self.scrob.lb_token)
                                .rounded(theme::radius_4xl())
                                .font_family(mono)
                                .text_xs(),
                        ),
                    )
                    .child(connect),
            )
    }

    fn field_label(f: &str) -> String {
        t(&format!("settings.scrobbling.field_{f}"))
    }

    /// The label and hint over a block drawn in place of a card (`LABEL`, `HINT`).
    fn heading(&self, label: &str, hint: &str, cx: &App) -> Div {
        div().child(rows::label(t(label), cx)).child(
            div()
                .mb_2()
                .px_1()
                .max_w(px(560.))
                .text_xs()
                .line_height(px(19.5))
                .text_color(cx.theme().muted_foreground)
                .child(t(hint)),
        )
    }

    fn rules_block(&mut self, cx: &mut Context<Self>) -> Div {
        let preview = self.scrob.preview.as_ref();
        let applied: Vec<usize> = preview.map(|p| p.2.rules.clone()).unwrap_or_default();
        let errors: Vec<(usize, String)> = preview.map(|p| p.2.errors.clone()).unwrap_or_default();
        let mut rules = self.scrob.cfg["rules"].as_array().cloned().unwrap_or_default();
        let total = rules.len();
        if !self.scrob.all_rules {
            rules.truncate(RULES_SHOWN);
        }
        let theme = cx.theme();
        let (muted, danger, primary) = (theme.muted_foreground, theme.danger, theme.primary);
        let mono = theme.mono_font_family.clone();
        let view = cx.entity().downgrade();
        let items: Vec<AnyElement> = rules
            .iter()
            .enumerate()
            .filter_map(|(i, rule)| {
                let fields = self.scrob.rules.get(i)?;
                let on = rule["enabled"].as_bool().unwrap_or(true);
                let field = rule["field"].as_str().unwrap_or("title");
                let error = errors.iter().find(|(n, _)| *n == i).map(|(_, e)| e.clone());
                let toggle = rows::switch(("scrob-rule-on", i), on, {
                    let view = view.clone();
                    move |on, _, cx| {
                        let _ = view.update(cx, |this, cx| {
                            this.scrob_set(|c| c["rules"][i]["enabled"] = json!(on), true, cx)
                        });
                    }
                });
                let picker = TabBar::new(("scrob-rule-field", i))
                    .segmented()
                    .small()
                    .selected_index(FIELDS.iter().position(|f| *f == field).unwrap_or(0))
                    .on_click({
                        let view = view.clone();
                        move |ix, _, cx| {
                            let f = FIELDS[*ix];
                            let _ = view.update(cx, |this, cx| {
                                this.scrob_set(|c| c["rules"][i]["field"] = json!(f), true, cx)
                            });
                        }
                    })
                    .children(
                        FIELDS.map(|f| KitTab::new().cursor_pointer().label(Self::field_label(f))),
                    );
                let remove = widgets::icon_button(
                    ("scrob-rule-remove", i),
                    "Delete02Icon",
                    15.,
                    t("settings.scrobbling.rule_remove"),
                    muted,
                    cx,
                    {
                        let view = view.clone();
                        move |_, _, cx| {
                            let _ = view.update(cx, |this, cx| this.remove_rule(i, cx));
                        }
                    },
                )
                .custom(widgets::danger_icon(muted, cx));
                let input = |s: &Entity<InputState>| {
                    Input::new(s).rounded(theme::radius_4xl()).font_family(mono.clone()).text_xs()
                };
                Some(
                    div()
                        .px_4()
                        .py_3()
                        .when(!on, |d| d.opacity(0.6))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(10.))
                                .child(div().flex_none().child(toggle))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .flex_wrap()
                                        .items_center()
                                        .gap(px(10.))
                                        .child(picker)
                                        .when(applied.contains(&i), |d| {
                                            d.child(pill(
                                                t("settings.scrobbling.rule_applied"),
                                                primary,
                                            ))
                                        }),
                                )
                                .child(div().flex_none().child(remove)),
                        )
                        .child(
                            div()
                                .mt(px(10.))
                                .grid()
                                .grid_cols(2)
                                .gap_2()
                                .child(
                                    div()
                                        .id(("scrob-find", i))
                                        .min_w_0()
                                        .child(
                                            input(&fields.find)
                                                .when(error.is_some(), |i| i.border_color(danger)),
                                        )
                                        .tooltip(|window, cx| {
                                            Tooltip::new(t("settings.scrobbling.find_hint"))
                                                .build(window, cx)
                                        }),
                                )
                                .child(div().min_w_0().child(input(&fields.replace))),
                        )
                        // The regex crate's message runs over lines with a caret under the
                        // column, which lines up only in a monospace face.
                        .children(error.map(|e| {
                            div()
                                .mt_2()
                                .font_family(mono.clone())
                                .text_size(px(11.))
                                .line_height(px(14.))
                                .text_color(danger)
                                .child(e)
                        }))
                        .into_any_element(),
                )
            })
            .collect();
        let n = items.len();
        let add = self.add_rule_button(cx);
        let import = self.import_button(cx);
        let all = (total > n).then(|| {
            let count = total.to_string();
            widgets::button("scrob-rules-all")
                .custom(widgets::ghost(muted, cx))
                .px_3()
                .label(tf("settings.scrobbling.edits_show_all", &[("count", &count)]))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.scrob.all_rules = true;
                    cx.notify();
                }))
        });
        self.heading("settings.scrobbling.section_rules", "settings.scrobbling.rules_hint", cx)
            .when(n > 0, |d| d.child(rows::card(items, cx).mb(px(10.))))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(add)
                    .child(import)
                    .children(all),
            )
    }

    /// Add rule, with a blank rule and the presets under it.
    fn add_rule_button(&mut self, cx: &mut Context<Self>) -> AnyElement {
        const ID: &str = "scrob-add-rule";
        let open = self.open_select == Some(ID);
        let trigger = widgets::button(ID)
            .secondary()
            .px_3()
            .icon(Icon::new(Hi("Add01Icon")))
            .label(t("settings.scrobbling.add_rule"));
        let (view, list_view) = (cx.entity().downgrade(), cx.entity().downgrade());
        let border = cx.theme().border;
        Popover::new("scrob-add-rule-list")
            .anchor(Anchor::TopLeft)
            .open(open)
            .on_open_change(move |open, _, cx| {
                let open = *open;
                let _ = view.update(cx, |this, cx| {
                    this.open_select = open.then_some(ID);
                    cx.notify();
                });
            })
            .trigger(trigger)
            .p_1()
            .rounded(theme::radius_xl())
            .content(move |_, _, _| {
                let item = |n: usize, label: String, preset: Option<usize>| {
                    let view = list_view.clone();
                    motion::hovered(motion::key((ID, n), "item"), move |h, _, cx| {
                        let el = div()
                            .id(motion::key((ID, n), "row"))
                            .px_2()
                            .py(px(6.))
                            .rounded(theme::radius_md())
                            .bg(cx.theme().accent.opacity(h.t))
                            .cursor_pointer()
                            .text_sm()
                            .child(label.clone())
                            .on_click({
                                let view = view.clone();
                                move |_, window, cx| {
                                    let _ = view
                                        .update(cx, |this, cx| this.add_rule(preset, window, cx));
                                }
                            });
                        h.track(el).into_any_element()
                    })
                };
                let presets = PRESETS.iter().enumerate().map(|(i, (id, ..))| {
                    item(i + 1, t(&format!("settings.scrobbling.preset_{id}")), Some(i))
                });
                div()
                    .w(px(320.))
                    .flex()
                    .flex_col()
                    .child(item(0, t("settings.scrobbling.blank_rule"), None))
                    .child(div().mx_1().my_1().h(px(1.)).bg(border))
                    .children(presets)
            })
            .into_any_element()
    }

    fn edits_block(&self, cx: &mut Context<Self>) -> Div {
        // Borrowed, not copied: an import can bring thousands.
        let edits = self.scrob.cfg["edits"].as_array().map(Vec::as_slice).unwrap_or_default();
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let view = cx.entity().downgrade();
        let s = |e: &Value, k: &str| e[k].as_str().unwrap_or("").to_owned();
        let join = |parts: &[String]| {
            parts.iter().filter(|p| !p.trim().is_empty()).cloned().collect::<Vec<_>>().join(" · ")
        };
        let shown = self.scrob.edits_shown;
        let mut items: Vec<AnyElement> = edits
            .iter()
            .take(shown)
            .enumerate()
            .map(|(i, e)| {
                let key = s(e, "key");
                let album = if key.is_empty() { s(e, "from_album") } else { String::new() };
                let from = join(&[s(e, "from_artist"), s(e, "from_title"), album]);
                let from = if from.is_empty() { key } else { from };
                let skip = e["skip"].as_bool() == Some(true);
                let or = |a: String, b: String| if a.is_empty() { b } else { a };
                let to = if skip {
                    t("settings.scrobbling.not_scrobbled")
                } else {
                    join(&[
                        or(s(e, "artist"), s(e, "from_artist")),
                        or(s(e, "title"), s(e, "from_title")),
                        s(e, "album"),
                    ])
                };
                let view = view.clone();
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .px_4()
                    .py(px(10.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(div().truncate().text_xs().text_color(muted).child(from))
                            .child(
                                div()
                                    .truncate()
                                    .text_sm()
                                    .when(skip, |d| d.italic().text_color(muted))
                                    .child(to),
                            ),
                    )
                    .child(
                        widgets::icon_button(
                            ("scrob-edit-remove", i),
                            "Cancel01Icon",
                            15.,
                            t("settings.scrobbling.edit_remove"),
                            muted,
                            cx,
                            move |_, _, cx| {
                                let _ = view.update(cx, |this, cx| this.remove_edit(i, cx));
                            },
                        )
                        .custom(widgets::danger_icon(muted, cx)),
                    )
                    .into_any_element()
            })
            .collect();
        if items.is_empty() {
            items.push(
                div()
                    .px_4()
                    .py(px(14.))
                    .text_xs()
                    .line_height(px(19.5))
                    .text_color(muted)
                    .child(t("settings.scrobbling.edits_empty"))
                    .into_any_element(),
            );
        }
        let more = (edits.len() > EDITS_SHOWN).then(|| {
            let left = edits.len().saturating_sub(shown);
            let (label, next) = if left == 0 {
                (t("settings.scrobbling.edits_show_less"), EDITS_SHOWN)
            } else if left <= EDITS_MORE {
                let count = edits.len().to_string();
                (tf("settings.scrobbling.edits_show_all", &[("count", &count)]), usize::MAX)
            } else {
                let count = EDITS_MORE.to_string();
                (
                    tf("settings.scrobbling.edits_show_more", &[("count", &count)]),
                    shown + EDITS_MORE,
                )
            };
            let view = cx.entity().downgrade();
            div().mt(px(6.)).flex().child(
                widgets::button("scrob-edits-all")
                    .custom(widgets::ghost(muted, cx))
                    .h_7()
                    .px_2()
                    .text_xs()
                    .label(label)
                    .on_click(move |_, _, cx| {
                        let _ = view.update(cx, |this, cx| {
                            this.scrob.edits_shown = next;
                            cx.notify();
                        });
                    }),
            )
        });
        self.heading("settings.scrobbling.section_edits", "settings.scrobbling.edits_hint", cx)
            .child(rows::card(items, cx))
            .children(more)
    }

    /// The preview beside the rows: the track as YouTube names it, what changed it, and the row
    /// the profile will show, or the editor for this one track.
    pub(super) fn scrobble_preview(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let card = self.preview_card(cx);
        let theme = cx.theme();
        div()
            .w(px(352.))
            .h_full()
            .flex_none()
            .border_l_1()
            .border_color(theme.border)
            .bg(theme.muted.opacity(0.3))
            .p_5()
            .child(card)
            .into_any_element()
    }

    fn preview_card(&mut self, cx: &mut Context<Self>) -> Div {
        let (song, source) = self.scrob_track(cx);
        self.scrob_resolve(&song);
        self.scrob.drawn = self.scrob_drawn(cx);
        let Some((_, cfg, r)) = self.scrob.preview.as_ref() else {
            return div();
        };
        let theme = cx.theme();
        let (muted, border, primary, fg) =
            (theme.muted_foreground, theme.border, theme.primary, theme.foreground);
        let view = cx.entity().downgrade();
        let tag = pill(
            t(match source {
                Source::Picked => "settings.scrobbling.preview_picked",
                Source::Live => "settings.discord.preview_live",
                Source::Sample => "settings.discord.preview_sample",
            }),
            primary,
        );
        let back = (source == Source::Picked).then(|| {
            let view = view.clone();
            div()
                .id("scrob-back")
                .ml_auto()
                .cursor_pointer()
                .text_size(px(11.))
                .text_color(muted)
                .hover(move |s| s.text_color(fg))
                .child(t("settings.scrobbling.preview_back"))
                .on_click(move |_, _, cx| {
                    let _ = view.update(cx, |this, cx| {
                        this.scrob.picked = None;
                        this.scrob.editing = false;
                        cx.notify();
                    });
                })
        });
        let join = |a: &str, b: &str| {
            [a, b].iter().filter(|p| !p.trim().is_empty()).copied().collect::<Vec<_>>().join(" · ")
        };
        let mut chips = Vec::new();
        if r.edit.is_some() {
            chips.push(pill(t("settings.scrobbling.applied_edit"), primary));
        }
        if r.split {
            chips.push(pill(t("settings.scrobbling.applied_split"), primary));
        }
        for n in &r.rules {
            chips.push(pill(
                tf("settings.scrobbling.applied_rule", &[("n", &(n + 1).to_string())]),
                primary,
            ));
        }
        let small_label = |key: &str| {
            div()
                .text_size(px(11.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(muted)
                .child(t(key).to_uppercase())
        };
        let youtube = div()
            .rounded(theme::radius_xl())
            .border_1()
            .border_dashed()
            .border_color(border)
            .p_3()
            .child(small_label("settings.scrobbling.from_youtube").mb(px(6.)))
            .child(div().truncate().text_sm().child(song.title.clone()))
            .child(
                div()
                    .truncate()
                    .text_xs()
                    .text_color(muted)
                    .child(join(&song.artists, song.album.as_deref().unwrap_or(""))),
            )
            .when(!chips.is_empty(), |d| {
                d.child(div().mt_2().flex().flex_wrap().gap_1().children(chips))
            });
        let arrow = div()
            .my(px(10.))
            .flex()
            .justify_center()
            .child(widgets::icon("ArrowDown02Icon").size(px(14.)).text_color(muted));
        let body = if self.scrob.editing {
            self.editor(&song, cx)
        } else {
            self.recent_row(&song, source, cfg, r, cx)
        };
        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .mb(px(10.))
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(rows::label(t("settings.discord.preview"), cx).mb_0())
                    .child(tag)
                    .children(back),
            )
            .child(youtube)
            .child(arrow)
            .child(body)
    }

    /// A row of Last.fm's Recent Tracks in the app's theme, where the scrobble fires against where
    /// playback is, and whether this play counts.
    fn recent_row(
        &self,
        song: &SongItem,
        source: Source,
        cfg: &ScrobbleConfig,
        r: &Resolved,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let (muted, primary, fg, bg) =
            (theme.muted_foreground, theme.primary, theme.foreground, theme.muted);
        let pb = cx.global::<nav::Ui>().playback.read(cx);
        let (position, duration) = (pb.position, pb.duration);
        let at = (source == Source::Live).then(|| lastfm::scrobble_at(duration, cfg)).flatten();
        let connected = user(lastfm::status(&self.state)).is_some()
            || user(listenbrainz::status(&self.state)).is_some();
        let enabled = self.cfg_on("enabled");
        let clock = widgets::clock;
        // The first reason that applies wins: nothing else matters with no account connected.
        let status = if !connected {
            Some(t("settings.scrobbling.status_disconnected"))
        } else if !enabled {
            Some(t("settings.scrobbling.status_paused"))
        } else if r.skip == Some("edit") {
            Some(t("settings.scrobbling.status_skip_edit"))
        } else if r.skip == Some("incomplete") {
            Some(t("settings.scrobbling.status_incomplete"))
        } else if source != Source::Live {
            None
        } else {
            match at {
                None => (duration > 0.).then(|| t("settings.scrobbling.status_short")),
                Some(at) if self.state.lastfm.heard() >= at => {
                    Some(tf("settings.scrobbling.status_done", &[("time", &clock(at))]))
                }
                Some(at) => Some(tf("settings.scrobbling.status_at", &[("time", &clock(at))])),
            }
        };
        let sending = connected && enabled && r.skip.is_none();
        let text = if r.skip.is_some() {
            div()
                .child(
                    div()
                        .truncate()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .italic()
                        .text_color(muted)
                        .child(t("settings.scrobbling.not_scrobbled")),
                )
                .child(div().truncate().text_xs().text_color(muted).child(song.title.clone()))
        } else {
            div()
                .child(
                    div()
                        .truncate()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(r.title.clone()),
                )
                .child(div().truncate().text_xs().child(r.artist.clone()))
                .when(!r.album.is_empty(), |d| {
                    d.child(div().truncate().text_xs().text_color(muted).child(r.album.clone()))
                })
        };
        let bar = at.filter(|_| duration > 0.).map(|at| {
            let fill = (position / duration).clamp(0., 1.) as f32;
            let mark = (at / duration).clamp(0., 1.) as f32;
            div()
                .relative()
                .mt_3()
                .h_1()
                .rounded_full()
                .bg(bg)
                .child(div().h_full().w(relative(fill)).rounded_full().bg(primary))
                .child(
                    div()
                        .absolute()
                        .top(px(-4.))
                        .left(relative(mark))
                        .h_3()
                        .w(px(2.))
                        .rounded_full()
                        .bg(fg),
                )
        });
        let view = cx.entity().downgrade();
        let edit = (source != Source::Sample).then(|| {
            div().mt_3().flex().child(
                widgets::button("scrob-edit-track")
                    .secondary()
                    .px_3()
                    .icon(Icon::new(Hi("PencilEdit02Icon")))
                    .label(t("settings.scrobbling.edit_track"))
                    .on_click(move |_, window, cx| {
                        let _ = view.update(cx, |this, cx| this.open_editor(window, cx));
                    }),
            )
        });
        let card = div()
            .rounded(theme::radius_xl())
            .border_1()
            .border_color(theme.border)
            .bg(theme::extra(cx).card)
            .p_3()
            .when(!sending, |d| d.opacity(0.6))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(widgets::cover(song, 48., theme::radius_md(), 96, cx))
                    .child(text.flex_1().min_w_0()),
            )
            .children(bar);
        div()
            .flex()
            .flex_col()
            .child(card)
            .children(status.map(|s| {
                div().mt_2().px_1().text_xs().line_height(px(19.5)).text_color(muted).child(s)
            }))
            .children(edit)
            .into_any_element()
    }

    /// Editing one track (#404): what it scrobbles as from now on, or that it never does.
    fn editor(&self, song: &SongItem, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let view = cx.entity().downgrade();
        let skip = self.scrob.skip;
        let fields = EDIT_ORDER.iter().zip(self.scrob.draft.iter()).map(|(k, input)| {
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(div().text_xs().text_color(muted).child(Self::field_label(k)))
                .child(Input::new(input).rounded(theme::radius_4xl()).disabled(skip))
        });
        let skip_switch = rows::switch("scrob-skip", skip, {
            let view = view.clone();
            move |on, _, cx| {
                let _ = view.update(cx, |this, cx| {
                    this.scrob.skip = on;
                    cx.notify();
                });
            }
        });
        let own = self.own_edit(song);
        let (v1, v2, v3) = (view.clone(), view.clone(), view);
        div()
            .flex()
            .flex_col()
            .gap_2()
            .rounded(theme::radius_xl())
            .border_1()
            .border_color(theme.border)
            .bg(theme::extra(cx).card)
            .p_3()
            .child(
                div()
                    .text_size(px(11.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(muted)
                    .child(t("settings.scrobbling.edit_track").to_uppercase()),
            )
            .children(fields)
            .child(
                div()
                    .mt_1()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(div().text_sm().child(t("settings.scrobbling.skip_track")))
                    .child(skip_switch),
            )
            .child(
                div()
                    .text_xs()
                    .line_height(px(19.5))
                    .text_color(muted)
                    .child(t("settings.scrobbling.edit_hint")),
            )
            .child(
                div()
                    .mt_1()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        widgets::button("scrob-save")
                            .primary()
                            .px_3()
                            .label(t("common.save"))
                            .on_click(move |_, _, cx| {
                                let _ = v1.update(cx, |this, cx| this.save_edit(cx));
                            }),
                    )
                    .child(
                        widgets::button("scrob-cancel")
                            .custom(widgets::ghost(theme.foreground, cx))
                            .px_3()
                            .label(t("common.cancel"))
                            .on_click(move |_, _, cx| {
                                let _ = v2.update(cx, |this, cx| this.close_editor(cx));
                            }),
                    )
                    .children(own.map(|i| {
                        div().ml_auto().child(
                            widgets::button("scrob-remove")
                                .custom(widgets::danger(cx))
                                .px_3()
                                .label(t("settings.scrobbling.edit_remove"))
                                .on_click(move |_, _, cx| {
                                    let _ = v3.update(cx, |this, cx| this.remove_edit(i, cx));
                                }),
                        )
                    })),
            )
            .into_any_element()
    }
}

/// The web's small pill (`bg-primary/12`, 10px semibold), not uppercased.
/// A sign-in call. A failure clears its waiting flag even when Settings has closed meanwhile,
/// which `nav::fetch` would skip, leaving every later attempt blocked.
fn account_job<V: 'static>(
    cx: &mut Context<V>,
    job: impl std::future::Future<Output = Result<(), String>> + Send + 'static,
    ok: Option<&'static str>,
    clear: fn(&mut Accounts),
) {
    let job = limusic_core::rt::spawn(job);
    cx.spawn(async move |_, cx| {
        let Ok(r) = job.await else { return };
        let _ = cx.update(|cx| match r {
            Ok(()) => {
                if let Some(key) = ok {
                    toast::info(cx, t(key));
                }
            }
            Err(e) => {
                cx.update_global::<Accounts, _>(|a, _| clear(a));
                toast::error(cx, e);
            }
        });
    })
    .detach();
}

fn pill(text: String, primary: gpui::Hsla) -> Div {
    div()
        .flex_none()
        .rounded(theme::radius_4xl())
        .bg(primary.opacity(0.12))
        .px(px(6.))
        .py(px(2.))
        .text_size(px(10.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(primary)
        .child(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_compile_and_name_a_label() {
        let en: Value = serde_json::from_str(include_str!("../../../../locales/en.json")).unwrap();
        for (id, field, find, replace) in PRESETS {
            assert!(FIELDS.contains(field), "{id}: {field}");
            let rule = json!({ "field": field, "find": find, "replace": replace });
            let cfg = ScrobbleConfig::parse(&json!({ "rules": [rule] }).to_string());
            let song = SongItem { title: "A".into(), artists: "B".into(), ..Default::default() };
            let r = lastfm::resolve(&lastfm::Track::from(&song), &cfg);
            assert!(r.errors.is_empty(), "{id} does not compile: {:?}", r.errors);
            assert!(en["settings"]["scrobbling"][format!("preset_{id}")].is_string(), "{id}");
        }
    }

    #[test]
    fn a_stored_config_round_trips_with_its_defaults() {
        let cfg = ScrobbleConfig::parse(r#"{"percent":70,"rules":[{"find":"x"}]}"#);
        let v = serde_json::to_value(cfg).unwrap();
        assert_eq!(v["percent"], 70);
        assert_eq!(v["minutes"], 4);
        assert_eq!(v["rules"][0]["enabled"], true);
        assert_eq!(v["rules"][0]["field"], "title");
        // The two switches live in their own rows, never in the blob.
        assert!(v.get("primary_artist").is_none());
    }
}
