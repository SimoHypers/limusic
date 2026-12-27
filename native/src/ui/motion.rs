//! The app's motion in one place (native/DECISIONS.md D12, D22). The kit's motion tokens carry the web UI's
//! durations and curves (`theme::apply` sets them) and time the kit's own controls; this module is
//! the app's named transitions on gpui-base's value transitions: hover fades, arrivals (a page, a
//! panel, a cover settling), the cover crossfade, the heart's pop, and eased wheel and touchpad
//! scrolling.
//!
//! Transitions behave like CSS ones: retargeted midway, they turn back from where they are. Anything
//! that animates re-renders the view it sits in every frame it runs (D6), so effects stay short.
//! Under the system's reduced motion, movement (slides, zooms, glides) jumps to its end and fades
//! keep their timing.

use std::cell::RefCell;
use std::f32::consts::{PI, TAU};
use std::hash::{Hash, Hasher};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use gpui::{
    canvas, div, img, point, prelude::*, px, AnyElement, AnyWindowHandle, App, DispatchPhase, Div,
    ElementId, Entity, ImageSource, ImgResourceLoader, MouseButton, MouseDownEvent, MouseMoveEvent,
    PathBuilder, Pixels, RenderImage, ScrollDelta, ScrollEvent, ScrollSource, Stateful, TouchPhase,
    Window,
};
use gpui_base::{Easing, ReducedMotion, Transition};
use gpui_component::ActiveTheme as _;

/// Tailwind's `transition-colors`: every hover in the web UI.
pub const HOVER: Duration = Duration::from_millis(150);
/// A card's picture zooming inside its frame (the zoom #341 took out of the web UI).
pub const ZOOM: Duration = Duration::from_millis(300);
/// A card lighting under the pointer, and its play mark showing: slower than a row (D69), the web
/// UI's 150 ms read as a flicker on a picture that size.
pub const CARD_HOVER: Duration = Duration::from_millis(320);
/// A card's picture drifting closer, long after its light has settled (D69).
pub const CARD_ZOOM: Duration = Duration::from_millis(700);
/// One cover giving way to the next.
pub const CROSSFADE: Duration = Duration::from_millis(250);
/// The now-playing cover settling in on a new song (`in:scale`, NowPlaying.svelte).
pub const SETTLE: Duration = Duration::from_millis(360);
/// The heart's pop on a like (`heart-pop`, layout.css).
pub const POP: Duration = Duration::from_millis(300);
/// The player bar rising on the first play (`in:fly y: 64`, +layout.svelte).
pub const RISE: Duration = Duration::from_millis(250);

fn curve(x1: f32, y1: f32, x2: f32, y2: f32) -> Easing {
    Easing::cubic_bezier(x1, y1, x2, y2).expect("a valid curve")
}

/// Tailwind's default `cubic-bezier(0.4, 0, 0.2, 1)`, the hovers' curve.
pub fn hover_curve() -> Easing {
    curve(0.4, 0., 0.2, 1.)
}

/// CSS's `ease`, the cards' curve (D69): gentler at both ends than [`hover_curve`].
pub fn card_curve() -> Easing {
    curve(0.25, 0.1, 0.25, 1.)
}

/// Material You's `cubic-bezier(0.2, 0, 0, 1)`: its corners squeezing, its thumbs growing (D130).
pub fn material_curve() -> Easing {
    curve(0.2, 0., 0., 1.)
}

/// A lyric line lighting up under the pointer (`LyricsView.svelte`: 500 ms on [`line_curve`]).
pub const LINE_HOVER: Duration = Duration::from_millis(500);

/// The lyric lines' `cubic-bezier(0.2, 0.7, 0.3, 1)`.
pub fn line_curve() -> Easing {
    curve(0.2, 0.7, 0.3, 1.)
}

/// Svelte's `cubicOut`: what everything arriving uses.
pub fn enter(cx: &App) -> Easing {
    cx.theme().motion.easing_enter.clone()
}

#[allow(dead_code)] // wired in by the screen passes (bar, now playing, lyrics)
/// The curve for something moving between two places it can rest (layout.css's transforms).
pub fn moving(cx: &App) -> Easing {
    cx.theme().motion.easing_move.clone()
}

#[allow(dead_code)] // wired in by the screen passes (bar, now playing, lyrics)
pub fn fast(cx: &App) -> Duration {
    cx.theme().motion.duration_fast
}
pub fn normal(cx: &App) -> Duration {
    cx.theme().motion.duration_normal
}
pub fn slow(cx: &App) -> Duration {
    cx.theme().motion.duration_slow
}

/// The system asks for reduced motion: movement jumps, fades stay.
pub fn still(cx: &App) -> bool {
    cx.reduce_motion()
}

