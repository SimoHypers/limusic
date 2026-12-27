//! The sleep timer: the music fades out and pauses after a while, or stops when the playing song
//! ends. The engine owns the countdown (`AppState::set_sleep_timer`), so it runs on with the
//! window closed to the tray; this shows its `sleep-timer` and sets it. The player's ⋮ menus open
//! the panel; the bar and theater carry a pill counting down only while a timer runs, and the pill
//! opens the same panel over itself (D145).

use std::time::{Duration, Instant};

use gpui::{
    canvas, div, linear_color_stop, linear_gradient, prelude::*, px, Anchor, AnyElement, App,
    Context, Corners, Entity, FontWeight, Global, Hsla, Subscription, Task, Window,
};
use gpui_base::Easing;
use gpui_component::button::ButtonVariants as _;
use gpui_component::popover::Popover;
use gpui_component::slider::{SliderEvent, SliderState};
use gpui_component::{ActiveTheme as _, WindowExt as _};
use serde_json::Value;

use super::widgets::{self, button, clock, cover, ghost, icon, range_in};
use super::{bar, cards, episode, motion, nav, room, together};
use crate::i18n::{t, tf};
use crate::theme;

/// The panel's width, the inset of what is in it, and its lit head's height.
const PANEL_W: f32 = 324.;
const INSET: f32 = 6.;
const HEAD_H: f32 = 168.;
/// The one-click lengths, in minutes, and what a running timer is put off by.
const PRESETS: [u32; 4] = [15, 30, 45, 60];
const MORE: u32 = 10;
/// The slider's end, and the minutes it lands on.
const MAX: f32 = 120.;
const SNAP: f32 = 5.;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Timer {
    Off,
    /// Unix time in milliseconds.
    At(i64),
    EndOfTrack,
}

impl Timer {
    /// The engine's words for it (`AppState::sleep_timer_json`).
    fn from_json(v: &Value) -> Self {
        match (v["endsAt"].as_i64(), v["endOfTrack"].as_bool()) {
            (Some(at), _) => Timer::At(at),
            (_, Some(true)) => Timer::EndOfTrack,
            _ => Timer::Off,
        }
    }

    /// Milliseconds until the music stops, 0 with no timer.
    fn left(self, cx: &App) -> i64 {
        match self {
            Timer::Off => 0,
            Timer::At(at) => (at - now_ms()).max(0),
            Timer::EndOfTrack => song_left(cx),
        }
    }
}

