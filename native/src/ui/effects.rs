//! Tempo, pitch and reverb (`TempoPitchDialog.svelte`, `effect-presets.ts`), from the player bar
//! and the now-playing ⋮ menus. Pick a ready-made sound or adjust one yourself; every change
//! applies on release, and the reverb's finer controls stay folded away until asked for.

use gpui::{
    div, prelude::*, px, relative, AnyElement, App, ClickEvent, Context, Entity, FontWeight,
    Subscription, Window,
};
use gpui_component::button::ButtonVariants as _;
use gpui_component::input::{Escape, Input, InputEvent, InputState};
use gpui_component::slider::{SliderEvent, SliderState};
use gpui_component::switch::Switch;
use gpui_component::{ActiveTheme as _, Disableable as _, WindowExt as _};
use limusic_core::rt;
use player::Reverb;

use super::widgets::{self, button, icon};
use super::{motion, nav, toast, together};
use crate::i18n::{t, tf};
use crate::model::Playback;
use crate::theme;

/// The Tauri app keeps these in the webview's localStorage (`limusic:effect-presets`); here they
/// are a setting of our own in the same shape (D5).
pub(super) const PRESETS_KEY: &str = "native_effect_presets";
const NAME_MAX: usize = 80;

/// What you hear: the session's tempo, pitch and reverb.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Sound {
    pub speed: f64,
    pub semitones: i32,
    pub reverb: Reverb,
}

/// A saved sound, stored as `{name, speed, semitones, reverb}` like the web's.
#[derive(Clone, PartialEq, Debug)]
struct Preset {
    name: String,
    sound: Sound,
}

impl Preset {
    fn from_json(v: &serde_json::Value) -> Option<Self> {
        let speed = v["speed"].as_f64()?;
        let semitones = i32::try_from(v["semitones"].as_i64()?).ok()?;
        let reverb = serde_json::from_value(v["reverb"].clone()).ok()?;
        Some(Preset {
            name: v["name"].as_str()?.to_owned(),
            sound: Sound { speed, semitones, reverb },
        })
    }

    fn to_json(&self) -> serde_json::Value {
        let s = &self.sound;
        serde_json::json!({
            "name": self.name, "speed": s.speed, "semitones": s.semitones, "reverb": s.reverb,
        })
    }
}

/// Each room's natural length (`player::REVERB_DECAYS`), in `ROOMS` order.
const DECAYS: [f64; 6] = [0.4, 0.7, 1.1, 1.8, 3.2, 1.8];
const ROOMS: [&str; 6] = [
    "dialogs.tempo_pitch.reverb_types.small_room",
    "dialogs.tempo_pitch.reverb_types.medium_room",
    "dialogs.tempo_pitch.reverb_types.large_room",
    "dialogs.tempo_pitch.reverb_types.medium_hall",
    "dialogs.tempo_pitch.reverb_types.large_hall",
    "dialogs.tempo_pitch.reverb_types.plate",
];

/// Reverb on, in `room` at its natural length: picking a room undoes a length fine-tune.
fn with_room(r: Reverb, room: u8) -> Reverb {
    Reverb { enabled: true, preset: room, decay: DECAYS[room as usize - 1], ..r }
}

const ORIGINAL: Sound = Sound { speed: 1., semitones: 0, reverb: DEFAULT_REVERB };
const DEFAULT_REVERB: Reverb = Reverb {
    enabled: false,
    preset: 3,
    dry: 100,
    wet: 25,
    decay: 1.1,
    pre_delay: 0,
    damping: 8000,
    reflections: 100,
};