/// A value's own id under an element's: `key(&row, "zoom")`.
pub fn key(id: impl Into<ElementId>, name: &'static str) -> ElementId {
    ElementId::NamedChild(Arc::new(id.into()), name.into())
}

fn child(id: &ElementId, name: &'static str) -> ElementId {
    key(id.clone(), name)
}

/// `a` turning into `b`: a colour transition. A grey has no hue, so it takes the other's.
pub fn mix(a: gpui::Hsla, b: gpui::Hsla, t: f32) -> gpui::Hsla {
    let t = t.clamp(0., 1.);
    let h = if a.s < 0.01 {
        b.h
    } else if b.s < 0.01 {
        a.h
    } else {
        // The short way round the wheel.
        let d = (b.h - a.h + 1.5).rem_euclid(1.) - 0.5;
        (a.h + d * t).rem_euclid(1.)
    };
    gpui::Hsla { h, s: lerp(a.s, b.s, t), l: lerp(a.l, b.l, t), a: lerp(a.a, b.a, t) }
}

/// 0..1 following `on` over `dur`. `moves`: spatial, so it jumps under reduced motion.
pub fn follow(
    id: impl Into<ElementId>,
    on: bool,
    dur: Duration,
    easing: Easing,
    moves: bool,
    window: &mut Window,
    cx: &mut App,
) -> f32 {
    let reduced = if moves { ReducedMotion::Finish } else { ReducedMotion::Continue };
    let policy = Transition::new(dur).easing(easing).reduced_motion(reduced);
    gpui_base::transition(id.into(), if on { 1f32 } else { 0. }, policy, window, cx)
}

/// Eased 0..1 since `key` last changed, 1 once done: something arriving (a page opened, content
/// landing over its skeleton, a new cover). The first sample is already done, so nothing plays when
/// a view first shows what it already had.
pub fn arrive(
    id: impl Into<ElementId>,
    key: impl Hash,
    dur: Duration,
    easing: &Easing,
    window: &mut Window,
    cx: &mut App,
) -> f32 {
    let key = hash(key);
    let st = window.use_keyed_state(id.into(), cx, |_, _| (key, None::<Instant>));
    let (last, mut start) = *st.read(cx);
    let now = Instant::now();
    if last != key {
        start = Some(now);
        st.update(cx, |s, _| *s = (key, start));
    }
    let Some(start) = start else { return 1. };
    let p = now.duration_since(start).as_secs_f32() / dur.as_secs_f32().max(1e-3);
    if p >= 1. {
        st.update(cx, |s, _| s.1 = None);
        return 1.;
    }
    window.request_animation_frame();
    easing.sample(p)
}

pub fn hash(key: impl Hash) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    key.hash(&mut h);
    h.finish()
}

/// A pointer over an element, faded: `t` runs 0..1 over [`HOVER`] as it comes and goes.
pub struct Hover {
    #[allow(dead_code)]
    pub on: bool,
    pub t: f32,
    #[allow(dead_code)]
    id: ElementId,
    state: Entity<bool>,
}

impl Hover {
    pub fn new(id: &ElementId, window: &mut Window, cx: &mut App) -> Self {
        let state = window.use_keyed_state(child(id, "hover"), cx, |_, _| false);
        let on = *state.read(cx);
        let t = follow(child(id, "hover-t"), on, HOVER, hover_curve(), false, window, cx);
        Hover { on, t, id: id.clone(), state }
    }

    /// Another value following the same pointer at its own pace (a cover's zoom).
    pub fn follow(
        &self,
        name: &'static str,
        dur: Duration,
        easing: Easing,
        moves: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> f32 {
        follow(child(&self.id, name), self.on, dur, easing, moves, window, cx)
    }

    /// Feed the element's hover into this. Its only `on_hover`: GPUI allows one per element.
    pub fn track(&self, el: Stateful<Div>) -> Stateful<Div> {
        let state = self.state.clone();
        el.on_hover(move |on, _, cx| {
            state.update(cx, |s, cx| {
                if *s != *on {
                    *s = *on;
                    cx.notify();
                }
            })
        })
    }
}

/// An element drawn from its own hover's fade: `build` gets the [`Hover`] and returns the element,
/// having passed the hovered part (the one with `id`) through [`Hover::track`]. Lets a builder that
/// only has `&App` (a card, a row) fade.
#[derive(IntoElement)]
pub struct Hovered {
    id: ElementId,
    build: Box<dyn FnOnce(&Hover, &mut Window, &mut App) -> AnyElement>,
}

pub fn hovered(
    id: impl Into<ElementId>,
    build: impl FnOnce(&Hover, &mut Window, &mut App) -> AnyElement + 'static,
) -> Hovered {
    Hovered { id: id.into(), build: Box::new(build) }
}

impl RenderOnce for Hovered {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let hover = Hover::new(&self.id, window, cx);
        (self.build)(&hover, window, cx)
    }
}

