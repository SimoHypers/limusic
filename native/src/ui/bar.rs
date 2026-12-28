//! The player bar (`PlayerBar.svelte`, refined past it, D72): a card floating over the page at
//! the window's foot with what is playing, the transport over the seek row, the sound and the
//! views (lyrics, queue, the player). Clicking anywhere on it that is not a control opens or
//! closes the player view.

use std::sync::Arc;

use gpui::{
    div, prelude::*, px, relative, size, Anchor, AnyView, ClickEvent, Context, ElementId, Entity,
    FontWeight, Hsla, MouseButton, Pixels, ScrollEvent, ScrollSource, Task, Transformation, Window,
};
use gpui_base::Easing;
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::kbd::Kbd;
use gpui_component::menu::{ContextMenuExt as _, DropdownMenu as _};
use gpui_component::slider::{SliderEvent, SliderState};
use gpui_component::tooltip::Tooltip;
use gpui_component::{ActiveTheme as _, Icon, Sizable as _};
use limusic_core::rt;
use limusic_core::state::{AppState, RepeatMode};

use super::nav::{self, Page};
use super::tracks::{self, Hi};
use super::widgets::*;
use super::{engine, motion, BoxFuture, Models, Panels};
use crate::i18n::t;
use crate::model::{Playback, Queue};
use crate::theme;

pub struct PlayerBar {
    state: Arc<AppState>,
    playback: Entity<Playback>,
    queue: Entity<Queue>,
    panels: Entity<Panels>,
    pub(super) seek: Entity<SliderState>,
    /// The seek and its times, a view of their own: their clock redraws them up to 30 times a
    /// second, and only them.
    pub(super) seek_row: Entity<SeekRow>,
    pub(super) volume: Entity<SliderState>,
    /// The volume's thumb is held: changes leave it alone until it is let go, or they would pull
    /// it back to the saved volume.
    pub(super) volume_held: bool,
    /// The volume's standing slider, over the speaker of a bar too narrow for a flat one: up or
    /// not, what will change that shortly, and where it and the speaker are.
    level_open: bool,
    level_task: Option<gpui::Task<()>>,
    level_at: std::rc::Rc<std::cell::Cell<gpui::Bounds<Pixels>>>,
    /// Wheel travel over the volume not yet turned into a step.
    wheel: Pixels,
    /// The title and artist lines' scrolls, each keeping its own box width and place in a pass.
    title: Scroll,
    artist: Scroll,
    /// Karaoke's dot on the lyrics button, as last drawn.
    karaoke_dot: super::karaoke::Dot,
}

