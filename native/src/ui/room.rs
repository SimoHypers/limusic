//! The playing cover as light for the now-playing view (`artroom.svelte.ts`, `wash.ts`,
//! `artcolor.ts`). New layout: the room is the cover blurred into a wash, three soft blobs off its
//! colour and a vignette back to the background, baked once per song and theme into one small
//! opaque picture stretched over the view; a glow in the same colour sits behind the stage's cover.
//! Classic layout: the cover lightly blurred, cropped to the view, at 30% (40% in dark).
//!
//! A view of its own under the stage and the tabs column, so its 700 ms fade on a new song redraws
//! neither. Baked from the 120 the player bar already has, on a background thread. While a music
//! video plays and the ambient light is on, the wash (or the classic blur) is baked again from the
//! video's own small frames a few times a second (video.rs), each blended into the last so a cut
//! eases in; the mesh keeps the cover's colour, so the room does not change hue with every shot.
//! The ambient light off (`prefs.ambient`, Panels::ambient), the room keeps the cover's, so a
//! video's colours never leave its box.
//!
//! Artwork background off (`appearance.artworkBackground`, Panels::artwork_bg): the player view is
//! the plain background in both layouts, the glow behind the stage's cover kept; theater keeps its
//! mesh and vignette and loses only the cover. Nothing is baked from a video then.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui::{
    canvas, div, prelude::*, Bounds, Context, Corners, Entity, EntityId, ImageSource, ObjectFit,
    Pixels, RenderImage, Rgba, Task, Window,
};
use gpui_base::Easing;
use gpui_component::ActiveTheme as _;
use image::imageops::FilterType;
use image::RgbaImage;

use super::widgets::cover_src;
use super::{motion, video, Panels};
use crate::model::Playback;

/// The wash's side and blur (`WASH`, `WASH_BLUR`): big enough that stretching it across the
/// window has nothing to invent, blurred until no shape is left.
const WASH: u32 = 160;
const WASH_BLUR: usize = 28;
/// The classic layout's blur on its 120 (`blur-2xl` over a cover stretched about ten times).
const CLASSIC_BLUR: usize = 3;
const GLOW: u32 = 128;
/// The wash fades in over the last one (`transition:fade={{ duration: 700 }}`).
const FADE: Duration = Duration::from_millis(700);
/// The theme's own hue, for a cover with no colour of its own (or none at all).
const NO_HUE: f32 = 265.;

/// The glow behind the stage's cover, handed to the stage when a bake lands. A cell rather than
/// a read of this view: the stage would then redraw on every frame of the room's fade (D28).
pub type Glow = Rc<RefCell<Option<Arc<RenderImage>>>>;

/// The newest small frame of the playing video, from mpv's render thread.
pub type VideoGlow = Arc<Mutex<Option<player::VideoFrame>>>;

/// How much of a new video bake shows over the last one: at four bakes a second, a cut lands in
/// about half a second.
const VIDEO_BLEND: f32 = 0.5;

struct Baked {
    /// The room (new layout) or the blurred cover (classic); none for a classic view of a song
    /// without art.
    image: Option<Arc<RenderImage>>,
    glow: Arc<RenderImage>,
    /// The cover's own hue, kept for the bakes from the video.
    hue: f32,
}

pub struct Room {
    playback: Entity<Playback>,
    panels: Entity<Panels>,
    /// The view that draws the glow: the player view's stage, or theater's.
    stage: EntityId,
    /// Theater's room: always the new layout's, whatever the player view's layout.
    theater: bool,
    glow: Glow,
    videos: Entity<video::Videos>,
    video_glow: VideoGlow,
    showing: Option<(String, Option<String>)>,
    baked: Option<(u64, Baked)>,
    baking: Option<(u64, Task<()>)>,
    /// While a video is the picture: the bake's key and what it bakes for.
    video: Option<(u64, Rgba, bool, bool)>,
    /// A bake from the video, waiting for the next video frame to show.
    landed: Option<(u64, Arc<RenderImage>)>,
    /// Pictures already handed to the GPU: dropped from its atlas two bakes later, once neither
    /// the fade nor the stage can still be drawing them.
    spent: Vec<Arc<RenderImage>>,
}