/// Visible at `t`, and out of the way of the pointer at 0: something that shows on hover.
pub fn reveal<E: Styled>(el: E, t: f32) -> E {
    if t <= 0. {
        el.invisible()
    } else {
        el.opacity(t)
    }
}

/// A cover, as far as it has loaded: `Some(None)` is "no art" (none given, or it failed).
pub fn resolve(
    src: &Option<ImageSource>,
    window: &mut Window,
    cx: &mut App,
) -> Option<Option<Art>> {
    let got = match src {
        None => return Some(None),
        Some(ImageSource::Resource(gpui::Resource::Uri(u))) => {
            match super::covers::net(u.clone()) {
                ImageSource::Custom(f) => f(window, cx),
                _ => None,
            }
        }
        Some(ImageSource::Resource(r)) => window.use_asset::<ImgResourceLoader>(r, cx),
        Some(ImageSource::Custom(f)) => f(window, cx),
        Some(ImageSource::Render(r)) => Some(Ok(r.clone())),
        Some(ImageSource::Image(_)) => Some(Err(gpui::ImageCacheError::Other(Arc::new(
            anyhow::anyhow!("unsupported cover source"),
        )))),
    };
    got.map(Result::ok)
}

type Art = Arc<RenderImage>;

/// The first of `srcs` (sharpest first) that has loaded, `Some(None)` when none has art (none
/// given, or each failed), `None` while the ones left are still loading.
fn best(srcs: &[Option<ImageSource>], window: &mut Window, cx: &mut App) -> Option<Option<Art>> {
    let mut loading = false;
    for src in srcs {
        match resolve(src, window, cx) {
            Some(Some(art)) => return Some(Some(art)),
            Some(None) => {}
            None => loading = true,
        }
    }
    (!loading).then_some(None)
}

struct Faded {
    key: Option<u64>,
    now: Option<Art>,
    /// What `now` fades in over, while it does: `Some(None)` is the placeholder.
    before: Option<Option<Art>>,
    start: Instant,
    /// The cover asked for had to load: when it lands it fades in, even as the view's first.
    waited: bool,
}

/// A cover that crossfades to the next one over `dur`, starting once the next has loaded, so it
/// never passes through a blank or the placeholder. `key` names the cover (a song id); `srcs` are
/// its sizes, sharpest first: a smaller one already loaded stands in until the sharp one lands.
/// `draw` paints one layer (`None` is the placeholder) and gets how far that layer has arrived,
/// eased 0..1 (1 for a settled cover), for anything that settles with the fade.
#[allow(clippy::too_many_arguments)]
pub fn crossfade(
    id: impl Into<ElementId>,
    key: impl Hash,
    srcs: &[Option<ImageSource>],
    dur: Duration,
    easing: &Easing,
    window: &mut Window,
    cx: &mut App,
    draw: impl Fn(Option<Art>, f32, &App) -> AnyElement,
) -> Div {
    let key = hash(key);
    let st = window.use_keyed_state(id.into(), cx, |_, _| Faded {
        key: None,
        now: None,
        before: None,
        start: Instant::now(),
        waited: false,
    });
    let got = best(srcs, window, cx);
    if st.read(cx).key != Some(key) {
        match got {
            // Still loading: keep what shows; GPUI redraws this view when it lands.
            None => st.update(cx, |s, _| s.waited = true),
            Some(art) => st.update(cx, |s, _| {
                let fade = s.key.is_some() || s.waited;
                let old = std::mem::replace(&mut s.now, art);
                s.before = fade.then_some(old);
                s.key = Some(key);
                s.start = Instant::now();
                s.waited = false;
            }),
        }
    } else if let Some(art) = got {
        // The same cover, sharper (its big size landed) or gone (it failed): swap it in place.
        let same = match (&st.read(cx).now, &art) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (a, b) => a.is_none() && b.is_none(),
        };
        if !same {
            st.update(cx, |s, _| s.now = art);
        }
    }
    let s = st.read(cx);
    let p = s.start.elapsed().as_secs_f32() / dur.as_secs_f32().max(1e-3);
    let t = if s.before.is_none() || p >= 1. { 1. } else { easing.sample(p) };
    let (now, before) = (s.now.clone(), s.before.clone());
    if t >= 1. && before.is_some() {
        st.update(cx, |s, _| s.before = None);
    }
    let mut stack = div().relative();
    match before {
        Some(old) if t < 1. => {
            window.request_animation_frame();
            stack = stack
                .child(draw(old, 1., cx))
                .child(div().absolute().inset_0().opacity(t).child(draw(now, t, cx)));
        }
        _ => stack = stack.child(draw(now, 1., cx)),
    }
    stack
}

