//! A podcast episode's own controls (#500; `SpeedPicker.svelte` and the skips of `PlayerBar.svelte`,
//! `TheaterMode.svelte` and `MiniPlayer.svelte`): the speed chip in shuffle's place and the skips
//! either side of play, in the player bar and theater; the skips in the mini player too.
//!
//! Better than the web's: each speed says how long the rest of the episode takes at it; the skips
//! go as far as the listener likes, back and forward each on its own (5 to 60 seconds, set in the
//! speed chip's panel or from a right-click on a skip), the same in every player, and the mark on
//! the button says how far; a narrow player bar keeps the speed and the skips and lets repeat, then
//! previous and next, go first (`bar::episode_keeps`).

use gpui::{
    div, prelude::*, px, Anchor, AnyElement, App, ElementId, Entity, FontWeight, Global, Hsla,
    Window,
};
use gpui_base::Easing;
use gpui_component::button::ButtonVariants as _;
use gpui_component::menu::{PopupMenu, PopupMenuItem};
use gpui_component::popover::{Popover, PopoverState};
use gpui_component::{ActiveTheme as _, Disableable as _};
use limusic_core::state::AppState;

use super::widgets::{button, ghost, icon};
use super::{effects, engine, motion, nav, together};
use crate::i18n::{t, tf};
use crate::model::Playback;
use crate::theme;

/// The speeds on offer, a podcast app's steps.
const SPEEDS: [f64; 7] = [0.5, 0.75, 1., 1.25, 1.5, 1.75, 2.];
/// The skip lengths on offer, in seconds: the ones HugeIcons draws a mark for.
const LENGTHS: [u32; 5] = [5, 10, 15, 30, 60];
/// The web's `SKIP_SECS`.
const DEFAULT: u32 = 15;
const BACK_KEY: &str = "native_skip_back";
const FORWARD_KEY: &str = "native_skip_forward";
/// The speed chip's panel.
const PANEL_W: f32 = 240.;

/// How far each skip goes, in the episode's own seconds whatever the speed.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Skips {
    pub back: u32,
    pub forward: u32,
}

impl Global for Skips {}

impl Skips {
    fn of(self, back: bool) -> u32 {
        if back {
            self.back
        } else {
            self.forward
        }
    }
}

/// A stored length, or the web's 15 seconds for none or one not on offer.
fn length(stored: Option<String>) -> u32 {
    stored.and_then(|v| v.parse().ok()).filter(|n| LENGTHS.contains(n)).unwrap_or(DEFAULT)
}

pub fn init(state: &AppState, cx: &mut App) {
    let db = &state.db;
    cx.set_global(Skips {
        back: length(db.get_setting(BACK_KEY)),
        forward: length(db.get_setting(FORWARD_KEY)),
    });
}

pub fn skips(cx: &App) -> Skips {
    *cx.global::<Skips>()
}

fn set_length(back: bool, secs: u32, cx: &mut App) {
    let mut s = skips(cx);
    if back {
        s.back = secs;
    } else {
        s.forward = secs;
    }
    nav::state(cx).db.set_setting(if back { BACK_KEY } else { FORWARD_KEY }, &secs.to_string());
    cx.set_global(s);
    // The bar, theater and the mini player each draw the skips, cached or not.
    cx.refresh_windows();
}

/// The playing track is a podcast episode.
pub fn playing(pb: &Playback) -> bool {
    pb.now.as_ref().is_some_and(|s| s.is_episode)
}

/// The speed chip takes shuffle's place: an episode plays, here. While the bar is another
/// device's remote the speed would change this computer's player, not the one heard, so shuffle
/// stays (the web's chip changed the wrong one); the skips still seek there.
pub fn speed_here(pb: &Playback, cx: &App) -> bool {
    playing(pb) && !super::devices::model(cx).read(cx).remote()
}

/// Move `by` seconds of the episode, within it: past the end is the end, which moves on as
/// finishing the episode would. Shown at once, so presses in a row add up.
pub fn skip(pb: &Entity<Playback>, by: f64, cx: &mut App) {
    let p = pb.read(cx);
    let end = if p.duration > 0. { p.duration } else { f64::INFINITY };
    let to = (p.song_secs() + by).clamp(0., end);
    pb.update(cx, |p, cx| {
        p.position = to;
        p.position_at = std::time::Instant::now();
        cx.notify();
    });
    engine(&nav::state(cx), move |st| {
        Box::pin(async move {
            let _ = st.user_seek(to).await;
        })
    });
}

