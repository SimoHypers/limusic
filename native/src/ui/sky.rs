//! Home's living header (D58): the playing cover's colours as soft pools of light that drift while
//! the music plays, crossfade to the next song's, and scroll at half the page's speed. It replaces
//! the still picture `HomeHero.svelte` bakes. Its own view, drawn by the shell under the page, so
//! the page stays cached while the light moves (D23, D24).

use std::f32::consts::TAU;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    canvas, div, point, prelude::*, px, size, Bounds, ContentMask, Context, Entity, ListState,
    Pixels, RenderImage, Rgba, Window,
};
use gpui_component::ActiveTheme as _;
use image::imageops::FilterType;
use image::RgbaImage;
use innertube::SongItem;

use super::widgets::cover_src;
use super::{hover, motion, room};
use crate::model::Playback;

/// The header's height (`h-[30rem]`) and the part the cover's light fills (`bottom-16`).
pub const HERO_H: f32 = 480.;
const HERO_ART: f32 = 416.;
/// How fast the light scrolls against the page.
const PARALLAX: f32 = 0.5;
/// How often the light moves while it drifts. Its pools move under 2px a step at this rate, which
/// over edges this soft shows no steps, and each step redraws the shell (D23): 10 a second, not 60.
const TICK: Duration = Duration::from_millis(100);
/// A song change's crossfade.
const FADE: Duration = Duration::from_millis(1200);
/// A pool's picture: a soft round falloff, stretched to its ellipse.
const BLOB: u32 = 128;

/// One pool of light: its picture, its home on the cover's light (0..1 across and down) and its
/// half size there (a share of the page's width and of the light's height). `drift`: it wanders.
#[derive(Clone)]
struct Pool {
    art: Arc<RenderImage>,
    u: f32,
    v: f32,
    rx: f32,
    ry: f32,
    drift: bool,
}

/// The pools for one cover (or for none: the primary's wash), under the key they were made for.
struct Light {
    key: u64,
    pools: Vec<Pool>,
}

pub struct Sky {
    /// Home's list: where the page is scrolled, for the parallax and to stop once the header is gone.
    list: ListState,
    song: Option<SongItem>,
    playing: bool,
    light: Option<Light>,
    /// What `light` crossfades in over, while it does, and since when.
    before: Option<Light>,
    since: Instant,
    /// The fade back to the background over the light, under the colours it was made for.
    veil: Option<(u64, Arc<RenderImage>)>,
    /// Seconds the light has drifted: it moves only while music plays, and resumes where it stopped.
    clock: f32,
    at: Instant,
    /// A tick is on its way.
    queued: bool,
    /// Pictures let go of, dropped a frame later: the hover layer may still draw them this frame.
    spent: Vec<Arc<RenderImage>>,
    /// The light takes the playing cover's colours (Edit Home); off, the theme's own light.
    cover: bool,
}

impl Sky {
    pub(super) fn new(
        list: ListState,
        playback: &Entity<Playback>,
        cover: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(playback, |this, pb, cx| {
            let pb = pb.read(cx);
            let (song, playing) = (pb.now.clone(), pb.playing);
            // Playback notifies on every tick: only what the light shows counts (rule 7).
            if cover_key(&song) != cover_key(&this.song) || playing != this.playing {
                this.song = song;
                this.playing = playing;
                cx.notify();
            }
        })
        .detach();
        let pb = playback.read(cx);
        Sky {
            list,
            song: pb.now.clone(),
            playing: pb.playing,
            light: None,
            before: None,
            since: Instant::now(),
            veil: None,
            clock: 0.,
            at: Instant::now(),
            queued: false,
            spent: Vec::new(),
            cover,
        }
    }

    /// The cover's colours on or off: the light crossfades to the other.
    pub(super) fn set_cover_light(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.cover != on {
            self.cover = on;
            cx.notify();
        }
    }