/// A decoded cover as an image element (what [`crossfade`] layers are drawn with).
pub fn art(image: Art) -> gpui::Img {
    img(ImageSource::Render(image)).object_fit(gpui::ObjectFit::Cover)
}

/// Start loading a cover nothing shows yet (the next song's), so it is there when it is wanted.
pub fn prefetch(src: &Option<ImageSource>, window: &mut Window, cx: &mut App) {
    let _ = resolve(src, window, cx);
}

/// The heart's scale `p` (linear 0..1) of the way through its pop: up to 140% by 40%, back by the
/// end, each leg on CSS's `ease-out` (`heart-pop`, layout.css).
pub fn pop(p: f32) -> f32 {
    let ease = curve(0., 0., 0.58, 1.);
    if p < 0.4 {
        1. + 0.4 * ease.sample(p / 0.4)
    } else {
        1.4 - 0.4 * ease.sample(((p - 0.4) / 0.6).min(1.))
    }
}

/// The loader (`LimusicLoader.svelte`), `side` px square in `color`: the logo's rind as an arc
/// turning once every 1.1 s while it swells from 60 to 300 of its 503 and back over 1.8 s, round
/// the note, whose outline traces itself, fills, then fades over the same 1.8 s. Painted as paths,
/// which GPUI places to a fraction of a pixel, so nothing steps (D25). Its cycle starts at `since`;
/// whoever draws it keeps frames coming. Under reduced motion it stands still, as the web's does.
pub fn loader(since: Instant, side: f32, color: gpui::Hsla, still: bool) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |b, _, window, _| {
            let ease = curve(0.42, 0., 0.58, 1.); // CSS's `ease-in-out`, per keyframe leg
            let leg =
                |c: f32, from: f32, to: f32| ease.sample(((c - from) / (to - from)).clamp(0., 1.));
            let s = since.elapsed().as_secs_f32();
            let c = (s / 1.8).fract();
            let k = side / 200.;
            let at = |(x, y): (f32, f32)| point(b.origin.x + px(x * k), b.origin.y + px(y * k));

            // The rind: r 80, an 18 wide stroke with round ends, as one filled outline.
            let swell = match (still, c < 0.5) {
                (true, _) => 1.,
                (_, true) => leg(c, 0., 0.5),
                _ => 1. - leg(c, 0.5, 1.),
            };
            let from = if still { 0. } else { (s / 1.1).fract() * TAU };
            let to = from + (60. + 240. * swell) / 80.;
            let polar = |r: f32, a: f32| (100. + r * a.cos(), 100. + r * a.sin());
            let n = ((to - from) / 0.08).ceil() as usize;
            let mut rind: Vec<_> =
                (0..=n).map(|i| polar(89., lerp(from, to, i as f32 / n as f32))).collect();
            // Round the end from outside to inside through its tip; `dir` -1 rounds the start.
            let cap = |rind: &mut Vec<(f32, f32)>, a: f32, dir: f32| {
                let (x, y) = polar(80., a);
                for j in 1..8 {
                    let phi = PI * j as f32 / 8.;
                    let (out, ahead) = (dir * phi.cos(), dir * phi.sin());
                    rind.push((
                        x + 9. * (out * a.cos() - ahead * a.sin()),
                        y + 9. * (out * a.sin() + ahead * a.cos()),
                    ));
                }
            };
            cap(&mut rind, to, 1.);
            rind.extend((0..=n).rev().map(|i| polar(71., lerp(from, to, i as f32 / n as f32))));
            cap(&mut rind, from, -1.);
            let mut path = PathBuilder::fill();
            path.add_polygon(&rind.into_iter().map(at).collect::<Vec<_>>(), true);
            if let Ok(path) = path.build() {
                window.paint_path(path, color);
            }

            // The note: its outline traced over the first 40%, filled from 30% to 48%, both
            // faded from 75%.
            let (outline, length) = note();
            let (traced, filled, lined) = if still {
                (1., 1., 1.)
            } else {
                let gone = 1. - leg(c, 0.75, 1.);
                (leg(c, 0., 0.4), leg(c, 0.3, 0.48).min(gone), gone)
            };
            if filled > 0. {
                let mut path = PathBuilder::fill();
                path.add_polygon(&outline.iter().copied().map(at).collect::<Vec<_>>(), true);
                if let Ok(path) = path.build() {
                    window.paint_path(path, color.opacity(filled));
                }
            }
            if traced > 0. && lined > 0. {
                let mut path = PathBuilder::stroke(px(9. * 0.66 * k));
                path.move_to(at(outline[0]));
                let mut left = traced * length;
                for w in outline.windows(2) {
                    let d = dist(w[0], w[1]);
                    let f = (left / d).min(1.);
                    path.line_to(at((lerp(w[0].0, w[1].0, f), lerp(w[0].1, w[1].1, f))));
                    left -= d;
                    if left <= 0. {
                        break;
                    }
                }
                if let Ok(path) = path.build() {
                    window.paint_path(path, color.opacity(lined));
                }
            }
        },
    )
    .size(px(side))
    .flex_none()
}

