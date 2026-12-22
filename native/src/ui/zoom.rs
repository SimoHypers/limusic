//! Zoom (the web's `zoom.svelte.ts`): everything in the window drawn larger or smaller.
//!
//! The web zooms its page. Here GPUI multiplies the screen's scale factor by the zoom (the
//! vendored `Window::set_zoom`, D103), so text, icons, covers and video are drawn at the screen's
//! own resolution at every size, and every page lays out again in its own pixels, sharp.
//!
//! Better than the web's: a size only counts when the window's floor (#703), grown by it, still
//! fits the screen, so no size can break the layout; the steps go past the web's 175% on a screen
//! that has the room (a 4K screen left at 100%, #243); a smaller screen draws the largest size that
//! fits and gives the chosen one back on a bigger screen; the wheel with Ctrl and a touchpad's pinch
//! zoom too; and a bubble shows the size as it changes, with its buttons, wherever it was changed.

use std::time::{Duration, Instant};

use gpui::{
    canvas, div, prelude::*, px, size, App, Context, DispatchPhase, FontWeight, Global, Hsla,
    PinchEvent, Pixels, ScrollDelta, ScrollEvent, Size, Task, Window,
};
use gpui_component::{button::ButtonVariants as _, ActiveTheme as _, Disableable as _};

use super::{motion, nav, widgets};
use crate::i18n::t;

/// Every size there is, the web's set (`LEVELS`) and three more past it for screens that have the
/// room. Keys, the wheel, the pinch, the bubble and Settings all walk this list.
pub const LEVELS: [f32; 13] = [0.5, 0.67, 0.75, 0.8, 0.9, 1., 1.1, 1.25, 1.5, 1.75, 2., 2.5, 3.];
pub(super) const KEY: &str = "native_zoom";
/// The main window's floor in its own pixels (#703); on screen it grows with the zoom.
pub const FLOOR: Size<Pixels> = Size { width: px(640.), height: px(620.) };
/// How long the bubble stays after the last change, while the pointer is not on it.
const HOLD: Duration = Duration::from_millis(1600);
/// GPUI reports a wheel notch as three lines; a touchpad's pixels make a step every this many.
const NOTCH_LINES: f32 = 3.;
const SWIPE_PX: f32 = 120.;
/// A pinch takes a step every time it has opened or closed by this much.
const PINCH_STEP: f32 = 0.15;

#[derive(Default)]
pub struct Zoom {
    /// The size picked; a screen too small for it draws a smaller one ([`effective`]).
    chosen: f32,
    /// When the keys, the wheel or a pinch last changed it, for the bubble.
    poked: Option<Instant>,
    /// The last step asked for more than the screen fits.
    at_limit: bool,
    /// The wheel and the pinch, adding up to a step.
    wheel: f32,
    pinch: f32,
}

impl Global for Zoom {}

pub fn init(cx: &mut App) {
    let stored = nav::state(cx).db.get_setting(KEY).and_then(|v| v.parse::<f32>().ok());
    cx.set_global(Zoom { chosen: stored.map_or(1., nearest_level), ..Default::default() });
}

/// The size the listener picked.
pub fn chosen(cx: &App) -> f32 {
    cx.try_global::<Zoom>().map_or(1., |z| z.chosen)
}

/// The level in [`LEVELS`] nearest `v`, so a stored value always lands on a step.
fn nearest_level(v: f32) -> f32 {
    LEVELS[nearest(v)]
}

fn nearest(v: f32) -> usize {
    (0..LEVELS.len())
        .min_by(|&a, &b| (LEVELS[a] - v).abs().total_cmp(&(LEVELS[b] - v).abs()))
        .unwrap_or(5)
}

/// Whether the window's floor at `level` fits in `room` (the screen less its panels). Every size
/// up to 100% counts: the app's floor is the floor whatever the screen.
fn fits(level: f32, room: Option<Size<Pixels>>) -> bool {
    level <= 1.
        || room.is_none_or(|r| FLOOR.width * level <= r.width && FLOOR.height * level <= r.height)
}