    /// The pools for the playing cover and the theme, made once the cover has loaded (until then,
    /// the last ones stay); a new set crossfades in over the old.
    fn update_light(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let primary = cx.theme().primary.to_rgb();
        let song = if self.cover { &self.song } else { &None };
        let id = cover_key(song);
        let key = motion::hash((&id, [primary.r, primary.g, primary.b].map(f32::to_bits)));
        if self.light.as_ref().is_some_and(|l| l.key == key) {
            return;
        }
        let cover = match song {
            Some(s) => motion::resolve(&cover_src(s, 120), window, cx),
            None => Some(None),
        };
        let Some(cover) = cover else { return };
        let pools = match cover.and_then(|c| room::rgba(&c)) {
            Some(c) => pools(&c),
            None => vec![Pool {
                // radial-gradient(90% 75% at 10% 0%, primary 0%, transparent 70%), at 20%
                art: blob([primary.r * 255., primary.g * 255., primary.b * 255.], 0.25),
                u: 0.1,
                v: 0.,
                rx: 0.63,
                ry: 0.53,
                drift: false,
            }],
        };
        let light = Light { key, pools };
        // The first light shows at once; a later one fades in over what is there.
        let old = self.light.replace(light);
        if old.is_some() {
            // A cover that comes mid-fade fades in over whichever light showed more, not over the
            // one that had barely begun.
            let early = self.before.is_some() && self.since.elapsed() < FADE / 2;
            let (keep, gone) =
                if early { (self.before.take(), old) } else { (old, self.before.take()) };
            self.before = keep;
            self.since = Instant::now();
            if let Some(gone) = gone {
                self.spent.extend(gone.pools.into_iter().map(|p| p.art));
            }
        }
    }

    /// The veil for the background `bg`, made when the theme changes.
    fn veil(&mut self, bg: Rgba) -> Arc<RenderImage> {
        let key = motion::hash([bg.r, bg.g, bg.b].map(f32::to_bits));
        if let Some((k, v)) = &self.veil {
            if *k == key {
                return v.clone();
            }
        }
        let v = veil(bg);
        if let Some((_, old)) = self.veil.replace((key, v.clone())) {
            self.spent.push(old);
        }
        v
    }
}

impl Render for Sky {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        for art in std::mem::take(&mut self.spent) {
            let _ = window.drop_image(art);
        }
        self.update_light(window, cx);
        let veil = self.veil(cx.theme().background.to_rgb());

        let fade = match self.before {
            Some(_) => (self.since.elapsed().as_secs_f32() / FADE.as_secs_f32()).min(1.),
            None => 1.,
        };
        if fade >= 1. {
            if let Some(gone) = self.before.take() {
                self.spent.extend(gone.pools.into_iter().map(|p| p.art));
            }
        } else {
            window.request_animation_frame();
        }

        // The light drifts while music plays, the header shows and the window has the focus, and
        // never under reduced motion. Its clock stands still otherwise, so it picks up where it was.
        let off = -f32::from(self.list.scroll_px_offset_for_scrollbar().y);
        let shown = off * PARALLAX < HERO_H;
        let drifting =
            self.cover && self.playing && shown && window.is_window_active() && !motion::still(cx);
        let now = Instant::now();
        if drifting {
            // At most two ticks' worth: a window that slept does not leap.
            self.clock += now.duration_since(self.at).min(TICK * 2).as_secs_f32();
            if !self.queued {
                self.queued = true;
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(TICK).await;
                    let _ = this.update(cx, |s, cx| {
                        s.queued = false;
                        cx.notify();
                    });
                })
                .detach();
            }
        }
        self.at = now;

        let clock = self.clock;
        let list = self.list.clone();
        let eased = motion::enter(cx).sample(fade);
        let pools = |l: &Option<Light>| l.iter().flat_map(|l| l.pools.clone()).collect::<Vec<_>>();
        let (under, over) = (pools(&self.before), pools(&self.light));
        // Each set is painted in its own box: a box's opacity is the only way to fade a picture.
        let layer = |pools: Vec<Pool>, list: ListState| {
            canvas(
                |_, _, _| {},
                move |b, _, window, _| {
                    let art = art_box(b, &list);
                    window.with_content_mask(Some(ContentMask { bounds: art }), |window| {
                        for (img, at) in place(&pools, art, clock) {
                            room::stretch(window, at, at, img);
                        }
                    });
                },
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full()
        };
        // What a hover copy over the header paints under itself: the light as it stands (the newer
        // set once it is the stronger), then the veil (D24).
        let base = if fade < 0.5 && !under.is_empty() { under.clone() } else { over.clone() };
        let top = {
            let list = list.clone();
            canvas(
                |_, _, _| {},
                move |b, _, window, _| {
                    let (hero, art) = (hero_box(b, &list), art_box(b, &list));
                    if hero.bottom() <= b.top() {
                        hover::BACKDROP.take();
                        return;
                    }
                    room::stretch(window, hero.intersect(&b), hero, veil.clone());
                    let mut v: Vec<_> =
                        place(&base, art, clock).into_iter().map(|(i, at)| (i, at, art)).collect();
                    v.push((veil.clone(), hero, hero));
                    hover::BACKDROP.set(v);
                },
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full()
        };
        div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .overflow_hidden()
            // The old light fades out as the new comes: its pools are see-through, so one left at
            // full strength would step away when the fade ends.
            .when(!under.is_empty(), |d| {
                d.child(
                    div()
                        .absolute()
                        .size_full()
                        .opacity(1. - eased)
                        .child(layer(under, list.clone())),
                )
            })
            .child(div().absolute().size_full().opacity(eased).child(layer(over, list)))
            .child(top)
    }
}

