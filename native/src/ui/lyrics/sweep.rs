//! How a sung line is drawn (`lyricmotion.ts`, `.lyric-held` and `.lyric-halo` in layout.css).
//!
//! A run of words is one text, laid out the same whether its line is being sung or not, so a change
//! of line moves no word (the web keeps its word boxes for the same reason). On the line being sung
//! the text takes each word's colour in place. The word being sung and a held note's letters are
//! left clear in it and painted over it, glyph by glyph, at the positions that text's own layout
//! gave them: lit up to the singer with a soft edge, one device pixel column at a time. A held
//! letter crests as its outline moved and grown on the GPU, so it travels by fractions of a pixel
//! as the web's layer does. A word animation moves the word's own glyphs on the GPU the same way,
//! only while the word moves. A halo, a held note's or every word's (Glow), is each glyph blurred
//! into a picture in the text's colour (a text shadow, which GPUI lacks), faded on its own and
//! painted under the text.
//! Everything is a function of the song's clock, so none of it keeps state.

use std::cell::RefCell;
use std::collections::HashMap;
use std::fmt::Write as _;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    canvas, div, point, prelude::*, px, size, svg, App, Bounds, ContentMask, Corners, FontFeatures,
    FontId, FontWeight, GlyphId, HighlightStyle, Hsla, LineLayout, Pixels, Point, RenderImage,
    Rgba, ScaledPixels, SharedString, StyledText, TextAlign, TextLayout, Transformation,
    TransformationMatrix, Window, WrapBoundary,
};
use gpui_base::Easing;
use limusic_core::lyrics::LyricWord;

use super::moves::{Anim, Place};
use super::voices::{join, letters, separable};
use crate::theme;

/// The soft edge of the sweep, in em (`FEATHER`).
pub const FEATHER: f32 = 0.5;
/// A held letter's crest (`lyric-held`: 0.9 s, up 0.12 em and 12% larger at 40%).
const CREST_MS: f64 = 900.;
const CREST: f32 = 0.12;
/// A held note's halo builds over 0.3 s per letter and lets go over 1.2 s, 150 ms after the note.
const HALO_IN_MS: f64 = 300.;
const HALO_OUT_MS: f64 = 1200.;
const HALO_HOLD_MS: f64 = 150.;
/// How long after its word a halo is gone.
pub const HALO_MS: f64 = HALO_HOLD_MS + HALO_OUT_MS;
/// The size every halo is made at, whatever size it is drawn at: a blur scales without showing it,
/// and one picture serves the lines, the readings, the cover line and any screen.
const HALO_EM: f32 = 20.;
/// Past this many halos (about 20 KB each with their texture), those not drawn for a while go.
const HALOS_KEPT: usize = 240;
const HALO_IDLE: Duration = Duration::from_secs(5);
/// The pulse of an instrumental break's note (`note-pulse`, 1.6 s).
const PULSE_MS: f64 = 1600.;

/// The colours, curves and face a run of words is drawn with.
#[derive(Clone)]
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
    /// A long word is a held note, whose letters crest and glow. Not in a translation: nobody sings
    /// its letters, and so small they blink and shake.
    pub held: bool,
    /// The sweep's soft edge, in em: none on "Crisp".
    pub feather: f32,
    /// How a word that is no held note moves as it is sung, and how far (1 is its own reach).
    pub anim: Anim,
    pub strength: f32,
    /// How strongly every word glows as it is sung, 0 to 1, and the halos' colour.
    pub glow: f32,
    pub halo: Hsla,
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
            held: true,
            feather: FEATHER,
            anim: Anim::None,
            strength: 1.,
            glow: 0.,
            halo: lit,
        }
    }

    /// `w`'s move at `ms`, while it is on one.
    fn moves(&self, w: &LyricWord, ms: f64) -> Option<Moves> {
        let (e, sung) = (ms - w.start_ms as f64, length(w));
        let on = !self.still && (0. ..self.anim.lasts(sung)).contains(&e);
        on.then(|| Moves {
            anim: self.anim,
            strength: self.strength,
            e,
            sung,
            whole: !w.text.trim().chars().all(separable),
        })
    }

    /// How long `w` looks different from frame to frame, from when it is reached.
    pub fn lasts(&self, w: &LyricWord) -> f64 {
        let sung = length(w);
        let held = self.held && self.fade.is_none() && letters(w).is_some();
        let lit = self.fade.unwrap_or(sung) + 50.;
        let glows = if held || self.glow > 0. { sung + HALO_MS } else { 0. };
        let moves = if held || self.still { 0. } else { self.anim.lasts(sung) };
        lit.max(glows).max(moves)
    }
}

/// How long a word is sung, in ms.
fn length(w: &LyricWord) -> f64 {
    w.end_ms.saturating_sub(w.start_ms) as f64
}

