//! How a sung line is drawn (`lyricmotion.ts`, `.lyric-held` and `.lyric-halo` in layout.css).
//!
//! A run of words is one text, laid out the same whether its line is being sung or not, so a change
//! of line moves no word (the web keeps its word boxes for the same reason). On the line being sung
//! the text takes each word's colour in place. The word being sung and a held note's letters are
//! left clear in it and painted over it, glyph by glyph, at the positions that text's own layout
//! gave them: lit up to the singer with a soft edge, one device pixel column at a time. A held
//! letter crests as its outline moved and grown on the GPU, so it travels by fractions of a pixel
//! as the web's layer does. A held note's halo is each letter's outline blurred into a picture in
//! the text's colour (a text shadow, which GPUI lacks), faded on its own and painted under the
//! text.
//! Everything is a function of the song's clock, so none of it keeps state.

use std::cell::RefCell;
use std::collections::HashMap;
use std::fmt::Write as _;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    canvas, div, point, prelude::*, px, size, svg, App, Bounds, ContentMask, Corners, FontFeatures,
    FontId, FontWeight, GlyphId, HighlightStyle, Hsla, LineLayout, Pixels, Point, RenderImage,
    Rgba, ScaledPixels, SharedString, StyledText, TextAlign, TextLayout, Transformation,
    TransformationMatrix, Window, WrapBoundary,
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
    /// Whole words: each lights over this many ms from when it is reached, on `ease_out`, in place
    /// of the sweep, and no held note crests or glows ("Word" highlight, and guessed timings).
    pub fade: Option<f64>,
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
            fade: None,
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

/// The words of a line are being sung, a word still fades in, or a held note in them still
/// crests or glows: the line needs every frame.
pub fn busy(words: &[LyricWord], ms: f64, ink: &Ink) -> bool {
    let Some(a) = words.first() else { return false };
    // The last to end, not the last listed: background vocals can outlast the lead.
    let end = words.iter().map(|w| w.end_ms).max().unwrap_or(a.end_ms);
    let tail = match ink.fade {
        Some(fade) => fade.max(50.),
        None if words.iter().any(|w| letters(w).is_some()) => HALO_HOLD_MS + HALO_OUT_MS,
        None => 50.,
    };
    until_busy(words, ms).is_none() && ms <= end as f64 + tail
}

/// How many song ms until `words` start to be [`busy`], if they have yet to: a run asks for no
/// frames before then, and the position ticks redraw nothing, so it has to wake itself.
pub fn until_busy(words: &[LyricWord], ms: f64) -> Option<f64> {
    let start = words.first()?.start_ms as f64 - 50.;
    (ms < start).then(|| start - ms)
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

/// How one span of the run's text is drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Show {
    /// Sung: the lit ink.
    Lit,
    /// Not reached yet: the dim ink.
    Dim,
    /// A whole word lighting: the dim ink mixed this far toward the lit one.
    Tint(f32),
    /// Being sung: left clear, and painted over lit up to the singer by `p`.
    Sweep(f32),
    /// A held letter cresting: left clear, and painted over as its own outline moving, `k` into the
    /// crest.
    Crest(f32, char),
}

/// A stretch of the run's text and how it is drawn.
struct Span {
    range: Range<usize>,
    show: Show,
    /// A right-to-left word fills from the right.
    rtl: bool,
}

/// A span of the text painted over it: a word being sung, or a held letter.
struct Over {
    range: Range<usize>,
    /// How far the singer is through it.
    p: f32,
    /// A held letter cresting: how far into its crest (0 to 1 and back), and the letter.
    crest: Option<(f32, char)>,
    /// A right-to-left word fills from the right.
    rtl: bool,
}

/// A held letter's halo under the text.
struct Glow {
    range: Range<usize>,
    letter: char,
}