/// What tells two covers apart: the song and its picture.
fn cover_key(s: &Option<SongItem>) -> Option<(String, Option<String>)> {
    s.as_ref().map(|s| (s.video_id.clone(), s.thumbnail.clone()))
}

/// The header's box in the page area `b`, scrolled at `PARALLAX` of the page's speed.
fn hero_box(b: Bounds<Pixels>, list: &ListState) -> Bounds<Pixels> {
    let top = b.origin.y + list.scroll_px_offset_for_scrollbar().y * PARALLAX;
    Bounds::new(point(b.origin.x, top), size(b.size.width, px(HERO_H)))
}

/// The part of the header the light fills.
fn art_box(b: Bounds<Pixels>, list: &ListState) -> Bounds<Pixels> {
    let h = hero_box(b, list);
    Bounds::new(h.origin, size(h.size.width, px(HERO_ART)))
}

/// Where each pool is at `clock` seconds of drift, in `art` (the light's box): around its home on
/// a slow figure of its own, breathing a little. No two pools share a period, so the field never
/// repeats in a way the eye catches.
fn place(
    pools: &[Pool],
    art: Bounds<Pixels>,
    clock: f32,
) -> Vec<(Arc<RenderImage>, Bounds<Pixels>)> {
    let (w, h) = (f32::from(art.size.width), f32::from(art.size.height));
    pools
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let s = i as f32;
            let (dx, dy, grow) = if p.drift {
                (
                    0.08 * w * (TAU * clock / (31. + 6. * s) + 1.7 * s).sin(),
                    0.12 * h * (TAU * clock / (37. + 5. * s) + 2.3 * s + 0.5).sin(),
                    1. + 0.07 * (TAU * clock / (23. + 4. * s) + s).sin(),
                )
            } else {
                (0., 0., 1.)
            };
            let (hw, hh) = (p.rx * w * grow, p.ry * h * grow);
            let at = Bounds::new(
                point(art.origin.x + px(p.u * w + dx - hw), art.origin.y + px(p.v * h + dy - hh)),
                size(px(2. * hw), px(2. * hh)),
            );
            (p.art.clone(), at)
        })
        .collect()
}

/// A cover's pools: a wash of its mean colour over the whole light, then a pool for each of its
/// main colours where that colour sits on the cover, biggest first (the cover blurred at 70%,
/// melted into pools that can move).
fn pools(cover: &RgbaImage) -> Vec<Pool> {
    let colours = palette(cover);
    let total: f32 = colours.iter().map(|c| c.1).sum();
    let mut mean = [0f32; 3];
    for (c, share, ..) in &colours {
        for i in 0..3 {
            mean[i] += c[i] * share / total.max(1e-3);
        }
    }
    let flat = room::render(4, 4, |_| [mean[0], mean[1], mean[2], 0.4 * 255.]);
    let wash = Pool { art: flat, u: 0.5, v: 0.5, rx: 0.5, ry: 0.5, drift: false };
    std::iter::once(wash)
        .chain(colours.into_iter().map(|(c, share, u, v)| {
            let r = share.sqrt();
            Pool {
                art: blob(c, 0.75),
                // Kept off the very edges, where the fades would swallow them.
                u: 0.08 + 0.84 * u,
                v: 0.1 + 0.8 * v,
                rx: 0.2 + 0.3 * r,
                ry: 0.45 + 0.55 * r,
                drift: true,
            }
        }))
        .collect()
}