/// The one-tap sounds (`BUILTIN_PRESETS`): name, hint, icon, sound.
fn builtins() -> [(&'static str, &'static str, &'static str, Sound); 5] {
    let d = DEFAULT_REVERB;
    [
        (
            "dialogs.tempo_pitch.builtin.original",
            "dialogs.tempo_pitch.builtin_hints.original",
            "MusicNote01Icon",
            ORIGINAL,
        ),
        (
            "dialogs.tempo_pitch.builtin.slowed",
            "dialogs.tempo_pitch.builtin_hints.slowed",
            "Moon02Icon",
            Sound { speed: 0.85, semitones: -3, reverb: Reverb { wet: 40, ..with_room(d, 4) } },
        ),
        (
            "dialogs.tempo_pitch.builtin.nightcore",
            "dialogs.tempo_pitch.builtin_hints.nightcore",
            "SparklesIcon",
            Sound {
                speed: 1.2,
                semitones: 3,
                reverb: Reverb { wet: 15, decay: 1.2, pre_delay: 20, ..with_room(d, 6) },
            },
        ),
        (
            "dialogs.tempo_pitch.builtin.practice",
            "dialogs.tempo_pitch.builtin_hints.practice",
            "GuitarIcon",
            Sound { speed: 0.75, semitones: 0, reverb: d },
        ),
        (
            "dialogs.tempo_pitch.builtin.hall",
            "dialogs.tempo_pitch.builtin_hints.hall",
            "TheaterIcon",
            Sound { speed: 1., semitones: 0, reverb: with_room(d, 5) },
        ),
    ]
}

/// A switched-off reverb's settings make no difference to what you hear (`sameSound`).
fn same_sound(a: &Sound, b: &Sound) -> bool {
    a.speed == b.speed
        && a.semitones == b.semitones
        && a.reverb.enabled == b.reverb.enabled
        && (!a.reverb.enabled || a == b)
}

/// A sound as it plays here: a listening room keeps its shared clock at normal tempo.
fn here(s: Sound, room: bool) -> Sound {
    Sound { speed: if room { 1. } else { s.speed }, ..s }
}

/// Apply `next` now: shown at once, sent to the engine, and on a refusal put back to what the
/// engine actually plays. The dialog and the episode's speed chip (`episode.rs`) both set it here.
pub(super) fn apply(playback: &Entity<Playback>, next: Sound, cx: &mut App) {
    let next = here(next, Effects::in_room(cx));
    playback.update(cx, |p, cx| {
        (p.speed, p.semitones, p.reverb) = (next.speed, next.semitones, next.reverb);
        cx.notify();
    });
    let st = nav::state(cx);
    let job = rt::spawn(async move {
        let got = st.set_playback_params(next.speed, next.semitones, next.reverb).await;
        got.map_err(|e| (e, st.player.playback_params()))
    });
    let playback = playback.clone();
    cx.spawn(async move |cx| {
        let Ok(Err((e, (speed, semitones, reverb)))) = job.await else { return };
        let _ = cx.update(|cx| {
            playback.update(cx, |p, cx| {
                (p.speed, p.semitones, p.reverb) = (speed, semitones, reverb);
                cx.notify();
            });
            toast::error(cx, e);
        });
    })
    .detach();
}

/// The saved presets, or `Err` when what is stored cannot be read: saving is then off, so it can
/// never overwrite them (`readEffectPresets`).
/// Whether a stored list of presets is one this app takes whole (the Tauri app's carried over).
pub(super) fn presets_valid(raw: &str) -> bool {
    read_presets(Some(raw)).is_ok()
}

fn read_presets(raw: Option<&str>) -> Result<Vec<Preset>, ()> {
    let Some(raw) = raw else { return Ok(Vec::new()) };
    let all: Vec<serde_json::Value> = serde_json::from_str(raw).map_err(|_| ())?;
    let list: Vec<Preset> = all.iter().map(Preset::from_json).collect::<Option<_>>().ok_or(())?;
    let ok = |p: &Preset| {
        let (s, r) = (&p.sound, &p.sound.reverb);
        p.name.trim() == p.name
            && !p.name.is_empty()
            && p.name.chars().count() <= NAME_MAX
            && (0.25..=2.).contains(&s.speed)
            && (-12..=12).contains(&s.semitones)
            && (1..=6).contains(&r.preset)
            && r.dry <= 100
            && r.wet <= 100
            && (0.1..=10.).contains(&r.decay)
            && r.pre_delay <= 200
            && (500..=20000).contains(&r.damping)
            && r.reflections <= 100
    };
    let mut names: Vec<String> = list.iter().map(|p| p.name.to_lowercase()).collect();
    names.sort();
    names.dedup();
    if !list.iter().all(ok) || names.len() != list.len() {
        return Err(());
    }
    // Older app versions saved tempos below the current minimum.
    Ok(list
        .into_iter()
        .map(|p| Preset { sound: Sound { speed: p.sound.speed.max(0.5), ..p.sound }, ..p })
        .collect())
}

/// The dialog's sliders, by index: their range, step, and where in a `Sound` each one reads.
#[derive(Clone, Copy)]
struct Knob {
    min: f32,
    max: f32,
    step: f32,
}
const TEMPO: usize = 0;
const PITCH: usize = 1;
const WET: usize = 2;
/// The fold-away reverb controls, from `FINE` on: label key, hint key.
const FINE: usize = 3;
const KNOBS: [Knob; 8] = [
    Knob { min: 0.5, max: 2., step: 0.05 },
    Knob { min: -12., max: 12., step: 1. },
    Knob { min: 0., max: 100., step: 1. },
    Knob { min: 0., max: 100., step: 1. },
    Knob { min: 0.1, max: 10., step: 0.1 },
    Knob { min: 0., max: 200., step: 1. },
    Knob { min: 500., max: 20000., step: 100. },
    Knob { min: 0., max: 100., step: 1. },
];
const FINE_KEYS: [(&str, &str); 5] = [
    ("dialogs.tempo_pitch.reverb_controls.dry", "dialogs.tempo_pitch.reverb_control_hints.dry"),
    ("dialogs.tempo_pitch.reverb_controls.decay", "dialogs.tempo_pitch.reverb_control_hints.decay"),
    (
        "dialogs.tempo_pitch.reverb_controls.preDelay",
        "dialogs.tempo_pitch.reverb_control_hints.preDelay",
    ),
    (
        "dialogs.tempo_pitch.reverb_controls.damping",
        "dialogs.tempo_pitch.reverb_control_hints.damping",
    ),
    (
        "dialogs.tempo_pitch.reverb_controls.reflections",
        "dialogs.tempo_pitch.reverb_control_hints.reflections",
    ),
];

fn get(s: &Sound, k: usize) -> f64 {
    let r = &s.reverb;
    match k {
        TEMPO => s.speed,
        PITCH => s.semitones as f64,
        WET => r.wet as f64,
        3 => r.dry as f64,
        4 => r.decay,
        5 => r.pre_delay as f64,
        6 => r.damping as f64,
        _ => r.reflections as f64,
    }
}

/// `s` with knob `k` at `v`, on that knob's grid: a slider's f32 lands a hair off it.
fn set(mut s: Sound, k: usize, v: f64) -> Sound {
    let r = &mut s.reverb;
    match k {
        TEMPO => s.speed = (v * 20.).round() / 20.,
        PITCH => s.semitones = v.round() as i32,
        WET => r.wet = v.round() as u8,
        3 => r.dry = v.round() as u8,
        4 => r.decay = (v * 10.).round() / 10.,
        5 => r.pre_delay = v.round() as u16,
        6 => r.damping = v.round() as u16,
        _ => r.reflections = v.round() as u8,
    }
    s
}

fn signed(n: i32) -> String {
    match n {
        0 => "0".into(),
        n if n > 0 => format!("+{n}"),
        n => format!("\u{2212}{}", -n),
    }
}

fn fine_value(k: usize, v: f64) -> String {
    match k {
        4 => format!("{v:.1} s"),
        6 => format!("{:.1} kHz", v / 1000.),
        5 => format!("{v} ms"),
        _ => format!("{v}%"),
    }
}

/// What a saved preset does, where a built-in has its hint.
fn summary(s: &Sound) -> String {
    let mut parts = Vec::new();
    if s.speed != 1. {
        parts.push(format!("{:.2}\u{d7}", s.speed));
    }
    if s.semitones != 0 {
        parts.push(tf("dialogs.tempo_pitch.pitch_short", &[("n", &signed(s.semitones))]));
    }
    if s.reverb.enabled {
        parts.push(t(ROOMS[s.reverb.preset as usize - 1]));
    }
    if parts.is_empty() {
        t("dialogs.tempo_pitch.builtin.original")
    } else {
        parts.join(", ")
    }
}

/// Each room's tail as nine bars over 3.6 s, so a hall reads as longer than a room at a glance.
fn tail(room: usize) -> [f32; 9] {
    std::array::from_fn(|i| {
        let x = (1. - (i as f64 * 0.4) / (DECAYS[room] * 1.25)).max(0.);
        (16. * x.powf(1.6)).round().max(2.) as f32
    })
}

/// Whether anything is off normal: the bar's button is lit then, since a tempo set last week and
/// forgotten makes every song sound wrong.
pub fn effects_on(pb: &Playback) -> bool {
    pb.speed != 1. || pb.semitones != 0 || pb.reverb.enabled
}

pub fn open(window: &mut Window, cx: &mut App) {
    let playback = cx.global::<nav::Ui>().playback.clone();
    let view = cx.new(|cx| Effects::new(playback, window, cx));
    window.open_dialog(cx, move |dialog, window, cx| {
        let theme = cx.theme();
        let (primary, muted) = (theme.primary, theme.muted_foreground);
        let reset = view.clone();
        let original = view.read(cx).sound(cx) == ORIGINAL;
        widgets::dialog(dialog, window, cx)
            .w(px(576.))
            .title(
                div()
                    .flex()
                    .items_start()
                    .gap_3()
                    .pr(px(28.))
                    .child(
                        div()
                            .size(px(40.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(theme::radius_xl())
                            .bg(primary.opacity(0.1))
                            .child(
                                icon("PreferenceVerticalIcon").size(px(20.)).text_color(primary),
                            ),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .child(
                                div()
                                    .font_family(theme::heading())
                                    .text_base()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(t("dialogs.tempo_pitch.title")),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::NORMAL)
                                    .text_color(muted)
                                    .child(t("dialogs.tempo_pitch.desc")),
                            ),
                    ),
            )
            .child(view.clone())
            .footer(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        button("effects-reset")
                            .custom(widgets::ghost(theme.foreground, cx))
                            .icon(gpui_component::Icon::new(super::tracks::Hi(
                                "ArrowTurnBackwardIcon",
                            )))
                            .label(t("dialogs.tempo_pitch.reset_all"))
                            .px_3()
                            .disabled(original)
                            .when(original, |b| b.cursor_default())
                            .on_click(move |_, _, cx| {
                                reset.update(cx, |this, cx| this.commit(ORIGINAL, cx))
                            }),
                    )
                    .child(
                        button("effects-done")
                            .primary()
                            .label(t("common.done"))
                            .px_3()
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    ),
            )
    });
}

struct Effects {
    playback: Entity<Playback>,
    knobs: Vec<Entity<SliderState>>,
    /// The sound and song length last drawn.
    shown: (Sound, f64),
    /// The knob being dragged: its value shows from the slider until it is let go.
    held: Option<usize>,
    /// `Err`: what is stored could not be read, and saving is off to protect it.
    presets: Result<Vec<Preset>, ()>,
    naming: bool,
    name: Entity<InputState>,
    fine_open: bool,
    _subs: Vec<Subscription>,
}

impl Effects {
    fn new(playback: Entity<Playback>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let now = Self::playing(&playback, cx);
        let knobs: Vec<_> = KNOBS
            .iter()
            .enumerate()
            .map(|(k, n)| {
                let v = (get(&now, k) as f32).clamp(n.min, n.max);
                cx.new(|_| SliderState::new().min(n.min).max(n.max).step(n.step).default_value(v))
            })
            .collect();
        let mut subs = Vec::new();
        for (k, knob) in knobs.iter().enumerate() {
            subs.push(cx.subscribe(knob, move |this, _, ev: &SliderEvent, cx| match ev {
                SliderEvent::Change(_) => {
                    this.held = Some(k);
                    cx.notify();
                }
                SliderEvent::Release(v) => {
                    this.held = None;
                    let next = set(this.sound(cx), k, v.start() as f64);
                    this.commit(next, cx);
                }
            }));
        }
        // A preset, Reset all, another window or a refused change moves the sliders that are not
        // in the hand.
        subs.push(cx.observe_in(&playback, window, |this, pb, window, cx| {
            // Position ticks land here four times a second: only a new sound or song redraws.
            let now = (Self::playing(&pb, cx), pb.read(cx).duration);
            if now == this.shown {
                return;
            }
            this.shown = now;
            let now = now.0;
            for (k, knob) in this.knobs.iter().enumerate() {
                if this.held == Some(k) {
                    continue;
                }
                let v = get(&now, k) as f32;
                knob.update(cx, |s, cx| {
                    if s.value().start() != v {
                        s.set_value(v, window, cx)
                    }
                });
            }
            cx.notify();
            // The footer's Reset all is built by the dialog, which draws again only with the window.
            window.refresh();
        }));
        let name = cx.new(|cx| {
            InputState::new(window, cx).placeholder(t("dialogs.tempo_pitch.preset_name"))
        });
        subs.push(cx.subscribe_in(&name, window, |this, _, ev: &InputEvent, _, cx| match ev {
            InputEvent::PressEnter { .. } => this.save(cx),
            InputEvent::Change => cx.notify(),
            _ => {}
        }));
        let raw = nav::state(cx).db.get_setting(PRESETS_KEY);
        Effects {
            shown: (now, playback.read(cx).duration),
            playback,
            knobs,
            held: None,
            presets: read_presets(raw.as_deref()),
            naming: false,
            name,
            fine_open: false,
            _subs: subs,
        }
    }

    fn playing(pb: &Entity<Playback>, cx: &App) -> Sound {
        let pb = pb.read(cx);
        Sound { speed: pb.speed, semitones: pb.semitones, reverb: pb.reverb }
    }

    /// What the engine plays, or will once the last change lands.
    fn sound(&self, cx: &App) -> Sound {
        Self::playing(&self.playback, cx)
    }

    /// What the dialog shows: the sound, with the slider in the hand where it is now.
    fn view(&self, cx: &App) -> Sound {
        let s = self.sound(cx);
        match self.held {
            Some(k) => set(s, k, self.knobs[k].read(cx).value().start() as f64),
            None => s,
        }
    }

    fn in_room(cx: &App) -> bool {
        together::model(cx).read(cx).in_room()
    }

    fn commit(&mut self, next: Sound, cx: &mut Context<Self>) {
        apply(&self.playback, next, cx);
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let raw = self.name.read(cx).value();
        let name: String = raw.trim().chars().take(NAME_MAX).collect::<String>().trim().to_owned();
        let room = Self::in_room(cx);
        let view = self.view(cx);
        let Ok(list) = &mut self.presets else { return };
        if name.is_empty() {
            return;
        }
        let existing = list.iter().position(|p| p.name.to_lowercase() == name.to_lowercase());
        // In a room the tempo shown is the room's, so a replaced preset keeps its own.
        let speed = if room { existing.map_or(1., |i| list[i].sound.speed) } else { view.speed };
        let preset = Preset { name, sound: Sound { speed, ..view } };
        match existing {
            Some(i) => list[i] = preset,
            None => list.push(preset),
        }
        self.store(cx);
        self.naming = false;
        cx.notify();
    }

    fn delete(&mut self, name: &str, cx: &mut Context<Self>) {
        if let Ok(list) = &mut self.presets {
            list.retain(|p| p.name != name);
            self.store(cx);
            cx.notify();
        }
    }

    fn store(&self, cx: &App) {
        if let Ok(list) = &self.presets {
            let json = serde_json::Value::from_iter(list.iter().map(Preset::to_json)).to_string();
            nav::state(cx).db.set_setting(PRESETS_KEY, &json);
        }
    }

    fn start_naming(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.naming = true;
        self.name.update(cx, |i, cx| {
            i.set_value("", window, cx);
            i.focus(window, cx);
        });
        cx.notify();
    }

    /// A preset card (`card` in the dialog): icon and name, lit when it is what plays; its
    /// description is the tooltip. Sized like the room tiles, so the two pickers read as one.
    #[allow(clippy::too_many_arguments)]
    fn card(
        id: gpui::ElementId,
        label: String,
        tip: String,
        icon_name: &'static str,
        on: bool,
        off: bool,
        dashed: bool,
        right_pad: bool,
        click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> AnyElement {
        motion::hovered(id.clone(), move |h, _, cx| {
            let theme = cx.theme();
            let (fg, muted, primary) = (theme.foreground, theme.muted_foreground, theme.primary);
            let lit = !off && !on && h.t > 0.;
            let border = if on {
                primary
            } else if lit {
                motion::mix(theme.border, fg.opacity(0.25), h.t)
            } else {
                theme.border
            };
            let ink =
                if on || lit { motion::mix(muted, fg, if on { 1. } else { h.t }) } else { muted };
            let el = div()
                .id(id)
                .w_full()
                .flex()
                .items_center()
                .gap_2()
                .rounded(theme::radius_lg())
                .border_1()
                .when(dashed, |d| d.border_dashed())
                .border_color(border)
                .px(px(10.))
                .py_2()
                .when(right_pad, |d| d.pr_8())
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(ink)
                .when(on, |d| d.bg(primary.opacity(0.08)))
                .when(off, |d| d.opacity(0.5))
                .when(!off, |d| d.cursor_pointer().on_click(click))
                .tooltip(move |window, cx| {
                    gpui_component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
                })
                .child(icon(icon_name).size_4().flex_none().text_color(if on {
                    primary
                } else {
                    ink
                }))
                .child(div().min_w_0().truncate().child(label));
            h.track(el).into_any_element()
        })
        .into_any_element()
    }

    fn presets_block(&self, view: &Sound, room: bool, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, danger) = (theme.muted_foreground, theme.danger);
        let me = cx.entity().downgrade();
        let saved = self.presets.as_ref().map(|l| l.as_slice()).unwrap_or(&[]);
        let active_builtin = builtins().iter().position(|b| same_sound(view, &here(b.3, room)));
        let active_saved = saved
            .iter()
            .position(|p| same_sound(view, &here(p.sound, room)))
            .filter(|_| active_builtin.is_none());
        let nothing_to_save = active_builtin.is_some() || active_saved.is_some();
        let storage_ok = self.presets.is_ok();

        let mut grid = div().grid().grid_cols(3).gap_2();
        for (i, (label, hint, icon_name, sound)) in builtins().into_iter().enumerate() {
            let me = me.clone();
            grid = grid.child(Self::card(
                ("fx-builtin", i).into(),
                t(label),
                t(hint),
                icon_name,
                active_builtin == Some(i),
                false,
                false,
                false,
                move |_, _, cx| {
                    let _ = me.update(cx, |this, cx| this.commit(sound, cx));
                },
            ));
        }
        for (i, p) in saved.iter().enumerate() {
            let (me, me2, sound, name) = (me.clone(), me.clone(), p.sound, p.name.clone());
            let card = Self::card(
                ("fx-saved", i).into(),
                p.name.clone(),
                summary(&p.sound),
                "Bookmark02Icon",
                active_saved == Some(i),
                false,
                false,
                true,
                move |_, _, cx| {
                    let _ = me.update(cx, |this, cx| this.commit(sound, cx));
                },
            );
            // Beside the card rather than in it, shown while the pointer is over the card.
            let group: gpui::SharedString = format!("fx-saved-{i}").into();
            grid = grid.child(
                div().relative().group(group.clone()).child(card).child(
                    div()
                        .id(("fx-del", i))
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .right(px(6.))
                        .flex()
                        .items_center()
                        .opacity(0.)
                        .group_hover(group, |s| s.opacity(1.))
                        .child(
                            widgets::icon_button(
                                ("fx-del-btn", i),
                                "Cancel01Icon",
                                12.,
                                tf("dialogs.tempo_pitch.preset_delete", &[("name", &name)]),
                                muted,
                                cx,
                                move |_, _, cx| {
                                    let _ = me2.update(cx, |this, cx| this.delete(&name, cx));
                                },
                            )
                            .custom(widgets::danger_icon(muted, cx))
                            .size(px(20.)),
                        ),
                ),
            );
        }
        let me2 = me.clone();
        grid = grid.child(Self::card(
            "fx-save".into(),
            t("dialogs.tempo_pitch.preset_save"),
            t(if nothing_to_save {
                "dialogs.tempo_pitch.preset_save_none"
            } else {
                "dialogs.tempo_pitch.preset_save_hint"
            }),
            "BookmarkAdd02Icon",
            self.naming,
            !storage_ok || nothing_to_save,
            true,
            false,
            move |_, window, cx| {
                let _ = me2.update(cx, |this, cx| this.start_naming(window, cx));
            },
        ));

        let note =
            |text: String, color| div().mt_2().px_1().text_xs().text_color(color).child(text);
        let mut block = div().mb_6().child(grid);
        if self.naming {
            let trimmed = self.name.read(cx).value().trim().to_lowercase();
            let exists =
                !trimmed.is_empty() && saved.iter().any(|p| p.name.to_lowercase() == trimmed);
            let (save, cancel) = (me.clone(), me.clone());
            block = block
                .child(
                    div()
                        .mt_3()
                        .flex()
                        .items_center()
                        .gap_2()
                        // Escape here backs out of naming, not out of the whole dialog.
                        .capture_action(cx.listener(|this, _: &Escape, _, cx| {
                            cx.stop_propagation();
                            this.naming = false;
                            cx.notify();
                        }))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(Input::new(&self.name).rounded(theme::radius_4xl())),
                        )
                        .child(
                            button("fx-name-save")
                                .primary()
                                .label(t(if exists {
                                    "dialogs.tempo_pitch.preset_replace"
                                } else {
                                    "common.save"
                                }))
                                .px_3()
                                .disabled(trimmed.is_empty())
                                .on_click(move |_, _, cx| {
                                    let _ = save.update(cx, |this, cx| this.save(cx));
                                }),
                        )
                        .child(
                            button("fx-name-cancel")
                                .custom(widgets::ghost(theme.foreground, cx))
                                .label(t("common.cancel"))
                                .px_3()
                                .on_click(move |_, _, cx| {
                                    let _ = cancel.update(cx, |this, cx| {
                                        this.naming = false;
                                        cx.notify();
                                    });
                                }),
                        ),
                )
                .when(exists, |d| {
                    d.child(note(t("dialogs.tempo_pitch.preset_duplicate"), muted).mt_1p5())
                });
        }
        if !storage_ok {
            block = block.child(note(t("dialogs.tempo_pitch.preset_load_error"), danger));
        }
        if room {
            block = block.child(note(t("dialogs.tempo_pitch.preset_room_hint"), muted));
        }
        block.into_any_element()
    }

    /// A slider's name, its Reset, and its value in a pill.
    fn value_row(
        &self,
        label: String,
        value: String,
        reset: Option<(bool, Sound)>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let me = cx.entity().downgrade();
        let id = gpui::SharedString::from(format!("fx-reset-{label}"));
        div()
            .mb_3()
            .flex()
            .items_center()
            .gap_2()
            .child(div().flex_1().min_w_0().text_sm().font_weight(FontWeight::MEDIUM).child(label))
            .when_some(reset, |d, (changed, to)| {
                // Kept in the layout while hidden, so the value beside it does not jump.
                d.child(
                    div()
                        .id(id)
                        .px_1()
                        .rounded_sm()
                        .text_xs()
                        .text_color(theme.primary)
                        .opacity(if changed { 1. } else { 0. })
                        .when(changed, |d| {
                            d.cursor_pointer().hover(|s| s.opacity(0.8)).on_click(
                                move |_, _, cx| {
                                    let _ = me.update(cx, |this, cx| this.commit(to, cx));
                                },
                            )
                        })
                        .child(t("common.reset")),
                )
            })
            .child(
                div()
                    .min_w(px(72.))
                    .px_2()
                    .py(px(2.))
                    .rounded(theme::radius_md())
                    .bg(theme.muted)
                    .text_center()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(value),
            )
            .into_any_element()
    }

    /// The slider's plain words at both ends, and its normal value marked where it sits.
    fn scale(low: String, high: String, normal_at: f32, cx: &App) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        div()
            .relative()
            .mt_2()
            .h_5()
            .text_size(px(11.))
            .text_color(muted)
            .child(div().absolute().left_0().top_1().child(low))
            // A box of no width at the mark, its column centred over it.
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left(relative(normal_at))
                    .w(px(0.))
                    .flex()
                    .flex_col()
                    .items_center()
                    .child(div().h_1().w(px(1.)).bg(muted.opacity(0.5)))
                    .child(div().whitespace_nowrap().child(t("dialogs.tempo_pitch.normal"))),
            )
            .child(div().absolute().right_0().top_1().child(high))
            .into_any_element()
    }

    fn slider(&self, k: usize, disabled: bool, cx: &App) -> AnyElement {
        const IDS: [&str; 8] = [
            "fx-tempo", "fx-pitch", "fx-wet", "fx-dry", "fx-decay", "fx-pre", "fx-damp", "fx-refl",
        ];
        div()
            .flex()
            .child(widgets::slider(IDS[k], &self.knobs[k], disabled, true, cx))
            .into_any_element()
    }

    fn reverb_block(&self, view: &Sound, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, primary, fg) = (theme.muted_foreground, theme.primary, theme.foreground);
        let well = theme.muted.opacity(0.4);
        let me = cx.entity().downgrade();
        let on = view.reverb.enabled;
        let toggle = me.clone();
        let mut block = div().px_4().py_4().child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_4()
                .child(
                    div()
                        .min_w_0()
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::MEDIUM)
                                .child(t("dialogs.tempo_pitch.reverb")),
                        )
                        .child(
                            div()
                                .mt_0p5()
                                .text_xs()
                                .text_color(muted)
                                .child(t("dialogs.tempo_pitch.reverb_hint")),
                        ),
                )
                .child(Switch::new("fx-reverb").checked(on).on_click(move |v, _, cx| {
                    let v = *v;
                    let _ = toggle.update(cx, |this, cx| {
                        let s = this.sound(cx);
                        this.commit(Sound { reverb: Reverb { enabled: v, ..s.reverb }, ..s }, cx)
                    });
                })),
        );
        if !on {
            return block.into_any_element();
        }

        let mut rooms = div().mt_2().grid().grid_cols(3).gap_2();
        for (i, key) in ROOMS.iter().enumerate() {
            let picked = view.reverb.preset as usize == i + 1;
            let me = me.clone();
            let bars = tail(i);
            rooms = rooms.child(
                motion::hovered(("fx-room", i), move |h, _, cx| {
                    let theme = cx.theme();
                    let lit = !picked && h.t > 0.;
                    let border = if picked {
                        primary
                    } else if lit {
                        motion::mix(theme.border, fg.opacity(0.25), h.t)
                    } else {
                        theme.border
                    };
                    let ink = if picked { fg } else { motion::mix(muted, fg, h.t) };
                    let bar = if picked { primary } else { muted.opacity(0.35) };
                    let el = div()
                        .id(("fx-room", i))
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .rounded(theme::radius_lg())
                        .border_1()
                        .border_color(border)
                        .px(px(10.))
                        .py_2()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(ink)
                        .cursor_pointer()
                        .when(picked, |d| d.bg(primary.opacity(0.08)))
                        .on_click(move |_, _, cx| {
                            let _ = me.update(cx, |this, cx| {
                                let s = this.sound(cx);
                                let reverb = with_room(s.reverb, i as u8 + 1);
                                this.commit(Sound { reverb, ..s }, cx)
                            });
                        })
                        .child(div().h_4().flex_none().flex().items_end().gap(px(2.)).children(
                            bars.iter().map(|&b| div().w(px(2.)).h(px(b)).rounded_full().bg(bar)),
                        ))
                        .child(div().min_w_0().truncate().child(t(key)));
                    h.track(el).into_any_element()
                })
                .into_any_element(),
            );
        }
        block = block
            .child(
                div()
                    .mt_4()
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(muted)
                    .child(t("dialogs.tempo_pitch.reverb_room")),
            )
            .child(rooms)
            .child(
                div()
                    .mt_4()
                    .child(self.value_row(
                        t("dialogs.tempo_pitch.reverb_amount"),
                        format!("{}%", view.reverb.wet),
                        None,
                        cx,
                    ))
                    .child(self.slider(WET, false, cx)),
            );

        let fine_open = self.fine_open;
        let fold = me.clone();
        block = block.child(
            motion::hovered("fx-fine", move |h, _, _| {
                let el = div()
                    .id("fx-fine")
                    .mt_4()
                    .flex()
                    .items_center()
                    .gap_1()
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(motion::mix(muted, fg, h.t))
                    .cursor_pointer()
                    .on_click(move |_, _, cx| {
                        let _ = fold.update(cx, |this, cx| {
                            this.fine_open = !this.fine_open;
                            cx.notify();
                        });
                    })
                    .child(t("dialogs.tempo_pitch.reverb_fine_tune"))
                    .child(
                        icon(if fine_open { "ArrowUp01Icon" } else { "ArrowDown01Icon" })
                            .size(px(14.))
                            .text_color(motion::mix(muted, fg, h.t)),
                    );
                h.track(el).into_any_element()
            })
            .into_any_element(),
        );
        if fine_open {
            let mut fine =
                div().mt_3().flex().flex_col().gap_5().rounded(theme::radius_lg()).bg(well).p_3();
            for (j, (label, hint)) in FINE_KEYS.iter().enumerate() {
                let k = FINE + j;
                fine = fine.child(
                    div()
                        .child(
                            div()
                                .mb(px(10.))
                                .flex()
                                .items_baseline()
                                .justify_between()
                                .gap_3()
                                .child(div().text_sm().child(t(label)))
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(muted)
                                        .child(fine_value(k, get(view, k))),
                                ),
                        )
                        .child(self.slider(k, false, cx))
                        .child(div().mt_1p5().text_xs().text_color(muted).child(t(hint))),
                );
            }
            block = block.child(fine);
        }
        block.into_any_element()
    }
}