fn dist(a: (f32, f32), b: (f32, f32)) -> f32 {
    (b.0 - a.0).hypot(b.1 - a.1)
}

/// The note in the logo's 200x200 viewport.
const NOTE_PATH: &str = "M116.513 114.139C115.69 118.653 113.869 122.903 111.196 126.545C108.522 130.187 105.071 133.121 101.12 135.109C97.1688 137.098 92.8279 138.086 88.4464 137.994C84.0648 137.902 79.7649 136.734 75.8926 134.581C72.0202 132.429 68.6834 129.354 66.1507 125.603C63.6179 121.851 61.9598 117.529 61.3098 112.983C60.6598 108.438 61.0359 103.795 62.408 99.4298C63.7801 95.0643 66.1099 91.0975 69.2099 87.8484C74.4593 82.3408 81.5795 79.2458 89.0045 79.2441C94.2541 79.2441 98.1038 80.4187 103.003 83.1351C103.003 83.1351 104.053 83.7959 104.753 84.3832C104.053 81.8136 103.157 74.8685 103.003 71.9025C102.863 66.9239 102.805 61.9432 102.828 56.9625V34.9011C102.828 31.0835 105.852 28 109.583 28C110.304 28 111.025 28.1175 111.718 28.3524L143.72 40.7523C146.841 41.8168 147.898 42.4409 148.934 43.3439C149.97 44.2395 150.74 45.3261 151.244 46.6182C151.755 47.9103 152 49.129 152 52.4988V61.015C152 64.8179 148.899 67.9161 145.175 67.9161C144.45 67.9144 143.73 67.793 143.041 67.5563L133.388 64.2747L132.331 63.9076C129.273 62.8798 128.006 62.4393 126.816 61.9988C125.594 61.5537 124.393 61.0465 123.218 60.4791C122.713 60.2349 122.216 59.9729 121.727 59.6935C121.041 59.3264 120.068 58.7832 118.08 57.7627L117.002 57.2194L117.079 108.61C117.079 110.482 116.883 112.333 116.506 114.139H116.513Z";

/// The logo's note as a closed polyline in the loader's 200 box, where
/// it sits at two thirds of its size on the centre, and that polyline's length.
fn note() -> &'static (Vec<(f32, f32)>, f32) {
    static NOTE: LazyLock<(Vec<(f32, f32)>, f32)> = LazyLock::new(|| {
        let pts: Vec<_> = flatten(NOTE_PATH)
            .into_iter()
            .map(|(x, y)| (100. + 0.66 * (x - 106.5), 100. + 0.66 * (y - 83.)))
            .collect();
        let length = pts.windows(2).map(|w| dist(w[0], w[1])).sum();
        (pts, length)
    });
    &NOTE
}

/// An SVG path's absolute M, L, H, V, C and Z (all the logo's note uses) as one polyline, each
/// curve cut in 8.
fn flatten(d: &str) -> Vec<(f32, f32)> {
    let cmds: Vec<usize> =
        d.char_indices().filter(|(_, c)| c.is_ascii_alphabetic()).map(|(i, _)| i).collect();
    let (mut out, mut at) = (Vec::new(), (0f32, 0f32));
    for (k, &i) in cmds.iter().enumerate() {
        let args = &d[i + 1..cmds.get(k + 1).copied().unwrap_or(d.len())];
        let n: Vec<f32> = args
            .replace('-', " -")
            .split([' ', ','])
            .filter(|t| !t.is_empty())
            .map(|t| t.parse().expect("a number in the path"))
            .collect();
        match &d[i..i + 1] {
            "M" | "L" => n.chunks(2).for_each(|p| {
                at = (p[0], p[1]);
                out.push(at);
            }),
            "H" => n.iter().for_each(|&x| {
                at.0 = x;
                out.push(at);
            }),
            "V" => n.iter().for_each(|&y| {
                at.1 = y;
                out.push(at);
            }),
            "C" => n.chunks(6).for_each(|c| {
                let (p1, p2, p3) = ((c[0], c[1]), (c[2], c[3]), (c[4], c[5]));
                for j in 1..=8 {
                    let t = j as f32 / 8.;
                    let u = 1. - t;
                    let (a, b, cc, e) = (u * u * u, 3. * u * u * t, 3. * u * t * t, t * t * t);
                    out.push((
                        a * at.0 + b * p1.0 + cc * p2.0 + e * p3.0,
                        a * at.1 + b * p1.1 + cc * p2.1 + e * p3.1,
                    ));
                }
                at = p3;
            }),
            "Z" => {
                if let Some(&first) = out.first() {
                    out.push(first);
                }
            }
            other => panic!("path command {other} is not handled"),
        }
    }
    out
}