/// A round pool of `rgb` (0..255) at `peak` opacity in its middle, falling off smoothly to nothing
/// at its edge.
fn blob(rgb: [f32; 3], peak: f32) -> Arc<RenderImage> {
    let half = BLOB as f32 / 2.;
    room::render(BLOB, BLOB, |i| {
        let x = (i as u32 % BLOB) as f32 + 0.5 - half;
        let y = (i as u32 / BLOB) as f32 + 0.5 - half;
        let t = (x.hypot(y) / half).min(1.);
        let a = (1. - t * t).powi(2);
        [rgb[0], rgb[1], rgb[2], peak * a * 255.]
    })
}

/// The fades back to the background over the light (`HomeHero.svelte`'s two): from-background/25
/// via-background/70 to-background to-85% downwards, from-background/60 via-background/15 to
/// transparent from the left. One picture, stretched over the header.
fn veil(bg: Rgba) -> Arc<RenderImage> {
    const W: u32 = 64;
    const H: u32 = 48;
    let back = [bg.r * 255., bg.g * 255., bg.b * 255.];
    room::render(W, H, |i| {
        let u = ((i as u32 % W) as f32 + 0.5) / W as f32;
        let v = ((i as u32 / W) as f32 + 0.5) / H as f32;
        let down = if v < 0.5 { 0.25 + 0.9 * v } else { (0.7 + 0.3 * (v - 0.5) / 0.35).min(1.) };
        let left = if u < 0.5 { 0.6 - 0.9 * u } else { 0.3 * (1. - u) };
        // The last rows are the page's own colour, so the header ends without a line.
        let a = if i as u32 / W >= H - 2 { 1. } else { 1. - (1. - down) * (1. - left) };
        [back[0], back[1], back[2], a * 255.]
    })
}

