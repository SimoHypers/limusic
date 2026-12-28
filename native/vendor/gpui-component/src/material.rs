//! LIMUSIC: Material 3 Expressive shapes and spring motion (the app's D130), for controls drawn
//! while [`crate::Theme::material`] is set.

use std::time::Duration;

use gpui::{App, ElementId, Entity, InteractiveElement, MouseButton, Window};
use gpui_base::{Easing, Spring};

/// AndroidX M3 Expressive fast spatial spring (damping 0.6, stiffness 800).
pub const FAST_SPATIAL: Spring = Spring::new(Duration::from_millis(222)).with_damping(0.6);

/// AndroidX M3 Expressive default spatial spring (damping 0.8, stiffness 380).
pub const DEFAULT_SPATIAL: Spring = Spring::new(Duration::from_millis(322)).with_damping(0.8);

/// AndroidX M3 Expressive fast effects spring (damping 1.0, stiffness 3800, no overshoot).
pub const FAST_EFFECTS: Spring = Spring::new(Duration::from_millis(102)).with_damping(1.0);

/// Material's `cubic-bezier(0.2, 0, 0, 1)`.
pub fn curve() -> Easing {
    Easing::cubic_bezier(0.2, 0., 0., 1.).expect("a valid curve")
}

/// 0..1 spatial morph on the M3E fast spatial spring (slight bounce).
pub fn spring_fast(id: impl Into<ElementId>, on: bool, window: &mut Window, cx: &mut App) -> f32 {
    gpui_base::spring(id.into(), if on { 1f32 } else { 0. }, FAST_SPATIAL, window, cx)
}

/// 0..1 spatial morph on the M3E default spatial spring.
pub fn spring_default(
    id: impl Into<ElementId>,
    on: bool,
    window: &mut Window,
    cx: &mut App,
) -> f32 {
    gpui_base::spring(id.into(), if on { 1f32 } else { 0. }, DEFAULT_SPATIAL, window, cx)
}

/// 0..1 color/opacity effect on the M3E fast effects spring (critically damped, clamped 0..1).
pub fn spring_effects(
    id: impl Into<ElementId>,
    on: bool,
    window: &mut Window,
    cx: &mut App,
) -> f32 {
    gpui_base::spring(id.into(), if on { 1f32 } else { 0. }, FAST_EFFECTS, window, cx)
        .clamp(0., 1.)
}

/// 0..1 following `on` on an M3E spatial spring chosen from the caller's nominal timing.
pub fn ease(id: impl Into<ElementId>, on: bool, ms: u64, window: &mut Window, cx: &mut App) -> f32 {
    let policy = if ms <= 220 { FAST_SPATIAL } else { DEFAULT_SPATIAL };
    gpui_base::spring(id.into(), if on { 1f32 } else { 0. }, policy, window, cx)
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