thread_local! {
    /// The bar sits in its own row at the window's foot instead of floating over the page (D201).
    /// Whole pages and panels leave room for it, so it is read where the layout is, like the
    /// folded sidebar.
    static DOCKED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
pub(super) const DOCKED_KEY: &str = "native_bar_docked";

pub(super) fn docked() -> bool {
    DOCKED.get()
}

pub(super) fn dock(on: bool) {
    DOCKED.set(on);
}

/// What the docked bar's row takes off the window's height, for what is measured against the
/// window rather than the page.
pub(super) fn docked_h() -> f32 {
    if docked() {
        CARD_H
    } else {
        0.
    }
}

/// The card: its height, the air left above it in [`super::bar_h`], and its margin from the
/// window's foot (and from its sides when it spans the window).
pub(super) const CARD_H: f32 = 68.;
pub(super) const CARD_TOP: f32 = 8.;
pub(super) const CARD_SIDE: f32 = 12.;
/// Its width at most, the least it takes before spanning the window instead, and the page it
/// leaves showing between it and the sidebar at the least.
const CARD_MAX: f32 = 1120.;
const CARD_MIN: f32 = 640.;
const CARD_AIR: f32 = 16.;
/// What the card holds by its width: the heart, then save to playlist (each to the ⋮ menu below
/// it), so the title keeps room to read. The volume's slider takes what its side has ([`slider_w`]).
const HEART_W: f32 = 860.;
const SAVE_W: f32 = 1000.;
/// The cover's side: the card's height less 12 px above and below.
const COVER: f32 = CARD_H - 24.;
/// The air between the speaker and the volume's standing slider.
const LEVEL_GAP: f32 = 8.;
/// The play button, the views' chips and the buttons by the title.
const PLAY: f32 = 32.;
const CHIP: f32 = 28.;
const NEAR: f32 = 28.;
/// How long the fill runs on past mpv's last position before it waits for the next: a stall
/// (buffering) holds it rather than running it ahead of the sound.
const HOLD: std::time::Duration = std::time::Duration::from_millis(750);
/// The card's edge: the accent at this strength over the card. The cover's own colour was tried
/// and dropped: a bright red or pink cover made a neon line however far it was toned down.
const EDGE: f32 = 0.3;
/// Mute's keys as the shortcut list gives them: macOS keeps ⌘M for "minimize".
const MUTE_KEYS: &str = if cfg!(target_os = "macos") { "cmd-shift-m" } else { "ctrl-m" };

/// Where the card floats in a window `w` wide (D72, D80): its left edge and width. With a column
/// `beside` it at the window's right (the player's tabs, the side panels) and room for its least,
/// it stays clear of that column, centred in the room between it and the sidebar, so the column
/// runs to the window's foot uncovered. Else it is centred in the window, so the play button sits
/// at its middle, as wide as it can be within its cap while clear of the sidebar on both sides,
/// over the columns. When it cannot take its least that way either, it spans the window, over the
/// sidebar's foot (`true`). Whole pixels: a card at a half pixel blurs its text (#75).
pub(super) fn card_box(w: f32, beside: f32) -> (f32, f32, bool) {
    let side = super::sidebar::width_in(w) + CARD_AIR;
    let room = w - side - beside - CARD_AIR;
    if beside > 0. && room >= CARD_MIN {
        let width = room.min(CARD_MAX).round();
        return ((side + (room - width) / 2.).round(), width, false);
    }
    let room = w - 2. * side;
    if room < CARD_MIN {
        return (CARD_SIDE, (w - 2. * CARD_SIDE).round(), true);
    }
    let width = room.min(CARD_MAX).round();
    (((w - width) / 2.).round(), width, false)
}

/// [`card_box`] for the window and the columns now open; docked, the window's whole width.
pub(super) fn card_now(window: &Window, cx: &gpui::App) -> (f32, f32, bool) {
    if docked() {
        return (0., f32::from(window.viewport_size().width), true);
    }
    let beside = super::now::beside(cx.global::<nav::Ui>().panels.read(cx), window);
    card_box(f32::from(window.viewport_size().width), beside)
}

/// The volume slider's width in a card `card_w` wide: what its third of the card (less the
/// padding, the gaps, and the transport's extra quarter) leaves beside the speaker (32), the views'
/// well (92) and their gaps, keeping 12 px off the seek row's time; up to 100 px, and none under
/// 48, where the speaker alone takes the wheel and shows the level.
fn slider_w(card_w: f32) -> Option<f32> {
    let side = (card_w - 24. - 32.) / 3.25;
    let w = (side - 32. - 12. - 92. - 4. - 12.).min(100.).floor();
    (w >= 48.).then_some(w)
}

/// How the sleep timer's pill (`sleep.rs`) shows at the end of the transport's row, over the
/// song's length: with its words (`true`), as its moon alone, or not at all where the transport
/// (six buttons in an episode's 280 px, five in 192) leaves no room beside it. The ⋮ button wears
/// a dot then, and its menu ticks the timer and opens it.
fn pill_words(card_w: f32, episode: bool) -> Option<bool> {
    let center = (card_w - 24. - 32.) * 1.25 / 3.25;
    let side = (center - if episode { 280. } else { 192. }) / 2. - 12.;
    (side >= 26.).then_some(side >= 84.)
}

/// What an episode's transport keeps in a card `card_w` wide: repeat, then previous and next. The
/// transport gets its share of the card (the web's `flex-[1.5]`, [`slider_w`]'s sums); the whole
/// row (the speed chip, play and six buttons) takes 280 px of it, without repeat 240. The speed
/// and the skips either side of play stay, a podcast app's row.
fn episode_keeps(card_w: f32) -> (bool, bool) {
    let room = (card_w - 24. - 32.) * 1.25 / 3.25;
    (room >= 280., room >= 240.)
}

/// The room a panel or column from `x0` to `x1` leaves at its foot so nothing in it ends under
/// the card: [`super::bar_h`] where the card is over it, else none. Its background still runs to
/// the window's foot, under the card. Docked, the bar is over nothing.
pub(super) fn under_card(x0: f32, x1: f32, window: &Window, cx: &gpui::App) -> f32 {
    if docked() {
        return 0.;
    }
    let (x, w, _) = card_now(window, cx);
    if x < x1 && x + w > x0 {
        super::bar_h()
    } else {
        0.
    }
}

/// Volume moved by one notch of the wheel over it (`wheelVolume`), or by [`WHEEL_STEP_FINE`] while
/// Shift is held, so a level the fives step over can be reached from the wheel itself.
const WHEEL_STEP: i64 = 5;
const WHEEL_STEP_FINE: i64 = 1;
/// GPUI's Linux clients report a wheel notch as three lines.
const NOTCH_LINES: f32 = 3.;

/// The wheel as the volume (`wheelVolume`), over the bar's volume and the now-playing cover: `acc`
/// adds up the smooth wheel's pixel steps until they make a notch.
pub(super) fn wheel_volume(
    acc: &mut Pixels,
    ev: &ScrollEvent,
    st: &Arc<AppState>,
    window: &Window,
) {
    let line_height = window.line_height();
    let notch = line_height * NOTCH_LINES;
    let step = wheel_turn(acc, wheel_travel(ev, line_height), notch, ev.modifiers.shift);
    if step != 0 {
        let st = st.clone();
        rt::spawn_blocking(move || st.change_volume(|v| v + step));
    }
}

/// The whole notches the wheel has turned with `ev`, up counting up, for a surface that steps by them.
pub(super) fn wheel_steps(acc: &mut Pixels, ev: &ScrollEvent, window: &Window) -> i64 {
    let line_height = window.line_height();
    notches(acc, wheel_travel(ev, line_height), line_height * NOTCH_LINES)
}

/// The travel a wheel event carries: its vertical distance, or the horizontal one when Shift has
/// made the wheel sideways. GPUI's Windows, X11 and Wayland backends swap the axes while Shift is
/// held, a trackpad's smooth pan keeps its own, and AppKit leaves the wheel vertical.
fn wheel_travel(ev: &ScrollEvent, line_height: Pixels) -> Pixels {
    let d = ev.delta.pixel_delta(line_height);
    if ev.modifiers.shift && d.y == px(0.) {
        d.x
    } else {
        d.y
    }
}

/// How far one wheel event moves the volume, in percent, with the whole notches in `delta` taken
/// out of `acc`: five a notch, one while Shift is held.
fn wheel_turn(acc: &mut Pixels, delta: Pixels, notch: Pixels, shift: bool) -> i64 {
    let step = if shift { WHEEL_STEP_FINE } else { WHEEL_STEP };
    notches(acc, delta, notch) * step
}

/// Mute, or back to the level before it (the bar's speaker and Ctrl+M).
pub(super) fn toggle_mute(st: &Arc<AppState>) {
    let st = st.clone();
    rt::spawn_blocking(move || {
        st.change_volume(|v| {
            if v > 0 {
                0
            } else {
                limusic_core::state::LAST_NONZERO_VOLUME
                    .load(std::sync::atomic::Ordering::Relaxed)
                    .max(1)
            }
        })
    });
}

/// Where the song is, in song seconds: mpv's last position, run on at the tempo for at most
/// [`HOLD`] while it plays.
pub(super) fn coasted(pb: &Playback) -> f64 {
    if !pb.playing {
        return pb.position;
    }
    pb.position + pb.position_at.elapsed().min(HOLD).as_secs_f64() * pb.speed
}

/// The repeat button for the mode `repeat` names: its icon, the mode a click moves to (off, all,
/// one, off), and what it says on hover. The bar, theater and the queue draw the same one.
pub(super) fn repeat_step(repeat: &str) -> (&'static str, RepeatMode, String) {
    match repeat {
        "all" => ("RepeatIcon", RepeatMode::One, t("player.repeat_all")),
        "one" => ("RepeatOne01Icon", RepeatMode::Off, t("player.repeat_one")),
        _ => ("RepeatIcon", RepeatMode::All, t("player.repeat_off")),
    }
}

/// Whole notches in `acc` once `delta` is added, taken out of it. Rounded, not cut: the smooth
/// wheel hands a notch over as small steps whose sum can land a hair under it, and cutting left
/// almost a notch behind, so every turn back the other way was eaten by it. Rounded, a notch counts
/// halfway through its glide and leaves nothing behind.
fn notches(acc: &mut Pixels, delta: Pixels, notch: Pixels) -> i64 {
    *acc += delta;
    let n = (*acc / notch).round();
    *acc -= notch * n;
    n as i64
}

impl PlayerBar {
    pub(super) fn new(
        state: Arc<AppState>,
        models: &Models,
        panels: Entity<Panels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (playback, queue) = (models.playback.clone(), models.queue.clone());
        let pb = playback.read(cx);
        let frac = if pb.duration > 0. { (pb.position / pb.duration) as f32 } else { 0. };
        let vol = pb.volume as f32;
        let seek = cx.new(|_| SliderState::new().min(0.).max(1.).step(0.001).default_value(frac));
        let volume = cx.new(|_| SliderState::new().min(0.).max(100.).step(1.).default_value(vol));

        cx.observe_in(&playback, window, |this, pb, window, cx| {
            let vol = pb.read(cx).volume as f32;
            if !this.volume_held {
                this.volume.update(cx, |s, cx| {
                    if s.value().start() != vol {
                        s.set_value(vol, window, cx)
                    }
                });
            }
            cx.notify();
        })
        .detach();
        cx.observe(&queue, |_, _, cx| cx.notify()).detach();
        cx.observe(&panels, |_, _, cx| cx.notify()).detach();
        // The devices button names the device the bar controls.
        cx.observe(&super::devices::model(cx), |_, _, cx| cx.notify()).detach();
        cx.observe(&super::sleep::model(cx), |_, _, cx| cx.notify()).detach();
        // Karaoke's dot: redrawn only when it changes, not on each progress step.
        cx.observe(&super::karaoke::model(cx), |this, _, cx| {
            let now = this.playback.read(cx).now.as_ref().map(|s| s.video_id.clone());
            let dot = super::karaoke::dot(now.as_deref(), cx);
            if dot != this.karaoke_dot {
                this.karaoke_dot = dot;
                cx.notify();
            }
        })
        .detach();
        cx.subscribe_in(&volume, window, |this, _, ev: &SliderEvent, window, cx| match ev {
            // Heard while dragging, saved and announced on release (`change_volume`).
            SliderEvent::Change(v) => {
                this.volume_held = true;
                let _ = this.state.player.set_volume(v.start() as i64);
                cx.notify();
            }
            SliderEvent::Release(v) => {
                this.volume_held = false;
                // Let go outside the standing slider: it goes, as the hover it lost went long ago.
                this.level_soon(false, window, cx);
                cx.notify();
                let v = v.start() as i64;
                // The level let go at, until the `volume` event confirms it.
                this.playback.update(cx, |p, _| p.volume = v);
                let st = this.state.clone();
                rt::spawn_blocking(move || st.change_volume(|_| v));
            }
        })
        .detach();
        let seek_row =
            cx.new(|cx| SeekRow::new(state.clone(), playback.clone(), seek.clone(), window, cx));
        PlayerBar {
            state,
            playback,
            queue,
            panels,
            seek,
            seek_row,
            volume,
            volume_held: false,
            level_open: false,
            level_task: None,
            level_at: Default::default(),
            wheel: px(0.),
            title: Scroll::default(),
            artist: Scroll::default(),
            karaoke_dot: super::karaoke::Dot::Off,
        }
    }

    /// A notch of the wheel over the volume moves it by five, or by one with Shift held; the
    /// window's smooth wheel hands a notch over as pixel steps, so they are added up to a notch's
    /// worth first.
    fn on_wheel(&mut self, ev: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        // A pen or finger pan scrolls, as the web's touch never sends a wheel; only the wheel is
        // the volume.
        if ev.source == ScrollSource::Touch {
            return;
        }
        cx.stop_propagation();
        wheel_volume(&mut self.wheel, ev, &self.state, window);
    }

    /// Bring the standing volume slider up once the pointer rests on the speaker, or take it away
    /// once it has left both.
    fn level_soon(&mut self, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        let wait = std::time::Duration::from_millis(if open { 100 } else { 250 });
        self.level_task = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(wait).await;
            this.update_in(cx, |this, window, cx| {
                // A drag drops every hover, so where the pointer is decides, not what it left.
                let used =
                    this.volume_held || this.level_at.get().contains(&window.mouse_position());
                if this.level_open != open && (open || !used) {
                    this.level_open = open;
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    /// The standing slider's panel over the speaker, `t` of the way in.
    fn level_panel(&self, volume: i64, t: f32, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (pop, border, muted) = (theme.popover, theme.border, theme.muted_foreground);
        let at = self.level_at.clone();
        gpui::deferred(
            div()
                .id("volume-tall")
                .occlude()
                .absolute()
                .bottom_full()
                .left(px(-6.))
                .mb(px(LEVEL_GAP))
                .w(px(44.))
                .py_2()
                .flex()
                .flex_col()
                .items_center()
                .gap_2()
                .rounded(theme::radius_xl())
                .border_1()
                .border_color(border)
                .bg(pop)
                .shadow_lg()
                .opacity(t)
                .on_hover(cx.listener(|this, on: &bool, window, cx| {
                    if !on {
                        this.level_soon(false, window, cx)
                    }
                }))
                .on_scroll(cx.listener(Self::on_wheel))
                .on_click(|_, _, cx| cx.stop_propagation())
                .child(
                    gpui::canvas(
                        // The speaker and the gap over it count too: the pointer crosses them.
                        move |b, _, _| {
                            at.set(gpui::Bounds {
                                size: gpui::size(b.size.width, b.size.height + px(LEVEL_GAP + 32.)),
                                ..b
                            })
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .inset_0(),
                )
                .child(div().text_xs().text_color(muted).child(format!("{volume}%")))
                .child(div().h(px(104.)).py(px(6.)).child(range_tall(&self.volume, cx))),
        )
    }

    /// Change the panels from a button.
    fn panels(&self, f: fn(&mut Panels)) -> impl Fn(&ClickEvent, &mut Window, &mut gpui::App) {
        let panels = self.panels.clone();
        move |_, _, cx| {
            panels.update(cx, |p, cx| {
                f(p);
                cx.notify();
            })
        }
    }
}

/// A ghost icon button with no tooltip of its own, for [`hint`] to give it one: the kit button's
/// tooltip takes words only.
fn bare(
    id: &'static str,
    name: &'static str,
    icon_px: f32,
    color: Hsla,
    cx: &gpui::App,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> Button {
    button(id)
        .custom(ghost(color, cx))
        .icon(Icon::new(Hi(name)))
        .with_size(px(icon_px / 0.75))
        .size(px(32.))
        // Material You's player bar: 16px corners squeezing to 9 (D130).
        .squeeze(Some((px(16.), px(9.))))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |ev, window, cx| {
            cx.stop_propagation();
            on_click(ev, window, cx)
        })
}

/// `el` with a tooltip saying what it does and, beside the words, the key that does it from
/// anywhere (`keys` in GPUI's form, `secondary` being ⌘ on macOS and Ctrl elsewhere), drawn as the
/// kit's key chip: the shortcuts are found where they are used (D72). `keys` names the shortcut by
/// the keys it comes with; the chip shows the ones the user gave it (`keys::current`).
pub(super) fn hint(
    id: &'static str,
    label: String,
    keys: Option<&'static str>,
    el: impl IntoElement,
) -> gpui::Stateful<gpui::Div> {
    div().id(id).flex_none().child(el).tooltip(move |window, cx| {
        Tooltip::new(label.clone())
            .key_binding(keys.and_then(|k| super::keys::current(k, cx)).map(Kbd::new))
            .build(window, cx)
    })
}

/// A mode that stays on (shuffle, repeat, the sound effects): `rest` while off, the primary colour
/// and a dot under the icon while on, both fading in (D72).
#[allow(clippy::too_many_arguments)]
fn mode(
    id: &'static str,
    name: &'static str,
    icon_px: f32,
    label: String,
    keys: Option<&'static str>,
    on: bool,
    rest: Hsla,
    window: &mut Window,
    cx: &mut gpui::App,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    let t = motion::follow(
        motion::key(id, "on"),
        on,
        motion::fast(cx),
        motion::hover_curve(),
        false,
        window,
        cx,
    );
    let primary = cx.theme().primary;
    // Material You's pressed mode (`aria-pressed`): a secondary 10px pill in place of the dot.
    if theme::extra(cx).material {
        let theme = cx.theme();
        let (fill, ink) = (theme.secondary, theme.secondary_foreground);
        let wash = if theme.is_dark() { theme.muted.opacity(0.5) } else { theme.muted };
        let b = bare(id, name, icon_px, motion::mix(rest, ink, t), cx, on_click)
            .custom(
                ghost(motion::mix(rest, ink, t), cx)
                    .hover(motion::mix(wash, fill, t))
                    .active(motion::mix(theme.muted, fill, t)),
            )
            .squeeze(Some((px(motion::lerp(16., 10., t)), px(9.))))
            .when(t > 0., |b| b.bg(fill.opacity(t)));
        return hint(id, label, keys, b);
    }
    let face = div()
        .relative()
        .child(bare(id, name, icon_px, motion::mix(rest, primary, t), cx, on_click))
        .when(t > 0., |d| {
            d.child(
                div()
                    .absolute()
                    .bottom(px(1.))
                    .left(px(14.))
                    .size(px(4.))
                    .rounded_full()
                    .bg(primary)
                    .opacity(t),
            )
        });
    // The wrapper's id sits over the control's, so the two never meet.
    hint(id, label, keys, face)
}

/// One chip of the views' group (lyrics, the queue, the player): open, it fills with a wash of
/// the primary colour and its icon takes the colour, fading in; shut, a quiet icon in the group.
#[derive(Clone, Copy)]
enum ChipPos {
    First,
    Middle,
    Last,
}

#[allow(clippy::too_many_arguments)]
fn view_chip(
    id: &'static str,
    name: &'static str,
    label: String,
    keys: Option<&'static str>,
    open: bool,
    pos: ChipPos,
    window: &mut Window,
    cx: &mut gpui::App,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    let material = theme::extra(cx).material;
    let t = if material {
        gpui_component::material::spring_fast(motion::key(id, "open"), open, window, cx)
            .clamp(0., 1.)
    } else {
        motion::follow(
            motion::key(id, "open"),
            open,
            motion::fast(cx),
            motion::hover_curve(),
            false,
            window,
            cx,
        )
    };
    let theme = cx.theme();
    let (fg, primary) = (theme.foreground, theme.primary);
    let chip = if material {
        let icon_c = motion::mix(fg.opacity(0.8), theme.secondary_foreground, t);
        let fill_c = motion::mix(theme.muted, theme.secondary, t);
        let pill = px(CHIP * 0.5);
        let inner = px(6.);
        let (l_base, r_base) = match pos {
            ChipPos::First => (pill, inner),
            ChipPos::Middle => (inner, inner),
            ChipPos::Last => (inner, pill),
        };
        let l = l_base + (pill - l_base) * t;
        let r = r_base + (pill - r_base) * t;
        bare(id, name, 18., icon_c, cx, on_click)
            .size(px(CHIP))
            .bg(fill_c)
            .squeeze_corners((l, r, r, l), inner)
    } else {
        let icon_c = motion::mix(fg.opacity(0.75), primary, t);
        let fill_c = primary.opacity(0.16 * t);
        bare(id, name, 18., icon_c, cx, on_click).size(px(CHIP)).when(t > 0., |b| b.bg(fill_c))
    };
    hint(id, label, keys, chip)
}

/// The seek row's height, fixed: a cached view takes its size from the style it is given.
const SEEK_ROW_H: gpui::Rems = gpui::Rems(1.25);

/// The seek row: the time played, the seek and the length. Its own view, so the fill's clock
/// redraws this and nothing around it (gpui-fast splices a nested view into the last frame of the
/// views around it while its layout holds: the thumb, placed by layout, is drawn only while the row
/// is hovered or held).
pub struct SeekRow {
    state: Arc<AppState>,
    playback: Entity<Playback>,
    seek: Entity<SliderState>,
    /// A thumb is held: the clock leaves it alone until it is let go, or it would pull it back to
    /// where the song is.
    pub(super) seeking: bool,
    hovered: bool,
    /// The seek fill's clock while the song plays (D72): mpv's position comes about four times a
    /// second, and a fill that waited for it moved in visible hops.
    coast: Option<Task<()>>,
    /// Material You's line (D130), which runs its own clock in place of the fill's.
    wave: Entity<super::wave::Wave>,
}

impl SeekRow {
    fn new(
        state: Arc<AppState>,
        playback: Entity<Playback>,
        seek: Entity<SliderState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // Notified for a pause, a resume or a new song; the position ticks come as `Tick`, and a
        // seek made elsewhere while paused moves the fill only through them.
        let follow = |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
            this.steer(window, cx);
            cx.notify();
        };
        cx.observe_in(&playback, window, move |this, _, window, cx| follow(this, window, cx))
            .detach();
        cx.subscribe_in(&playback, window, move |this, _, _: &crate::model::Tick, window, cx| {
            follow(this, window, cx)
        })
        .detach();
        // Built while a song plays (the window rebuilt, back from the mini player): the clock runs
        // from the start, not from the next pause or song.
        cx.defer_in(window, move |this, window, cx| follow(this, window, cx));
        cx.subscribe(&seek, |this, _, ev: &SliderEvent, cx| match ev {
            SliderEvent::Change(_) => this.seeking = true,
            SliderEvent::Release(v) => {
                this.seeking = false;
                cx.notify();
                let to = v.start() as f64 * this.playback.read(cx).duration;
                // Where it was let go, until mpv's next tick confirms it.
                this.playback.update(cx, |p, _| {
                    p.position = to;
                    p.position_at = std::time::Instant::now();
                });
                engine(&this.state, move |st| {
                    Box::pin(async move {
                        let _ = st.user_seek(to).await;
                    })
                });
            }
        })
        .detach();
        let wave = cx.new(|cx| {
            super::wave::Wave::new(playback.clone(), seek.clone(), super::wave::BAR, false, cx)
        });
        SeekRow { state, playback, seek, seeking: false, hovered: false, coast: None, wave }
    }

    /// Puts the seek where the song is and runs the fill's clock on from here while it plays: a
    /// position tick takes a step's place, not a frame between two. A paused bar asks for none.
    /// A live station has no fill to move, only its [`Beat`](crate::model::Beat) to give.
    fn steer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        const LIVE: std::time::Duration = std::time::Duration::from_millis(100);
        let pb = self.playback.read(cx);
        let fills = pb.duration > 0. && !pb.live;
        let runs = pb.playing && !theme::extra(cx).material;
        let mut wait = self.coast(window, cx);
        if !fills {
            wait = LIVE;
        }
        self.coast = runs.then(|| {
            cx.spawn_in(window, async move |this, cx| loop {
                cx.background_executor().timer(wait).await;
                let step = this.update_in(cx, |this, window, cx| {
                    this.playback.update(cx, |_, cx| cx.emit(crate::model::Beat));
                    if fills {
                        this.coast(window, cx)
                    } else {
                        LIVE
                    }
                });
                match step {
                    Ok(next) => wait = next,
                    Err(_) => break,
                }
            })
        });
    }

    /// Puts the seek where the song is now (not while its thumb is held), and says how soon the
    /// fill moves by a quarter of a pixel (the range paints part pixels), and at least ten times a
    /// second: on a long song in the narrow bar a quarter pixel took 0.2 s, and the part pixel
    /// visibly stepped. Never more than 30 times a second. A pixel of the layout, not of the
    /// screen: at 2x the same bar asked for twice the frames, each four times the size (#1056).
    fn coast(&mut self, window: &mut Window, cx: &mut Context<Self>) -> std::time::Duration {
        let pb = self.playback.read(cx);
        let (secs, dur, speed) = (coasted(pb), pb.duration, pb.speed.max(0.01));
        if !self.seeking {
            let frac = if dur > 0. { (secs / dur).clamp(0., 1.) as f32 } else { 0. };
            self.seek.update(cx, |s, cx| {
                if s.value().start() != frac {
                    s.set_value(frac, window, cx)
                }
            });
        }
        let quarters = f32::from(self.seek.read(cx).bounds().size.width).max(1.) * 4.;
        std::time::Duration::from_secs_f64((dur / speed / quarters as f64).clamp(1. / 30., 0.1))
    }
}

impl Render for SeekRow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pb = self.playback.read(cx);
        let speed = pb.speed.max(0.01);
        // Shown at the chosen tempo; mpv still seeks in track seconds.
        let (position, duration) = (coasted(pb) / speed, pb.duration / speed);
        let can_seek = pb.duration > 0. && !pb.live;
        // While the thumb is held, the left time reads where it would land.
        let shown = if self.seeking {
            self.seek.read(cx).value().start() as f64 * duration
        } else {
            position
        };
        let thumb = self.seeking || self.hovered;
        div()
            .id("seek-row")
            .size_full()
            .flex()
            .items_center()
            .gap_2()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .on_hover(cx.listener(|this, on: &bool, _, cx| {
                this.hovered = *on;
                cx.notify();
            }))
            // Fixed slots for the times, or the bar twitches as the position ticks.
            .child(div().flex_none().min_w(px(40.)).text_right().child(clock(shown)))
            .child(if theme::extra(cx).material {
                let wave = AnyView::from(self.wave.clone())
                    .cached(gpui::StyleRefinement::default().flex_1().min_w_0().h(px(16.)));
                super::chapters::titled(wave.into_any_element(), cx)
            } else {
                super::chapters::seek("seek", &self.seek, !can_seek, self.seeking, thumb, None, cx)
            })
            .child(div().flex_none().min_w(px(40.)).child(clock(duration)))
    }
}

impl Render for PlayerBar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The next song's cover, fetched while this one plays, so the change shows it at once.
        let next = self.queue.read(cx).items.get(self.queue.read(cx).current + 1).cloned();
        if let Some(next) = next {
            motion::prefetch(&cover_src(&next, 120), window, cx);
        }
        let theme = cx.theme();
        let (fg, muted, danger) = (theme.foreground, theme.muted_foreground, theme.danger);
        let (primary, on_primary, wash) =
            (theme.primary, theme.primary_foreground, theme.muted.opacity(0.6));
        let border = theme.border;
        let card = Hsla { a: 1., ..theme::extra(cx).card };
        let pb = self.playback.read(cx);
        let q = self.queue.read(cx);
        let p = self.panels.read(cx);
        let (player_open, queue_lit, lyrics_lit) = (p.player, p.queue_lit(), p.lyrics_lit());
        // `appearance.emptyClickTogglesPlayer`: a click on the bar's empty space opens or closes
        // the player view.
        let empty_click = p.empty_click;
        let playing = pb.playing;
        // While the volume is dragged its slider leads: the saved level follows on release.
        let volume =
            if self.volume_held { self.volume.read(cx).value().start() as i64 } else { pb.volume };
        let live = pb.live;
        let episode = super::episode::playing(pb);
        let speed_chip = super::episode::speed_here(pb, cx);
        let now = pb.now.clone();
        let error = pb.error.clone();
        let (shuffle, repeat) = (q.shuffle, q.repeat.clone());
        let dynamic = shuffle && q.dynamic;
        // The ∞ by the title: autoplay added this track. Matched on the id, so a moment where the
        // queue and now-playing disagree (mid gapless advance) cannot mark the wrong song.
        let row = q
            .items
            .get(q.current)
            .filter(|r| Some(&r.video_id) == now.as_ref().map(|n| &n.video_id));
        let autoplayed = row.is_some_and(|r| r.autoplay);
        // Or dynamic shuffle's star: it lined this track up between the playlist's own.
        let suggested = !autoplayed && row.is_some_and(|r| r.suggested);
        let ai = now.as_ref().is_some_and(|s| super::ai::song_is(s, cx));
        // The queue's row when it is there: it carries the album and the artist links that a
        // playlist on this machine keeps, and the now-playing event does not.
        let song = now.as_ref().map(|s| {
            q.items
                .get(q.current)
                .filter(|r| r.video_id == s.video_id)
                .cloned()
                .unwrap_or_else(|| s.clone())
        });
        // The card's width as the shell lays it out.
        let (_, card_w, _) = card_now(window, cx);
        let (heart_room, slider, save_room) =
            (card_w >= HEART_W, slider_w(card_w), card_w >= SAVE_W);

        // The sleep timer pauses this computer, so nothing of it while the bar is another device's.
        let remote = super::devices::model(cx).read(cx).remote();
        let sleep_words = pill_words(card_w, episode).filter(|_| !remote);
        let sleep_dot = match sleep_words.is_none() && !remote && super::sleep::running(cx) {
            true => super::karaoke::Dot::On,
            false => super::karaoke::Dot::Off,
        };

        // The old cover stays until the new one has loaded, then fades over it.
        // Material You's `[data-player-art]` is 14px round (D130).
        let r = if theme::extra(cx).material { px(14.) } else { theme::radius_lg() };
        let easing = motion::hover_curve();
        let art = match &now {
            Some(s) => motion::crossfade(
                "bar-cover",
                &s.video_id,
                &[cover_src(s, 120)],
                motion::CROSSFADE,
                &easing,
                window,
                cx,
                move |art, _, cx| match art {
                    Some(a) => motion::art(a).size(px(COVER)).rounded(r).into_any_element(),
                    None => placeholder(px(COVER), r, cx).into_any_element(),
                },
            )
            .into_any_element(),
            None => placeholder(px(COVER), r, cx).into_any_element(),
        };
        // A hairline holds the cover's edge on a card of the same colour. Like the title, the
        // cover opens the song's album, dimming a little under the pointer.
        let album = song
            .as_ref()
            .filter(|s| !limusic_core::local::is_local_song(&s.video_id))
            .and_then(|s| s.album_id.clone());
        let cover_hover = motion::Hover::new(&ElementId::from("bar-cover-link"), window, cx);
        let dim = if album.is_some() { cover_hover.t } else { 0. };
        let art = div()
            .id("bar-cover-link")
            .relative()
            .flex_none()
            .size(px(COVER))
            .child(art)
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(r)
                    .border_1()
                    .border_color(fg.opacity(0.1))
                    .when(dim > 0., |d| d.bg(gpui::black().opacity(0.2 * dim))),
            )
            .when_some(album.clone(), |d, id| {
                cover_hover
                    .track(d)
                    .cursor_pointer()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        nav::go(Page::Album(id.clone()), cx)
                    })
            });
        // A like pops the heart: up to 140% and back over 300 ms, scaled on the GPU, so it grows by
        // fractions of a pixel where a resized icon would step (D25).
        let pops = cx.global::<super::rating::Ratings>().pops;
        let pop_p = motion::arrive("heart-pop", pops, motion::POP, &Easing::Linear, window, cx);
        let pop = if motion::still(cx) { 1. } else { motion::pop(pop_p) };
        // The track the lines belong to: a new one starts their scroll over, even when it reads
        // the same as the last (`Marquee.svelte` remounts on the text), and fades its words in.
        let track_key = motion::hash(now.as_ref().map(|s| s.video_id.as_str()));
        let words_in = motion::arrive(
            "bar-words",
            track_key,
            motion::normal(cx),
            &motion::enter(cx),
            window,
            cx,
        );
        let playing_t = motion::follow(
            "bar-playing",
            playing,
            motion::fast(cx),
            motion::hover_curve(),
            false,
            window,
            cx,
        );
        // Material You's play button: a circle that squares off while playing (`.theme-material`).
        let round = theme::extra(cx).material.then(|| {
            let t = gpui_component::material::spring_default("bar-shape", playing, window, cx);
            px(motion::lerp(PLAY / 2., PLAY / 3., t).max(0.))
        });

        let saved = song
            .as_ref()
            .filter(|s| !limusic_core::local::is_local_song(&s.video_id))
            .map_or_else(Vec::new, |s| super::rating::saved_in(s, cx));
        let menu_song = song.clone();
        // A title too wide for its box scrolls itself (`Marquee.svelte`); the same for the artist
        // line below, each with its own box.
        let title =
            now.as_ref().map(|s| s.title.clone()).unwrap_or_else(|| t("player.not_playing"));
        let (fit_title, copy_title) = (title.clone(), title.clone());
        // The title links to the song's album: there is no song page. The link is the whole strip,
        // both copies of the scroll: mid-pass the half on screen is the trailing copy, so a link
        // around the text alone stops answering. Under the pointer it fades to the primary colour,
        // which the text inherits wherever the pass has it.
        let title_hover = motion::Hover::new(&ElementId::from("bar-title"), window, cx);
        let title_line = self
            .title
            .line(
                &title,
                track_key,
                14.,
                FontWeight::SEMIBOLD,
                window,
                cx,
                move || div().min_w_0().truncate().child(fit_title).into_any_element(),
                move |_live| div().whitespace_nowrap().child(copy_title.clone()).into_any_element(),
            )
            .id("bar-title")
            .when_some(album, |d, id| {
                title_hover
                    .track(d)
                    .text_color(motion::mix(fg, primary, title_hover.t))
                    .cursor_pointer()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        nav::go(Page::Album(id.clone()), cx)
                    })
            });
        let track = div()
            .id("bar-track")
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap_3()
            .child(art)
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .opacity(words_in)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(
                                div()
                                    .min_w_0()
                                    .text_size(px(14.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(fg)
                                    .child(title_line),
                            )
                            // In your playlists already: the tick a table row carries after its
                            // title, naming them on hover (D67).
                            .when(!saved.is_empty(), |d| {
                                d.child(tracks::saved_mark(
                                    &ElementId::from("bar"),
                                    saved.clone(),
                                    true,
                                    primary,
                                ))
                            })
                            .when(autoplayed, |d| {
                                d.child(icon("InfinityIcon").size(px(14.)).text_color(muted))
                            })
                            .when(suggested, |d| {
                                d.child(tracks::suggested_mark(&gpui::ElementId::from("bar"), cx))
                            })
                            .when(ai, |d| d.child(super::ai::badge(cx))),
                    )
                    .child(match &error {
                        Some(e) => div().text_xs().text_color(danger).truncate().child(e.clone()),
                        None => match &song {
                            Some(s) => self
                                .artist
                                .line(
                                    &artist_text(s),
                                    track_key,
                                    12.,
                                    FontWeight::NORMAL,
                                    window,
                                    cx,
                                    || {
                                        artist_line("bar-artist", s, Some(muted), cx)
                                            .into_any_element()
                                    },
                                    |live| {
                                        artist_copy("bar-artist", s, live, Some(muted), cx)
                                            .into_any_element()
                                    },
                                )
                                .text_xs()
                                .text_color(muted),
                            None => div(),
                        },
                    }),
            )
            // The heart (`toggleLike`, not for a file on this machine), save to playlist and the
            // ⋮ menu, one tight cluster. On a narrower card the first two drop in turn and the menu
            // carries them.
            .when_some(song, |d, song| {
                let local = limusic_core::local::is_local_song(&song.video_id);
                let liked = super::rating::rating_of(&song, cx) == innertube::Rating::Like;
                let (save, menu) = (song.clone(), song.clone());
                let heart = if liked { "FavouriteIconFill" } else { "FavouriteIcon" };
                let more = button("more")
                    .custom(ghost(muted, cx))
                    .icon(Icon::new(Hi("MoreVerticalIcon")))
                    .with_size(px(16. / 0.75))
                    .size(px(NEAR))
                    .tooltip(t("a11y.track_options"))
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .dropdown_menu_with_anchor(Anchor::BottomLeft, move |m, window, cx| {
                        tracks::track_menu(m, &menu, tracks::From::Bar, window, cx)
                    });
                d.child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .when(heart_room && !local, |d| {
                            d.child(hint(
                                "like",
                                t("common.like"),
                                Some("secondary-l"),
                                bare(
                                    "like",
                                    heart,
                                    16.,
                                    if liked { primary } else { muted },
                                    cx,
                                    move |_, _, cx| super::rating::toggle_like(&song, cx),
                                )
                                .size(px(NEAR))
                                .icon(if pop == 1. {
                                    Icon::new(Hi(heart))
                                } else {
                                    // Edges soft enough to move by fractions of a pixel (front.rs `soften`).
                                    Icon::default()
                                        .path(format!("soft/icons/{heart}.svg"))
                                        .transform(Transformation::scale(size(pop, pop)))
                                }),
                            ))
                        })
                        .when(save_room, |d| {
                            d.child(hint(
                                "save",
                                t("player.save_to_playlist"),
                                None,
                                bare("save", "Add01Icon", 16., muted, cx, move |_, window, cx| {
                                    super::picker::open(&save, window, cx)
                                })
                                .size(px(NEAR)),
                            ))
                        })
                        .child(
                            div()
                                .relative()
                                .child(more)
                                .children(super::karaoke::dot_el(sleep_dot, cx)),
                        ),
                )
            });

        // Right-clicking the cover or the title opens the ⋮ menu (the web's `data-ctx`).
        let track = match menu_song {
            Some(s) => track
                .context_menu(move |m, window, cx| {
                    tracks::track_menu(m, &s, tracks::From::Bar, window, cx)
                })
                .into_any_element(),
            None => track.into_any_element(),
        };

        let st = self.state.clone();
        let call = move |f: fn(Arc<AppState>) -> BoxFuture| {
            let st = st.clone();
            move |_: &ClickEvent, _: &mut Window, _: &mut gpui::App| engine(&st, f)
        };
        let (repeat_icon, next_mode, repeat_label) = repeat_step(&repeat);
        let st = self.state.clone();
        let play = call(|st| Box::pin(async move { st.resume_or_toggle().await }));
        // Play and pause cross over each other rather than swap.
        let glyph = |name: &'static str, o: f32| {
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .opacity(o)
                .child(icon(name).size(px(20.)).text_color(on_primary))
        };
        // A podcast episode trades shuffle for its speed and gets the skips round play (#500).
        let first = if speed_chip {
            super::episode::speed_chip("speed", 32., 12., muted, window, cx)
        } else {
            mode(
                "shuffle",
                if dynamic { "DynamicShuffleIcon" } else { "ShuffleIcon" },
                18.,
                t(if dynamic { "player.dynamic_shuffle" } else { "player.shuffle" }),
                Some("secondary-s"),
                shuffle,
                muted,
                window,
                cx,
                call(|st| Box::pin(async move { st.toggle_shuffle().await })),
            )
            .into_any_element()
        };
        let (keep_repeat, keep_steps) = if episode { episode_keeps(card_w) } else { (true, true) };
        let skip = |back: bool, cx: &gpui::App| {
            let (by, name, label) = super::episode::skip_now(back, cx);
            let id = if back { "skip-back" } else { "skip-forward" };
            let pb = self.playback.clone();
            hint(
                id,
                label,
                None,
                bare(id, name, 20., fg, cx, move |_, _, cx| super::episode::skip(&pb, by, cx)),
            )
            .context_menu(move |m, _, cx| super::episode::length_menu(m, back, cx))
        };
        let (back, forward) = (episode.then(|| skip(true, cx)), episode.then(|| skip(false, cx)));
        let prev = hint(
            "prev",
            t("player.previous"),
            Some("secondary-d"),
            bare(
                "prev",
                "PreviousIcon",
                20.,
                fg,
                cx,
                call(|st| Box::pin(async move { st.prev_in_queue().await })),
            ),
        );
        let toggle = hint(
            "toggle",
            t(if playing { "player.pause" } else { "player.play" }),
            Some("space"),
            button("toggle")
                .primary()
                .size(px(PLAY))
                .when_some(round, |b, r| b.rounded(r))
                .squeeze(round.map(|r| (r, px(PLAY * 10. / 42.))))
                // The kit pads a button with children as a labelled one (10 px a side), which
                // squeezed the 20 px glyphs into 12 and drew the pause bars squashed.
                .p_0()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |ev, window, cx| {
                    cx.stop_propagation();
                    play(ev, window, cx)
                })
                .child(
                    div()
                        .relative()
                        .flex_none()
                        .size(px(20.))
                        .when(playing_t < 1., |d| d.child(glyph("PlayIcon", 1. - playing_t)))
                        .when(playing_t > 0., |d| d.child(glyph("PauseIcon", playing_t))),
                ),
        );
        let next = hint(
            "next",
            t("player.next"),
            Some("secondary-f"),
            bare(
                "next",
                "NextIcon",
                20.,
                fg,
                cx,
                call(|st| Box::pin(async move { st.next_in_queue().await })),
            ),
        );
        let repeat = mode(
            "repeat",
            repeat_icon,
            18.,
            repeat_label,
            Some("secondary-r"),
            !(repeat == "off" || repeat.is_empty()),
            muted,
            window,
            cx,
            move |_, _, _| {
                engine(&st, move |st| Box::pin(async move { st.set_repeat(next_mode).await }))
            },
        );
        let transport = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .child(first)
            .when(keep_steps, |d| d.child(prev))
            .children(back)
            .child(toggle)
            .children(forward)
            .when(keep_steps, |d| d.child(next))
            .when(keep_repeat, |d| d.child(repeat));

        // A broadcast has no length to show and no seek: the row is the LIVE pill, in the same
        // 16 px (`PlayerBar.svelte`).
        let seek_row = if live {
            div()
                .w_full()
                .max_w(px(520.))
                .h(px(16.))
                .flex()
                .items_center()
                .justify_center()
                .child(live_badge(cx, false))
        } else {
            // Cached, so its clock redraws the row alone: gpui-fast draws a view around a dirty
            // nested view from last frame only when that view is cached.
            div().w_full().max_w(px(520.)).child(
                AnyView::from(self.seek_row.clone())
                    .cached(gpui::StyleRefinement::default().w_full().h(SEEK_ROW_H)),
            )
        };

        // The sound: the speaker (its icon follows the level; a click mutes) and the level. Tempo,
        // pitch and reverb are in the ⋮ menu.
        let st = self.state.clone();
        let speaker = match volume {
            0 => "VolumeMute02Icon",
            1..50 => "VolumeLowIcon",
            _ => "VolumeHighIcon",
        };
        // No room for the flat slider: it stands up over the speaker, under the pointer (the wheel
        // and the click to mute stay).
        let tall = slider.is_none().then(|| {
            let (ease, open) = (motion::enter(cx), self.level_open);
            motion::follow("volume-tall", open, motion::HOVER, ease, false, window, cx)
        });
        let panel = tall.filter(|t| *t > 0.).map(|t| self.level_panel(volume, t, cx));
        let mute = bare("mute", speaker, 18., fg, cx, move |_, _, _| toggle_mute(&st));
        let volume_group = div()
            .id("volume")
            .when(tall.is_some(), |d| {
                d.on_hover(
                    cx.listener(|this, on: &bool, window, cx| this.level_soon(*on, window, cx)),
                )
            })
            .group("vol")
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .gap_1()
            .on_scroll(cx.listener(Self::on_wheel))
            // The level while the slider is in use (#609), out of the flow left of the speaker.
            // shortcut: Latin digits, while the web formats them in the locale's; upgrade when a
            // number formatter lands in i18n.rs.
            .children(slider.map(|_| {
                div()
                    // An id, or GPUI keeps no hover state for it and never redraws on the group's.
                    .id("volume-level")
                    .absolute()
                    .right(relative(1.))
                    .mr_1()
                    .h_full()
                    .flex()
                    .items_center()
                    .whitespace_nowrap()
                    .text_xs()
                    // Held as well as hovered: GPUI drops group hover while a drag is on.
                    .text_color(if self.volume_held { muted } else { cx.theme().transparent })
                    .group_hover("vol", move |s| s.text_color(muted))
                    .child(format!("{volume}\u{a0}%"))
            }))
            // Its words would land on the standing slider.
            .child(match tall {
                Some(_) => mute.into_any_element(),
                None => hint(
                    "mute",
                    t(if volume == 0 { "player.unmute" } else { "player.mute" }),
                    Some(MUTE_KEYS),
                    mute,
                )
                .into_any_element(),
            })
            .children(panel)
            .when_some(slider, |d, w| {
                d.child(div().w(px(w)).flex().child(range(
                    "volume",
                    &self.volume,
                    false,
                    self.volume_held,
                    cx,
                )))
            });
        // The views, one group: what each opens is a place, not a switch, so they sit together in
        // a well and the open ones fill (in the tabbed player, lyrics and queue are its tabs).
        let now_id = self.playback.read(cx).now.as_ref().map(|s| s.video_id.clone());
        let views = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(2.))
            .when(!theme::extra(cx).material, |d| d.p(px(2.)).rounded(theme::radius_4xl()).bg(wash))
            .child({
                // Karaoke's switch is in the lyrics footer; the dot says it is on, and where.
                let dot = super::karaoke::dot(now_id.as_deref(), cx);
                self.karaoke_dot = dot;
                let label = match dot {
                    super::karaoke::Dot::Off => t("player.lyrics"),
                    _ => t("karaoke.lyrics_hint"),
                };
                view_chip(
                    "lyrics",
                    "Mic01Icon",
                    label,
                    None,
                    lyrics_lit,
                    ChipPos::First,
                    window,
                    cx,
                    self.panels(Panels::toggle_lyrics),
                )
                .relative()
                .children(super::karaoke::dot_el(dot, cx))
            })
            .child(view_chip(
                "queue",
                "Queue01Icon",
                t("player.queue"),
                None,
                queue_lit,
                ChipPos::Middle,
                window,
                cx,
                self.panels(Panels::toggle_queue),
            ))
            .child(view_chip(
                "player",
                if player_open { "ArrowDown01Icon" } else { "ArrowUp01Icon" },
                t(if player_open { "player.minimize_player" } else { "player.open_player" }),
                Some("secondary-e"),
                player_open,
                ChipPos::Last,
                window,
                cx,
                self.panels(|p| p.set_player(!p.player)),
            ));
        // While the bar shows another device, this computer's level is not the one heard there.
        let right = div()
            .flex_1()
            .flex()
            .items_center()
            .justify_end()
            .gap_3()
            .when(!remote, |d| d.child(volume_group))
            // Right of the level, which hangs out to the left of the speaker.
            .child(super::devices::bar_button(cx))
            .child(views);

        let sleep =
            sleep_words.and_then(|words| super::sleep::pill("bar-sleep", words, fg, window, cx));
        let mut center = div()
            .relative()
            .min_w_0()
            .flex()
            .flex_col()
            .items_center()
            .gap_0p5()
            // The seek row's 6 px of air under its track, matched over the play button: the
            // transport and the track then span the cover's height, rather than the play button
            // riding up against the card's top edge.
            .pt(px(6.))
            .child(transport)
            .child(seek_row)
            // Out of the flow, so the transport stays centred as it comes and goes: over the
            // song's length, level with the play button.
            .children(sleep.map(|pill| {
                // Its words end where the length does.
                div()
                    .absolute()
                    .right(px(7.))
                    .top(px(6.))
                    .h(px(PLAY))
                    .flex()
                    .items_center()
                    .child(pill)
            }));
        // The transport takes a quarter again what each side does: in a card narrower than the
        // window the title needs the room more than the seek row (the web's `flex-[1.5]`).
        center.style().flex_grow = Some(1.25);
        center.style().flex_shrink = Some(1.);
        center.style().flex_basis = Some(px(0.).into());

        // The card, floating over the page: rounded, bordered and shadowed, solid so the page
        // under it never shows through (D47), and holding the pointer, so nothing under it lights.
        div()
            .id("player-bar")
            .occlude()
            .size_full()
            .flex()
            .items_center()
            .gap_4()
            .px_3()
            // Docked, it is a row of the window with a rule over it. Material You's bar
            // (`[data-player-bar]`, D130): 24px round, no edge.
            .map(|d| match (docked(), theme::extra(cx).material) {
                (true, true) => d,
                (true, false) => d.border_t_1().border_color(border),
                (false, true) => {
                    d.rounded(px(24.)).border_1().border_color(gpui::transparent_black())
                }
                (false, false) => {
                    d.rounded(theme::radius_2xl()).border_1().border_color(primary.opacity(EDGE))
                }
            })
            .bg(card)
            .when(!docked(), |d| {
                d.shadow(vec![
                    gpui::BoxShadow {
                        color: gpui::black().opacity(0.16),
                        offset: gpui::point(px(0.), px(2.)),
                        blur_radius: px(4.),
                        spread_radius: px(0.),
                        inset: false,
                    },
                    gpui::BoxShadow {
                        color: gpui::black().opacity(0.4),
                        offset: gpui::point(px(0.), px(12.)),
                        blur_radius: px(32.),
                        spread_radius: px(0.),
                        inset: false,
                    },
                ])
            })
            .when(empty_click, |d| d.on_click(self.panels(|p| p.set_player(!p.player))))
            .child(track)
            .child(center)
            .child(right)
    }
}

