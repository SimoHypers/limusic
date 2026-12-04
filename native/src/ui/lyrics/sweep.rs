//! How a sung line is drawn (`lyricmotion.ts`, `.lyric-held` and `.lyric-halo` in layout.css).
//!
//! A run of words is one text, laid out the same whether its line is being sung or not, so a change
//! of line moves no word (the web keeps its word boxes for the same reason). On the line being sung
//! the text takes each word's colour in place. The word being sung and a held note's letters are
//! left clear in it and painted over it, glyph by glyph, at the positions that text's own layout
//! gave them: lit up to the singer with a soft edge, one device pixel column at a time, and a held
//! letter cresting by being painted larger about its centre. A held note's halo is its letters'
//! outlines blurred into an SVG mask (a text shadow, which GPUI lacks), painted under the text.
//! Everything is a function of the song's clock, so none of it keeps state.

use std::cell::RefCell;
use std::collections::HashMap;
use std::fmt::Write as _;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    canvas, div, point, prelude::*, px, size, svg, App, Bounds, ContentMask, FontId, GlyphId,
    HighlightStyle, Hsla, LineLayout, Pixels, Point, Rgba, SharedString, StyledText, TextAlign,
    TextLayout, Transformation, TransformationMatrix, Window, WrapBoundary,
};
use gpui_base::Easing;
use limusic_core::lyrics::LyricWord;

use super::voices::{join, letters};
use crate::theme;

/// The soft edge of the sweep, in em (`FEATHER`).
const FEATHER: f32 = 0.5;
/// A held letter's crest (`lyric-held`: 0.9 s, up 0.12 em and 12% larger at 40%).
const CREST_MS: f64 = 900.;
const CREST: f32 = 0.12;
/// A held note's halo builds over 0.3 s per letter and lets go over 1.2 s, 150 ms after the note.
const HALO_IN_MS: f64 = 300.;
const HALO_OUT_MS: f64 = 1200.;
const HALO_HOLD_MS: f64 = 150.;
/// The pulse of an instrumental break's note (`note-pulse`, 1.6 s).
const PULSE_MS: f64 = 1600.;

/// The colours, curves and face a run of words is drawn with.
pub struct Ink {
    pub dim: Hsla,
    pub lit: Hsla,
    /// Held notes glow: dark themes only, on a light one a glow is a dark smudge.
    pub dark: bool,
    /// Reduced motion: nothing crests or pulses.
    pub still: bool,
    /// `lyric-held`'s `cubic-bezier(0.3, 0.7, 0.4, 1)`.
    pub crest: Easing,
    /// CSS `ease-out` (the halo's fades) and `ease-in-out` (the note's pulse).
    pub ease_out: Easing,
    pub in_out: Easing,
    /// The heading family, whose outlines the halo is drawn from.
    pub family: SharedString,
}

impl Ink {
    pub fn new(dim: Hsla, lit: Hsla, dark: bool, still: bool) -> Self {
        let curve = |a, b, c, d| Easing::cubic_bezier(a, b, c, d).expect("a valid curve");
        Ink {
            dim,
            lit,
            dark,
            still,
            crest: curve(0.3, 0.7, 0.4, 1.),
            ease_out: curve(0., 0., 0.58, 1.),
            in_out: curve(0.42, 0., 0.58, 1.),
            family: theme::heading(),
        }
    }
}

/// A font size on a 1/20 px grid. GPUI keeps every size it rasterizes a glyph at for good (its
/// atlas never drops a glyph), so a size that eases continuously would grow it every frame.
pub fn quantize(size: f32) -> f32 {
    (size * 20.).round() / 20.
}