/// Eased scrolling, for the whole window. A notch of a wheel (`ScrollDelta::Lines`) is taken
/// before anything scrolls and handed back as small pixel steps over about 180 ms, the way WebKit
/// scrolls the Tauri app; a sideways wheel passes straight through. A touchpad's pixels do too,
/// and on Linux the page runs on after the fingers leave it ([`fingers`]). Every scroller in the
/// window gets the steps unchanged, its own handlers included (a list's "load more near the end"
/// still sees each one).
pub fn smooth_wheel() -> impl IntoElement {
    canvas(
        |_, _, _| {},
        |_, _, window, _| {
            window.on_mouse_event(|ev: &ScrollEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture || GLIDE.with_borrow(|g| g.stepping) {
                    return;
                }
                if cfg!(target_os = "linux") && fingers(ev, window, cx) {
                    cx.stop_propagation();
                    return;
                }
                if still(cx) {
                    return;
                }
                let ScrollDelta::Lines(lines) = ev.delta else { return };
                if lines.y == 0. || lines.x.abs() > lines.y.abs() {
                    return;
                }
                cx.stop_propagation();
                let dy = ev.delta.pixel_delta(window.line_height()).y;
                push(point(px(0.), dy), false, ev.position, ev.modifiers, window, cx);
            });
            window.on_mouse_event(|ev: &MouseDownEvent, phase, _, cx| {
                // A tap that stops the page is spent on that, or it would play whatever row was
                // going by.
                if phase == DispatchPhase::Capture && stop_coast() && ev.button == MouseButton::Left
                {
                    cx.stop_propagation();
                }
            });
            window.on_mouse_event(|ev: &MouseMoveEvent, phase, _, _| {
                // Each step puts the pointer back where the fingers were, so it can't also move;
                // lifting two fingers nudges it a little.
                let away = GLIDE.with_borrow(|g| (ev.position - g.at).magnitude() > 10.);
                if phase == DispatchPhase::Capture && away {
                    stop_coast();
                }
            });
        },
    )
    .absolute()
    .size_0()
}

/// Page Up, Page Down, Home and End (`keys`): `dy` pixels, a wheel's sign (up is positive), for
/// whatever scrolls at `at`, eased as the wheel is, or in one step under reduced motion. Keyboard
/// input hides hovers, so the pointer GPUI moves to `at` lights nothing there.
pub fn scroll_at(at: gpui::Point<Pixels>, dy: Pixels, window: &Window, cx: &mut App) {
    push(point(px(0.), dy), false, at, gpui::Modifiers::default(), window, cx);
}

/// What a touchpad's fingers did, on Linux: it says when they leave, but unlike Windows and macOS
/// sends no steps for the page to run on with, so those are made here, as GTK makes them. Returns
/// whether the event was only that news, with nothing to scroll.
fn fingers(ev: &ScrollEvent, window: &Window, cx: &mut App) -> bool {
    stop_coast();
    // A touchscreen's pan: GPUI runs that one on itself.
    if ev.source == ScrollSource::Touch {
        return false;
    }
    let now = Instant::now();
    let delta = ev.delta.pixel_delta(window.line_height());
    let nothing = delta.x == px(0.) && delta.y == px(0.);
    // X11 has no word for it: there a scroll of nothing is the fingers leaving.
    let left =
        ev.touch_phase == TouchPhase::Ended || nothing && matches!(ev.delta, ScrollDelta::Lines(_));
    if left {
        let moves = MOVES.take();
        if !still(cx) {
            let on = flick(&moves, now) * COAST_TAU;
            push(on, true, ev.position, ev.modifiers, window, cx);
        }
    } else if !nothing {
        MOVES.with_borrow_mut(|moves| {
            moves.retain(|&(at, _)| now.duration_since(at) <= FLICK_SPAN);
            moves.push((now, delta));
        });
    }
    left || nothing
}

/// How far back a flick's speed is read, as in GTK.
const FLICK_SPAN: Duration = Duration::from_millis(150);