/// A word on its way: its animation, `e` ms in.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Moves {
    anim: Anim,
    strength: f32,
    e: f64,
    sung: f64,
    /// A joined script (Arabic, Devanagari...) moves in one piece: a wave would tear its letters.
    whole: bool,
}

/// Where a word's text is: its ends, the middle of its row, its font size, and which way it reads.
#[derive(Clone, Copy)]
struct Room {
    x0: f32,
    x1: f32,
    y: f32,
    em: f32,
    rtl: bool,
}

impl Room {
    fn of(mine: &[&Glyph], em: f32, lh: Pixels, rtl: bool) -> Option<Room> {
        let first = mine.first()?;
        let x0 = mine.iter().map(|g| f32::from(g.at.x)).fold(f32::INFINITY, f32::min);
        let x1 = mine.iter().map(|g| f32::from(g.at.x + g.adv)).fold(f32::NEG_INFINITY, f32::max);
        Some(Room { x0, x1, y: f32::from(first.top + lh / 2.), em, rtl })
    }
}

impl Moves {
    /// Where `g` of the word in `r` is drawn: a point p of it goes to `scale * p + shift`.
    fn at(&self, r: &Room, g: &Glyph) -> (f32, Point<f32>) {
        let wide = (r.x1 - r.x0).max(1.);
        let along = (f32::from(g.at.x + g.adv / 2.) - r.x0) / wide;
        let at = match (self.whole, r.rtl) {
            (true, _) => 0.,
            (_, true) => 1. - along,
            _ => along,
        };
        let Place { along, up, grow } = self.anim.place(self.e, self.sung, at.clamp(0., 1.));
        // A long word swells less: it grows into the spaces beside it, about a quarter em each.
        let scale = 1. + (grow * self.strength).min(0.25 * r.em / wide);
        let along = if r.rtl { -along } else { along } * self.strength * r.em;
        let rest = |mid: f32| (1. - scale) * mid;
        let x = rest((r.x0 + r.x1) / 2.) + along;
        (scale, point(x, rest(r.y) - up * self.strength * r.em))
    }

