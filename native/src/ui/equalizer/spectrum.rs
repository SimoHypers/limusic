//! What is playing, as the equalizer leaves it, moving behind the graph. Its own cached view (D95):
//! it draws thirty times a second, and nothing around it needs to.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use gpui::{
    canvas, linear_color_stop, linear_gradient, point, prelude::*, App, Bounds, Context, Entity,
    Hsla, PathBuilder, Pixels, Task, Window,
};
use gpui_component::ActiveTheme as _;
use limusic_core::rt;
use player::{spectrum_hz, SPECTRUM_BANDS};

use super::super::nav;
use super::graph::x_of;
use crate::model::Playback;

const FRAME: Duration = Duration::from_millis(33);
/// How long before it is heard a sound is measured: what mpv keeps ready for the speakers.
const AHEAD: Duration = Duration::from_millis(200);
/// The quietest level drawn and the loudest, in dB of a full-scale tone.
const FLOOR: f32 = -72.;
const CEILING: f32 = -8.;
/// How far a band falls in a frame, of the graph's height: it rises at once and sinks slowly, as
/// a level meter does.
const FALL: f32 = 0.04;

type Bands = [f32; SPECTRUM_BANDS];

/// Graphs on screen. Measuring costs the player about 2% of a core, so it is on only for them.
static SHOWN: AtomicUsize = AtomicUsize::new(0);

/// Bring the player's meter to whether anything shows it. In turn and reading the count there, so
/// that one dialog closing as the next opens cannot leave it off.
fn meter(cx: &App) {
    static TURN: Mutex<()> = Mutex::new(());
    let st = nav::state(cx);
    rt::spawn_blocking(move || {
        let _turn = TURN.lock().unwrap();
        st.player.set_spectrum(SHOWN.load(Ordering::Relaxed) > 0);
    });
}

pub struct Spectrum {
    playback: Entity<Playback>,
    /// Measured, and not heard yet.
    coming: VecDeque<(Instant, Bands)>,
    /// Heard now, 0 to 1.
    heard: Bands,
    shown: Bands,
    /// Drawn since the last step: a window nobody sees measures nothing.
    drawn: bool,
    _clock: Task<()>,
}

impl Spectrum {
    pub fn new(cx: &mut Context<Self>) -> Self {
        SHOWN.fetch_add(1, Ordering::Relaxed);
        meter(cx);
        cx.on_release(|_, cx| {
            SHOWN.fetch_sub(1, Ordering::Relaxed);
            meter(cx);
        })
        .detach();
        let st = nav::state(cx);
        let clock = cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(FRAME).await;
            let Ok(read) = this.update(cx, |s, cx| s.playback.read(cx).playing && s.drawn) else {
                return;
            };
            // Off the window's thread: it waits on the player.
            let got = match read {
                true => {
                    let st = st.clone();
                    rt::spawn_blocking(move || st.player.spectrum()).await.ok().flatten()
                }
                false => None,
            };
            if this.update(cx, |s, cx| s.step(got, cx)).is_err() {
                return;
            }
        });
        Spectrum {
            playback: cx.global::<nav::Ui>().playback.clone(),
            coming: VecDeque::new(),
            heard: [0.; SPECTRUM_BANDS],
            shown: [0.; SPECTRUM_BANDS],
            drawn: true,
            _clock: clock,
        }
    }

    fn step(&mut self, got: Option<Bands>, cx: &mut Context<Self>) {
        let now = Instant::now();
        if !self.playback.read(cx).playing {
            self.coming.clear();
            self.heard = [0.; SPECTRUM_BANDS];
        } else if let Some(levels) = got {
            self.coming.push_back((now, levels.map(height)));
        }
        while self.coming.front().is_some_and(|(at, _)| now.duration_since(*at) >= AHEAD) {
            self.heard = self.coming.pop_front().map_or(self.heard, |(_, levels)| levels);
        }
        let next = settle(&self.shown, &self.heard);
        if next != self.shown {
            self.shown = next;
            self.drawn = false;
        }
        // Asked for again while nobody drew it, or it would stay as it was once the window is back.
        if !self.drawn {
            cx.notify();
        }
    }
}

/// A level's height on the graph, 0 to 1.
fn height(db: f32) -> f32 {
    ((db - FLOOR) / (CEILING - FLOOR)).clamp(0., 1.)
}

/// One frame from `shown` towards `heard`.
fn settle(shown: &Bands, heard: &Bands) -> Bands {
    std::array::from_fn(|i| {
        let (from, to) = (shown[i], heard[i]);
        if to > from {
            from + (to - from) * 0.6
        } else {
            to.max(from - FALL)
        }
    })
}

impl Render for Spectrum {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.drawn = true;
        let (shown, ink) = (self.shown, cx.theme().foreground);
        canvas(|_, _, _| {}, move |b, _, window, _| paint(&shown, ink, b, window)).size_full()
    }
}

/// A hill over the bands, smooth between them and level past the first and last.
fn paint(shown: &Bands, ink: Hsla, b: Bounds<Pixels>, window: &mut Window) {
    if shown.iter().all(|h| *h <= 0.) {
        return;
    }
    let at = |x: f32, h: f32| {
        point(b.left() + b.size.width * x, b.bottom() - b.size.height * 0.92 * h.clamp(0., 1.))
    };
    let level = |i: isize| shown[i.clamp(0, SPECTRUM_BANDS as isize - 1) as usize];
    let x = |i: isize| x_of(spectrum_hz(i as usize));
    let mut hill = PathBuilder::fill();
    hill.move_to(at(0., 0.));
    hill.line_to(at(0., level(0)));
    hill.line_to(at(x(0), level(0)));
    for i in 0..SPECTRUM_BANDS as isize - 1 {
        // Catmull and Rom's curve through the bands, as the cubic it is.
        let (x0, x1) = (x(i), x(i + 1));
        let third = (x1 - x0) / 3.;
        hill.cubic_bezier_to(
            at(x1, level(i + 1)),
            at(x0 + third, level(i) + (level(i + 1) - level(i - 1)) / 6.),
            at(x1 - third, level(i + 1) - (level(i + 2) - level(i)) / 6.),
        );
    }
    hill.line_to(at(1., level(SPECTRUM_BANDS as isize)));
    hill.line_to(at(1., 0.));
    hill.close();
    if let Ok(hill) = hill.build() {
        let fade = linear_gradient(
            180.,
            linear_color_stop(ink.opacity(0.2), 0.),
            linear_color_stop(ink.opacity(0.04), 1.),
        );
        window.paint_path(hill, fade);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_jumps_up_and_sinks_to_rest() {
        assert_eq!((height(-200.), height(FLOOR), height(CEILING), height(0.)), (0., 0., 1., 1.));
        let (quiet, loud) = ([0.; SPECTRUM_BANDS], [1.; SPECTRUM_BANDS]);
        let mut now = settle(&quiet, &loud);
        assert!(now[0] >= 0.6);
        // It comes to rest exactly, so that the clock stops asking for frames.
        for _ in 0..40 {
            now = settle(&now, &quiet);
        }
        assert_eq!(now, quiet);
    }
}