#[cfg(test)]
mod tests {
    use gpui::{point, px, Modifiers, ScrollDelta, ScrollEvent, ScrollSource, TouchPhase};

    /// A wheel event as a platform hands it over: `lines` of travel on each axis, Shift held or
    /// not. One line is a notch's worth here, so a test reads in notches.
    fn wheel(lines: (f32, f32), shift: bool) -> ScrollEvent {
        ScrollEvent {
            position: point(px(0.), px(0.)),
            delta: ScrollDelta::Lines(point(lines.0, lines.1)),
            modifiers: Modifiers { shift, ..Default::default() },
            touch_phase: TouchPhase::Moved,
            source: ScrollSource::Pointer,
        }
    }

    #[test]
    fn the_card_centres_on_the_window_clear_of_the_sidebar_or_spans_it() {
        use super::card_box;
        // A wide window: capped, its middle the window's.
        let (x, w, wide) = card_box(1920., 0.);
        assert_eq!((x, w, wide), (400., 1120., false));
        // A middling window: as wide as it can be, 16 px clear of the sidebar.
        assert_eq!(card_box(1366., 0.), (256., 854., false));
        // No room for the least that way: the whole window, 12 px in.
        assert_eq!(card_box(1100., 0.), (12., 1076., true));
    }

    #[test]
    fn the_card_keeps_clear_of_a_column_while_it_has_room() {
        use super::card_box;
        // The player's 416 px tabs: centred in the room left of them, capped.
        assert_eq!(card_box(1920., 416.), (312., 1120., false));
        assert_eq!(card_box(1366., 416.), (256., 678., false));
        // No room for its least: over the column, as with none.
        assert_eq!(card_box(1280., 416.), card_box(1280., 0.));
        assert_eq!(card_box(913., 352.), card_box(913., 0.));
    }