/// `a` mixed toward `b` by `t` in Oklab, as CSS `color-mix(in oklab, ...)` does.
pub fn oklab_mix(a: Hsla, b: Hsla, t: f32) -> Hsla {
    fn lin(c: f32) -> f32 {
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    }
    fn gam(c: f32) -> f32 {
        let c = c.clamp(0., 1.);
        if c <= 0.0031308 {
            c * 12.92
        } else {
            1.055 * c.powf(1. / 2.4) - 0.055
        }
    }
    fn lab(c: Rgba) -> [f32; 3] {
        let (r, g, b) = (lin(c.r), lin(c.g), lin(c.b));
        let l = (0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b).cbrt();
        let m = (0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b).cbrt();
        let s = (0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b).cbrt();
        [
            0.2104542553 * l + 0.7936177850 * m - 0.0040720468 * s,
            1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s,
            0.0259040371 * l + 0.7827717662 * m - 0.8086757660 * s,
        ]
    }
    let (x, y) = (lab(a.into()), lab(b.into()));
    let [ll, aa, bb] = [0, 1, 2].map(|i| x[i] + (y[i] - x[i]) * t);
    let l = (ll + 0.3963377774 * aa + 0.2158037573 * bb).powi(3);
    let m = (ll - 0.1055613458 * aa - 0.0638541728 * bb).powi(3);
    let s = (ll - 0.0894841775 * aa - 1.2914855480 * bb).powi(3);
    Rgba {
        r: gam(4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s),
        g: gam(-1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s),
        b: gam(-0.0041960863 * l - 0.7034186147 * m + 1.7076147010 * s),
        a: 1.,
    }
    .into()
}

/// How far through `w` the singer is at `ms`, 0 to 1.
pub fn progress(w: &LyricWord, ms: f64) -> f32 {
    let (start, end) = (w.start_ms as f64, w.end_ms as f64);
    if end <= start {
        return if ms >= start { 1. } else { 0. };
    }
    ((ms - start) / (end - start)).clamp(0., 1.) as f32
}

/// The words of a line are being sung, or a held note in them still crests or glows: the line
/// needs every frame.
pub fn busy(words: &[LyricWord], ms: f64) -> bool {
    let (Some(a), Some(b)) = (words.first(), words.last()) else { return false };
    let tail =
        if words.iter().any(|w| letters(w).is_some()) { HALO_HOLD_MS + HALO_OUT_MS } else { 50. };
    ms >= a.start_ms as f64 - 50. && ms <= b.end_ms as f64 + tail
}

/// How far into its crest a held letter is at `ms`: 0 to 1 at 40% and back to 0, on the crest's
/// curve each way, or None outside it.
fn crest(letter: &LyricWord, ms: f64, ink: &Ink) -> Option<f32> {
    let e = ms - letter.start_ms as f64;
    if ink.still || !(0. ..CREST_MS).contains(&e) {
        return None;
    }
    let t = (e / CREST_MS) as f32;
    Some(if t < 0.4 { ink.crest.sample(t / 0.4) } else { 1. - ink.crest.sample((t - 0.4) / 0.6) })
}

/// How lit a held letter's halo is at `ms`: in over 0.3 s from when the letter is reached, then
/// out over 1.2 s from a moment after the whole note ends, from wherever it had got to (the CSS
/// transitions of `.lyric-halo > span`).
fn halo(letter: &LyricWord, note: &LyricWord, ms: f64, ink: &Ink) -> f32 {
    let up =
        |at: f64| ink.ease_out.sample(((at - letter.start_ms as f64) / HALO_IN_MS).min(1.) as f32);
    if ms < letter.start_ms as f64 {
        return 0.;
    }
    let off = note.end_ms as f64 + HALO_HOLD_MS;
    if ms <= off {
        return up(ms);
    }
    up(off) * (1. - ink.ease_out.sample(((ms - off) / HALO_OUT_MS).min(1.) as f32))
}

/// A span of the text painted over it: a word being sung, or a held letter.
struct Over {
    range: Range<usize>,
    /// How far the singer is through it, and how far into its crest (0 for none).
    p: f32,
    crest: f32,
    /// A right-to-left word fills from the right.
    rtl: bool,
}

/// A held letter's halo under the text.
struct Glow {
    range: Range<usize>,
    letter: char,
    t: f32,
}