impl Room {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn new(
        playback: Entity<Playback>,
        panels: Entity<Panels>,
        stage: EntityId,
        theater: bool,
        glow: Glow,
        videos: Entity<video::Videos>,
        video_glow: VideoGlow,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&playback, |this, pb, cx| {
            let now = pb.read(cx).now.as_ref().map(|s| (s.video_id.clone(), s.thumbnail.clone()));
            if now != this.showing {
                this.showing = now;
                cx.notify();
            }
        })
        .detach();
        cx.observe(&panels, |_, _, cx| cx.notify()).detach();
        cx.observe(&videos, |_, _, cx| cx.notify()).detach();
        Room {
            playback,
            panels,
            stage,
            theater,
            glow,
            videos,
            video_glow,
            showing: None,
            baked: None,
            baking: None,
            video: None,
            landed: None,
            spent: Vec::new(),
        }
    }

    fn landed(&mut self, key: u64, baked: Baked, window: &mut Window, cx: &mut Context<Self>) {
        *self.glow.borrow_mut() = Some(baked.glow.clone());
        gpui::App::notify(cx, self.stage);
        if let Some((_, old)) = self.baked.replace((key, baked)) {
            self.spent.extend(old.image);
            self.spent.push(old.glow);
        }
        // The last bake's two may still show (the fade's lower layer, the stage's glow).
        while self.spent.len() > 2 {
            let _ = window.drop_image(self.spent.remove(0));
        }
        cx.notify();
    }

    /// The video sent a small frame: bake it, when the room is showing this song's video and no
    /// bake is running. Off the render, so a frame arriving draws nothing by itself.
    pub fn video_frame(&mut self, cx: &mut Context<Self>) {
        let Some((key, bg, dark, classic)) = self.video else { return };
        let Some((_, baked)) = self.baked.as_ref().filter(|(k, _)| *k == key) else { return };
        if self.baking.is_some() {
            return;
        }
        let Some(frame) = self.video_glow.lock().unwrap().take() else { return };
        let hue = baked.hue;
        let last = baked.image.as_ref().and_then(|i| i.as_bytes(0).map(<[u8]>::to_vec));
        let job = cx.background_spawn(async move {
            let mut px = frame.bgra;
            for p in px.as_chunks_mut::<4>().0 {
                p.swap(0, 2);
            }
            let img = RgbaImage::from_raw(frame.width, frame.height, px)?;
            let image = if classic { classic_blur(&img) } else { room(Some(&img), bg, dark, hue) };
            Some(blend(image, last.as_deref(), VIDEO_BLEND))
        });
        let task = cx.spawn(async move |this, cx| {
            let image = job.await;
            let _ = this.update(cx, |this, _| {
                this.baking = None;
                this.landed = image.map(|i| (key, i));
            });
        });
        self.baking = Some((key, task));
    }

    /// A video frame is being drawn: a bake that has landed since swaps in with it, so the room
    /// costs that frame a redraw of this view, never a frame of its own. In place, as the same
    /// song's (no fade); the stage, which draws no glow around a video, is left alone.
    pub fn show_landed(&mut self, cx: &mut Context<Self>) {
        let Some((key, image)) = self.landed.take() else { return };
        let Some((k, b)) = &mut self.baked else { return };
        if *k == key {
            self.spent.extend(b.image.replace(image));
            cx.notify();
        }
    }
}

/// `image` over `last` (the same size, BGRA) at `a`.
fn blend(image: Arc<RenderImage>, last: Option<&[u8]>, a: f32) -> Arc<RenderImage> {
    let Some(last) = last.filter(|l| Some(l.len()) == image.as_bytes(0).map(<[u8]>::len)) else {
        return image;
    };
    let size = image.size(0);
    let mut px = image.as_bytes(0).map(<[u8]>::to_vec).unwrap_or_default();
    for (n, o) in px.iter_mut().zip(last) {
        *n = (*o as f32 + (*n as f32 - *o as f32) * a).round() as u8;
    }
    match RgbaImage::from_raw(size.width.0 as u32, size.height.0 as u32, px) {
        Some(img) => Arc::new(RenderImage::new(vec![image::Frame::new(img)])),
        None => image,
    }
}