/// What a word not split into letters shows at `ms`.
fn inked(w: &LyricWord, ms: f64, ink: &Ink) -> Show {
    if let Some(fade) = ink.fade {
        let t = ((ms - w.start_ms as f64) / fade.max(1.)).clamp(0., 1.) as f32;
        return match t {
            t if t >= 1. => Show::Lit,
            t if t <= 0. => Show::Dim,
            t => Show::Tint(ink.ease_out.sample(t)),
        };
    }
    let p = progress(w, ms);
    match p > 0. && p < 1. {
        true => Show::Sweep(p),
        false if p >= 1. => Show::Lit,
        false => Show::Dim,
    }
}

/// What one of a held word's letters shows at `ms`.
fn lettered(l: &LyricWord, ms: f64, ink: &Ink) -> Show {
    let p = progress(l, ms);
    let letter = l.text.chars().next();
    // A letter with a combining mark sweeps as shaped text: the crest draws one character.
    let single = l.text.chars().nth(1).is_none();
    match crest(l, ms, ink).zip(letter.filter(|_| single)) {
        Some((k, c)) => Show::Crest(k, c),
        None if p > 0. && p < 1. => Show::Sweep(p),
        None if p >= 1. => Show::Lit,
        None => Show::Dim,
    }
}

/// The text a run of words is laid out as, every span of it in order, and the held letters' halos.
/// A span covers the words' own bytes and nothing of the spaces between them: what is left out
/// takes the line's colour.
fn spans(
    words: &[&LyricWord],
    ms: f64,
    sung: bool,
    glow: bool,
    ink: &Ink,
) -> (String, Vec<Span>, Vec<(Glow, f32)>) {
    let (text, ranges) = join(words);
    let mut out = Vec::new();
    let mut under = Vec::new();
    for (w, r) in words.iter().zip(&ranges) {
        let rtl = gpui::reads_right_to_left(&w.text);
        let held = if (sung || glow) && ink.fade.is_none() { letters(w) } else { None };
        let Some(held) = held else {
            if sung {
                out.push(Span { range: r.clone(), show: inked(w, ms, ink), rtl });
            }
            continue;
        };
        let mut at = r.start;
        for l in &held {
            let range = at..at + l.text.len();
            at = range.end;
            if glow && ink.dark {
                let t = halo(l, w, ms, ink);
                if let Some(letter) = l.text.chars().next().filter(|_| t > 0.) {
                    under.push((Glow { range: range.clone(), letter }, t));
                }
            }
            if sung {
                out.push(Span { range, show: lettered(l, ms, ink), rtl });
            }
        }
    }
    (text, out, under)
}

