//! Material You's seek bar (`M3SeekWave.svelte`, D130), in the player bar, theater and the mini
//! player: the played part a wave that travels while the song plays and lies flat once it pauses,
//! a gap either side of a vertical bar thumb that grows under the pointer and while held, the rest a
//! flat line. It animates, so it is its own small view, drawn cached (SCREENS rule 2): its clock
//! redraws it alone, at the web's 24 frames a second while it waves, and stops when nothing moves
//! or nothing draws it.

use std::f32::consts::{PI, TAU};
use std::time::{Duration, Instant};

use gpui::{
    canvas, div, point, prelude::*, px, App, Bounds, Context, ElementId, Entity, Hsla, MouseButton,
    PathBuilder, Pixels, Point, Task, Window,
};
use gpui_base::{Slider, SliderIndicator, SliderTrack};
use gpui_component::slider::{SliderEvent, SliderState};
use gpui_component::ActiveTheme as _;

use super::motion;
use crate::model::Playback;

/// The wave's measures (`M3SeekWave` props): the bar's and the mini player's, or theater's bigger
/// one, read from across a room.
#[derive(Clone, Copy)]
pub(super) struct Look {
    stroke: f32,
    thumb_w: f32,
    thumb_h: f32,
    amp: f32,
    wavelength: f32,
}

pub(super) const BAR: Look =
    Look { stroke: 3.5, thumb_w: 4., thumb_h: 18., amp: 2.8, wavelength: 20. };
pub(super) const THEATER: Look =
    Look { stroke: 4.5, thumb_w: 5., thumb_h: 22., amp: 3.4, wavelength: 24. };

/// Steady waving draws on the web's budget: at 60 Hz the wave travels 0.3 px a frame, and the extra
/// frames bought nothing visible. Growing, flattening and a drag draw every frame.
const GAP: Duration = Duration::from_micros(41_667);
const FRAME: Duration = Duration::from_millis(16);
/// The wave grows in and flattens out over this.
const SWELL: f32 = 0.28;
/// One wavelength of travel.
const PERIOD: f32 = 1.1;

pub(super) struct Wave {
    playback: Entity<Playback>,
    seek: Entity<SliderState>,
    look: Look,
    /// Over a picture (the mini player, a video in theater): the rest of the line is white at 35%.
    pub(super) art: bool,
    held: bool,
    hovered: bool,
    /// 0 flat, 1 a full wave.
    amp: f32,
    phase: f32,
    last: Instant,
    ticking: bool,
    clock: Option<Task<()>>,
    /// Drawn since the clock's last step: a wave nothing draws (the bar under theater, a hidden
    /// window) stops its clock, and the next draw starts it again.
    drawn: bool,
}

impl Wave {
    pub(super) fn new(
        playback: Entity<Playback>,
        seek: Entity<SliderState>,
        look: Look,
        art: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&playback, |_, _, cx| cx.notify()).detach();
        crate::model::on_tick(&playback, cx, |this, cx| {
            // The tick draws a frame for the times beside it, so the wave moves in that one. One
            // stepped and not drawn yet has a frame coming.
            if !this.ticking {
                cx.notify();
            } else if this.drawn {
                this.run(cx);
            }
        })
        .detach();
        cx.observe(&seek, |this, _, cx| {
            if this.held {
                cx.notify()
            }
        })
        .detach();
        cx.subscribe(&seek, |this, _, ev: &SliderEvent, cx| {
            this.held = matches!(ev, SliderEvent::Change(_));
            cx.notify();
        })
        .detach();
        Wave {
            playback,
            seek,
            look,
            art,
            held: false,
            hovered: false,
            amp: 0.,
            phase: 0.,
            last: Instant::now(),
            ticking: false,
            clock: None,
            drawn: false,
        }
    }

    /// Whether the line should wave: the song plays, and motion is not turned down.
    fn waves(&self, cx: &App) -> bool {
        self.playback.read(cx).playing && !motion::still(cx)
    }

    fn steer(&mut self, cx: &mut Context<Self>) {
        if self.ticking || !(self.waves(cx) || self.amp > 0.) {
            return;
        }
        self.ticking = true;
        self.last = Instant::now();
        let me = cx.weak_entity();
        cx.defer(move |cx| {
            let _ = me.update(cx, |this, cx| this.run(cx));
        });
    }

    /// Steps now, and runs the clock on from here.
    fn run(&mut self, cx: &mut Context<Self>) {
        self.clock = self.step(cx).map(|mut wait| {
            cx.spawn(async move |this, cx| loop {
                cx.background_executor().timer(wait).await;
                match this.update(cx, |this, cx| this.step(cx)) {
                    Ok(Some(next)) => wait = next,
                    _ => break,
                }
            })
        });
    }

    /// One frame of the clock: the swell and the travel. How long until the next, or none when
    /// nothing moves.
    fn step(&mut self, cx: &mut Context<Self>) -> Option<Duration> {
        if !std::mem::take(&mut self.drawn) {
            self.ticking = false;
            return None;
        }
        let now = Instant::now();
        let dt = now.duration_since(self.last).as_secs_f32().min(0.064);
        self.last = now;
        let target = if self.waves(cx) { 1. } else { 0. };
        self.amp = swell(self.amp, target, dt);
        if self.amp > 0. {
            self.phase = (self.phase + dt / PERIOD * TAU) % TAU;
        }
        cx.notify();
        self.playback.update(cx, |_, cx| cx.emit(crate::model::Beat));
        if target == 0. && self.amp == 0. {
            self.ticking = false;
            return None;
        }
        Some(if self.amp != target || self.held { FRAME } else { GAP })
    }
}