/// The skip back or forward as set now: how far in seconds (signed), its mark and what it says.
pub fn skip_now(back: bool, cx: &App) -> (f64, &'static str, String) {
    let secs = skips(cx).of(back);
    let by = if back { -(secs as f64) } else { secs as f64 };
    (by, skip_icon(back, secs), skip_label(back, secs))
}

fn skip_icon(back: bool, secs: u32) -> &'static str {
    match (back, secs) {
        (true, 5) => "GoBackward5SecIcon",
        (true, 10) => "GoBackward10SecIcon",
        (true, 30) => "GoBackward30SecIcon",
        (true, 60) => "GoBackward60SecIcon",
        (true, _) => "GoBackward15SecIcon",
        (false, 5) => "GoForward5SecIcon",
        (false, 10) => "GoForward10SecIcon",
        (false, 30) => "GoForward30SecIcon",
        (false, 60) => "GoForward60SecIcon",
        (false, _) => "GoForward15SecIcon",
    }
}

fn skip_label(back: bool, secs: u32) -> String {
    let key = if back { "player.skip_back" } else { "player.skip_forward" };
    tf(key, &[("seconds", &secs.to_string())])
}

/// What a right-click on a skip offers: its lengths, the one in use ticked.
pub fn length_menu(menu: PopupMenu, back: bool, cx: &App) -> PopupMenu {
    let now = skips(cx).of(back);
    LENGTHS.iter().fold(menu, |m, &n| {
        m.item(
            PopupMenuItem::new(skip_label(back, n))
                .checked(n == now)
                .on_click(move |_, _, cx| set_length(back, n, cx)),
        )
    })
}

/// `1x`, `1.25x`: the web's `+s.toFixed(2)`.
// shortcut: a point for the decimal mark in every language, as the lyrics footer; upgrade when a
// number formatter lands in i18n.rs.
fn speed_text(s: f64) -> String {
    format!("{}x", (s * 100.).round() / 100.)
}

/// The speed chip in shuffle's place (`SpeedPicker.svelte`): the speed, in the primary colour off
/// 1x (`rest` at 1x), the new one fading in as it changes. A listening room plays at the room's speed, so there
/// the chip is greyed and says why instead of failing on a click.
pub fn speed_chip(
    id: &'static str,
    height: f32,
    text_px: f32,
    rest: Hsla,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let speed = cx.global::<nav::Ui>().playback.read(cx).speed;
    let shown = motion::arrive(
        motion::key(id, "speed"),
        speed.to_bits(),
        motion::fast(cx),
        &Easing::Linear,
        window,
        cx,
    );
    let primary = cx.theme().primary;
    let face = button(id)
        .custom(ghost(if speed != 1. { primary } else { rest }, cx))
        .h(px(height))
        .min_w(px(height))
        .px_1()
        .on_click(|_, _, cx| cx.stop_propagation())
        .child(
            div()
                .text_size(px(text_px))
                .font_weight(FontWeight::SEMIBOLD)
                .opacity(shown)
                .child(speed_text(speed)),
        );
    if together::model(cx).read(cx).in_room() {
        let why = t("dialogs.tempo_pitch.tempo_room_locked");
        return div()
            .id(ElementId::Name(format!("{id}-locked").into()))
            .flex_none()
            .child(face.disabled(true))
            .tooltip(move |window, cx| {
                gpui_component::tooltip::Tooltip::new(why.clone()).build(window, cx)
            })
            .into_any_element();
    }
    Popover::new(ElementId::Name(format!("{id}-panel").into()))
        .anchor(Anchor::BottomCenter)
        .offset(px(10.))
        .trigger(face.tooltip(t("player.speed")))
        .w(px(PANEL_W))
        .p_0()
        .rounded(theme::radius_xl())
        .content(|_, _, cx| panel(cx.entity(), cx))
        .into_any_element()
}