/// Milliseconds until the playing song ends, at its tempo.
fn song_left(cx: &App) -> i64 {
    let pb = cx.global::<nav::Ui>().playback.read(cx);
    ((pb.duration - bar::coasted(pb)).max(0.) / pb.speed.max(0.01) * 1000.) as i64
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// What the pill says with `left` milliseconds to go: whole minutes, rounded up, then the last
/// minute's seconds.
fn short(left: i64) -> String {
    if left > 60_000 {
        tf("player.left_minutes", &[("count", &(left as u64).div_ceil(60_000).to_string())])
    } else {
        clock((left as u64).div_ceil(1000) as f64)
    }
}

/// How long [`short`] holds, and at most what the pill's fill takes to move a pixel or so.
fn holds(left: i64) -> Duration {
    let minute = (left - 1).rem_euclid(60_000) + 1;
    Duration::from_millis(if left > 60_000 { minute.min(20_000) as u64 } else { 1000 })
}

/// The minutes a slider at `v` stands for, 0 being off.
fn snapped(v: f32) -> u32 {
    ((v / SNAP).round() * SNAP) as u32
}

pub struct Sleep {
    timer: Timer,
    /// The milliseconds it was set for: the pill's fill drains by them.
    total: i64,
    /// The pill whose panel is open. It stays while it is, so a timer turned off in it can be set
    /// again.
    open: Option<&'static str>,
    /// Redraws the pill as what it says changes.
    _tick: Option<Task<()>>,
}

impl Sleep {
    fn set(&mut self, timer: Timer, cx: &mut Context<Self>) {
        self.timer = timer;
        self.total = timer.left(cx);
        self._tick = (timer != Timer::Off).then(|| {
            cx.spawn(async move |this, cx| loop {
                let Ok(wait) = this.update(cx, |s, cx| {
                    cx.notify();
                    match s.timer {
                        // A seek or a pause moves the song's end.
                        Timer::EndOfTrack => Duration::from_secs(1),
                        timer => holds(timer.left(cx)),
                    }
                }) else {
                    return;
                };
                cx.background_executor().timer(wait).await;
            })
        });
        cx.notify();
    }
}

struct SleepModel(Entity<Sleep>);
impl Global for SleepModel {}

/// Read where the engine is. After the `Ui` global.
pub fn init(cx: &mut App) {
    let timer = Timer::from_json(&nav::state(cx).sleep_timer_json());
    let sleep = cx.new(|cx| {
        let mut s = Sleep { timer: Timer::Off, total: 0, open: None, _tick: None };
        s.set(timer, cx);
        s
    });
    cx.set_global(SleepModel(sleep));
}

pub fn model(cx: &App) -> Entity<Sleep> {
    cx.global::<SleepModel>().0.clone()
}

pub fn on_event(name: &str, v: &Value, cx: &mut App) {
    if name == "sleep-timer" {
        show(Timer::from_json(v), cx);
    }
}

pub fn running(cx: &App) -> bool {
    model(cx).read(cx).timer != Timer::Off
}

/// Draw `timer`. The engine's own word for one just set here changes nothing.
fn show(timer: Timer, cx: &mut App) {
    model(cx).update(cx, |s, cx| {
        if s.timer != timer {
            s.set(timer, cx);
        }
    });
}

/// Shown at once; the engine's `sleep-timer` confirms it.
fn set(timer: Timer, cx: &mut App) {
    show(timer, cx);
    let (at, end) = match timer {
        Timer::Off => (None, false),
        Timer::At(at) => (Some(at as u64), false),
        Timer::EndOfTrack => (None, true),
    };
    nav::run(cx, move |st| Box::pin(async move { st.set_sleep_timer(at, end).await }))
}

/// In `n` minutes, or off at 0.
fn set_minutes(n: u32, cx: &mut App) {
    set(if n == 0 { Timer::Off } else { Timer::At(now_ms() + i64::from(n) * 60_000) }, cx);
}

/// "Music stops at 11:42 PM", `left` milliseconds from now.
fn stops_at(left: i64, cx: &App) -> String {
    let at = chrono::Local::now() + chrono::Duration::milliseconds(left);
    tf(
        "player.sleep_timer_stops_at",
        &[("time", &super::theater::time_of_day(&nav::state(cx), at))],
    )
}

fn when_it_ends(cx: &App) -> String {
    let episode = episode::playing(cx.global::<nav::Ui>().playback.read(cx));
    t(if episode { "player.sleep_timer_episode" } else { "player.sleep_timer_song" })
}

/// The panel in a dialog, from a ⋮ menu. The window shows behind it: the pill arrives there.
pub fn open(window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| Panel::new(window, cx));
    window.open_dialog(cx, move |dialog, window, cx| {
        widgets::dialog(dialog, window, cx)
            .w(px(PANEL_W))
            .p_0()
            .rounded(theme::radius_xl())
            .close_button(false)
            .overlay_dim(0.35)
            .child(view.clone())
    });
}