/// The size drawn: the one chosen, or the largest under it that fits the screen.
fn effective(chosen: f32, room: Option<Size<Pixels>>) -> f32 {
    LEVELS.iter().rev().copied().find(|&l| l <= chosen && fits(l, room)).unwrap_or(chosen)
}

/// The screen `window` is on, less its panels.
fn room(window: &Window, cx: &App) -> Option<Size<Pixels>> {
    window.display(cx).map(|d| d.visible_bounds().size)
}

/// Whether the next size up fits the screen `window` is on.
pub fn can_grow(window: &Window, cx: &App) -> bool {
    let now = nearest(effective(chosen(cx), room(window, cx)));
    LEVELS.get(now + 1).is_some_and(|&l| fits(l, room(window, cx)))
}

/// Whether the zoom is at its smallest.
pub fn at_smallest(window: &Window, cx: &App) -> bool {
    nearest(drawn(window, cx)) == 0
}

/// The size `window` is drawn at.
pub fn drawn(window: &Window, cx: &App) -> f32 {
    effective(chosen(cx), room(window, cx))
}

/// The main window's first size: the web's 1200 by 800, grown by the zoom, inside the screen.
pub fn first_size(cx: &App) -> Size<Pixels> {
    let room = cx.primary_display().map(|d| d.visible_bounds().size);
    let z = effective(chosen(cx), room);
    let want = size(px(1200.) * z, px(800.) * z);
    room.map_or(want, |r| want.min(&r).max(&FLOOR.map(|d| d * z)))
}

/// Draw `window` at the size the screen it is on allows. The mini player keeps its card's size,
/// so it grows on screen with the zoom instead of losing room inside.
pub fn apply(window: &mut Window, cx: &mut App) {
    let z = drawn(window, cx);
    if z == window.zoom() {
        return;
    }
    window.set_zoom(z, cx);
    if super::mini::is(window, cx) {
        window.resize(super::mini::card_size(cx));
    }
}

/// Pick `level` (from [`LEVELS`]), keep it, and draw every window at it. Deferred, like every
/// change here: a new zoom tells the window's views their size changed, and a view the caller is
/// inside the update of (the shell, from a key) cannot take that.
pub fn set(level: f32, window: &mut Window, cx: &mut App) {
    window.defer(cx, move |window, cx| set_now(level, window, cx));
}

/// Watching the window's size: moved to another screen, it draws at the largest size that screen
/// fits, up to the one chosen. Deferred for the same reason as [`set`].
pub fn follow_screen(window: &mut Window, cx: &mut App) {
    window.defer(cx, apply);
}

fn set_now(level: f32, window: &mut Window, cx: &mut App) {
    let level = nearest_level(level);
    nav::state(cx).db.set_setting(KEY, &level.to_string());
    cx.global_mut::<Zoom>().chosen = level;
    apply(window, cx);
    let this = window.window_handle();
    for other in cx.windows().into_iter().filter(|w| *w != this) {
        let _ = other.update(cx, |_, window, cx| apply(window, cx));
    }
}

/// One size up (`by` 1) or down (-1) from the one drawn, and the bubble says so. A step past what
/// the screen fits stays put and the bubble says why.
pub fn step(by: i32, window: &mut Window, cx: &mut App) {
    window.defer(cx, move |window, cx| {
        let limit = change_now(by, window, cx);
        poke(limit, cx);
    });
}

/// [`step`] without the bubble (Settings shows the size itself).
pub fn change(by: i32, window: &mut Window, cx: &mut App) {
    window.defer(cx, move |window, cx| {
        change_now(by, window, cx);
    });
}

/// Whether the step hit the largest size the screen fits.
fn change_now(by: i32, window: &mut Window, cx: &mut App) -> bool {
    let now = nearest(drawn(window, cx));
    let to = (now as i32 + by).clamp(0, LEVELS.len() as i32 - 1) as usize;
    let limit = by > 0 && (to == now || !fits(LEVELS[to], room(window, cx)));
    if to != now && !limit {
        set_now(LEVELS[to], window, cx);
    }
    limit
}