/// A run of words at `ms`, wrapping only between words. `sung`: its line is being sung, so its
/// words sweep; off it they take the line's colour. `glow`: its held notes keep their halo (the
/// line being sung and the one before, which lets go of it).
pub fn run(words: &[&LyricWord], ms: f64, sung: bool, glow: bool, ink: &Ink) -> gpui::Div {
    let (text, ranges) = join(words);
    let tint = |c: Hsla| HighlightStyle { color: Some(c), ..Default::default() };
    let clear = gpui::transparent_black();
    let mut marks = Vec::new();
    let mut over = Vec::new();
    let mut under = Vec::new();
    for (w, r) in words.iter().zip(&ranges) {
        let rtl = super::is_rtl(&w.text);
        let held = if sung || glow { letters(w) } else { None };
        let Some(held) = held else {
            if sung {
                let p = progress(w, ms);
                if p > 0. && p < 1. {
                    marks.push((r.clone(), tint(clear)));
                    over.push(Over { range: r.clone(), p, crest: 0., rtl });
                } else {
                    marks.push((r.clone(), tint(if p >= 1. { ink.lit } else { ink.dim })));
                }
            }
            continue;
        };
        let mut at = r.start;
        for l in &held {
            let lr = at..at + l.text.len();
            at = lr.end;
            if glow && ink.dark {
                let t = halo(l, w, ms, ink);
                if let Some(letter) = l.text.chars().next().filter(|_| t > 0.) {
                    under.push(Glow { range: lr.clone(), letter, t });
                }
            }
            if !sung {
                continue;
            }
            let p = progress(l, ms);
            match crest(l, ms, ink) {
                Some(k) => {
                    marks.push((lr.clone(), tint(clear)));
                    over.push(Over { range: lr, p, crest: k, rtl });
                }
                None if p > 0. && p < 1. => {
                    marks.push((lr.clone(), tint(clear)));
                    over.push(Over { range: lr, p, crest: 0., rtl });
                }
                None => marks.push((lr, tint(if p >= 1. { ink.lit } else { ink.dim }))),
            }
        }
    }
    let text = StyledText::new(text).with_highlights(marks);
    let layout = text.layout().clone();
    let mut el = div().relative();
    if !under.is_empty() {
        let (layout, family, lit) = (layout.clone(), ink.family.clone(), ink.lit);
        el = el.child(
            canvas(
                |_, _, _| {},
                move |_, _, window, cx| paint_halo(&layout, &under, &family, lit, window, cx),
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        );
    }
    el = el.child(text);
    if !over.is_empty() {
        let (dim, lit) = (ink.dim, ink.lit);
        el = el.child(
            canvas(
                |_, _, _| {},
                move |_, _, window, _| paint_over(&layout, &over, dim, lit, window),
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        );
    }
    el
}

/// One glyph as the text painted it: its pen position on the baseline, the top of its row, and its
/// advance.
struct Glyph {
    at: Point<Pixels>,
    top: Pixels,
    adv: Pixels,
    font: FontId,
    id: GlyphId,
    index: usize,
}

/// Where `layout` put each of its glyphs, as GPUI's own `paint_line` works it out (wrapping and
/// alignment included), with its font size and row height.
fn glyphs(layout: &TextLayout, align: TextAlign) -> (Vec<Glyph>, Pixels, Pixels) {
    let b = layout.bounds();
    let lh = layout.line_height();
    let mut out = Vec::new();
    let mut font_size = px(0.);
    let mut y = b.origin.y;
    for wl in layout.line_layouts() {
        let lay = &wl.unwrapped_layout;
        font_size = lay.font_size;
        let pad = (lh - lay.ascent - lay.descent) / 2.;
        let flat: Vec<_> = lay
            .runs
            .iter()
            .enumerate()
            .flat_map(|(ri, r)| {
                r.glyphs.iter().enumerate().map(move |(gi, g)| (ri, gi, r.font_id, g))
            })
            .collect();
        let mut wraps = wl.wrap_boundaries.iter().peekable();
        let mut x = aligned_x(b.origin.x, b.size.width, px(0.), align, lay, wraps.peek().copied());
        let mut prev = px(0.);
        for (n, &(ri, gi, font, g)) in flat.iter().enumerate() {
            x += g.position.x - prev;
            if wraps.peek().is_some_and(|w| w.run_ix == ri && w.glyph_ix == gi) {
                wraps.next();
                x = aligned_x(
                    b.origin.x,
                    b.size.width,
                    g.position.x,
                    align,
                    lay,
                    wraps.peek().copied(),
                );
                y += lh;
            }
            prev = g.position.x;
            let next = flat.get(n + 1).map_or(lay.width, |(_, _, _, h)| h.position.x);
            out.push(Glyph {
                at: point(x, y + pad + lay.ascent + g.position.y),
                top: y,
                adv: next - g.position.x,
                font,
                id: g.id,
                index: g.index,
            });
        }
        y += lh;
    }
    (out, font_size, lh)
}

/// GPUI's `aligned_origin_x`: where a row starts.
fn aligned_x(
    x: Pixels,
    width: Pixels,
    row_start: Pixels,
    align: TextAlign,
    lay: &LineLayout,
    wrap: Option<&WrapBoundary>,
) -> Pixels {
    let end = wrap.map_or(lay.width, |w| lay.runs[w.run_ix].glyphs[w.glyph_ix].position.x);
    let row = end - row_start;
    match align {
        TextAlign::Left => x,
        TextAlign::Center => (x * 2. + width - row) / 2.,
        TextAlign::Right => x + width - row,
    }
}

/// The words being sung and the cresting letters, over the text that left them clear.
fn paint_over(layout: &TextLayout, jobs: &[Over], dim: Hsla, lit: Hsla, window: &mut Window) {
    let (gs, font_size, lh) = glyphs(layout, window.text_style().text_align);
    let size = f32::from(font_size);
    let (dim, lit) = (Rgba::from(dim), Rgba::from(lit));
    for job in jobs {
        let mine: Vec<&Glyph> = gs.iter().filter(|g| job.range.contains(&g.index)).collect();
        let Some(first) = mine.first() else { continue };
        let x0 = mine.iter().map(|g| f32::from(g.at.x)).fold(f32::INFINITY, f32::min);
        let x1 = mine.iter().map(|g| f32::from(g.at.x + g.adv)).fold(f32::NEG_INFINITY, f32::max);
        let (w, f, p) = (x1 - x0, FEATHER * size, job.p);
        // 0 lit, 1 dim: the lit stop one feather before the singer at the start, the dim one a
        // feather after at the end, so the edge is always a feather wide (`sweep` in lyricmotion.ts).
        let level = |x: f32| {
            let t = if job.rtl {
                ((x1 - p * w + (1. - p) * f) - x) / f
            } else {
                (x - (x0 + p * w - (1. - p) * f)) / f
            };
            t.clamp(0., 1.)
        };
        // The crest grows the letter about its centre and lifts it; its neighbours stay put.
        let grow = quantize(size * (1. + CREST * job.crest)) / size;
        let lift = CREST * job.crest * size;
        let (cx, cy) = ((x0 + x1) / 2., f32::from(first.top + lh / 2.));
        for g in mine {
            let at = point(
                px(cx + (f32::from(g.at.x) - cx) * grow),
                px(cy + (f32::from(g.at.y) - cy) * grow - lift),
            );
            // Its ink can reach a little past its advance (bold overhangs).
            let reach = 0.25 * size;
            let span = [f32::from(g.at.x) - reach, f32::from(g.at.x + g.adv) + reach]
                .map(|x| cx + (x - cx) * grow);
            let rows = (f32::from(at.y) - 1.4 * size * grow, f32::from(at.y) + 0.6 * size * grow);
            // The gradient's own interpolation: sRGB, as a CSS gradient between two colours.
            let tone = |t: f32| -> Hsla {
                let mix = |a: f32, b: f32| a + (b - a) * t;
                Rgba { r: mix(lit.r, dim.r), g: mix(lit.g, dim.g), b: mix(lit.b, dim.b), a: 1. }
                    .into()
            };
            let glyph = (at, g.font, g.id, px(size * grow));
            columns(window, glyph, span, rows, |x| level(cx + (x - cx) / grow), tone);
        }
    }
}

/// Paints a glyph across `span` one device pixel column at a time where `level` (0 lit, 1 dim)
/// changes inside it, and in one piece where it holds, so a gradient across a glyph is as smooth
/// as the screen allows. Each column is painted once: copies stacked over each other would
/// thicken the glyph's antialiased edge.
fn columns(
    window: &mut Window,
    (at, font, id, font_size): (Point<Pixels>, FontId, GlyphId, Pixels),
    span: [f32; 2],
    rows: (f32, f32),
    level: impl Fn(f32) -> f32,
    tone: impl Fn(f32) -> Hsla,
) {
    let sf = window.scale_factor();
    let x = |c: i32| c as f32 / sf;
    let t_at = |c: i32| level(x(c) + 0.5 / sf);
    let (mut col, end) = ((span[0] * sf).floor() as i32, (span[1] * sf).ceil() as i32);
    while col < end {
        let t = t_at(col);
        let mut stop = col + 1;
        if t <= 0. || t >= 1. {
            while stop < end && t_at(stop) == t {
                stop += 1;
            }
        }
        let mask =
            Bounds::from_corners(point(px(x(col)), px(rows.0)), point(px(x(stop)), px(rows.1)));
        let color = tone(t);
        window.with_content_mask(Some(ContentMask { bounds: mask }), |w| {
            let _ = w.paint_glyph(at, font, id, font_size, color);
        });
        col = stop;
    }
}

/// Each glowing letter's halo, under the text.
fn paint_halo(
    layout: &TextLayout,
    glows: &[Glow],
    family: &SharedString,
    lit: Hsla,
    window: &mut Window,
    cx: &mut App,
) {
    let (gs, font_size, _) = glyphs(layout, window.text_style().text_align);
    for g in glows {
        let Some(gl) = gs.iter().find(|x| g.range.contains(&x.index)) else { continue };
        let Some(m) = halo_mask(family, f32::from(font_size), g.letter) else { continue };
        let bounds =
            Bounds::new(point(gl.at.x - px(m.left), gl.at.y - px(m.top)), size(px(m.w), px(m.h)));
        let unit = TransformationMatrix::unit();
        let _ = window.paint_svg(bounds, m.key.clone(), Some(&m.svg), unit, lit.opacity(g.t), cx);
    }
}

/// A letter's halo: its outline blurred as `.lyric-halo`'s text shadows are (0.18 em at 55% over
/// 0.55 em at 30%; a CSS blur radius is two standard deviations), with where its pen sits in it.
struct Mask {
    key: SharedString,
    svg: Arc<[u8]>,
    left: f32,
    top: f32,
    w: f32,
    h: f32,
}

thread_local! {
    /// Built once per face, whole-pixel size and letter (a blur hides the rounding); GPUI's atlas
    /// keeps the rasters.
    static MASKS: RefCell<HashMap<(SharedString, u32, char), Option<Rc<Mask>>>> =
        RefCell::new(HashMap::new());
}

fn halo_mask(family: &SharedString, size: f32, letter: char) -> Option<Rc<Mask>> {
    let size = size.round().max(1.);
    MASKS.with(|m| {
        m.borrow_mut()
            .entry((family.clone(), size as u32, letter))
            .or_insert_with(|| outline_mask(family, size, letter).map(Rc::new))
            .clone()
    })
}

fn outline_mask(family: &str, size: f32, letter: char) -> Option<Mask> {
    let face = ttf_parser::Face::parse(theme::bold_face(family), 0).ok()?;
    let id = face.glyph_index(letter)?;
    let s = size / face.units_per_em() as f32;
    let (near, far) = (0.09 * size, 0.275 * size);
    let margin = (far * 3.).ceil();
    let asc = face.ascender() as f32 * s;
    let desc = -(face.descender() as f32) * s;
    let adv = face.glyph_hor_advance(id).unwrap_or(0) as f32 * s;
    let (w, h) = ((adv + 2. * margin).ceil(), (asc + desc + 2. * margin).ceil());
    let mut path = Outline { d: String::new(), s, x: margin, y: margin + asc };
    face.outline_glyph(id, &mut path)?;
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 {w} {h}"><filter id="h" filterUnits="userSpaceOnUse" x="0" y="0" width="{w}" height="{h}"><feGaussianBlur in="SourceAlpha" stdDeviation="{far}" result="f"/><feComponentTransfer in="f" result="fa"><feFuncA type="linear" slope="0.3"/></feComponentTransfer><feGaussianBlur in="SourceAlpha" stdDeviation="{near}" result="n"/><feComponentTransfer in="n" result="na"><feFuncA type="linear" slope="0.55"/></feComponentTransfer><feMerge><feMergeNode in="fa"/><feMergeNode in="na"/></feMerge></filter><path filter="url(#h)" d="{}"/></svg>"#,
        path.d
    );
    Some(Mask {
        key: format!("lyric-halo/{family}/{size}/{letter}").into(),
        svg: svg.into_bytes().into(),
        left: margin,
        top: margin + asc,
        w,
        h,
    })
}

/// A glyph outline as SVG path data, scaled from font units with the baseline at `y`.
struct Outline {
    d: String,
    s: f32,
    x: f32,
    y: f32,
}

impl Outline {
    fn pt(&mut self, x: f32, y: f32) {
        let _ = write!(self.d, " {:.2} {:.2}", self.x + x * self.s, self.y - y * self.s);
    }
}

impl ttf_parser::OutlineBuilder for Outline {
    fn move_to(&mut self, x: f32, y: f32) {
        self.d.push('M');
        self.pt(x, y);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.d.push('L');
        self.pt(x, y);
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        self.d.push('Q');
        self.pt(x1, y1);
        self.pt(x, y);
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        self.d.push('C');
        self.pt(x1, y1);
        self.pt(x2, y2);
        self.pt(x, y);
    }
    fn close(&mut self) {
        self.d.push('Z');
    }
}

/// An instrumental break's note, `side` square, drawn at the line's `scale`. On the line being
/// played it pulses, larger and brighter and back (`note-pulse`), on the song's clock so a pause
/// holds it. Scaled on the GPU from a soft raster while it moves (D28).
pub fn note(side: f32, color: Hsla, scale: f32, pulse_since: Option<f64>, ink: &Ink) -> gpui::Div {
    let (grow, alpha) = match pulse_since.filter(|_| !ink.still) {
        Some(e) => {
            let t = (e.rem_euclid(PULSE_MS) / PULSE_MS) as f32;
            let k = if t < 0.5 {
                ink.in_out.sample(t * 2.)
            } else {
                1. - ink.in_out.sample(t * 2. - 1.)
            };
            (1. + 0.18 * k, 0.55 + 0.45 * k)
        }
        None => (1., 1.),
    };
    let moving = pulse_since.is_some() || (scale - 1.).abs() > 1e-3 && (scale - 0.96).abs() > 1e-3;
    let path = if moving { "soft/icons/MusicNote01Icon.svg" } else { "icons/MusicNote01Icon.svg" };
    let s = scale * grow;
    div().size(px(side)).flex_none().child(
        svg()
            .path(path)
            .size(px(side))
            .with_transformation(Transformation::scale(size(s, s)))
            .text_color(color.opacity(alpha)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ink() -> Ink {
        let mut ink = Ink::new(gpui::black(), gpui::white(), true, false);
        ink.family = "IBM Plex Sans".into();
        ink
    }

    #[test]
    fn crest_and_halo_follow_the_clock() {
        let ink = ink();
        let l = LyricWord { text: "o".into(), start_ms: 1000, end_ms: 1300, bg: false };
        let note = LyricWord { text: "oh".into(), start_ms: 1000, end_ms: 2000, bg: false };
        assert_eq!(crest(&l, 900., &ink), None);
        assert!((crest(&l, 1360., &ink).unwrap() - 1.).abs() < 1e-3, "the peak at 40%");
        assert_eq!(crest(&l, 1900., &ink), None);
        assert_eq!(halo(&l, &note, 999., &ink), 0.);
        assert_eq!(halo(&l, &note, 1500., &ink), 1.);
        let going = halo(&l, &note, 2150. + 600., &ink);
        assert!(going > 0. && going < 0.5, "letting go, ease-out: {going}");
        assert_eq!(halo(&l, &note, 2150. + 1200., &ink), 0.);
        assert!(busy(&[note.clone()], 3000.) && !busy(&[note], 3400.));
    }

    #[test]
    fn dim_is_mixed_in_oklab() {
        // The web's DIM between white and near-black: Oklab lands darker than an sRGB mix would.
        let bg: Hsla = Rgba { r: 0.05, g: 0.05, b: 0.05, a: 1. }.into();
        let dim = Rgba::from(oklab_mix(gpui::white(), bg, 0.45));
        assert!((dim.r - 0.53).abs() < 0.01 && (dim.r - dim.b).abs() < 1e-3, "{dim:?}");
        assert_eq!(quantize(19.237), 19.25);
    }

    #[test]
    fn a_halo_is_its_letter_blurred() {
        let m = outline_mask("IBM Plex Sans", 20., 'o').expect("a mask");
        let svg = std::str::from_utf8(&m.svg).unwrap();
        assert!(svg.contains("feGaussianBlur") && svg.contains("<path"), "{svg}");
        assert!(m.left >= 16. && m.top > m.left && m.w > 2. * m.left);
        assert!(outline_mask("IBM Plex Sans", 20., ' ').is_none(), "nothing to glow");
    }
}