/// The chip's panel: the speeds, each with how long the rest of the episode takes at it, then how
/// far the skips go. Built on every draw, so it follows the speed and the skips while open.
fn panel(pop: Entity<PopoverState>, cx: &mut App) -> AnyElement {
    let ui = cx.global::<nav::Ui>();
    let playback = ui.playback.clone();
    let pb = playback.read(cx);
    let (speed, semitones, reverb) = (pb.speed, pb.semitones, pb.reverb);
    let rest =
        if pb.duration > 0. && !pb.live { (pb.duration - pb.song_secs()).max(0.) } else { 0. };
    let theme = cx.theme();
    let (muted, border) = (theme.muted_foreground, theme.border);
    let heading = |key: &str| {
        div()
            .px(px(10.))
            .pt_1()
            .pb_1p5()
            .text_xs()
            .font_weight(FontWeight::MEDIUM)
            .text_color(muted)
            .child(t(key))
    };
    let rows = SPEEDS.iter().map(|&s| {
        let pop = pop.clone();
        let playback = playback.clone();
        let label = if s == 1. { t("dialogs.tempo_pitch.normal") } else { speed_text(s) };
        // Under a minute says nothing, as the queue's time left.
        let left = super::queue::format_left(rest / s);
        let current = (s - speed).abs() < 1e-6;
        motion::hovered(ElementId::Name(format!("speed-{s}").into()), move |h, _, cx| {
            let theme = cx.theme();
            let (fg, muted, primary) = (theme.foreground, theme.muted_foreground, theme.primary);
            let (pop, playback) = (pop.clone(), playback.clone());
            let el =
                div()
                    .id(ElementId::Name(format!("speed-{s}").into()))
                    .w_full()
                    .h(px(32.))
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .gap_2()
                    .rounded(theme::radius_lg())
                    .bg(theme.accent.opacity(h.t))
                    .cursor_pointer()
                    .on_click(move |_, window, cx| {
                        let next = effects::Sound { speed: s, semitones, reverb };
                        effects::apply(&playback, next, cx);
                        pop.update(cx, |p, cx| p.dismiss(window, cx));
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_sm()
                            .when(current, |d| d.font_weight(FontWeight::SEMIBOLD))
                            .text_color(if current { primary } else { fg })
                            .child(label.clone()),
                    )
                    .child(div().flex_none().text_xs().text_color(muted).child(left.clone()))
                    .child(div().flex_none().size_4().when(current, |d| {
                        d.child(icon("Tick02Icon").size_4().text_color(primary))
                    }));
            h.track(el).into_any_element()
        })
        .into_any_element()
    });
    let skips = skips(cx);
    let lengths = |back: bool| {
        let now = skips.of(back);
        div()
            .px(px(6.))
            .pb_2()
            .child(div().px_1().pb_1().text_xs().text_color(muted).child(t(if back {
                "player.skip_back_short"
            } else {
                "player.skip_forward_short"
            })))
            .child(div().grid().grid_cols(LENGTHS.len() as u16).gap_1().children(LENGTHS.map(
                |n| {
                    let id = ElementId::Name(format!("skip-length-{back}-{n}").into());
                    motion::hovered(id.clone(), move |h, _, cx| {
                        let theme = cx.theme();
                        let (fg, primary) = (theme.foreground, theme.primary);
                        let on = n == now;
                        let el = div()
                            .id(id.clone())
                            .h(px(28.))
                            .min_w_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(theme::radius_4xl())
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .bg(if on { primary.opacity(0.15) } else { theme.accent.opacity(h.t) })
                            .text_color(if on { primary } else { fg })
                            .cursor_pointer()
                            .on_click(move |_, _, cx| set_length(back, n, cx))
                            .child(
                                div().min_w_0().truncate().child(tf(
                                    "player.seconds_short",
                                    &[("seconds", &n.to_string())],
                                )),
                            );
                        h.track(el).into_any_element()
                    })
                    .into_any_element()
                },
            )))
    };
    div()
        .flex()
        .flex_col()
        .child(div().p(px(6.)).child(heading("player.speed")).children(rows))
        .child(
            div()
                .border_t_1()
                .border_color(border)
                .pt(px(6.))
                .child(div().px(px(6.)).child(heading("player.skip_lengths")))
                .child(lengths(true))
                .child(lengths(false)),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_stored_length_off_the_list_is_the_web_s_fifteen() {
        use super::length;
        assert_eq!(length(Some("30".into())), 30);
        assert_eq!(length(Some("7".into())), 15);
        assert_eq!(length(Some("ten".into())), 15);
        assert_eq!(length(None), 15);
    }

    #[test]
    fn every_length_has_its_own_mark() {
        for n in super::LENGTHS {
            assert!(super::skip_icon(true, n).contains(&format!("{n}Sec")));
            assert!(super::skip_icon(false, n).contains(&format!("{n}Sec")));
        }
    }

    #[test]
    fn speeds_read_as_the_web_writes_them() {
        use super::speed_text;
        assert_eq!(speed_text(1.), "1x");
        assert_eq!(speed_text(0.75), "0.75x");
        assert_eq!(speed_text(1.5), "1.5x");
        assert_eq!(speed_text(1.1000000001), "1.1x");
    }
}