impl Render for Room {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (back, dark) = (theme.background, theme.is_dark());
        let bg = back.to_rgb();
        let p = self.panels.read(cx);
        let (classic, ambient, wash) = (!self.theater && p.classic, p.ambient, p.artwork_bg);
        let theater = self.theater;
        let now = self.playback.read(cx).now.clone();
        let id = now.as_ref().map(|s| s.video_id.clone());
        // The ambient light (`prefs.ambient`): off, the room stays the cover's whatever is on
        // stage. In the key too, so switching it re-bakes from the cover or the video.
        let video = self.videos.read(cx).on_stage(now.as_ref()) && ambient && wash;
        let key =
            motion::hash((&id, classic, wash, dark, video, [bg.r, bg.g, bg.b].map(f32::to_bits)));
        let ready = self.baked.as_ref().is_some_and(|(k, _)| *k == key);
        if !ready && self.baking.as_ref().is_none_or(|(k, _)| *k != key) {
            // The bar's 120, once it has loaded (or failed: then the room is lit by the mesh alone).
            let cover = match &now {
                Some(s) => motion::resolve(&cover_src(s, 120), window, cx),
                None => Some(None),
            };
            if let Some(cover) = cover {
                let job = cx
                    .background_spawn(async move { bake(cover, bg, dark, classic, wash, theater) });
                let task = cx.spawn_in(window, async move |this, cx| {
                    let baked = job.await;
                    let _ = this.update_in(cx, |this, window, cx| {
                        this.baking = None;
                        this.landed(key, baked, window, cx);
                    });
                });
                self.baking = Some((key, task));
            }
        }
        self.video = (video && ready).then_some((key, bg, dark, classic));
        // The ones the last two bakes replaced may still show (the fade's lower layer, the
        // stage's glow, the video's last frame).
        while self.spent.len() > 2 {
            let _ = window.drop_image(self.spent.remove(0));
        }

        // Still baking: the last room stays up (the fade starts once the new one is there).
        let src = match &self.baked {
            Some((k, b)) if *k == key => b.image.clone().map(ImageSource::Render),
            _ => Some(ImageSource::Custom(Arc::new(|_, _| None))),
        };
        let layer = motion::crossfade(
            if self.theater { "theater-room" } else { "np-room" },
            (&id, classic, wash),
            &[src],
            FADE,
            &Easing::Linear,
            window,
            cx,
            move |art, _, _| match art {
                Some(art) => canvas(
                    |_, _, _| {},
                    move |frame, _, window, _| {
                        // Classic: `object-cover` at 110%; new: stretched (`background-size: 100%
                        // 100%`, its blur hides the stretch and keeps all of its colour).
                        if classic {
                            let fit = ObjectFit::Cover.get_bounds(frame, art.size(0));
                            let to = Bounds::centered_at(fit.center(), fit.size.map(|d| d * 1.1));
                            let _ = window.paint_image(
                                frame,
                                to,
                                Corners::default(),
                                art.clone(),
                                0,
                                false,
                            );
                        } else {
                            stretch(window, frame, frame, art.clone());
                        }
                    },
                )
                .size_full()
                .into_any_element(),
                // The background itself rather than nothing: the crossfade only fades the new layer
                // in, so a room switched off fades out under it instead of vanishing at the end.
                None => div().size_full().bg(back).into_any_element(),
            },
        )
        .size_full();
        div().size_full().when(classic, |d| d.opacity(if dark { 0.4 } else { 0.3 })).child(layer)
    }
}

/// The glow behind the stage's cover (`room.glow`): bigger than it by 14% each side, 60% strong
/// (75% in dark). Drawn by the stage, so it moves with the cover.
pub(super) fn glow(side: f32, art: Arc<RenderImage>, dark: bool) -> impl IntoElement {
    let out = side * 0.14;
    div()
        .absolute()
        .left(gpui::px(-out))
        .top(gpui::px(-out))
        .size(gpui::px(side + 2. * out))
        .opacity(if dark { 0.75 } else { 0.6 })
        .child(
            canvas(|_, _, _| {}, move |b, _, window, _| stretch(window, b, b, art.clone()))
                .size_full(),
        )
}