/// The countdown while a timer runs, its fill draining from the right, with the panel over it on a
/// click: `words` for the time left beside the moon, in `ink`, the text's colour where it is drawn.
/// None with no timer.
pub fn pill(
    id: &'static str,
    words: bool,
    ink: Hsla,
    window: &mut Window,
    cx: &mut App,
) -> Option<AnyElement> {
    let s = model(cx).read(cx);
    let (timer, total, open) = (s.timer, s.total, s.open == Some(id));
    let on = timer != Timer::Off;
    let arrived = motion::arrive(
        motion::key(id, "on"),
        on || open,
        motion::normal(cx),
        &motion::enter(cx),
        window,
        cx,
    );
    if !on && !open {
        return None;
    }
    let left = timer.left(cx);
    let share = match timer {
        Timer::Off => 0.,
        Timer::At(_) => left as f32 / total.max(1) as f32,
        Timer::EndOfTrack => {
            let pb = cx.global::<nav::Ui>().playback.read(cx);
            1. - (bar::coasted(pb) / pb.duration.max(1.)) as f32
        }
    }
    .clamp(0., 1.);
    let theme = cx.theme();
    // The ink over the accent's wash: a dark accent does not read at this size.
    let ink = if on { ink } else { ink.opacity(0.7) };
    let wash = if on { theme.primary } else { ink };
    let (full, spent) = (wash.opacity(0.4), wash.opacity(0.14));
    let label = match timer {
        Timer::Off => t("player.sleep_timer"),
        Timer::At(_) => stops_at(left, cx),
        Timer::EndOfTrack => when_it_ends(cx),
    };
    let trigger = button(id)
        .custom(ghost(ink, cx))
        // Two stops at one place: a hard edge, inside the pill's own round corners.
        .bg(linear_gradient(
            90.,
            linear_color_stop(full, share),
            linear_color_stop(spent, share + 0.001),
        ))
        .h(px(26.))
        .px(px(if words && on { 9. } else { 6. }))
        .tooltip(label)
        .on_click(|_, _, cx| cx.stop_propagation())
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(5.))
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(ink)
                .child(icon("Moon02Icon").size(px(14.)).flex_none().text_color(ink))
                .when(words && on, |d| d.child(div().whitespace_nowrap().child(short(left)))),
        );
    let panel = Popover::new(motion::key(id, "panel"))
        // The pill's right edge stays put as its words change, so the panel does too.
        .anchor(Anchor::BottomRight)
        .offset(px(20.))
        .open(open)
        .on_open_change(move |open, _, cx| {
            let open = open.then_some(id);
            model(cx).update(cx, |s, cx| {
                s.open = open;
                cx.notify();
            });
        })
        .trigger(trigger)
        .w(px(PANEL_W))
        .p_0()
        .rounded(theme::radius_xl())
        .content(|_, window, cx| window.use_keyed_state("sleep-panel", cx, Panel::new));
    Some(div().opacity(arrived).child(panel).into_any_element())
}

/// What the pill and the ⋮ menus open: the time left over the cover's light, a slider for any
/// length, the common ones a click each, and the end of the song. Everything takes at once.
pub struct Panel {
    slider: Entity<SliderState>,
    /// The slider is held: the head reads where it would land.
    held: bool,
    /// The glide under way, by when it began.
    glide: Option<Instant>,
    _tick: Task<()>,
    _subs: [Subscription; 2],
}