/// A cover's main colours (k-means over a 24x24 copy): each with its share of the cover and the
/// mean place of its pixels (0..1), biggest first. Colours a step apart fold into one, and a speck
/// under 4% of the cover makes no pool.
fn palette(cover: &RgbaImage) -> Vec<([f32; 3], f32, f32, f32)> {
    const N: u32 = 24;
    const K: usize = 5;
    let small = image::imageops::resize(cover, N, N, FilterType::Triangle);
    let px: Vec<([f32; 3], f32, f32)> = small
        .enumerate_pixels()
        .map(|(x, y, p)| {
            let at = |d: u32| (d as f32 + 0.5) / N as f32;
            ([p[0] as f32, p[1] as f32, p[2] as f32], at(x), at(y))
        })
        .collect();
    let d = |a: &[f32; 3], b: &[f32; 3]| (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f32>();
    let nearest = |c: &[f32; 3], seeds: &[[f32; 3]]| {
        (0..seeds.len()).min_by(|&a, &b| d(c, &seeds[a]).total_cmp(&d(c, &seeds[b]))).unwrap_or(0)
    };
    // Seeds from the mean outwards, each the pixel farthest from those so far: no randomness, and
    // a small bright colour gets a seed of its own instead of being averaged away.
    let n = px.len() as f32;
    let mut seeds = vec![[0, 1, 2].map(|i| px.iter().map(|p| p.0[i]).sum::<f32>() / n)];
    while seeds.len() < K {
        let far = px.iter().max_by(|a, b| {
            let m = |p: &[f32; 3]| seeds.iter().map(|s| d(p, s)).fold(f32::MAX, f32::min);
            m(&a.0).total_cmp(&m(&b.0))
        });
        match far {
            Some(p) if !seeds.contains(&p.0) => seeds.push(p.0),
            _ => break,
        }
    }
    let mut groups = Vec::new();
    for _ in 0..8 {
        groups = vec![([0f32; 3], 0f32, 0f32, 0f32); seeds.len()];
        for (c, x, y) in &px {
            let g = &mut groups[nearest(c, &seeds)];
            for i in 0..3 {
                g.0[i] += c[i];
            }
            (g.1, g.2, g.3) = (g.1 + 1., g.2 + x, g.3 + y);
        }
        for (s, g) in seeds.iter_mut().zip(&groups) {
            if g.1 > 0. {
                *s = g.0.map(|v| v / g.1);
            }
        }
    }
    let mut out: Vec<([f32; 3], f32, f32, f32)> = Vec::new();
    let mut found: Vec<_> = seeds
        .iter()
        .zip(&groups)
        .filter(|(_, g)| g.1 > 0.)
        .map(|(s, g)| (*s, g.1, g.2 / g.1, g.3 / g.1))
        .collect();
    found.sort_by(|a, b| b.1.total_cmp(&a.1));
    for (c, count, x, y) in found {
        match out.iter_mut().find(|o| d(&o.0, &c) < 36f32.powi(2)) {
            Some(o) => {
                let w = o.1 + count;
                o.0 = [0, 1, 2].map(|i| (o.0[i] * o.1 + c[i] * count) / w);
                (o.2, o.3) = ((o.2 * o.1 + x * count) / w, (o.3 * o.1 + y * count) / w);
                o.1 = w;
            }
            None => out.push((c, count, x, y)),
        }
    }
    out.retain(|o| o.1 / n >= 0.04);
    out.iter_mut().for_each(|o| o.1 /= n);
    out.sort_by(|a, b| b.1.total_cmp(&a.1));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alpha(img: &RenderImage, x: u32, y: u32) -> u8 {
        let w = img.size(0).width.0 as u32;
        img.as_bytes(0).unwrap()[((y * w + x) * 4 + 3) as usize]
    }

    #[test]
    fn a_cover_of_two_colours_makes_two_pools_where_they_sit() {
        // Red over the top quarter, blue below.
        let cover = RgbaImage::from_fn(64, 64, |_, y| {
            image::Rgba(if y < 16 { [230, 20, 20, 255] } else { [20, 40, 220, 255] })
        });
        let p = palette(&cover);
        assert_eq!(p.len(), 2, "{p:?}");
        let (blue, red) = (&p[0], &p[1]);
        assert!(blue.0[2] > 180. && red.0[0] > 180., "{p:?}");
        assert!((blue.1 - 0.75).abs() < 0.08 && (red.1 - 0.25).abs() < 0.08, "{p:?}");
        // Red is up top, blue lower down.
        assert!(red.3 < 0.2 && blue.3 > 0.5, "{p:?}");
        // A wash and a pool each.
        assert_eq!(pools(&cover).len(), 3);
    }

    #[test]
    fn a_grey_speck_makes_no_pool_of_its_own() {
        let cover = RgbaImage::from_fn(48, 48, |x, y| {
            image::Rgba(if x < 2 && y < 2 { [250, 250, 250, 255] } else { [30, 30, 30, 255] })
        });
        assert_eq!(palette(&cover).len(), 1);
    }

    #[test]
    fn a_pool_fades_to_nothing_at_its_edge_and_the_veil_ends_on_the_background() {
        let b = blob([255., 0., 0.], 0.75);
        assert_eq!(alpha(&b, 0, 0), 0);
        assert!(alpha(&b, BLOB / 2, BLOB / 2) > 180);
        let v = veil(Rgba { r: 0.1, g: 0.1, b: 0.1, a: 1. });
        let h = v.size(0).height.0 as u32;
        assert_eq!(alpha(&v, 30, h - 1), 255);
        // Near the top right it lets most of the light through.
        assert!(alpha(&v, 60, 1) < 100);
    }

    #[test]
    fn pools_wander_around_their_homes_and_stay_put_when_still() {
        let art = Bounds::new(point(px(0.), px(0.)), size(px(1000.), px(HERO_ART)));
        let pool = |drift| Pool { art: blob([0.; 3], 1.), u: 0.5, v: 0.5, rx: 0.2, ry: 0.4, drift };
        let pools = vec![pool(true), pool(false)];
        let a = place(&pools, art, 0.);
        let b = place(&pools, art, 7.);
        assert_ne!(a[0].1, b[0].1);
        assert_eq!(a[1].1, b[1].1);
        // Never more than its drift and breath away from home.
        let centre = b[0].1.center();
        assert!((f32::from(centre.x) - 500.).abs() <= 80.5, "{centre:?}");
        assert!((f32::from(centre.y) - HERO_ART / 2.).abs() <= 0.12 * HERO_ART + 0.5);
    }
}