/// A cover blurred into a small opaque picture for a `w` by `h` box (the web's `object-cover
/// scale-110 blur-2xl` at `alpha`, under a fade of the background): the cover fills the box at 110%,
/// blurred as 40px blurs it there, then `fade(u, v)` of the background goes over it (`u`, `v` from
/// the top left, 0 to 1). Stretched over the box; small, since nothing in it is sharp.
pub(super) fn wash(
    cover: &RgbaImage,
    bg: Rgba,
    w: f32,
    h: f32,
    alpha: f32,
    fade: impl Fn(f32, f32) -> f32,
) -> Arc<RenderImage> {
    wash_at(cover, bg, w, h, 40., alpha, fade)
}

/// `wash` blurred as `blur` CSS pixels blur it (`blur-2xl` is 40).
pub(super) fn wash_at(
    cover: &RgbaImage,
    bg: Rgba,
    w: f32,
    h: f32,
    blur_px: f32,
    alpha: f32,
    fade: impl Fn(f32, f32) -> f32,
) -> Arc<RenderImage> {
    const W: u32 = 192;
    const SIDE: u32 = 96;
    let rows = ((W as f32 * h / w).round() as u32).clamp(8, W);
    let n = SIDE as usize;
    let shown = 1.1 * w.max(h);
    let mut px = floats(&image::imageops::resize(cover, SIDE, SIDE, FilterType::Triangle));
    blur(&mut px, n, (blur_px * n as f32 / shown).round().max(1.) as usize);
    let back = [bg.r * 255., bg.g * 255., bg.b * 255.];
    render(W, rows, |i| {
        let u = ((i as u32 % W) as f32 + 0.5) / W as f32;
        let v = ((i as u32 / W) as f32 + 0.5) / rows as f32;
        let to = |d: f32, mid: f32| ((d - mid) / shown + 0.5) * n as f32 - 0.5;
        let mut c = back;
        over(&mut c, sample(&px, n, to(u * w, w / 2.), to(v * h, h / 2.)), alpha);
        over(&mut c, back, fade(u, v));
        [c[0], c[1], c[2], 255.]
    })
}

/// `art` stretched over `b` and drawn inside `clip`, its outermost texels cut off. GPUI samples a stretched picture
/// linearly, and at its edge that reaches into whatever sits beside it in the GPU's atlas: a line
/// of some other picture down each side.
pub(super) fn stretch(
    window: &mut Window,
    clip: Bounds<Pixels>,
    b: Bounds<Pixels>,
    art: Arc<RenderImage>,
) {
    stretch_round(window, clip, b, art, Corners::default())
}

/// `stretch` with `clip`'s corners rounded.
pub(super) fn stretch_round(
    window: &mut Window,
    clip: Bounds<Pixels>,
    b: Bounds<Pixels>,
    art: Arc<RenderImage>,
    corners: Corners<Pixels>,
) {
    let s = art.size(0);
    let texel = gpui::size(
        b.size.width / (s.width.0 as f32 - 2.).max(1.),
        b.size.height / (s.height.0 as f32 - 2.).max(1.),
    );
    let to = Bounds {
        origin: b.origin - gpui::point(texel.width, texel.height),
        size: b.size + texel + texel,
    };
    let _ = window.paint_image(clip, to, corners, art, 0, false);
}

fn bake(
    cover: Option<Arc<RenderImage>>,
    bg: Rgba,
    dark: bool,
    classic: bool,
    wash: bool,
    theater: bool,
) -> Baked {
    let cover = cover.and_then(|c| rgba(&c));
    let hue = cover
        .as_ref()
        .and_then(|c| accent_hue(&image::imageops::resize(c, 32, 32, FilterType::Triangle)))
        .unwrap_or(NO_HUE);
    let image = match (classic, wash) {
        (true, true) => cover.as_ref().map(classic_blur),
        (false, true) => Some(room(cover.as_ref(), bg, dark, hue)),
        // Artwork background off: theater keeps its light without the cover, the view goes plain.
        (false, false) if theater => Some(room(None, bg, dark, hue)),
        _ => None,
    };
    Baked { image, glow: glow_image(hue), hue }
}