impl Panel {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let at = Self::rest(cx);
        // Finer than what it lands on, so the thumb runs with the pointer.
        let slider = cx.new(|_| SliderState::new().min(0.).max(MAX).step(0.1).default_value(at));
        let subs = [
            cx.observe_in(&model(cx), window, |this, _, window, cx| this.glide(window, cx)),
            cx.subscribe_in(&slider, window, |this, _, ev: &SliderEvent, window, cx| match ev {
                SliderEvent::Change(_) => {
                    this.held = true;
                    this.glide = None;
                    cx.notify();
                }
                SliderEvent::Release(v) => {
                    this.held = false;
                    set_minutes(snapped(v.start()), cx);
                    this.glide(window, cx);
                }
            }),
        ];
        let tick = cx.spawn_in(window, async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_secs(1)).await;
            if this.update_in(cx, |this, window, cx| this.glide(window, cx)).is_err() {
                return;
            }
        });
        Panel { slider, held: false, glide: None, _tick: tick, _subs: subs }
    }

    /// Where the slider rests: the minutes left, or its start with none counted.
    fn rest(cx: &App) -> f32 {
        match model(cx).read(cx).timer {
            timer @ Timer::At(_) => (timer.left(cx) as f32 / 60_000.).min(MAX),
            _ => 0.,
        }
    }

    /// Takes the slider to where it rests: along with the seconds, gliding to a new timer.
    fn glide(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        if self.held {
            return;
        }
        let (from, to) = (self.slider.read(cx).value().start(), Self::rest(cx));
        if (to - from).abs() < 0.5 || motion::still(cx) {
            self.glide = None;
            self.slider.update(cx, |s, cx| s.set_value(to, window, cx));
            return;
        }
        let (since, dur, easing) = (Instant::now(), motion::slow(cx), motion::moving(cx));
        self.glide = Some(since);
        let this = cx.weak_entity();
        motion::each_frame(window, move |_, window, cx| {
            let p = (since.elapsed().as_secs_f32() / dur.as_secs_f32()).min(1.);
            let at = motion::lerp(from, to, easing.sample(p));
            let moved = this.update(cx, |this, cx| {
                // Held, or on its way somewhere else since.
                if this.glide != Some(since) {
                    return false;
                }
                this.slider.update(cx, |s, cx| s.set_value(at, window, cx));
                cx.notify();
                true
            });
            moved.unwrap_or(false) && p < 1.
        });
    }

    /// The time left in big type and when that is, over the playing cover's light, and the slider.
    fn head(&self, timer: Timer, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let now = cx.global::<nav::Ui>().playback.read(cx).now.clone();
        let w = PANEL_W - 2. * INSET;
        let url = now.as_ref().and_then(|s| s.thumbnail.as_deref());
        let light = cards::lit_of(url, w, HEAD_H, window, cx).map(|(_, aura)| aura);
        let lit = motion::follow(
            "sleep-light",
            light.is_some(),
            motion::slow(cx),
            motion::hover_curve(),
            false,
            window,
            cx,
        );
        let left = match self.held {
            true => i64::from(snapped(self.slider.read(cx).value().start())) * 60_000,
            false => timer.left(cx),
        };
        let counting = if self.held { left > 0 } else { timer != Timer::Off };
        let shown = motion::arrive(
            "sleep-counting",
            counting,
            motion::normal(cx),
            &Easing::Linear,
            window,
            cx,
        );
        let paused_song = !self.held
            && timer == Timer::EndOfTrack
            && !cx.global::<nav::Ui>().playback.read(cx).playing;
        let line = match counting {
            false => t("player.sleep_timer_fades"),
            // Paused, the end of the song has no hour.
            true if paused_song => when_it_ends(cx),
            true => stops_at(left, cx),
        };
        let (white, primary) = (gpui::white(), cx.theme().primary);
        let words = if counting {
            // A cell a digit, so the seconds change in place.
            let time = clock((left as f64 / 1000.).ceil());
            div().flex().text_size(px(48.)).line_height(px(52.)).children(time.chars().map(|c| {
                div().w(px(if c == ':' { 15. } else { 30. })).text_center().child(c.to_string())
            }))
        } else {
            div().text_xl().line_height(px(26.)).child(t("player.sleep_timer_ask"))
        };
        let radius = theme::radius_lg();
        div()
            .relative()
            .h(px(HEAD_H))
            .rounded(radius)
            // Under the cover's light, and with no cover: the accent, as dark as the light is.
            .bg(Hsla { s: primary.s * 0.6, l: 0.2, a: 1., ..primary })
            .children(light.map(|art| {
                canvas(
                    |_, _, _| {},
                    move |b, _, window, _| {
                        room::stretch_round(window, b, b, art.clone(), Corners::all(radius))
                    },
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .opacity(lit)
            }))
            .child(
                div()
                    .relative()
                    .size_full()
                    .px_4()
                    .pt(px(14.))
                    .pb(px(12.))
                    .flex()
                    .flex_col()
                    .text_color(white)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(white.opacity(0.75))
                            .child(
                                icon("Moon02Icon")
                                    .size(px(14.))
                                    .flex_none()
                                    .text_color(white.opacity(0.75)),
                            )
                            .child(div().min_w_0().truncate().child(t("player.sleep_timer"))),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .flex()
                            .flex_col()
                            .justify_center()
                            .gap_0p5()
                            .opacity(shown)
                            .child(
                                words
                                    .min_w_0()
                                    .font_family(theme::heading())
                                    .font_weight(FontWeight::BOLD),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_sm()
                                    .text_color(white.opacity(0.75))
                                    .child(line),
                            ),
                    )
                    .child(div().flex().flex_none().child(range_in(
                        "sleep-range",
                        &self.slider,
                        false,
                        // Its thumb always shows: at the start there is no fill to say it slides.
                        self.held || !theme::extra(cx).material,
                        true,
                        Some(white),
                        cx,
                    ))),
            )
    }
}

/// One of the panel's buttons, sharing its row evenly.
fn choice(
    id: &'static str,
    label: String,
    on_click: impl Fn(&mut App) + 'static,
    cx: &App,
) -> impl IntoElement {
    button(id)
        .custom(ghost(cx.theme().foreground, cx))
        .bg(cx.theme().muted.opacity(0.6))
        .w_full()
        .min_w_0()
        .h(px(32.))
        .px_2()
        .on_click(move |_, _, cx| on_click(cx))
        .child(div().min_w_0().truncate().text_sm().font_weight(FontWeight::MEDIUM).child(label))
}