    #[test]
    fn an_episode_keeps_its_speed_and_skips_as_the_card_narrows() {
        use super::episode_keeps;
        // The widest card: everything.
        assert_eq!(episode_keeps(1120.), (true, true));
        // A middling card: repeat goes first.
        assert_eq!(episode_keeps(760.), (false, true));
        // The 640 px window's card: previous and next go too.
        assert_eq!(episode_keeps(616.), (false, false));
    }

    #[test]
    fn the_volume_slider_shrinks_before_it_leaves() {
        use super::slider_w;
        assert_eq!(slider_w(1120.), Some(100.));
        assert_eq!(slider_w(753.), Some(62.));
        assert_eq!(slider_w(640.), None);
    }

    #[test]
    fn the_sleep_timers_pill_drops_its_words_before_it_leaves() {
        use super::pill_words;
        assert_eq!(pill_words(1120., false), Some(true));
        assert_eq!(pill_words(854., false), Some(false));
        // A 1270 px window's, beside the sidebar.
        assert_eq!(pill_words(757., false), Some(false));
        // An episode's transport is wider.
        assert_eq!(pill_words(1120., true), Some(false));
        // The 640 px window's card.
        assert_eq!(pill_words(616., false), None);
    }

    #[test]
    fn the_fill_runs_on_between_ticks_and_holds_through_a_stall() {
        use std::time::{Duration, Instant};
        let ago = |ms| Instant::now() - Duration::from_millis(ms);
        let pb = |playing, at| crate::model::Playback {
            playing,
            position: 10.,
            position_at: at,
            speed: 1.25,
            ..Default::default()
        };
        // 200 ms after a tick at 1.25x: a quarter second of song further on.
        assert!((super::coasted(&pb(true, ago(200))) - 10.25).abs() < 0.02);
        // Two seconds without a tick: held where 750 ms would have taken it.
        assert_eq!(super::coasted(&pb(true, ago(2000))), 10. + 0.75 * 1.25);
        // Paused: where mpv left it.
        assert_eq!(super::coasted(&pb(false, ago(2000))), 10.);
    }