/// The classic layout's lightly blurred cover (a video frame is squared like a cover: blurred and
/// cropped to the view, the stretch does not show).
fn classic_blur(c: &RgbaImage) -> Arc<RenderImage> {
    let side = c.width().clamp(1, 160);
    let mut px = floats(&image::imageops::resize(c, side, side, FilterType::Triangle));
    blur(&mut px, side as usize, CLASSIC_BLUR);
    render(side, side, |i| [px[i * 3], px[i * 3 + 1], px[i * 3 + 2], 255.])
}

/// A decoded cover's first frame, which GPUI keeps as BGRA, back in RGBA.
pub(super) fn rgba(art: &RenderImage) -> Option<RgbaImage> {
    let size = art.size(0);
    let mut bytes = art.as_bytes(0)?.to_vec();
    for p in bytes.chunks_exact_mut(4) {
        p.swap(0, 2);
    }
    RgbaImage::from_raw(size.width.0 as u32, size.height.0 as u32, bytes)
}

/// `top` over `c` at `a`.
pub(super) fn over(c: &mut [f32; 3], top: [f32; 3], a: f32) {
    for i in 0..3 {
        c[i] += (top[i] - c[i]) * a;
    }
}

/// `n`x`n` RGB pixels (`floats`) sampled between pixels at `x`, `y`, held at the edges.
pub(super) fn sample(px: &[f32], n: usize, x: f32, y: f32) -> [f32; 3] {
    let (x, y) = (x.clamp(0., n as f32 - 1.), y.clamp(0., n as f32 - 1.));
    let (x0, y0) = (x as usize, y as usize);
    let (x1, y1) = ((x0 + 1).min(n - 1), (y0 + 1).min(n - 1));
    let (fx, fy) = (x - x0 as f32, y - y0 as f32);
    let at = |x: usize, y: usize, c: usize| px[(y * n + x) * 3 + c];
    [0, 1, 2].map(|c| {
        let top = at(x0, y0, c) + (at(x1, y0, c) - at(x0, y0, c)) * fx;
        let low = at(x0, y1, c) + (at(x1, y1, c) - at(x0, y1, c)) * fx;
        top + (low - top) * fy
    })
}

pub(super) fn floats(img: &RgbaImage) -> Vec<f32> {
    img.pixels().flat_map(|p| [p[0] as f32, p[1] as f32, p[2] as f32]).collect()
}

/// `n`x`n` RGB pixels: three box blurs by running sums make a gaussian with sigma about `r`, edges
/// held so nothing darkens toward the frame (`wash.ts`).
pub(super) fn blur(px: &mut [f32], n: usize, r: usize) {
    let mut line = vec![0f32; n * 3];
    let at = |i: isize| i.clamp(0, n as isize - 1) as usize * 3;
    let mut pass = |px: &mut [f32], start: usize, step: usize| {
        for i in 0..n {
            line[i * 3..i * 3 + 3].copy_from_slice(&px[start + i * step..start + i * step + 3]);
        }
        let (r, w) = (r as isize, (2 * r + 1) as f32);
        for c in 0..3 {
            let mut sum: f32 = (-r..=r).map(|k| line[at(k) + c]).sum();
            for i in 0..n as isize {
                px[start + i as usize * step + c] = sum / w;
                sum += line[at(i + r + 1) + c] - line[at(i - r) + c];
            }
        }
    };
    for _ in 0..3 {
        for y in 0..n {
            pass(px, y * n * 3, 3);
        }
        for x in 0..n {
            pass(px, x * 3, n * 3);
        }
    }
}