/// A run of words at `ms`, wrapping only between words, in a face of `weight`. `sung`: its line
/// is being sung, so its words sweep; off it they take the line's colour. `glow`: its held notes
/// keep their halo (the line being sung and the one before, which lets go of it).
pub fn run(
    words: &[&LyricWord],
    ms: f64,
    sung: bool,
    glow: bool,
    weight: FontWeight,
    ink: &Ink,
) -> gpui::Div {
    let (text, spans, under) = spans(words, ms, sung, glow, ink);
    let tint = |c: Hsla| HighlightStyle { color: Some(c), ..Default::default() };
    let mut marks = Vec::new();
    let mut over = Vec::new();
    for s in &spans {
        match s.show {
            Show::Lit => marks.push((s.range.clone(), tint(ink.lit))),
            Show::Dim => marks.push((s.range.clone(), tint(ink.dim))),
            Show::Tint(t) => marks.push((s.range.clone(), tint(oklab_mix(ink.dim, ink.lit, t)))),
            Show::Sweep(p) => {
                marks.push((s.range.clone(), clear()));
                over.push(Over { range: s.range.clone(), p, crest: None, rtl: s.rtl });
            }
            Show::Crest(k, letter) => {
                marks.push((s.range.clone(), clear()));
                // Sung: a crest starts at the letter. The colour is the outline's, and the one
                // glyph it falls back to is lit.
                let crest = Some((k, letter));
                over.push(Over { range: s.range.clone(), p: 1., crest, rtl: s.rtl });
            }
        }
    }
    let text = StyledText::new(text).with_highlights(marks);
    let layout = text.layout().clone();
    // The sweep repaints glyphs by their byte ranges (`paint_over`): a ligature glyph (`fi` in
    // most faces) spans two letters' ranges, so the second letter's job finds no glyph in its
    // range and vanishes. Shape without ligatures so every letter keeps its own glyph.
    let mut el = div().relative().font_features(FontFeatures(Arc::new(vec![
        ("liga".to_string(), 0),
        ("calt".to_string(), 0),
    ])));
    // Each letter's halo is a layer of its own, so its opacity fades it alone (`.lyric-halo >
    // span`), under the text.
    for (g, t) in under {
        let (layout, lit, fam) = (layout.clone(), ink.lit, ink.family.clone());
        el = el.child(
            div().absolute().top_0().left_0().size_full().opacity(t).child(
                canvas(
                    |_, _, _| {},
                    move |_, _, window, cx| paint_halo(&layout, &g, &fam, weight, lit, window, cx),
                )
                .size_full(),
            ),
        );
    }
    el = el.child(text);
    if !over.is_empty() {
        let (dim, lit, fam) = (ink.dim, ink.lit, ink.family.clone());
        el = el.child(
            canvas(
                |_, _, _| {},
                move |_, _, window, cx| {
                    paint_over(&layout, &over, &fam, weight, dim, lit, window, cx)
                },
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        );
    }
    el
}

/// A span left out of the text, to be painted over it. Faded out, not coloured clear: GPUI blends
/// a highlight's colour over the text's, so a transparent one left the line's own colour under
/// every painted-over span (a lit copy of each cresting letter at rest).
fn clear() -> HighlightStyle {
    HighlightStyle { fade_out: Some(1.), ..Default::default() }
}

/// One glyph as the text painted it: its pen position on the baseline, the top of its row, and its
/// letter's room from there.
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
    for (wl, align) in layout.line_layouts().into_iter().zip(layout.line_aligns(align)) {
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
            // A letter's dots and marks are glyphs of their own, over it: its room ends at the
            // next letter's.
            let next = flat[n + 1..]
                .iter()
                .find(|(_, _, _, h)| h.index != g.index)
                .map_or(lay.width, |(_, _, _, h)| h.position.x);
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
fn sweep_level(dist: f32, w: f32, f: f32, p: f32) -> f32 {
    ((dist - (p * w - (1. - p) * f)) / f).clamp(0., 1.)
}

fn paint_over(
    layout: &TextLayout,
    jobs: &[Over],
    family: &SharedString,
    weight: FontWeight,
    dim: Hsla,
    lit: Hsla,
    window: &mut Window,
    cx: &App,
) {
    let (gs, font_size, lh) = glyphs(layout, window.text_style().text_align);
    let em = f32::from(font_size);
    let sf = window.scale_factor();
    let (dim, lit) = (Rgba::from(dim), Rgba::from(lit));
    // The gradient's own interpolation: sRGB, as a CSS gradient between two colours.
    let tone = |t: f32| -> Hsla {
        let mix = |a: f32, b: f32| a + (b - a) * t;
        Rgba { r: mix(lit.r, dim.r), g: mix(lit.g, dim.g), b: mix(lit.b, dim.b), a: 1. }.into()
    };
    // Its ink can reach a little past its advance (bold overhangs).
    let reach = 0.25 * em;
    for job in jobs {
        let mine: Vec<&Glyph> = gs.iter().filter(|g| job.range.contains(&g.index)).collect();
        let Some(first) = mine.first() else { continue };
        let (f, p) = (FEATHER * em, job.p);
        // The crest grows the letter about its centre and lifts it (`lyric-held`): its outline,
        // moved on the GPU, so it travels by fractions of a pixel as the web's layer does, where a
        // glyph would step a whole pixel at a time. Its outline comes from the bundled face that
        // draws the letter, which is the heading's own unless that face has no such character.
        let whole = em.round().max(1.);
        let crest = job.crest.and_then(|(k, letter)| {
            let face = theme::outline_face(family, weight, letter);
            letter_sprite(face, whole, letter, sf).map(|sprite| (k, sprite))
        });
        let Some((k, sprite)) = crest else {
            // A wrapped span crosses visual rows; track distance cumulatively across rows so
            // later rows stay dim until earlier ones finish.
            let mut segs: Vec<(f32, f32, &[&Glyph])> = Vec::new();
            let mut start = 0;
            while start < mine.len() {
                let top = mine[start].top;
                let mut end = start + 1;
                while end < mine.len() && mine[end].top == top {
                    end += 1;
                }
                let slice = &mine[start..end];
                let rx0 = slice.iter().map(|g| f32::from(g.at.x)).fold(f32::INFINITY, f32::min);
                let rx1 = slice
                    .iter()
                    .map(|g| f32::from(g.at.x + g.adv))
                    .fold(f32::NEG_INFINITY, f32::max);
                segs.push((rx0, rx1, slice));
                start = end;
            }
            let total_w: f32 = segs.iter().map(|(rx0, rx1, _)| rx1 - rx0).sum();
            let mut passed = 0.;
            for (rx0, rx1, slice) in segs {
                let level = |x: f32| {
                    let dist = if job.rtl { passed + (rx1 - x) } else { passed + (x - rx0) };
                    sweep_level(dist, total_w, f, p)
                };
                for g in slice {
                    let span = [f32::from(g.at.x) - reach, f32::from(g.at.x + g.adv) + reach];
                    let rows = (f32::from(g.at.y) - 1.4 * em, f32::from(g.at.y) + 0.6 * em);
                    columns(window, span, rows, &level, &tone, |w, c| {
                        let _ = w.paint_glyph(g.at, g.font, g.id, font_size, c);
                    });
                }
                passed += rx1 - rx0;
            }
            continue;
        };
        let x0 = mine.iter().map(|g| f32::from(g.at.x)).fold(f32::INFINITY, f32::min);
        let x1 = mine.iter().map(|g| f32::from(g.at.x + g.adv)).fold(f32::NEG_INFINITY, f32::max);
        let w = x1 - x0;
        let level = |x: f32| {
            let dist = if job.rtl { x1 - x } else { x - x0 };
            sweep_level(dist, w, f, p)
        };
        let grow = 1. + CREST * k;
        let lift = CREST * k * em;
        let (mx, my) = ((x0 + x1) / 2., f32::from(first.top + lh / 2.));
        let e = em / whole;
        // Where the text puts the glyph at rest: x to a quarter pixel, the baseline to a whole one.
        let pen =
            ((f32::from(first.at.x) * sf * 4.).round() / 4., (f32::from(first.at.y) * sf).round());
        // The sprite's box at rest, on whole device pixels, and its pen in it, in device pixels.
        let o = ((pen.0 - sprite.left * e * sf).floor(), (pen.1 - sprite.top * e * sf).floor());
        let box_ = Bounds::new(point(px(o.0 / sf), px(o.1 / sf)), size(px(sprite.w), px(sprite.h)));
        let p0 = (o.0 + sprite.left * sf, o.1 + sprite.top * sf);
        // q = centre + grow (pen - centre) + s (p - p0) - lift, for a point p of the sprite.
        let s = grow * e;
        let (cxd, cyd) = (mx * sf, my * sf);
        let t = (
            cxd + grow * (pen.0 - cxd) - s * p0.0,
            cyd + grow * (pen.1 - cyd) - s * p0.1 - lift * sf,
        );
        let m = TransformationMatrix::unit()
            .translate(point(ScaledPixels(t.0), ScaledPixels(t.1)))
            .scale(size(s, s));
        let span = [x0 - reach, x1 + reach].map(|x| mx + (x - mx) * grow);
        let base = my + (f32::from(first.at.y) - my) * grow - lift;
        let rows = (base - 1.4 * em * grow, base + 0.6 * em * grow);
        let level = |x: f32| level(mx + (x - mx) / grow);
        columns(window, span, rows, &level, &tone, |w, c| {
            let _ = w.paint_svg(box_, sprite.key.clone(), Some(&sprite.svg), m, c, cx);
        });
    }
}

/// Paints a letter across `span` one device pixel column at a time where `level` (0 lit, 1 dim)
/// changes inside it, and in one piece where it holds, so a gradient across a glyph is as smooth
/// as the screen allows. Each column is painted once: copies stacked over each other would
/// thicken the glyph's antialiased edge.
fn columns(
    window: &mut Window,
    span: [f32; 2],
    rows: (f32, f32),
    level: &dyn Fn(f32) -> f32,
    tone: &dyn Fn(f32) -> Hsla,
    mut paint: impl FnMut(&mut Window, Hsla),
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
        window.with_content_mask(Some(ContentMask { bounds: mask }), |w| paint(w, color));
        col = stop;
    }
}

/// A glowing letter's halo, under the text.
fn paint_halo(
    layout: &TextLayout,
    g: &Glow,
    family: &SharedString,
    weight: FontWeight,
    lit: Hsla,
    window: &mut Window,
    cx: &mut App,
) {
    let (gs, font_size, _) = glyphs(layout, window.text_style().text_align);
    let Some(gl) = gs.iter().find(|x| g.range.contains(&x.index)) else { return };
    let sf = window.scale_factor();
    let face = theme::outline_face(family, weight, g.letter);
    let Some(h) = halo_image(face, f32::from(font_size), g.letter, lit, sf, cx) else { return };
    let b = Bounds::new(point(gl.at.x - px(h.left), gl.at.y - px(h.top)), size(px(h.w), px(h.h)));
    let _ = window.paint_image(b, b, Corners::default(), h.image.clone(), 0, false);
}

/// A letter's halo as a picture in its colour, with where its pen sits in it.
struct Halo {
    image: Arc<RenderImage>,
    left: f32,
    top: f32,
    w: f32,
    h: f32,
}

/// A letter's outline for a crest, with where its pen sits in its box.
struct Letter {
    key: SharedString,
    svg: Arc<[u8]>,
    left: f32,
    top: f32,
    w: f32,
    h: f32,
}

/// A face, by where its bytes are, a size in whole pixels, a letter, and the screen's scale.
type Key = (usize, u32, char, u32);

thread_local! {
    /// Built once each and kept: GPUI's atlas keeps the rasters too.
    // shortcut: a halo is a few KB and never leaves the atlas, a theme's colour adds a set; drop
    // them with `window.drop_image` if themes come to be switched often.
    static HALOS: RefCell<HashMap<(Key, u32), Option<Rc<Halo>>>> = RefCell::new(HashMap::new());
    static LETTERS: RefCell<HashMap<Key, Option<Rc<Letter>>>> = RefCell::new(HashMap::new());
}

fn key(face: &[u8], size: f32, letter: char, sf: f32) -> Key {
    (face.as_ptr() as usize, size as u32, letter, (sf * 100.).round() as u32)
}

/// A letter's halo, as `.lyric-halo`'s text shadows draw it (0.18 em at 55% over 0.55 em at 30%;
/// a CSS blur radius is two standard deviations) in `color`. A picture, not a mask: GPUI gives a
/// mask the boost it gives glyphs' edges, which doubled the faint part of the glow.
fn halo_image(
    face: &'static [u8],
    size: f32,
    letter: char,
    color: Hsla,
    sf: f32,
    cx: &App,
) -> Option<Rc<Halo>> {
    let size = size.round().max(1.);
    let c = Rgba::from(color);
    let byte = |v: f32| (v.clamp(0., 1.) * 255.).round() as u8;
    let rgb = [byte(c.r), byte(c.g), byte(c.b)];
    let tag = u32::from_be_bytes([0, rgb[0], rgb[1], rgb[2]]);
    HALOS.with(|m| {
        m.borrow_mut()
            .entry((key(face, size, letter, sf), tag))
            .or_insert_with(|| {
                let (near, far) = (0.09 * size, 0.275 * size);
                let filter = format!(
                    r##"<filter id="h" filterUnits="userSpaceOnUse" x="0" y="0" width="100%" height="100%"><feGaussianBlur in="SourceAlpha" stdDeviation="{far}" result="f"/><feComponentTransfer in="f" result="fa"><feFuncA type="linear" slope="0.3"/></feComponentTransfer><feGaussianBlur in="SourceAlpha" stdDeviation="{near}" result="n"/><feComponentTransfer in="n" result="na"><feFuncA type="linear" slope="0.55"/></feComponentTransfer><feMerge result="m"><feMergeNode in="fa"/><feMergeNode in="na"/></feMerge><feFlood flood-color="#{:02x}{:02x}{:02x}"/><feComposite in2="m" operator="in"/></filter>"##,
                    rgb[0], rgb[1], rgb[2]
                );
                let o = outline(face, size, letter, (far * 3.).ceil(), sf, Some(&filter))?;
                // At the screen's own resolution: a blur needs no more.
                let image = cx
                    .svg_renderer()
                    .render_single_frame(o.svg.as_bytes(), sf / gpui::SMOOTH_SVG_SCALE_FACTOR)
                    .ok()?;
                Some(Rc::new(Halo { image, left: o.left, top: o.top, w: o.w, h: o.h }))
            })
            .clone()
    })
}

fn letter_sprite(face: &'static [u8], size: f32, letter: char, sf: f32) -> Option<Rc<Letter>> {
    let k = key(face, size, letter, sf);
    LETTERS.with(|m| {
        m.borrow_mut()
            .entry(k)
            .or_insert_with(|| {
                // Room for the crest's growth and a bold overhang, inside the box: GPUI drops a
                // piece whose box at rest misses its clip.
                let o = outline(face, size, letter, (0.25 * size).ceil(), sf, None)?;
                let key = format!("lyric-letter/{:x}/{}/{}/{}", k.0, k.1, k.3, letter as u32);
                Some(Rc::new(Letter {
                    key: key.into(),
                    svg: o.svg.into_bytes().into(),
                    left: o.left,
                    top: o.top,
                    w: o.w,
                    h: o.h,
                }))
            })
            .clone()
    })
}

/// `letter` of `face` at `size` px as SVG, `pad` px clear round its advance and line, in a box a
/// whole number of device pixels each way; the pen sits at (`left`, `top`) in it.
struct Shape {
    svg: String,
    left: f32,
    top: f32,
    w: f32,
    h: f32,
}

fn outline(
    face: &[u8],
    size: f32,
    letter: char,
    pad: f32,
    sf: f32,
    filter: Option<&str>,
) -> Option<Shape> {
    let face = ttf_parser::Face::parse(face, 0).ok()?;
    let id = face.glyph_index(letter)?;
    let s = size / face.units_per_em() as f32;
    let asc = face.ascender() as f32 * s;
    let desc = -(face.descender() as f32) * s;
    let adv = face.glyph_hor_advance(id).unwrap_or(0) as f32 * s;
    let w = ((adv + 2. * pad) * sf).ceil() / sf;
    let h = ((asc + desc + 2. * pad) * sf).ceil() / sf;
    let mut path = Outline { d: String::new(), s, x: pad, y: pad + asc };
    face.outline_glyph(id, &mut path)?;
    let (defs, attr) = match filter {
        Some(f) => (f, r#" filter="url(#h)""#),
        None => ("", ""),
    };
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 {w} {h}">{defs}<path{attr} d="{}"/></svg>"#,
        path.d
    );
    Some(Shape { svg, left: pad, top: pad + asc, w, h })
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
        assert!(busy(&[note.clone()], 3000., &ink) && !busy(&[note.clone()], 3400., &ink));
        // Not yet sung: idle, with the wait to its first word less the 50 ms lead.
        assert!(!busy(&[note.clone()], 900., &ink));
        assert_eq!(until_busy(&[note.clone()], 900.), Some(50.));
        assert_eq!(until_busy(&[note], 950.), None);
    }

    /// The Word highlight: a word lights whole over the fade from when it is reached, a held note
    /// is no longer split into letters and glows no halo, and the line wants frames until the last
    /// word's fade is done.
    #[test]
    fn whole_words_fade_in_and_hold_no_note() {
        let ink = Ink { fade: Some(150.), ..ink() };
        let words = nezabud(2);
        let refs: Vec<&LyricWord> = words.iter().collect();
        // 19715 + 75: "обезболы," halfway into its fade, the next word not reached.
        let (_, spans, halos) = spans(&refs, 19790., true, true, &ink);
        let shows: Vec<Show> = spans.iter().map(|s| s.show).collect();
        assert_eq!(shows.len(), 4, "one span a word, held notes included");
        assert_eq!((shows[0], shows[1], shows[3]), (Show::Lit, Show::Lit, Show::Dim));
        assert!(matches!(shows[2], Show::Tint(t) if t > 0.5 && t < 1.), "{:?}", shows[2]);
        assert!(halos.is_empty(), "no halo under a whole word");
        let last = &words[3];
        assert!(busy(&words, last.end_ms as f64 + 100., &ink));
        assert!(!busy(&words, last.end_ms as f64 + 200., &ink));
    }

    #[test]
    fn a_cleared_span_paints_nothing() {
        let style = gpui::TextStyle { color: gpui::white(), ..Default::default() };
        assert_eq!(style.highlight(clear()).color.a, 0.);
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
    fn a_letter_outline_sits_on_whole_device_pixels() {
        let face = theme::outline_face("IBM Plex Sans", FontWeight::BOLD, 'o');
        let o = outline(face, 20., 'o', 5., 1.5, Some("<filter/>")).expect("an outline");
        assert!(o.svg.contains("filter=\"url(#h)\"") && o.svg.contains("<path"), "{}", o.svg);
        assert!(o.left == 5. && o.top > o.left && o.w > 2. * o.left);
        assert!(((o.w * 1.5).fract()).abs() < 1e-3 && ((o.h * 1.5).fract()).abs() < 1e-3);
        assert!(outline(face, 20., ' ', 5., 1., None).is_none(), "nothing to draw");
        assert_ne!(
            face.as_ptr(),
            theme::outline_face("IBM Plex Sans", FontWeight::SEMIBOLD, 'o').as_ptr()
        );
    }

    /// The song from the report (`UI50xTjonPM`, "обезболы"): word-timed, two held notes, and the
    /// line that broke apart on screen.
    fn nezabud(line: usize) -> Vec<LyricWord> {
        let words = [
            ("Не ", 18668, 19166),
            ("помогут ", 19166, 19715),
            ("обезболы, ", 19715, 21153),
            ("обезболы", 21153, 22431),
        ];
        assert!(line == 2 || line == 19, "one of its identical lines");
        words
            .iter()
            .map(|(t, a, b)| LyricWord { text: (*t).into(), start_ms: *a, end_ms: *b, bg: false })
            .collect()
    }

    /// Every span a line yields, in order, over the text it yields: a word-timed line is its words
    /// and its held notes one letter each, and nothing of the line is left unmarked (a byte with no
    /// mark takes the line's colour and a cleared one is only ever painted over).
    #[test]
    fn a_word_timed_line_spans_its_words_and_letters() {
        let ink = ink();
        let words = nezabud(2);
        let refs: Vec<&LyricWord> = words.iter().collect();
        let (text, spans, _) = spans(&refs, 20000., true, true, &ink);
        assert_eq!(text, "Не помогут обезболы, обезболы");
        // Every character a word has is inside a span: what a span does not cover keeps the line's
        // own colour, and a marked span is the only thing the sweep can leave clear.
        let marked: String = spans.iter().map(|s| &text[s.range.clone()]).collect();
        assert_eq!(marked, "Непомогутобезболы,обезболы");
        assert!(spans.windows(2).all(|w| w[0].range.end <= w[1].range.start), "in order, apart");
        for pair in spans.windows(2) {
            let gap = &text[pair[0].range.end..pair[1].range.start];
            assert!(gap.chars().all(char::is_whitespace), "only a space is left out: {gap:?}");
        }
        for s in &spans {
            assert!(text.is_char_boundary(s.range.start) && text.is_char_boundary(s.range.end));
        }
    }

    /// A held note is one span a letter: the sweep lights it letter by letter, and each letter is
    /// left clear for its own outline to be painted over (`lyric-held`).
    #[test]
    fn a_held_note_is_a_span_a_letter_and_each_one_is_painted() {
        let ink = ink();
        let words = nezabud(2);
        let held: Vec<&LyricWord> =
            words.iter().filter(|w| w.text.starts_with("обезболы")).collect();
        // The first held note, "обезболы,": nine letters over 1438 ms of its own.
        let (text, letters, _) = spans(&[held[0]], 20000., true, false, &ink);
        assert_eq!(letters.len(), 9, "one span a letter, {} for 9 letters", letters.len());
        let marks: String = letters.iter().map(|s| text[s.range.clone()].to_owned()).collect();
        assert_eq!(marks, "обезболы,");
        // 20000 is 285 ms into it, so its first letters are cresting and the rest wait.
        assert!(
            matches!(letters[0].show, Show::Crest(..) | Show::Sweep(_)),
            "{:?}",
            letters[0].show
        );
        assert_eq!(letters[8].show, Show::Dim);
        // A short word is one span, swept as a whole.
        let short = LyricWord { text: "Не ".into(), start_ms: 18668, end_ms: 19166, bg: false };
        let (_, one, _) = spans(&[&short], 18900., true, false, &ink);
        assert_eq!(one.len(), 1);
        assert!(matches!(one[0].show, Show::Sweep(p) if p > 0. && p < 1.), "{:?}", one[0].show);
    }

    /// Every heading a theme can pick must give an outline for a Cyrillic letter: four of the
    /// bundled faces carry no Cyrillic, and a letter left clear with no outline to paint over it
    /// vanished (the line read "лы" alone under it).
    #[test]
    fn every_bundled_heading_can_cut_a_cyrillic_letter() {
        // The reported heading: Google Sans has no Cyrillic, so its crest comes from the face the
        // text itself falls back to, IBM Plex Sans.
        assert_eq!(
            theme::outline_face("Google Sans", FontWeight::BOLD, 'о').as_ptr(),
            theme::outline_face("IBM Plex Sans", FontWeight::BOLD, 'о').as_ptr()
        );
        for family in ["Oxanium", "IBM Plex Sans", "Montserrat", "Outfit", "DM Sans", "Google Sans"]
        {
            for letter in ['о', 'б', 'л', 'ы', 'Я'] {
                let face = theme::outline_face(family, FontWeight::BOLD, letter);
                assert!(outline(face, 20., letter, 5., 2., None).is_some(), "{family}: {letter}");
            }
        }
    }

    #[test]
    fn wrapped_span_keeps_second_row_dim_until_first_row_finishes() {
        let (row0_w, row1_w, f) = (400., 120., 18.);
        let total = row0_w + row1_w;
        assert_eq!(sweep_level(50., total, f, 0.35), 0.);
        assert_eq!(sweep_level(row0_w + 50., total, f, 0.35), 1.);
        assert_eq!(sweep_level(row0_w + 50., total, f, 0.95), 0.);
    }
}