    #[test]
    fn shift_turns_a_wheel_notch_into_one_step() {
        use super::{wheel_travel, wheel_turn};
        // A notch is a line's worth here, so the numbers read in percent moved.
        let notch = px(57.);
        let turn = |lines: (f32, f32), shift: bool| {
            let mut acc = px(0.);
            wheel_turn(&mut acc, wheel_travel(&wheel(lines, shift), notch), notch, shift)
        };
        // Wheel up: five with nothing held, one with Shift. Down is the same the other way.
        assert_eq!(turn((0., 1.), false), 5);
        assert_eq!(turn((0., 1.), true), 1);
        assert_eq!(turn((0., -1.), false), -5);
        assert_eq!(turn((0., -1.), true), -1);
        // Windows and X11 hand a wheel over sideways while Shift is held (the backends swap the
        // axes), and it is still the volume.
        assert_eq!(turn((1., 0.), true), 1);
        // Sideways with nothing held is a pan, not the volume.
        assert_eq!(turn((1., 0.), false), 0);
    }

    #[test]
    fn every_notch_counts_both_ways() {
        // One notch of 57 px as the smooth wheel hands it over: steps that sum a hair short.
        let (notch, mut acc) = (px(57.), px(0.));
        let mut turn = |sign: f32| {
            (0..13)
                .map(|_| super::notches(&mut acc, px(sign * 57. / 13. - sign * 1e-4), notch))
                .sum::<i64>()
        };
        for _ in 0..4 {
            assert_eq!(turn(1.), 1);
            assert_eq!(turn(-1.), -1);
        }
        assert_eq!(turn(1.) + turn(1.), 2);
    }
}