/// The swell `dt` seconds on: toward `target` at a full height per `SWELL`, and resting there.
fn swell(amp: f32, target: f32, dt: f32) -> f32 {
    if target > amp {
        (amp + dt / SWELL).min(target)
    } else {
        (amp - dt / SWELL).max(target)
    }
}

impl Render for Wave {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.drawn = true;
        self.steer(cx);
        let pb = self.playback.read(cx);
        let can_seek = pb.duration > 0. && !pb.live;
        // Held, the thumb is where it is dragged; else where the song is, run on between mpv's
        // ticks so it glides at the clock's rate.
        let p = if self.held {
            self.seek.read(cx).value().start()
        } else if pb.duration > 0. {
            (super::bar::coasted(pb) / pb.duration).clamp(0., 1.) as f32
        } else {
            0.
        };
        let theme = cx.theme();
        let fill = theme.primary;
        let rest = if self.art { gpui::white().opacity(0.35) } else { theme.secondary };
        let id = ElementId::from(("wave", cx.entity_id()));
        let hover = gpui_component::material::spring_fast(
            motion::key(id.clone(), "hover"),
            self.hovered,
            window,
            cx,
        );
        let press = gpui_component::material::spring_fast(
            motion::key(id.clone(), "press"),
            self.held,
            window,
            cx,
        );
        // M3E slider handle: thins from 4px to 2px while pressed and grows slightly on hover/press.
        let sx = (1. - 0.5 * press).max(0.4);
        let sy = (1. + 0.12 * hover.max(press) + 0.06 * press).max(0.5);
        let (look, amp, phase) = (self.look, self.amp, self.phase);
        let cuts = super::chapters::cuts(cx);
        let x0 = (look.stroke / 2.).ceil();
        div()
            .id(id)
            .size_full()
            .on_hover(cx.listener(|this, on: &bool, _, cx| {
                this.hovered = *on;
                cx.notify();
            }))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                Slider::new(&self.seek)
                    .disabled(!can_seek)
                    .size_full()
                    .flex()
                    .items_center()
                    .when(can_seek, |s| s.cursor_pointer())
                    .child(
                        SliderTrack::new(&self.seek).disabled(!can_seek).size_full().child(
                            // The value maps over the line between its round ends.
                            SliderIndicator::new(&self.seek).relative().h_full().mx(px(x0)).child(
                                canvas(
                                    |_, _, _| {},
                                    move |b, _, window, _| {
                                        paint(
                                            b,
                                            p,
                                            &cuts,
                                            amp,
                                            phase,
                                            (sx, sy),
                                            &look,
                                            fill,
                                            rest,
                                            window,
                                        )
                                    },
                                )
                                .absolute()
                                .top_0()
                                .left_0()
                                .size_full(),
                            ),
                        ),
                    ),
            )
    }
}