/// The new layout's room, opaque over `bg`: the wash at the strength the theme allows
/// (`washVars`), the mesh (`mesh`) and the vignette back to the background, in the order the web
/// stacks them.
fn room(cover: Option<&RgbaImage>, bg: Rgba, dark: bool, hue: f32) -> Arc<RenderImage> {
    let n = WASH as usize;
    let wash = cover.map(|c| {
        let mut px = floats(&image::imageops::resize(c, WASH, WASH, FilterType::Triangle));
        blur(&mut px, n, WASH_BLUR);
        // Pushed away from grey: a blur this heavy averages colour away.
        let (mut lo, mut hi) = (1f32, 0f32);
        for p in px.chunks_exact_mut(3) {
            let grey = 0.299 * p[0] + 0.587 * p[1] + 0.114 * p[2];
            for c in p.iter_mut() {
                *c = (grey + (*c - grey) * 1.5).clamp(0., 255.);
            }
            let hsp =
                (0.299 * p[0] * p[0] + 0.587 * p[1] * p[1] + 0.114 * p[2] * p[2]).sqrt() / 255.;
            (lo, hi) = (lo.min(hsp), hi.max(hsp));
        }
        // Text over it has to keep reading: on dark, its brightest spot may lift the room to
        // about 20% grey; on light, its darkest may pull it to about 85%.
        let fit = |room: f32, over: f32| (room / over.max(0.01)).min(1.);
        let strength = if dark { fit(0.2, hi).min(0.5) } else { fit(0.15, 1. - lo).min(0.4) };
        (px, strength)
    });
    let rgb = |h: f32, s: f32, l: f32| {
        let c = gpui::hsla(h.rem_euclid(360.) / 360., s, l, 1.).to_rgb();
        [c.r * 255., c.g * 255., c.b * 255.]
    };
    // Bottom first: the web lists the top blob first. (centre, radii, where it is gone, colour, alpha)
    let blobs = [
        ((0.72, 0.08), (0.55, 0.50), 0.70, rgb(hue - 46., 0.65, 0.52), 0.20),
        ((0.88, 0.82), (0.60, 0.55), 0.68, rgb(hue + 38., 0.70, 0.45), 0.28),
        ((0.12, 0.18), (0.70, 0.60), 0.68, rgb(hue, 0.72, 0.48), 0.34),
    ];
    let back = [bg.r * 255., bg.g * 255., bg.b * 255.];
    let over = |c: &mut [f32; 3], top: [f32; 3], a: f32| {
        for i in 0..3 {
            c[i] += (top[i] - c[i]) * a;
        }
    };
    let ellipse = |u: f32, v: f32, (cx, cy): (f32, f32), (rx, ry): (f32, f32)| {
        ((u - cx) / rx).hypot((v - cy) / ry)
    };
    render(WASH, WASH, |i| {
        let (u, v) = (((i % n) as f32 + 0.5) / n as f32, ((i / n) as f32 + 0.5) / n as f32);
        let mut c = back;
        if let Some((px, strength)) = &wash {
            over(&mut c, [px[i * 3], px[i * 3 + 1], px[i * 3 + 2]], *strength);
        }
        // The mesh is 15% bigger than the view on every side.
        let (mu, mv) = ((u + 0.15) / 1.3, (v + 0.15) / 1.3);
        for (centre, radii, gone, colour, alpha) in blobs {
            let t = ellipse(mu, mv, centre, radii);
            over(&mut c, colour, alpha * (1. - t / gone).max(0.));
        }
        let t = ellipse(u, v, (0.35, 0.42), (1., 0.95));
        over(&mut c, back, ((t - 0.25) / 0.75).clamp(0., 1.));
        [c[0], c[1], c[2], 255.]
    })
}

/// `radial-gradient(closest-side, hsl(h 80% 55% / 0.5), transparent)`.
fn glow_image(hue: f32) -> Arc<RenderImage> {
    let c = gpui::hsla(hue / 360., 0.8, 0.55, 1.).to_rgb();
    let half = GLOW as f32 / 2.;
    render(GLOW, GLOW, |i| {
        let (x, y) = ((i as u32 % GLOW) as f32 + 0.5, (i as u32 / GLOW) as f32 + 0.5);
        let t = (x - half).hypot(y - half) / half;
        [c.r * 255., c.g * 255., c.b * 255., 0.5 * (1. - t).max(0.) * 255.]
    })
}

/// A picture from RGBA values per pixel index, in the BGRA GPUI draws.
pub(super) fn render(w: u32, h: u32, pixel: impl Fn(usize) -> [f32; 4]) -> Arc<RenderImage> {
    let mut img = RgbaImage::new(w, h);
    for (i, p) in img.pixels_mut().enumerate() {
        let [r, g, b, a] = pixel(i);
        p.0 = [b, g, r, a].map(|v| v.round().clamp(0., 255.) as u8);
    }
    Arc::new(RenderImage::new(vec![image::Frame::new(img)]))
}

/// The cover's own hue (`pickAccent`), None for a grey one.
pub(super) fn accent_hue(img: &RgbaImage) -> Option<f32> {
    accent_rgb(img).map(|rgb| crate::theme::rgb_hsv(rgb).0)
}