    /// How far that takes `g`'s pen from its place, for what goes with a letter and keeps its size.
    fn by(&self, r: &Room, g: &Glyph) -> Point<Pixels> {
        let (scale, shift) = self.at(r, g);
        let moved = |at: Pixels, shift: f32| at * (scale - 1.) + px(shift);
        point(moved(g.at.x, shift.x), moved(g.at.y, shift.y))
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

/// How lit the halo of a letter reached at `from` is at `ms`: in over 0.3 s, then out over 1.2 s
/// from a moment after its word ends at `to`, from wherever it had got to (the CSS transitions of
/// `.lyric-halo > span`).
fn halo(from: f64, to: f64, ms: f64, ink: &Ink) -> f32 {
    let up = |at: f64| ink.ease_out.sample(((at - from) / HALO_IN_MS).min(1.) as f32);
    if ms < from {
        return 0.;
    }
    let off = to + HALO_HOLD_MS;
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
    /// Still on its move when its line gave way to the next: the line's own colour.
    Own,
}

/// A stretch of the run's text and how it is drawn.
struct Span {
    range: Range<usize>,
    show: Show,
    /// A right-to-left word fills from the right.
    rtl: bool,
    moves: Option<Moves>,
    /// What the look this one replaces, or replaces it, shows here, and its share ([`blend`]).
    mix: Option<(Show, f32)>,
}

/// How a run lit up before another pick of that, and how much of it still shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Was {
    pub sung: bool,
    pub glow: bool,
    /// Its [`Ink::fade`] and [`Ink::feather`].
    pub fade: Option<f64>,
    pub feather: f32,
    pub left: f32,
}

/// What a span painted over the text is filled with.
#[derive(Clone, Copy)]
enum Paint {
    /// Lit up to the singer, this far through it, and dim from there.
    Edge(f32),
    Flat(Hsla),
    /// The line's own colour.
    Line,
}

/// A span of the text painted over it: a word being sung or moving, or a held letter.
struct Over {
    range: Range<usize>,
    paint: Paint,
    /// A held letter cresting: how far into its crest (0 to 1 and back), and the letter.
    crest: Option<(f32, char)>,
    /// A right-to-left word fills from the right.
    rtl: bool,
    moves: Option<Moves>,
    /// Another look's colour here, the line's own when None, and its share of what is drawn.
    mix: Option<(Option<Hsla>, f32)>,
}

/// What the spans painted over the text are drawn with.
struct Brush {
    dim: Hsla,
    lit: Hsla,
    feather: f32,
    family: SharedString,
    weight: FontWeight,
}

/// A letter's halo under the text, how lit it is, and the word it is part of, if that moves.
struct Glow {
    range: Range<usize>,
    t: f32,
    word: Option<(Range<usize>, Moves)>,
    rtl: bool,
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
) -> (String, Vec<Span>, Vec<Glow>) {
    let (text, ranges) = join(words);
    let mut out = Vec::new();
    let mut under = Vec::new();
    for (w, r) in words.iter().zip(&ranges) {
        let rtl = gpui::reads_right_to_left(&w.text);
        let held = (sung || glow) && ink.held && ink.fade.is_none();
        let held = if held { letters(w) } else { None };
        let Some(held) = held else {
            let moves = if sung || glow { ink.moves(w, ms) } else { None };
            if glow && ink.glow > 0. {
                // Letter by letter with the sweep, all at once under a word lit whole.
                let per = match ink.fade {
                    Some(_) => 0.,
                    None => length(w) / text[r.clone()].chars().count().max(1) as f64,
                };
                for (i, (at, c)) in text[r.clone()].char_indices().enumerate() {
                    let from = w.start_ms as f64 + per * i as f64;
                    let t = halo(from, w.end_ms as f64, ms, ink) * ink.glow;
                    if t > 0. {
                        let range = r.start + at..r.start + at + c.len_utf8();
                        under.push(Glow { range, t, word: moves.map(|m| (r.clone(), m)), rtl });
                    }
                }
            }
            if sung || moves.is_some() {
                let show = if sung { inked(w, ms, ink) } else { Show::Own };
                out.push(Span { range: r.clone(), show, rtl, moves, mix: None });
            }
            continue;
        };
        // On a light theme a glow in the text's own dark is a smudge: only Glow asks for one.
        let strong = if ink.dark { 1. } else { ink.glow };
        let mut at = r.start;
        for l in &held {
            let range = at..at + l.text.len();
            at = range.end;
            if glow && strong > 0. {
                let t = halo(l.start_ms as f64, w.end_ms as f64, ms, ink) * strong;
                if t > 0. {
                    under.push(Glow { range: range.clone(), t, word: None, rtl });
                }
            }
            if sung {
                let show = lettered(l, ms, ink);
                out.push(Span { range, show, rtl, moves: None, mix: None });
            }
        }
    }
    (text, out, under)
}

/// Two looks of the same words as one: the finer cut of the two (one has a held note in letters
/// where the other has a word), each span with what the other shows there and how much of that is
/// left. Mixed colours, not one drawing over the other: letters both light alike would come out
/// bolder at every soft edge, and two half-clear ones would dip.
fn blend(now: Vec<Span>, was: Vec<Span>, left: f32) -> Vec<Span> {
    let (mut fine, coarse, share) = match was.len() > now.len() {
        true => (was, now, 1. - left),
        false => (now, was, left),
    };
    for s in &mut fine {
        let other = coarse.iter().find(|c| c.range.contains(&s.range.start));
        let show = other.map_or(Show::Own, |o| o.show);
        if let (Some(m), None) = (&mut s.moves, other.and_then(|o| o.moves)) {
            m.strength *= 1. - share;
        }
        s.mix = match (&mut s.show, show) {
            // Both sweep, and only their edges differ.
            (Show::Sweep(_), Show::Sweep(_)) => None,
            (mine, Show::Sweep(_)) => Some((std::mem::replace(mine, show), 1. - share)),
            (Show::Crest(..), Show::Crest(..)) => None,
            (mine, _) => {
                if let Show::Crest(k, _) = mine {
                    *k *= 1. - share;
                }
                Some((show, share))
            }
        };
    }
    fine
}

/// A run of words at `ms`, wrapping only between words, in a face of `weight`. `sung`: its line
/// is being sung, so its words sweep; off it they take the line's colour. `glow`: its held notes
/// keep their halo (the line being sung and the one before, which lets go of it). `was`: how it lit
/// before the pick it is turning from.
pub fn run(
    words: &[&LyricWord],
    ms: f64,
    sung: bool,
    glow: bool,
    weight: FontWeight,
    ink: &Ink,
    was: Option<Was>,
) -> gpui::Div {
    let (text, mut cut, mut under) = spans(words, ms, sung, glow, ink);
    let mut feather = ink.feather;
    if let Some(w) = was {
        let before = Ink { fade: w.fade, ..ink.clone() };
        let (_, old, old_under) = spans(words, ms, w.sung, w.glow, &before);
        feather += (w.feather - feather) * w.left;
        under.iter_mut().for_each(|g| g.t *= 1. - w.left);
        under.extend(old_under.into_iter().map(|g| Glow { t: g.t * w.left, ..g }));
        cut = blend(cut, old, w.left);
    }
    let mut marks = Vec::new();
    let mut over = Vec::new();
    let paint_of = |show: Show| match show {
        // Sung: a crest starts at the letter. The colour is the outline's, and the one glyph it
        // falls back to is lit.
        Show::Lit | Show::Crest(..) => Paint::Flat(ink.lit),
        Show::Dim => Paint::Flat(ink.dim),
        Show::Tint(t) => Paint::Flat(oklab_mix(ink.dim, ink.lit, t)),
        Show::Sweep(p) => Paint::Edge(p),
        Show::Own => Paint::Line,
    };
    for s in cut {
        let mix = s.mix.map(|(show, t)| match paint_of(show) {
            Paint::Flat(c) => (Some(c), t),
            _ => (None, t),
        });
        let (paint, mix) = match (paint_of(s.show), mix) {
            (Paint::Flat(c), Some((Some(o), t))) => (Paint::Flat(oklab_mix(c, o, t)), None),
            (paint, mix) => (paint, mix),
        };
        let crest = match s.show {
            Show::Crest(k, letter) => Some((k, letter)),
            _ => None,
        };
        match paint {
            // At rest and one colour: the text's own glyphs, in that colour.
            Paint::Flat(c) if crest.is_none() && s.moves.is_none() && mix.is_none() => {
                marks.push((s.range, HighlightStyle { color: Some(c), ..Default::default() }));
            }
            _ => {
                marks.push((s.range.clone(), clear()));
                over.push(Over { range: s.range, paint, crest, rtl: s.rtl, moves: s.moves, mix });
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
    let layer = |paint: Box<dyn FnOnce(&mut Window, &mut App)>| {
        canvas(|_, _, _| {}, move |_, _, window, cx| paint(window, cx))
            .absolute()
            .top_0()
            .left_0()
            .size_full()
    };
    if !under.is_empty() {
        let (layout, color) = (layout.clone(), ink.halo);
        el =
            el.child(layer(Box::new(move |window, _| paint_halos(&layout, &under, color, window))));
    }
    el = el.child(text);
    if !over.is_empty() {
        let brush =
            Brush { dim: ink.dim, lit: ink.lit, feather, family: ink.family.clone(), weight };
        el = el.child(layer(Box::new(move |window, cx| {
            paint_over(&layout, &over, &brush, window, cx)
        })));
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
    emoji: bool,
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
                emoji: g.is_emoji,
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

/// The words being sung or moving and the cresting letters, over the text that left them clear.
fn paint_over(layout: &TextLayout, jobs: &[Over], brush: &Brush, window: &mut Window, cx: &App) {
    let style = window.text_style();
    let (gs, font_size, lh) = glyphs(layout, style.text_align);
    let em = f32::from(font_size);
    let sf = window.scale_factor();
    let (dim, lit) = (Rgba::from(brush.dim), Rgba::from(brush.lit));
    // The gradient's own interpolation: sRGB, as a CSS gradient between two colours.
    let edge = |t: f32| -> Hsla {
        let mix = |a: f32, b: f32| a + (b - a) * t;
        Rgba { r: mix(lit.r, dim.r), g: mix(lit.g, dim.g), b: mix(lit.b, dim.b), a: 1. }.into()
    };
    // Its ink can reach a little past its advance (bold overhangs).
    let reach = 0.25 * em;
    for job in jobs {
        let mine: Vec<&Glyph> = gs.iter().filter(|g| job.range.contains(&g.index)).collect();
        let Some(room) = Room::of(&mine, em, lh, job.rtl) else { continue };
        let (first, x0, x1) = (mine[0], room.x0, room.x1);
        let (flat, p) = match job.paint {
            Paint::Edge(p) => (None, p),
            Paint::Flat(c) => (Some(c), 1.),
            Paint::Line => (Some(style.color), 1.),
        };
        let mixed = |c: Hsla| match job.mix {
            Some((other, t)) => oklab_mix(c, other.unwrap_or(style.color), t),
            None => c,
        };
        let flat = flat.map(mixed);
        let tone = |t: f32| mixed(edge(t));
        // A crisp edge is a feather too narrow to see.
        let (w, f) = (x1 - x0, (brush.feather * em).max(0.01));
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
        // The crest grows the letter about its centre and lifts it (`lyric-held`): its outline,
        // moved on the GPU, so it travels by fractions of a pixel as the web's layer does, where a
        // glyph would step a whole pixel at a time. Its outline comes from the bundled face that
        // draws the letter, which is the heading's own unless that face has no such character.
        let whole = em.round().max(1.);
        let crest = job.crest.and_then(|(k, letter)| {
            let face = theme::outline_face(&brush.family, brush.weight, letter)?;
            letter_sprite(face, whole, letter, sf).map(|sprite| (k, sprite))
        });
        let Some((k, sprite)) = crest else {
            // No outline to move (a font that isn't bundled, a face with no such letter, or a word
            // being sung): the glyph itself, so a span the text left clear always has something
            // painted over it. A cresting one still grows and lifts, by its picture.
            let crested = job.crest.map(|(k, _)| crested(&room, k));
            for g in mine {
                // It has no ink to light, and drawn as if it had would be left out.
                if g.emoji {
                    let by = job.moves.map_or(Point::default(), |m| m.by(&room, g));
                    let _ = window.paint_emoji(g.at + by, g.font, g.id, font_size);
                    continue;
                }
                let moved = job.moves.map(|m| m.at(&room, g)).or(crested);
                let (scale, shift) = moved.unwrap_or((1., Point::default()));
                let to = point(ScaledPixels(shift.x * sf), ScaledPixels(shift.y * sf));
                let paint = |w: &mut Window, c: Hsla| {
                    let _ = match moved {
                        Some(_) => w.paint_glyph_moved(g.at, g.font, g.id, font_size, c, scale, to),
                        None => w.paint_glyph(g.at, g.font, g.id, font_size, c),
                    };
                };
                if let Some(c) = flat {
                    paint(window, c);
                    continue;
                }
                let (left, base) = (f32::from(g.at.x), f32::from(g.at.y));
                let span =
                    [left - reach, f32::from(g.at.x + g.adv) + reach].map(|x| x * scale + shift.x);
                let rows = [base - 1.4 * em, base + 0.6 * em].map(|y| y * scale + shift.y);
                let level = |x: f32| level((x - shift.x) / scale);
                columns(window, span, (rows[0], rows[1]), &level, &tone, paint);
            }
            continue;
        };
        let grow = 1. + CREST * k;
        let lift = CREST * k * em;
        let (mx, my) = ((x0 + x1) / 2., room.y);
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
        // All of it sung: a crest starts at the letter.
        let c = flat.unwrap_or_else(|| mixed(brush.lit));
        let _ = window.paint_svg(box_, sprite.key.clone(), Some(&sprite.svg), m, c, cx);
    }
}

/// Where a letter `k` into its crest is drawn: a point p of it goes to `scale * p + shift`, grown
/// about the letter's centre and lifted.
fn crested(r: &Room, k: f32) -> (f32, Point<f32>) {
    let scale = 1. + CREST * k;
    let rest = |mid: f32| (1. - scale) * mid;
    (scale, point(rest((r.x0 + r.x1) / 2.), rest(r.y) - CREST * k * r.em))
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

/// The glowing letters' halos, under the text.
fn paint_halos(layout: &TextLayout, glows: &[Glow], color: Hsla, window: &mut Window) {
    let (gs, font_size, lh) = glyphs(layout, window.text_style().text_align);
    let em = f32::from(font_size);
    let k = em / HALO_EM;
    for glow in glows {
        let moves = glow.word.as_ref().and_then(|(word, moves)| {
            let mine: Vec<&Glyph> = gs.iter().filter(|g| word.contains(&g.index)).collect();
            Some((Room::of(&mine, em, lh, glow.rtl)?, moves))
        });
        for g in gs.iter().filter(|g| glow.range.contains(&g.index)) {
            let Some(h) = halo_image(g.font, g.id, color, window) else { continue };
            // It goes with its letter. A blur shows neither the whole pixels a picture steps by nor
            // the little a word swells.
            let by = moves.as_ref().map_or(Point::default(), |(room, m)| m.by(room, g));
            let at = g.at + by + point(px(h.left * k), px(h.top * k));
            let whole = Bounds::new(at, size(px(h.w * k), px(h.h * k)));
            // Without its outermost pixels, clear anyway: scaled, they would blend with whatever
            // the atlas packed beside it.
            let inner = whole.inset(px(k));
            window.with_element_opacity(Some(glow.t), |w| {
                let _ = w.paint_image(inner, whole, Corners::default(), h.image, 0, false);
            });
        }
    }
    if HALOS.with(|m| m.borrow().len()) > HALOS_KEPT {
        window.on_next_frame(drop_idle_halos);
    }
}

/// Lets go of the halos no lyric has drawn for a while: another song's letters, a colour since
/// changed. Between two frames, and every view draws again after it: one that kept its last frame
/// would still point at a texture freed here.
fn drop_idle_halos(window: &mut Window, cx: &mut App) {
    let mut idle = Vec::new();
    HALOS.with(|m| {
        m.borrow_mut().retain(|_, h| {
            let keep = h.used.elapsed() < HALO_IDLE;
            if !keep {
                idle.extend(h.halo.take().map(|h| h.image));
            }
            keep
        })
    });
    if !idle.is_empty() {
        for image in idle {
            cx.drop_image(image, Some(window));
        }
        window.refresh();
    }
}

/// A glyph's halo as a picture in its colour at [`HALO_EM`], with where it sits from the pen.
#[derive(Clone)]
struct Halo {
    image: Arc<RenderImage>,
    left: f32,
    top: f32,
    w: f32,
    h: f32,
}

/// A halo, or none for a glyph without ink, and when it was last drawn.
struct Kept {
    halo: Option<Halo>,
    used: Instant,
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
    /// By glyph and colour, up to about [`HALOS_KEPT`].
    static HALOS: RefCell<HashMap<(FontId, GlyphId, [u8; 3]), Kept>> = RefCell::new(HashMap::new());
    /// Built once each and kept: GPUI's atlas keeps the rasters too.
    static LETTERS: RefCell<HashMap<Key, Option<Rc<Letter>>>> = RefCell::new(HashMap::new());
}

fn key(face: &[u8], size: f32, letter: char, sf: f32) -> Key {
    (face.as_ptr() as usize, size as u32, letter, (sf * 100.).round() as u32)
}

/// A glyph's halo, as `.lyric-halo`'s text shadows draw it (0.18 em at 55% over 0.55 em at 30%; a
/// CSS blur radius is two standard deviations) in `color`. A picture, not a mask: GPUI gives a mask
/// the boost it gives glyphs' edges, which doubled the faint part of the glow. From the glyph the
/// text itself is drawn with, so any script and any font the listener picked glows.
fn halo_image(font: FontId, id: GlyphId, color: Hsla, window: &Window) -> Option<Halo> {
    let c = Rgba::from(color);
    let [r, g, b] = [c.r, c.g, c.b].map(|v| (v.clamp(0., 1.) * 255.).round() as u8);
    HALOS.with(|m| {
        let mut m = m.borrow_mut();
        let kept = m.entry((font, id, [r, g, b])).or_insert_with(|| Kept {
            halo: window.glyph_coverage(font, id, px(HALO_EM)).map(|(at, ink)| {
                let (w, h) = (at.size.width.0 as usize, at.size.height.0 as usize);
                let (pad, w, h, alpha) = halo_alpha(&ink, w, h);
                let bgra = alpha.iter().flat_map(|a| [b, g, r, *a]).collect();
                let img = image::RgbaImage::from_raw(w as u32, h as u32, bgra);
                let img = img.expect("four bytes a pixel");
                Halo {
                    image: Arc::new(RenderImage::new(vec![image::Frame::new(img)])),
                    left: at.origin.x.0 as f32 - pad as f32,
                    top: at.origin.y.0 as f32 - pad as f32,
                    w: w as f32,
                    h: h as f32,
                }
            }),
            used: Instant::now(),
        });
        kept.used = Instant::now();
        kept.halo.clone()
    })
}

/// The halo of a glyph covering `ink`, `w` by `h`: the room added on each side, its new width and
/// height, and its alpha.
fn halo_alpha(ink: &[u8], w: usize, h: usize) -> (usize, usize, usize, Vec<u8>) {
    let (near, far) = (0.09 * HALO_EM, 0.275 * HALO_EM);
    let pad = (far * 3.).ceil() as usize;
    let (tw, th) = (w + 2 * pad, h + 2 * pad);
    let mut glyph = vec![0f32; tw * th];
    for (y, row) in ink.chunks_exact(w).enumerate() {
        for (x, a) in row.iter().enumerate() {
            glyph[(y + pad) * tw + x + pad] = *a as f32 / 255.;
        }
    }
    let (near, far) = (blur(&glyph, tw, th, near), blur(&glyph, tw, th, far));
    let over = |(n, f): (&f32, &f32)| {
        let (n, f) = (0.55 * n, 0.3 * f);
        ((n + f * (1. - n)) * 255.).round() as u8
    };
    (pad, tw, th, near.iter().zip(&far).map(over).collect())
}

/// `src` under a Gaussian of `sigma`: along its rows, then along its columns, each pass leaving the
/// picture on its side.
fn blur(src: &[f32], w: usize, h: usize, sigma: f32) -> Vec<f32> {
    let reach = (3. * sigma).ceil() as usize;
    let mut kernel: Vec<f32> = (0..=2 * reach)
        .map(|i| (-(i as f32 - reach as f32).powi(2) / (2. * sigma * sigma)).exp())
        .collect();
    let sum: f32 = kernel.iter().sum();
    kernel.iter_mut().for_each(|k| *k /= sum);
    let pass = |src: &[f32], w: usize, h: usize| {
        let mut out = vec![0.; w * h];
        for (y, row) in src.chunks_exact(w).enumerate() {
            for (x, a) in row.iter().enumerate().filter(|(_, a)| **a > 0.) {
                // Each pixel spreads out: most of a glyph's box is empty.
                for (i, k) in kernel.iter().enumerate() {
                    if let Some(to) = (x + i).checked_sub(reach).filter(|to| *to < w) {
                        out[to * h + y] += a * k;
                    }
                }
            }
        }
        out
    };
    pass(&pass(src, w, h), h, w)
}

fn letter_sprite(face: &'static [u8], size: f32, letter: char, sf: f32) -> Option<Rc<Letter>> {
    let k = key(face, size, letter, sf);
    LETTERS.with(|m| {
        m.borrow_mut()
            .entry(k)
            .or_insert_with(|| {
                // Room for the crest's growth and a bold overhang, inside the box: GPUI drops a
                // piece whose box at rest misses its clip.
                let o = outline(face, size, letter, (0.25 * size).ceil(), sf)?;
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

fn outline(face: &[u8], size: f32, letter: char, pad: f32, sf: f32) -> Option<Shape> {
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
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 {w} {h}"><path d="{}"/></svg>"#,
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
        assert_eq!(halo(1000., 2000., 999., &ink), 0.);
        assert_eq!(halo(1000., 2000., 1500., &ink), 1.);
        let going = halo(1000., 2000., 2150. + 600., &ink);
        assert!(going > 0. && going < 0.5, "letting go, ease-out: {going}");
        assert_eq!(halo(1000., 2000., 2150. + 1200., &ink), 0.);
        assert_eq!(ink.lasts(&note), 2350., "a held note, until its halo is gone");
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
        assert_eq!(ink.lasts(&words[2]), 200., "still once it has faded in");
    }

    /// Every word glows, and moves: the word keeps one span and is painted over only while it is on
    /// its move, on the line sung before too, so nothing snaps back when the next line starts.
    #[test]
    fn a_glowing_moving_word() {
        let ink = Ink { anim: Anim::Bounce, glow: 0.5, ..ink() };
        let words = nezabud(2);
        let refs: Vec<&LyricWord> = words.iter().collect();
        let (text, spans_at, glows) = spans(&refs, 18900., true, true, &ink);
        assert!(spans_at[0].moves.is_some() && spans_at[1].moves.is_none());
        assert_eq!(glows.len(), 1, "the sweep has reached one of its two letters");
        assert_eq!(&text[glows[0].range.clone()], "Н");
        assert!(glows[0].t > 0. && glows[0].t < 0.5);
        // Its line is over, its hop is not: the line's own colour, in the air.
        let (_, after, _) = spans(&refs[..1], 19100., false, true, &ink);
        assert_eq!((after.len(), after[0].show), (1, Show::Own));
        // Held notes keep their crest instead of hopping.
        let (_, held, _) = spans(&refs[2..], 20000., true, true, &ink);
        assert!(held.iter().all(|s| s.moves.is_none()) && held.len() == 17);
        let still = Ink { still: true, ..ink };
        assert_eq!(still.moves(&words[0], 18900.), None, "reduced motion");
    }

    /// A long word's swell stays inside the spaces beside it, and a right-to-left word leans left.
    #[test]
    fn a_word_moves_within_its_room() {
        let glyph = |x: f32| Glyph {
            at: point(px(x), px(20.)),
            top: px(0.),
            adv: px(10.),
            font: FontId(0),
            id: GlyphId(0),
            index: 0,
            emoji: false,
        };
        let moves = |anim, e| Moves { anim, strength: 2., e, sung: 400., whole: false };
        let room = Room { x0: 100., x1: 300., y: 14., em: 20., rtl: false };
        let (scale, shift) = moves(Anim::Pop, 120.).at(&room, &glyph(100.));
        let left = 100. * scale + shift.x;
        assert!(scale > 1. && left > 95. && left < 100., "{left}");
        let slide = |rtl| moves(Anim::Slide, 110.).at(&Room { rtl, ..room }, &glyph(100.)).1.x;
        assert!(slide(false) > 0. && slide(true) == -slide(false));
        // Down the page too, where a halo that missed the scale's part stood off its letter.
        let low = Glyph { at: point(px(100.), px(620.)), ..glyph(100.) };
        let by = moves(Anim::Pop, 120.).by(&Room { y: 614., ..room }, &low);
        assert!(by.x.abs() < px(5.) && by.y.abs() < px(5.), "{by:?}");
    }

    #[test]
    fn a_halo_spreads_and_loses_no_light() {
        let mut dot = vec![0f32; 41 * 31];
        dot[15 * 41 + 20] = 1.;
        let out = blur(&dot, 41, 31, 2.);
        assert!((out.iter().sum::<f32>() - 1.).abs() < 1e-3);
        assert!(out[15 * 41 + 20] > out[15 * 41 + 22] && out[15 * 41 + 22] == out[17 * 41 + 20]);
        let (pad, w, h, alpha) = halo_alpha(&[255; 12 * 16], 12, 16);
        assert_eq!((w, h, alpha.len()), (12 + 2 * pad, 16 + 2 * pad, w * h));
        assert!(
            alpha[h / 2 * w + w / 2] > 140 && alpha[0] == 0,
            "bright inside, clear at the edge"
        );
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
        let face = theme::outline_face("IBM Plex Sans", FontWeight::BOLD, 'o').unwrap();
        let o = outline(face, 20., 'o', 5., 1.5).expect("an outline");
        assert!(o.svg.contains("<path"), "{}", o.svg);
        assert!(o.left == 5. && o.top > o.left && o.w > 2. * o.left);
        assert!(((o.w * 1.5).fract()).abs() < 1e-3 && ((o.h * 1.5).fract()).abs() < 1e-3);
        assert!(outline(face, 20., ' ', 5., 1.).is_none(), "nothing to draw");
        assert_ne!(
            face.as_ptr(),
            theme::outline_face("IBM Plex Sans", FontWeight::SEMIBOLD, 'o').unwrap().as_ptr()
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
    fn a_long_word_of_a_translation_only_sweeps() {
        let ink = Ink { held: false, ..ink() };
        let word = LyricWord { text: "mirror".into(), start_ms: 1000, end_ms: 3000, bg: false };
        let (_, spans, under) = spans(&[&word], 2000., true, true, &ink);
        assert_eq!(spans.len(), 1, "in one piece");
        assert_eq!(spans[0].show, Show::Sweep(0.5));
        assert!(spans[0].moves.is_none() && under.is_empty(), "nothing moves or glows");
        assert_eq!(ink.lasts(&word), 2050.);
    }

    /// Between two picks: whatever both draw alike keeps its colour, and the rest is a mix that starts
    /// at the old look and ends at the new one.
    #[test]
    fn two_looks_of_a_line_mix_without_a_jump() {
        let word = |text: &str, start_ms, end_ms| LyricWord {
            text: text.into(),
            start_ms,
            end_ms,
            bg: false,
        };
        let words = [word("a ", 0, 100), word("b ", 1000, 1200), word("c", 2000, 2200)];
        let refs: Vec<&LyricWord> = words.iter().collect();
        let look = |fade, sung| spans(&refs, 1100., sung, sung, &Ink { fade, ..ink() }).1;
        // Sweep to Word: the word being sung keeps its edge under the other's flat colour.
        let s = blend(look(Some(200.), true), look(None, true), 0.75);
        assert_eq!((s[0].show, s[0].mix), (Show::Lit, Some((Show::Lit, 0.75))));
        assert_eq!(s[1].show, Show::Sweep(0.5));
        assert!(matches!(s[1].mix, Some((Show::Tint(_), t)) if t == 0.25), "{:?}", s[1].mix);
        // Sweep to Line, which marks no word: the old spans, more and more in the line's colour.
        let s = blend(look(None, false), look(None, true), 0.75);
        assert_eq!((s.len(), s[2].show, s[2].mix), (3, Show::Dim, Some((Show::Own, 0.25))));
    }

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
        let cut = |family| theme::outline_face(family, FontWeight::BOLD, 'о').map(<[u8]>::as_ptr);
        assert_eq!(cut("Google Sans"), cut("IBM Plex Sans"));
        for family in ["Oxanium", "IBM Plex Sans", "Montserrat", "Outfit", "DM Sans", "Google Sans"]
        {
            for letter in ['о', 'б', 'л', 'ы', 'Я'] {
                let face = theme::outline_face(family, FontWeight::BOLD, letter).unwrap();
                assert!(outline(face, 20., letter, 5., 2.).is_some(), "{family}: {letter}");
            }
        }
    }

    /// A font the listener loaded has no bundled outline: its held notes are the text's own glyph,
    /// grown about the letter's centre and lifted as an outline is.
    #[test]
    fn a_held_note_keeps_a_font_that_is_not_bundled() {
        assert!(theme::outline_face("Comic Neue", FontWeight::BOLD, 'o').is_none());
        let r = Room { x0: 10., x1: 30., y: 50., em: 20., rtl: false };
        assert_eq!(crested(&r, 0.), (1., point(0., 0.)));
        let (scale, shift) = crested(&r, 1.);
        let at = |x: f32, y: f32| (x * scale + shift.x, y * scale + shift.y);
        let (x, y) = at(20., 50.);
        assert!((x - 20.).abs() < 1e-3 && (y - (50. - CREST * 20.)).abs() < 1e-3, "{x} {y}");
        assert!(at(10., 50.).0 < 10. && at(30., 50.).0 > 30.);
    }
}