impl Render for Effects {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let room = Self::in_room(cx);
        let view = self.view(cx);
        let base = self.sound(cx);
        let duration = self.playback.read(cx).duration;
        let theme = cx.theme();
        let (muted, border) = (theme.muted_foreground, theme.border);
        let card = theme::extra(cx).card;
        let heading = |key: &str| {
            div()
                .mb_2()
                .px_1()
                .text_size(px(11.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(muted)
                .child(t(key).to_uppercase())
        };
        let tempo_note = if room {
            Some(t("dialogs.tempo_pitch.tempo_room_locked"))
        } else if view.speed != 1. && duration > 0. {
            let time = widgets::clock(duration / view.speed);
            Some(tf("dialogs.tempo_pitch.song_length", &[("time", &time)]))
        } else {
            None
        };
        let normal = |n: Knob| (1. - n.min) / (n.max - n.min);

        let tempo = div()
            .px_4()
            .py_4()
            .child(self.value_row(
                t("dialogs.tempo_pitch.tempo"),
                if view.speed == 1. {
                    t("dialogs.tempo_pitch.normal")
                } else {
                    format!("{:.2}\u{d7}", view.speed)
                },
                Some((view.speed != 1. && !room, Sound { speed: 1., ..base })),
                cx,
            ))
            .child(self.slider(TEMPO, room, cx))
            .child(Self::scale(
                t("dialogs.tempo_pitch.slower"),
                t("dialogs.tempo_pitch.faster"),
                normal(KNOBS[TEMPO]),
                cx,
            ))
            .when_some(tempo_note, |d, note| {
                d.child(div().mt_2().text_xs().text_color(muted).child(note))
            });
        let pitch = div()
            .px_4()
            .py_4()
            .border_t_1()
            .border_color(border.opacity(0.6))
            .child(self.value_row(
                t("dialogs.tempo_pitch.pitch"),
                if view.semitones == 0 {
                    t("dialogs.tempo_pitch.normal")
                } else {
                    signed(view.semitones)
                },
                Some((view.semitones != 0, Sound { semitones: 0, ..base })),
                cx,
            ))
            .child(self.slider(PITCH, false, cx))
            .child(Self::scale(
                t("dialogs.tempo_pitch.lower"),
                t("dialogs.tempo_pitch.higher"),
                0.5,
                cx,
            ));
        let reverb = div()
            .border_t_1()
            .border_color(border.opacity(0.6))
            .child(self.reverb_block(&view, cx));

        div()
            .pb_2()
            .child(heading("dialogs.tempo_pitch.presets"))
            .child(self.presets_block(&view, room, cx))
            .child(heading("dialogs.tempo_pitch.adjust"))
            .child(
                div()
                    .overflow_hidden()
                    .rounded(theme::radius_xl())
                    .border_1()
                    .border_color(border)
                    .bg(card)
                    .child(tempo)
                    .child(pitch)
                    .child(reverb),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_read_like_the_web() {
        assert_eq!(read_presets(None), Ok(vec![]));
        assert_eq!(read_presets(Some("nonsense")), Err(()));
        let one = r#"[{"name":"Mine","speed":0.25,"semitones":2,"reverb":{"enabled":true,"preset":4,"dry":100,"wet":40,"decay":1.8,"preDelay":0,"damping":8000,"reflections":100}}]"#;
        let got = read_presets(Some(one)).unwrap();
        // An old tempo under the minimum is raised to it.
        assert_eq!(got[0].sound.speed, 0.5);
        assert_eq!(got[0].sound.reverb.wet, 40);
        // Two names the same but for case, or a padded name, are refused, never half-read.
        let dup = one.replace("}]", "},") + &one[1..].replace("Mine", "MINE");
        assert_eq!(read_presets(Some(&dup)), Err(()));
        assert_eq!(read_presets(Some(&one.replace("Mine", " Mine"))), Err(()));
        // What is written reads back.
        let json = serde_json::Value::from_iter(got.iter().map(Preset::to_json)).to_string();
        assert_eq!(read_presets(Some(&json)).unwrap(), got);
    }

    #[test]
    fn knobs_land_on_their_grid() {
        let s = set(ORIGINAL, TEMPO, 0.85f32 as f64);
        assert_eq!(s.speed, 0.85);
        assert!(same_sound(&set(s, PITCH, -3.0000002), &Sound { semitones: -3, ..s }));
        assert_eq!(set(ORIGINAL, 4, 1.7999999).reverb.decay, 1.8);
        // A switched-off reverb's settings do not count.
        let quiet = Sound { reverb: Reverb { wet: 90, ..DEFAULT_REVERB }, ..ORIGINAL };
        assert!(same_sound(&quiet, &ORIGINAL));
        assert_eq!(tail(4)[0], 16.);
    }
}
