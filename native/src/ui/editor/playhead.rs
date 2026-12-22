//! The word track's playhead: a small view the shell draws above the page (D23), so the line that
//! runs across the track every frame of a playing song redraws this view and not the editor.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{canvas, point, prelude::*, px, size, Bounds, Context, Entity, Pixels, Window};
use gpui_component::ActiveTheme as _;

use crate::model::Playback;

/// Where the track is on screen and the song time it spans, written by the editor as it paints
/// the track. `None` while no track is drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::ui) struct Spot {
    pub bounds: Bounds<Pixels>,
    /// Song milliseconds at the track's left and right edges.
    pub start: f64,
    pub end: f64,
}

impl Spot {
    /// Song milliseconds at window x `x`.
    pub fn ms_at(&self, x: Pixels) -> f64 {
        let w = f32::from(self.bounds.size.width).max(1.);
        let f = (f32::from(x - self.bounds.left()) / w).clamp(0., 1.) as f64;
        self.start + f * (self.end - self.start)
    }

    /// Pixels per song millisecond.
    pub fn px_per_ms(&self) -> f32 {
        f32::from(self.bounds.size.width) / (self.end - self.start).max(1.) as f32
    }
}

pub(in crate::ui) struct Playhead {
    playback: Entity<Playback>,
    spot: Rc<Cell<Option<Spot>>>,
}

impl Playhead {
    pub(in crate::ui) fn new(
        playback: Entity<Playback>,
        spot: Rc<Cell<Option<Spot>>>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&playback, |_, _, cx| cx.notify()).detach();
        crate::model::on_tick(&playback, cx, |_, cx| cx.notify()).detach();
        Playhead { playback, spot }
    }
}

impl Render for Playhead {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.playback.read(cx).playing && self.spot.get().is_some() {
            window.request_animation_frame();
        }
        let (spot, pb) = (self.spot.clone(), self.playback.clone());
        let color = cx.theme().foreground;
        canvas(
            |_, _, _| {},
            move |_, _, window, cx| {
                let Some(s) = spot.get() else { return };
                let ms = pb.read(cx).song_secs() * 1000.;
                if ms < s.start || ms > s.end {
                    return;
                }
                let x = s.bounds.left() + px(((ms - s.start) as f32) * s.px_per_ms());
                let at = Bounds::new(
                    point(x - px(1.), s.bounds.top()),
                    size(px(2.), s.bounds.size.height),
                );
                window.paint_quad(gpui::fill(at, color.opacity(0.9)));
            },
        )
        .size_0()
    }
}