#[allow(clippy::too_many_arguments)]
fn paint(
    b: Bounds<Pixels>,
    p: f32,
    cuts: &[f32],
    amp: f32,
    phase: f32,
    (sx, sy): (f32, f32),
    look: &Look,
    fill: Hsla,
    rest: Hsla,
    window: &mut Window,
) {
    let (left, w, cy) = (f32::from(b.left()), f32::from(b.size.width), f32::from(b.center().y));
    let r = look.stroke / 2.;
    let thumb_x = left + p.clamp(0., 1.) * w;
    let gap = look.stroke + look.thumb_w / 2. + 2.;
    let at = |x: f32, y: f32| point(px(x), px(y));

    // A chapter's gap is 2px clear between the round ends.
    let cuts = super::widgets::roomy(cuts, w, 16.);
    let runs = |from, to| runs(from, to, cuts.iter().map(|c| left + c * w), r + 1.);

    let mut line = PathBuilder::fill();
    let ahead = runs(thumb_x + gap, left + w);
    for (a, b) in &ahead {
        capsule(&mut line, at(*a, cy), at(*b, cy), r);
    }
    if let (Ok(line), false) = (line.build(), ahead.is_empty()) {
        window.paint_path(line, rest);
    }

    let mut solid = PathBuilder::fill();
    // M3E stop indicator dot at the end of the inactive track.
    if let Some(&(_, to)) = ahead.last().filter(|(a, b)| b - a > look.stroke * 2.5) {
        capsule(&mut solid, at(to - 2. * r, cy), at(to - 2. * r, cy), r);
    }
    let x1 = thumb_x - gap;
    let played = runs(left, x1);
    if !played.is_empty() {
        // Smoothstep, so the swell eases at both ends.
        let peak = look.amp * amp * amp * (3. - 2. * amp);
        let len = x1 - left;
        let taper = (len * 0.4).min(10.);
        let y = |x: f32| {
            let edge = (x - left).min(x1 - x);
            let env = if taper > 0. && edge < taper {
                0.5 * (1. - (PI * edge / taper).cos())
            } else {
                1.
            };
            cy + env * peak * (((x - left) / look.wavelength) * TAU - phase).sin()
        };
        let mut wave = PathBuilder::stroke(px(look.stroke));
        for (a, b) in played {
            wave.move_to(at(a, y(a)));
            let mut x = a + 2.;
            while x < b {
                wave.line_to(at(x, y(x)));
                x += 2.;
            }
            wave.line_to(at(b, y(b)));
            // Round ends: the stroke's own are square.
            capsule(&mut solid, at(a, y(a)), at(a, y(a)), r);
            capsule(&mut solid, at(b, y(b)), at(b, y(b)), r);
        }
        if let Ok(wave) = wave.build() {
            window.paint_path(wave, fill);
        }
    }
    let (half_w, half_h) = (look.thumb_w * sx / 2., look.thumb_h * sy / 2.);
    capsule(
        &mut solid,
        at(thumb_x, cy - half_h + half_w),
        at(thumb_x, cy + half_h - half_w),
        half_w,
    );
    if let Ok(solid) = solid.build() {
        window.paint_path(solid, fill);
    }
}

/// What is left of the line from `from` to `to` once `half` is taken off either side of each cut.
fn runs(from: f32, to: f32, cuts: impl Iterator<Item = f32>, half: f32) -> Vec<(f32, f32)> {
    let mut out = Vec::new();
    let mut a = from;
    for cut in cuts.filter(|c| *c + half > from && *c - half < to) {
        out.push((a, cut - half));
        a = cut + half;
    }
    out.push((a, to));
    out.retain(|(a, b)| b - a > 0.5);
    out
}

/// A pill of radius `r` round the segment from `a` to `b` (a dot when they meet), as a polygon:
/// a path is drawn at sub-pixel places, where a quad snaps to whole pixels.
fn capsule(path: &mut PathBuilder, a: Point<Pixels>, b: Point<Pixels>, r: f32) {
    let (dx, dy) = (f32::from(b.x - a.x), f32::from(b.y - a.y));
    let along = if dx == 0. && dy == 0. { 0. } else { dy.atan2(dx) };
    const N: usize = 8;
    let mut pts = Vec::with_capacity(2 * (N + 1));
    for (c, from) in [(b, along - PI / 2.), (a, along + PI / 2.)] {
        for i in 0..=N {
            let t = from + PI * i as f32 / N as f32;
            pts.push(point(c.x + px(r * t.cos()), c.y + px(r * t.sin())));
        }
    }
    path.add_polygon(&pts, true);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_is_cut_only_where_a_chapter_starts_on_it() {
        let runs = |from, to, cuts: &[f32]| runs(from, to, cuts.iter().copied(), 3.);
        assert_eq!(runs(0., 100., &[]), [(0., 100.)]);
        assert_eq!(runs(0., 100., &[40., 150.]), [(0., 37.), (43., 100.)]);
        // One under the thumb's gap only trims the end, and two side by side leave nothing between.
        assert_eq!(runs(50., 100., &[20., 51.]), [(54., 100.)]);
        assert_eq!(runs(0., 100., &[40., 44.]), [(0., 37.), (47., 100.)]);
        assert_eq!(runs(60., 50., &[]), []);
    }

    #[test]
    fn swell_rises_rests_and_falls() {
        let mut a = 0.;
        for _ in 0..7 {
            a = swell(a, 1., 0.05);
        }
        assert!(a > 0.99 && a <= 1.);
        // At full height it holds: a step that shrank it here made the wave pulse.
        assert_eq!(swell(1., 1., 0.0417), 1.);
        assert_eq!(swell(0., 0., 0.0417), 0.);
        assert!((swell(1., 0., SWELL / 2.) - 0.5).abs() < 1e-6);
    }
}