/// The speed the fingers left at, in pixels a second: none once they had come to rest.
fn flick(moves: &[(Instant, gpui::Point<Pixels>)], left: Instant) -> gpui::Point<Pixels> {
    let recent: Vec<_> =
        moves.iter().filter(|(at, _)| left.duration_since(*at) <= FLICK_SPAN).collect();
    // One move alone has no speed worth trusting.
    let [(first, _), _, ..] = recent[..] else { return Default::default() };
    let way = recent.iter().fold(gpui::Point::default(), |sum, (_, d)| sum + *d);
    // A slow frame hands several moves over at once; a touchpad sends one every 7 ms at the most.
    let span = left.duration_since(*first).max(Duration::from_millis(7) * recent.len() as u32);
    way * (1. / span.as_secs_f32())
}

/// Stops a page still running on after a flick, and says whether it was moving enough to see.
pub fn stop_coast() -> bool {
    GLIDE.with_borrow_mut(|g| {
        if !std::mem::take(&mut g.coast) {
            return false;
        }
        std::mem::take(&mut g.left).magnitude() > 10.
    })
}

/// Adds `by` to what the glide still has to scroll, stepped out at `at`: a wheel's notch, or how
/// far a flick runs on (`coast`).
fn push(
    by: gpui::Point<Pixels>,
    coast: bool,
    at: gpui::Point<Pixels>,
    modifiers: gpui::Modifiers,
    window: &Window,
    cx: &mut App,
) {
    if !coast {
        stop_coast();
    }
    if by == Default::default() {
        return;
    }
    let (snap, win) = (still(cx), Some(window.window_handle()));
    let start = GLIDE.with_borrow_mut(|g| {
        // The other window may have closed with its glide still running.
        if g.win != win {
            *g = Glide { win, run: g.run + 1, ..Default::default() };
        }
        // A turn of the wheel the other way drops what was still to come.
        if g.left.y.signum() != by.y.signum() {
            g.left.y = px(0.);
        }
        g.left += by;
        g.coast = coast;
        g.at = at;
        g.modifiers = modifiers;
        g.snap = snap;
        (!std::mem::replace(&mut g.running, true)).then_some(g.run)
    });
    if let Some(run) = start {
        glide(run, window);
    }
}

#[derive(Default)]
struct Glide {
    left: gpui::Point<Pixels>,
    /// A flick running on, not a wheel: slower to stop, and dropped by the next press or scroll.
    coast: bool,
    at: gpui::Point<Pixels>,
    modifiers: gpui::Modifiers,
    win: Option<AnyWindowHandle>,
    /// Bumped when another window takes over, so the steps left in the last one stop.
    run: u64,
    /// All of it in the next step (reduced motion).
    snap: bool,
    running: bool,
    /// The scroll being dispatched is one of these steps.
    stepping: bool,
}

thread_local! {
    static GLIDE: RefCell<Glide> = RefCell::new(Glide::default());
    /// What a touchpad scrolled in the last [`FLICK_SPAN`].
    static MOVES: RefCell<Vec<(Instant, gpui::Point<Pixels>)>> = const { RefCell::new(Vec::new()) };
}

/// How quickly the glide closes on its target: 1 - 1/e of the way every 45 ms.
const GLIDE_TAU: f32 = 0.045;
/// The same for a flick, GTK's friction of 4. A page slowing like that covers its starting speed
/// times this before it stops, so a flick is a glide with that far to go.
const COAST_TAU: f32 = 0.25;

/// Steps what the wheel asked for out as pixel scrolls, one a frame.
fn glide(run: u64, window: &Window) {
    each_frame(window, move |dt, window, cx| {
        let step = GLIDE.with_borrow_mut(|g| {
            // The wheel has turned over another window since, and what is left is that one's.
            if g.run != run {
                return None;
            }
            let mut take = g.step(dt);
            // A step with no vertical part is read as a vertical one by a scroller that only
            // goes up and down.
            if take.y == px(0.) {
                take.y = px(1e-4);
            }
            let ev = ScrollEvent {
                position: g.at,
                delta: ScrollDelta::Pixels(take),
                modifiers: g.modifiers,
                touch_phase: TouchPhase::Moved,
                // What turns the volume with the wheel leaves a finger's scroll alone, and a
                // flick must not run the volume up.
                source: if g.coast { ScrollSource::Touch } else { ScrollSource::Pointer },
            };
            // Nothing left is also a flick that was stopped.
            g.running = g.left != Default::default();
            g.coast &= g.running;
            g.stepping = take.magnitude() > 0.001;
            Some((g.stepping.then_some(ev), g.running))
        });
        let Some((ev, more)) = step else { return false };
        if let Some(ev) = ev {
            window.dispatch_event(gpui::PlatformInput::Scroll(ev), cx);
            GLIDE.with_borrow_mut(|g| g.stepping = false);
        }
        more
    });
}

