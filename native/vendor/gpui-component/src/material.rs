//! LIMUSIC: Material You's shapes (the app's D130), for the controls that draw them while
//! [`crate::Theme::material`] is set: corners that squeeze under a press, and what follows a
//! press or a state on Material's curve.

use std::time::Duration;

use gpui::{App, ElementId, Entity, InteractiveElement, MouseButton, Window};
use gpui_base::{Easing, ReducedMotion, Transition};

/// Material's `cubic-bezier(0.2, 0, 0, 1)`.
pub fn curve() -> Easing {
    Easing::cubic_bezier(0.2, 0., 0., 1.).expect("a valid curve")
}

/// 0..1 following `on` over `ms` on [`curve`]. Shapes, not travel: reduced motion keeps it.
pub fn ease(id: impl Into<ElementId>, on: bool, ms: u64, window: &mut Window, cx: &mut App) -> f32 {
    let policy = Transition::new(Duration::from_millis(ms))
        .easing(curve())
        .reduced_motion(ReducedMotion::Continue);
    gpui_base::transition(id.into(), if on { 1f32 } else { 0. }, policy, window, cx)
}

/// A left press on an element, held until it is let go, wherever that is.
pub struct Press {
    pub on: bool,
    state: Entity<bool>,
}

impl Press {
    pub fn new(id: impl Into<ElementId>, window: &mut Window, cx: &mut App) -> Self {
        let state = window.use_keyed_state(id.into(), cx, |_, _| false);
        Press { on: *state.read(cx), state }
    }

    /// Feeds the element's presses into this, in the capture phase: a listener on the same
    /// element that stops the press (a button keeping its click) does not hide it.
    pub fn track<E: InteractiveElement>(&self, el: E) -> E {
        let set = |state: &Entity<bool>, on: bool, cx: &mut App| {
            state.update(cx, |s, cx| {
                if *s != on {
                    *s = on;
                    cx.notify();
                }
            })
        };
        let (down, up, out) = (self.state.clone(), self.state.clone(), self.state.clone());
        el.capture_any_mouse_down(move |ev, _, cx| {
            if ev.button == MouseButton::Left {
                set(&down, true, cx)
            }
        })
        .capture_any_mouse_up(move |_, _, cx| set(&up, false, cx))
        .on_mouse_up_out(MouseButton::Left, move |_, _, cx| set(&out, false, cx))
    }
}