/// The end of the song as a choice: its cover, its name and the time it has left. A second click
/// takes it back.
fn song_row(timer: Timer, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
    let pb = cx.global::<nav::Ui>().playback.read(cx);
    // A broadcast has no end, and a Listen Together guest's songs end with the host's.
    let song = pb.now.clone().filter(|_| !pb.live && pb.duration > 0.)?;
    if together::model(cx).read(cx).is_guest() {
        return None;
    }
    let on = timer == Timer::EndOfTrack;
    let picked = motion::follow(
        "sleep-song-on",
        on,
        motion::fast(cx),
        motion::hover_curve(),
        false,
        window,
        cx,
    );
    let (title, left) = (when_it_ends(cx), clock(song_left(cx) as f64 / 1000.));
    Some(
        motion::hovered("sleep-song", move |h, _, cx| {
            let theme = cx.theme();
            let (muted, primary) = (theme.muted_foreground, theme.primary);
            let el = div()
                .id("sleep-song")
                .relative()
                .p_1p5()
                .flex()
                .items_center()
                .gap_2p5()
                .rounded(theme::radius_lg())
                .bg(motion::mix(theme.accent.opacity(h.t), primary.opacity(0.14), picked))
                .cursor_pointer()
                .on_click(move |_, _, cx| match on {
                    true => set_minutes(0, cx),
                    false => set(Timer::EndOfTrack, cx),
                })
                .child(cover(&song, 40., theme::radius_md(), 120, cx))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .truncate()
                                .text_sm()
                                .font_weight(FontWeight::MEDIUM)
                                .child(title.clone()),
                        )
                        .child(
                            div().truncate().text_xs().text_color(muted).child(song.title.clone()),
                        ),
                )
                .child(div().flex_none().pr_1p5().text_xs().text_color(muted).map(|d| match on {
                    true => {
                        d.opacity(picked).child(icon("Tick02Icon").size_4().text_color(primary))
                    }
                    false => d.child(left.clone()),
                }));
            h.track(el).into_any_element()
        })
        .into_any_element(),
    )
}

impl Render for Panel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let timer = model(cx).read(cx).timer;
        let on = timer != Timer::Off;
        let head = self.head(timer, window, cx);
        // Set, the lengths give way to what is left to do with it; the slider still takes any.
        let shown =
            motion::arrive("sleep-choices", on, motion::normal(cx), &Easing::Linear, window, cx);
        let choices = if on {
            let more = match timer {
                Timer::At(at) => {
                    let label = tf("player.left_minutes", &[("count", &MORE.to_string())]);
                    let to = Timer::At(at + i64::from(MORE) * 60_000);
                    Some(choice("sleep-more", format!("+{label}"), move |cx| set(to, cx), cx))
                }
                _ => None,
            };
            div().grid_cols(1 + u16::from(more.is_some())).children(more).child(choice(
                "sleep-off",
                t("player.sleep_timer_off"),
                |cx| set_minutes(0, cx),
                cx,
            ))
        } else {
            div().grid_cols(PRESETS.len() as u16).children(PRESETS.map(|n| {
                let id = ["sleep-15", "sleep-30", "sleep-45", "sleep-60"][(n / 15 - 1) as usize];
                let label = super::queue::format_left(f64::from(n) * 60.);
                choice(id, label, move |cx| set_minutes(n, cx), cx)
            }))
        };
        div()
            .p(px(INSET))
            .flex()
            .flex_col()
            .gap(px(INSET))
            .child(head)
            .child(choices.grid().gap(px(INSET)).opacity(shown))
            .children(song_row(timer, window, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_the_engines_timer() {
        assert_eq!(Timer::from_json(&json!({ "endsAt": 5_000 })), Timer::At(5_000));
        assert_eq!(Timer::from_json(&json!({ "endOfTrack": true })), Timer::EndOfTrack);
        assert_eq!(Timer::from_json(&Value::Null), Timer::Off);
    }

    #[test]
    fn the_pill_redraws_as_its_words_change() {
        // Mid-minute it waits for the minute's edge at most, then counts the last one's seconds.
        assert_eq!(holds(30 * 60_000), Duration::from_secs(20));
        assert_eq!(holds(130_000), Duration::from_secs(10));
        assert_eq!(holds(120_001), Duration::from_millis(1));
        assert_eq!(holds(65_000), Duration::from_secs(5));
        assert_eq!(holds(60_000), Duration::from_secs(1));
        assert_eq!(short(42_001), "0:43");
        assert_eq!(short(0), "0:00");
    }

    #[test]
    fn the_slider_lands_on_five_minutes_and_off_at_its_start() {
        assert_eq!(snapped(2.4), 0);
        assert_eq!(snapped(2.6), 5);
        assert_eq!(snapped(31.), 30);
        assert_eq!(snapped(MAX), 120);
    }
}