/// Calls `step` at the start of every frame of `window`, before it draws, with the seconds since
/// the last one, until it says to stop. Whatever moves by itself steps here and never on a short
/// timer: Windows rounds those up to its own 15.6 ms tick, so an 8 ms one ran at 64 a second on
/// any screen (#1057, D198). A window that closes takes its steps with it.
pub fn each_frame(window: &Window, step: impl FnMut(f32, &mut Window, &mut App) -> bool + 'static) {
    fn next(
        last: Option<Instant>,
        mut step: impl FnMut(f32, &mut Window, &mut App) -> bool + 'static,
        window: &Window,
    ) {
        window.on_next_frame(move |window, cx| {
            let now = Instant::now();
            if step(frame_secs(last, now), window, cx) {
                next(Some(now), step, window);
            }
        });
    }
    next(None, step, window);
}

/// The seconds a step stands for. The first frame may come at once, and still moves something; one
/// after a stall, or after the window was out of sight, does not leap.
fn frame_secs(last: Option<Instant>, now: Instant) -> f32 {
    last.map_or(0.008, |last| now.duration_since(last).as_secs_f32().min(0.1))
}

impl Glide {
    /// Takes the next `dt` seconds' worth out of what is left.
    fn step(&mut self, dt: f32) -> gpui::Point<Pixels> {
        let tau = if self.coast { COAST_TAU } else { GLIDE_TAU };
        let mut take = self.left * (1. - (-dt / tau).exp());
        if self.snap || (self.left - take).magnitude() < 0.5 {
            take = self.left;
        }
        self.left = self.left - take;
        take
    }
}

pub fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_stands_for_the_time_it_took() {
        let now = Instant::now();
        let ago = |ms| Some(now - Duration::from_millis(ms));
        assert_eq!(frame_secs(None, now), 0.008, "the first moves too");
        assert!((frame_secs(ago(7), now) - 0.007).abs() < 1e-6);
        assert_eq!(frame_secs(ago(5000), now), 0.1, "no leap after a stall");
    }

    #[test]
    fn mix_goes_the_short_way_round_and_greys_take_the_hue() {
        let c = |h, s| gpui::Hsla { h, s, l: 0.5, a: 1. };
        let h = mix(c(0.95, 1.), c(0.05, 1.), 0.5).h;
        assert!(h < 1e-3 || h > 1. - 1e-3, "{h}");
        assert_eq!(mix(c(0.3, 0.), c(0.7, 1.), 0.2).h, 0.7);
        assert_eq!(mix(c(0.3, 1.), c(0.7, 1.), 1.).l, 0.5);
        assert_eq!(lerp(8., 0., 0.25), 6.);
    }

    #[test]
    fn a_flick_runs_on_as_far_as_its_speed_says() {
        let t = Instant::now();
        let ms = |n| t + Duration::from_millis(n);
        let up = |dy: f32| point(px(0.), px(dy));
        // 20 px every 10 ms, let go 10 ms after the last: 2000 px a second.
        let moves: Vec<_> = (0..30).map(|n| (ms(n * 10), up(-20.))).collect();
        let speed = flick(&moves, ms(300)).y;
        assert!((f32::from(speed) + 2000.).abs() < 1., "{speed:?}");
        // Resting before letting go, or one move alone, throws nothing.
        assert_eq!(flick(&moves, ms(500)), Default::default());
        assert_eq!(flick(&moves[..1], ms(5)), Default::default());
        // Handed over all at once by a slow frame: no faster than a touchpad can send.
        let burst = [(t, up(20.)), (t, up(20.)), (t, up(20.))];
        assert!(f32::from(flick(&burst, t).y) < 3000.);

        let mut g = Glide { left: up(-2000.) * COAST_TAU, coast: true, ..Default::default() };
        let (mut way, mut time) = (0., 0.);
        while g.left != Default::default() {
            way += f32::from(g.step(0.008).y);
            time += 0.008;
        }
        assert!((way + 500.).abs() < 0.1, "{way}");
        assert!((1.5..2.).contains(&time), "{time}");
    }

    #[test]
    fn the_pop_peaks_at_two_fifths_and_the_note_is_read_whole() {
        assert_eq!(pop(0.), 1.);
        assert!((pop(0.4) - 1.4).abs() < 1e-3);
        assert!((pop(1.) - 1.).abs() < 1e-3);
        let square = [(0., 0.), (10., 0.), (10., 10.), (0., 10.), (0., 0.)];
        assert_eq!(flatten("M0 0L10 0V10H0Z"), square);
        let (outline, length) = note();
        // 25 curves of 8, 5 lines, the move and the close.
        assert_eq!(outline.len(), 25 * 8 + 5 + 1 + 1 + 1 + 2);
        assert_eq!(outline.first(), outline.last());
        assert!(outline
            .iter()
            .all(|&(x, y)| (20. ..180.).contains(&x) && (20. ..180.).contains(&y)));
        assert!(*length > 200., "{length}");
    }
}
