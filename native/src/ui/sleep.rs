//! The sleep timer's button in the player bar: pause after a while, or when the playing track
//! ends. The engine owns the countdown (`AppState::set_sleep_timer`), so it runs on with the
//! window closed to the tray; this shows its `sleep-timer` and sets it.

use std::time::Duration;

use gpui::{div, prelude::*, px, Anchor, App, Entity, Global, Hsla, Task};
use gpui_component::button::ButtonVariants as _;
use gpui_component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_component::ActiveTheme as _;
use serde_json::Value;

use super::widgets::{button, ghost, icon};
use super::{nav, together};
use crate::i18n::{t, tf};

/// What the menu offers, in minutes.
const MINUTES: [u32; 5] = [5, 15, 30, 45, 60];
/// How often the minutes left are read again while a countdown runs. They only show in minutes.
const TICK: Duration = Duration::from_secs(20);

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

    /// The button's tooltip and the menu's heading.
    fn label(self, now: i64) -> String {
        match self {
            Timer::Off => t("player.sleep_timer"),
            Timer::EndOfTrack => t("player.sleep_timer_end_of_track"),
            Timer::At(at) => {
                let left = minutes_left(at, now).to_string();
                tf("player.sleep_timer_left", &[("minutes", &left)])
            }
        }
    }
}

/// Whole minutes until `at`, rounded up: the last one reads 1, never 0.
fn minutes_left(at: i64, now: i64) -> i64 {
    ((at - now + 59_999) / 60_000).max(1)
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

pub struct Sleep {
    timer: Timer,
    /// Keeps the minutes in the tooltip current while a countdown runs.
    _tick: Option<Task<()>>,
}

impl Sleep {
    fn set(&mut self, timer: Timer, cx: &mut gpui::Context<Self>) {
        self.timer = timer;
        self._tick = matches!(timer, Timer::At(_)).then(|| {
            cx.spawn(async move |this, cx| loop {
                cx.background_executor().timer(TICK).await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    return;
                }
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
        let mut s = Sleep { timer: Timer::Off, _tick: None };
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
        let timer = Timer::from_json(v);
        model(cx).update(cx, |s, cx| s.set(timer, cx));
    }
}

/// A timer is set: the button stays in a bar too narrow for it, so it can be turned off.
pub fn running(cx: &App) -> bool {
    model(cx).read(cx).timer != Timer::Off
}

fn set(minutes: Option<u32>, end_of_track: bool, cx: &mut App) {
    nav::run(cx, move |st| Box::pin(async move { st.set_sleep_timer(minutes, end_of_track).await }))
}

fn menu(mut m: PopupMenu, timer: Timer, guest: bool) -> PopupMenu {
    m = m.label(timer.label(now_ms()));
    for n in MINUTES {
        let label = tf("player.sleep_timer_minutes", &[("minutes", &n.to_string())]);
        m = m.item(PopupMenuItem::new(label).on_click(move |_, _, cx| set(Some(n), false, cx)));
    }
    // A Listen Together guest's tracks end and start with the host's.
    if !guest {
        m = m.item(
            PopupMenuItem::new(t("player.sleep_timer_end_of_track"))
                .checked(timer == Timer::EndOfTrack)
                .on_click(|_, _, cx| set(None, true, cx)),
        );
    }
    if timer != Timer::Off {
        m = m.separator().item(
            PopupMenuItem::new(t("player.sleep_timer_off"))
                .on_click(|_, _, cx| set(None, false, cx)),
        );
    }
    m
}

/// The moon in the player bar, in the primary colour while a timer is set.
pub fn bar_button(cx: &App) -> impl IntoElement {
    let timer = model(cx).read(cx).timer;
    let theme = cx.theme();
    let ink: Hsla = if timer == Timer::Off { theme.muted_foreground } else { theme.primary };
    button("sleep-timer")
        .custom(ghost(ink, cx))
        .size(px(32.))
        .p_0()
        .tooltip(timer.label(now_ms()))
        .on_click(|_, _, cx| cx.stop_propagation())
        .child(div().flex_none().child(icon("Moon02Icon").size(px(18.)).text_color(ink)))
        .dropdown_menu_with_anchor(Anchor::BottomRight, move |m, _, cx| {
            menu(m, timer, together::model(cx).read(cx).is_guest())
        })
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
    fn minutes_left_round_up_and_never_read_zero() {
        assert_eq!(minutes_left(5 * 60_000, 0), 5);
        assert_eq!(minutes_left(5 * 60_000, 1), 5);
        assert_eq!(minutes_left(5 * 60_000, 60_000), 4);
        assert_eq!(minutes_left(1_000, 0), 1);
        assert_eq!(minutes_left(0, 1_000), 1);
    }
}