/// A decoded cover's colour for "Adapt colors to artwork" (`artworkAccent`): read at 32 px, as the
/// web does. None for a grey cover, which leaves the theme its own.
pub(super) fn cover_colour(art: &RenderImage) -> Option<[f32; 3]> {
    accent_rgb(&image::imageops::resize(&rgba(art)?, 32, 32, FilterType::Triangle))
}

/// The cover's own colour, red, green and blue 0..1 (`pickAccent`): 3-bit buckets scored for
/// saturated, mid-bright pixels, so the near-black and near-white most covers are made of do not
/// win by area. None for a grey one.
fn accent_rgb(img: &RgbaImage) -> Option<[f32; 3]> {
    let mut buckets: Vec<(u16, [u32; 4], f32)> = Vec::new();
    for p in img.pixels().filter(|p| p[3] >= 128) {
        let [r, g, b, _] = p.0;
        let max = r.max(g).max(b) as f32 / 255.;
        let min = r.min(g).min(b) as f32 / 255.;
        let sat = if max > 0. { (max - min) / max } else { 0. };
        let key = ((r as u16 >> 5) << 6) | ((g as u16 >> 5) << 3) | (b as u16 >> 5);
        let i = buckets.iter().position(|b| b.0 == key).unwrap_or_else(|| {
            buckets.push((key, [0; 4], 0.));
            buckets.len() - 1
        });
        let e = &mut buckets[i];
        e.1 = [e.1[0] + 1, e.1[1] + r as u32, e.1[2] + g as u32, e.1[3] + b as u32];
        e.2 += sat * (1. - (max - 0.65).abs());
    }
    // The first of equals wins, as the web's map walk does.
    let best = buckets.iter().fold(None::<&(u16, [u32; 4], f32)>, |best, b| match best {
        Some(x) if x.2 >= b.2 => Some(x),
        _ => Some(b),
    })?;
    let [n, r, g, b] = best.1;
    let avg = |c: u32| (c as f32 / n as f32).round() / 255.;
    let (r, g, b) = (avg(r), avg(g), avg(b));
    let max = r.max(g).max(b);
    if max == 0. || (max - r.min(g).min(b)) / max < 0.15 {
        return None;
    }
    Some([r, g, b])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_red_cover_is_red_and_a_grey_one_has_no_hue() {
        let red = RgbaImage::from_pixel(32, 32, image::Rgba([200, 40, 40, 255]));
        assert!(accent_hue(&red).is_some_and(|h| h < 1. || h > 359.));
        let grey = RgbaImage::from_pixel(32, 32, image::Rgba([120, 120, 125, 255]));
        assert_eq!(accent_hue(&grey), None);
    }

    #[test]
    fn blur_keeps_a_flat_colour_and_spreads_a_spot() {
        let n = 16;
        let mut flat = vec![100f32; n * n * 3];
        blur(&mut flat, n, 3);
        assert!(flat.iter().all(|v| (v - 100.).abs() < 1e-3));
        let mut spot = vec![0f32; n * n * 3];
        spot[(8 * n + 8) * 3] = 255.;
        blur(&mut spot, n, 2);
        assert!(spot[(8 * n + 8) * 3] < 255. && spot[(8 * n + 10) * 3] > 0.);
    }

    #[test]
    fn the_room_fades_to_the_background_at_its_edges() {
        let bg = Rgba { r: 0.05, g: 0.05, b: 0.05, a: 1. };
        let cover = RgbaImage::from_pixel(120, 120, image::Rgba([255, 255, 255, 255]));
        let img = room(Some(&cover), bg, true, 200.);
        let px = img.as_bytes(0).unwrap();
        let lift =
            |i: usize| px[i * 4..i * 4 + 3].iter().map(|&c| c.abs_diff(13) as u32).sum::<u32>();
        let n = WASH as usize;
        let (corner, middle) = (n * n - 1, (n * 42 / 100) * n + n * 35 / 100);
        assert!(lift(corner) * 3 < lift(middle), "{} vs {}", lift(corner), lift(middle));
        assert!(px.chunks_exact(4).all(|p| p[3] == 255));
    }
}