/// Back to 100%, and the bubble shows it.
pub fn reset(window: &mut Window, cx: &mut App) {
    window.defer(cx, |window, cx| {
        set_now(1., window, cx);
        poke(false, cx);
    });
}

fn poke(at_limit: bool, cx: &mut App) {
    let z = cx.global_mut::<Zoom>();
    z.poked = Some(Instant::now());
    z.at_limit = at_limit;
}

/// `0.67` as "67%".
pub fn percent(level: f32) -> String {
    format!("{}%", (level * 100.).round())
}

/// The wheel with Ctrl (⌘ on a Mac) and a touchpad's pinch, for the whole window: they zoom
/// instead of scrolling. Ahead of the smooth wheel (`motion::smooth_wheel`), which it keeps the
/// event from. A Windows touchpad's pinch arrives as the wheel with Ctrl, as browsers take it.
pub fn gestures() -> impl IntoElement {
    canvas(
        |_, _, _| {},
        |_, _, window, _| {
            window.on_mouse_event(|ev: &ScrollEvent, phase, window, cx| {
                let held = if cfg!(target_os = "macos") {
                    ev.modifiers.platform
                } else {
                    ev.modifiers.control
                };
                if phase != DispatchPhase::Capture || !held {
                    return;
                }
                cx.stop_propagation();
                let travel = match ev.delta {
                    ScrollDelta::Lines(l) => l.y / NOTCH_LINES,
                    ScrollDelta::Pixels(p) => f32::from(p.y) * window.zoom() / SWIPE_PX,
                };
                let z = cx.global_mut::<Zoom>();
                // A turn the other way starts over.
                if z.wheel.signum() != travel.signum() {
                    z.wheel = 0.;
                }
                z.wheel += travel;
                let steps = z.wheel.trunc();
                z.wheel -= steps;
                if steps != 0. {
                    step(steps.signum() as i32, window, cx);
                }
            });
            window.on_mouse_event(|ev: &PinchEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture {
                    return;
                }
                cx.stop_propagation();
                let z = cx.global_mut::<Zoom>();
                if z.pinch.signum() != ev.delta.signum() {
                    z.pinch = 0.;
                }
                z.pinch += ev.delta;
                if z.pinch.abs() >= PINCH_STEP {
                    let by = z.pinch.signum() as i32;
                    z.pinch = 0.;
                    step(by, window, cx);
                }
            });
        },
    )
    .absolute()
    .size_0()
}

/// The bubble a change from the keys, the wheel or a pinch brings up under the titlebar: the size,
/// a step either way and the reset, as a browser's. It goes a moment after the last change, and
/// stays while the pointer is on it.
pub struct Bubble {
    hovered: bool,
    seen: Option<Instant>,
    hide: Option<Task<()>>,
}

impl Bubble {
    pub fn new(cx: &mut Context<Self>) -> Self {
        cx.observe_global::<Zoom>(|this, cx| {
            let poked = cx.global::<Zoom>().poked;
            if poked != this.seen {
                this.seen = poked;
                this.hide_later(cx);
            }
            cx.notify();
        })
        .detach();
        Self { hovered: false, seen: None, hide: None }
    }

    /// Draw again once the hold is over, so it can go.
    fn hide_later(&mut self, cx: &mut Context<Self>) {
        self.hide = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(HOLD).await;
            let _ = this.update(cx, |_, cx| cx.notify());
        }));
    }
}

/// The bubble's top: under the 36 px titlebar, with air.
const BUBBLE_TOP: f32 = 46.;

