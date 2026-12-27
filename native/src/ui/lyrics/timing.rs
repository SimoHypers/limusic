//! How much later lyrics show: a step at a time, or typed. The footer's row has it for the song
//! playing and the display panel's for every song (#974), over the same control.

use gpui::{div, prelude::*, App, Context, Entity, Focusable as _, Window};
use gpui_component::input::{Escape, Input, InputEvent, InputState};
use gpui_component::ActiveTheme as _;

use super::footer::stepper;
use crate::i18n::{t, tf};
use crate::ui::widgets::icon_button;

/// One step. A finer value can be typed.
const STEP_MS: i64 = 100;
const MAX_MS: i64 = 15_000;

/// "+0.25 s", "-1.50 s", "0.00 s" (`signDisplay: 'exceptZero'`).
// shortcut: a point for the decimal mark in every language; the app's own number formatting
// (PARITY "numbers grouped by the language") brings the comma where it belongs.
pub(super) fn label(ms: i64) -> String {
    let v = ms as f64 / 1000.;
    let n = if ms > 0 { format!("+{v:.2}") } else { format!("{v:.2}") };
    tf("lyrics.timing_value", &[("value", &n)])
}

pub(super) fn clamp(ms: i64) -> i64 {
    ms.clamp(-MAX_MS, MAX_MS)
}

/// What was typed, in ms: the unit may be there or not, and the decimal mark is either one.
fn typed(text: &str) -> Option<i64> {
    let number: String = text
        .chars()
        .filter_map(|c| match c {
            '0'..='9' | '-' | '.' => Some(c),
            '\u{2212}' => Some('-'),
            ',' => Some('.'),
            _ => None,
        })
        .collect();
    // A unit written with a point of its own ("sek.") leaves it at the end.
    let secs = number.trim_end_matches('.').parse::<f64>().ok()?;
    // Held to the range first: a number long enough would not fit once multiplied.
    let max = MAX_MS as f64 / 1000.;
    Some((secs.clamp(-max, max) * 100.).round() as i64 * 10)
}

type Set = Box<dyn Fn(i64, &str, &mut Window, &mut App)>;

pub struct Timing {
    id: &'static str,
    ms: i64,
    /// The song it is for, given back with every change: one may have started since. Empty for all.
    song: String,
    enabled: bool,
    field: Entity<InputState>,
    set: Set,
}

impl Timing {
    /// `set` takes the new value and the song it was meant for.
    pub(super) fn new(
        id: &'static str,
        set: impl Fn(i64, &str, &mut Window, &mut App) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let field = cx.new(|cx| InputState::new(window, cx).default_value(label(0)));
        cx.subscribe_in(&field, window, |this, field, ev: &InputEvent, window, cx| match ev {
            InputEvent::Focus => field.update(cx, |f, cx| f.select_all(window, cx)),
            // Heard as it is typed, so nothing is lost to a click that shuts the panel.
            InputEvent::Change => {
                if let Some(ms) = typed(&field.read(cx).value()) {
                    this.put(ms, window, cx);
                }
            }
            // Ready for another try: the lyrics are playing, and the first guess is rarely right.
            InputEvent::PressEnter { .. } => {
                this.write(window, cx);
                field.update(cx, |f, cx| f.select_all(window, cx));
            }
            InputEvent::Blur => this.write(window, cx),
        })
        .detach();
        Timing { id, ms: 0, song: String::new(), enabled: true, field, set: Box::new(set) }
    }

    /// Show what holds now. From the owner's `render`.
    pub(super) fn show(
        &mut self,
        ms: i64,
        song: &str,
        enabled: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.enabled = enabled;
        if self.song != song {
            self.song = song.to_owned();
        }
        self.ms = ms;
        if !self.field.focus_handle(cx).is_focused(window) {
            self.write(window, cx);
        }
    }

    fn write(&self, window: &mut Window, cx: &mut Context<Self>) {
        let text = label(self.ms);
        if self.field.read(cx).value() != text.as_str() {
            self.field.update(cx, |f, cx| f.set_value(text, window, cx));
        }
    }

    fn put(&mut self, ms: i64, window: &mut Window, cx: &mut Context<Self>) {
        if ms != self.ms && self.enabled {
            self.ms = ms;
            (self.set)(ms, &self.song, window, cx);
            cx.notify();
        }
    }
}

impl Render for Timing {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let step = cx.entity().downgrade();
        let (ms, enabled) = (self.ms, self.enabled);
        let id = self.id;
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            // Escape puts back what is set, then shuts what the row is in.
            .capture_action(cx.listener(|this, _: &Escape, window, cx| this.write(window, cx)))
            // Held in place when there is nothing to reset, so the row does not jump.
            .child(div().size_7().flex_none().when(ms != 0, |d| {
                d.child(
                    icon_button(
                        crate::ui::motion::key(id, "reset"),
                        "ArrowTurnBackwardIcon",
                        14.,
                        t("lyrics.timing_reset"),
                        muted,
                        cx,
                        cx.listener(|this, _, window, cx| {
                            this.put(0, window, cx);
                            this.write(window, cx);
                        }),
                    )
                    .size_7(),
                )
            }))
            .child(stepper(
                id,
                Input::new(&self.field)
                    .appearance(false)
                    .disabled(!enabled)
                    .h_7()
                    .px_0()
                    .py_0()
                    .text_xs()
                    .text_center(),
                ms != 0,
                (t("lyrics.timing_earlier"), enabled && ms > -MAX_MS),
                (t("lyrics.timing_later"), enabled && ms < MAX_MS),
                move |dir, window, cx| {
                    let _ = step.update(cx, |this, cx| {
                        this.put(clamp(this.ms + dir as i64 * STEP_MS), window, cx);
                        this.write(window, cx);
                    });
                },
                cx,
            ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_typed_time_reads_back() {
        for ms in [0, 250, -1500, 15_000, -40] {
            assert_eq!(typed(&label(ms)), Some(ms));
        }
        assert_eq!(typed("0,35"), Some(350), "the other decimal mark");
        assert_eq!(typed(" \u{2212}0.05s"), Some(-50));
        assert_eq!(typed("1.5 sek."), Some(1500));
        assert_eq!(typed("99"), Some(MAX_MS));
        assert_eq!(typed("-100000000000000000000"), Some(-MAX_MS));
        for half in ["", "-", "+", ".", "s", "1-2"] {
            assert_eq!(typed(half), None, "{half}: nothing to set yet");
        }
        assert!(label(250).contains("+0.25") && label(-1500).contains("-1.50"));
        assert!(!label(0).contains('+'));
    }
}