impl Render for Bubble {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let z = cx.global::<Zoom>();
        let at_limit = z.at_limit;
        let fresh = z.poked.is_some_and(|at| at.elapsed() < HOLD);
        let shown = motion::follow(
            "zoom-bubble",
            fresh || self.hovered,
            motion::fast(cx),
            motion::enter(cx),
            false,
            window,
            cx,
        );
        let row = div().absolute().top(px(BUBBLE_TOP)).left_0().right_0();
        if shown <= 0. {
            return row;
        }
        let level = drawn(window, cx);
        let (grow, shrink) = (can_grow(window, cx), !at_smallest(window, cx));
        let theme = cx.theme();
        let (fg, muted) = (theme.foreground, theme.muted_foreground);
        let rise = if motion::still(cx) { 0. } else { -8. * (1. - shown) };
        let step_button =
            |id: &'static str, icon: &'static str, label: String, by: i32, on: bool| {
                widgets::icon_button(id, icon, 14., label, fg, cx, move |_, window, cx| {
                    step(by, window, cx)
                })
                .disabled(!on)
                .when(!on, |b| b.cursor_default())
            };
        row.flex().justify_center().child(
            div()
                .id("zoom-bubble")
                .occlude()
                .relative()
                .top(px(rise))
                .opacity(shown)
                .flex()
                .flex_col()
                .items_center()
                .gap_1()
                .p_1()
                .rounded(crate::theme::radius_lg())
                .border_1()
                .border_color(theme.border)
                // Opaque: it floats over covers (D47).
                .bg(Hsla { a: 1., ..theme.popover })
                .shadow_lg()
                .on_hover(cx.listener(|this, on: &bool, _, cx| {
                    this.hovered = *on;
                    if !on {
                        // A moment more once the pointer leaves, as after a change.
                        cx.global_mut::<Zoom>().poked = Some(Instant::now());
                    }
                    cx.notify();
                }))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(step_button(
                            "zoom-bubble-out",
                            "MinusSignIcon",
                            t("dialogs.shortcuts.zoom_out"),
                            -1,
                            shrink,
                        ))
                        .child(
                            div()
                                .w(px(52.))
                                .flex()
                                .justify_center()
                                .text_sm()
                                .font_weight(FontWeight::MEDIUM)
                                .child(percent(level)),
                        )
                        .child(step_button(
                            "zoom-bubble-in",
                            "PlusSignIcon",
                            t("dialogs.shortcuts.zoom_in"),
                            1,
                            grow,
                        ))
                        .child(div().w(px(1.)).h(px(20.)).mx_1().bg(theme.border))
                        .child(
                            widgets::button("zoom-bubble-reset")
                                .custom(widgets::ghost(fg, cx))
                                .label(t("common.reset"))
                                .h(px(32.))
                                .px_3()
                                .flex_none()
                                // The choice, not what this screen draws: a 150% held back to
                                // 100% here would still come back on a bigger one.
                                .disabled(chosen(cx) == 1.)
                                .when(chosen(cx) == 1., |b| b.cursor_default())
                                .on_click(|_, window, cx| reset(window, cx)),
                        ),
                )
                .when(at_limit, |d| {
                    d.child(
                        div()
                            .px_2()
                            .pb_1()
                            .text_xs()
                            .text_color(muted)
                            .child(t("settings.themes.zoom_screen_limit")),
                    )
                }),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_size_counts_only_where_the_floor_fits() {
        let laptop = Some(size(px(1366.), px(738.)));
        // 620 x 1.25 = 775: taller than the laptop's room.
        assert!(fits(1.1, laptop) && !fits(1.25, laptop));
        assert_eq!(effective(1.5, laptop), 1.1);
        // Under 100% always fits, and a size that fits is kept.
        assert_eq!(effective(0.8, laptop), 0.8);
        let uhd = Some(size(px(3840.), px(2100.)));
        assert_eq!(effective(3., uhd), 3.);
        // No screen known: the choice stands.
        assert_eq!(effective(2., None), 2.);
    }

    #[test]
    fn a_stored_size_lands_on_a_step() {
        assert_eq!(nearest_level(1.0), 1.);
        assert_eq!(nearest_level(1.3), 1.25);
        assert_eq!(nearest_level(9.), 3.);
        assert_eq!(percent(0.67), "67%");
    }
}
