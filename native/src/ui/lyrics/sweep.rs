//! How a sung word is drawn (`lyricmotion.ts`, `.lyric-held` and `.lyric-halo` in layout.css):
//! lit up to the singer with a soft edge, and a held note's letters cresting one by one over a
//! halo. Everything here is a function of the song's clock, so it needs no state of its own.

use gpui::{div, prelude::*, px, relative, AnyElement, BoxShadow, Hsla, SharedString};
use gpui_base::Easing;
use limusic_core::lyrics::LyricWord;

use super::super::motion;
use super::super::widgets::icon;
use super::voices::{groups, letters};

/// The soft edge of the sweep, in em (`FEATHER`).
const FEATHER: f32 = 0.5;
/// Bands that draw the soft edge: a lit copy clipped a little further each, a step dimmer.
const BANDS: usize = 5;
/// A held letter's crest (`lyric-held`: 0.9 s, its peak at 40%).
const CREST_MS: f64 = 900.;
/// A held note's halo builds over 0.3 s per letter and lets go over 1.2 s, 150 ms after the note.
const HALO_IN_MS: f64 = 300.;
const HALO_OUT_MS: f64 = 1200.;
const HALO_HOLD_MS: f64 = 150.;
/// The pulse of an instrumental break's note (`note-pulse`, 1.6 s).
const PULSE_MS: f64 = 1600.;

/// The colours and look a run of words is drawn with.
pub struct Ink {
    pub dim: Hsla,
    pub lit: Hsla,
    /// Held notes glow: dark themes only, on a light one a glow is a dark smudge.
    pub dark: bool,
    /// Reduced motion: nothing crests or pulses.
    pub still: bool,
    pub crest: Easing,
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

/// A word in the middle of being sung: the dim word, then lit copies clipped to the part sung, each
/// band a little wider and dimmer, so the edge is `FEATHER` em of soft. A right-to-left word fills
/// from the right.
fn feathered(text: SharedString, p: f32, size: f32, rtl: bool, ink: &Ink) -> AnyElement {
    let f = FEATHER * size;
    let mut el = div().relative().whitespace_nowrap().text_color(ink.dim).child(text.clone());
    // Widest and dimmest first, so the lit core paints last, on top.
    for j in (0..BANDS).rev() {
        // `p` of the word, moved by up to a feather: one before it at p = 0, one after at p = 1.
        let off = f * ((j as f32 + 0.5) / BANDS as f32 - (1. - p));
        let tone = motion::mix(ink.dim, ink.lit, 1. - j as f32 / BANDS as f32);
        let copy =
            div().absolute().top_0().whitespace_nowrap().text_color(tone).child(text.clone());
        let clip = div().absolute().top_0().bottom_0().overflow_hidden();
        let (copy, clip) = if rtl {
            (copy.right_0(), clip.right_0().left(px(-off)))
        } else {
            (copy.left_0(), clip.left_0().right(px(-off)))
        };
        let reach = div().absolute().top_0().h_full().w(relative(p));
        let reach = if rtl { reach.right_0() } else { reach.left_0() };
        el = el.child(reach.child(clip.child(copy)));
    }
    el.into_any_element()
}

/// One word on the line being sung: dim before, lit after, feathered while sung.
fn glyph(w: &LyricWord, ms: f64, size: f32, rtl: bool, ink: &Ink) -> AnyElement {
    let text: SharedString = w.text.trim_end().to_owned().into();
    match progress(w, ms) {
        p if p <= 0. => {
            div().whitespace_nowrap().text_color(ink.dim).child(text).into_any_element()
        }
        p if p >= 1. => {
            div().whitespace_nowrap().text_color(ink.lit).child(text).into_any_element()
        }
        p => feathered(text, p, size, rtl, ink),
    }
}

/// A held letter's lift and growth at `ms`: up 0.12 em and 12% larger at 40%, back at the end,
/// each half on the crest's curve.
fn crest(letter: &LyricWord, ms: f64, ink: &Ink) -> (f32, f32) {
    let e = ms - letter.start_ms as f64;
    if ink.still || !(0. ..CREST_MS).contains(&e) {
        return (0., 1.);
    }
    let t = (e / CREST_MS) as f32;
    let k =
        if t < 0.4 { ink.crest.sample(t / 0.4) } else { 1. - ink.crest.sample((t - 0.4) / 0.6) };
    (-0.12 * k, 1. + 0.12 * k)
}

/// How lit a held letter's halo is at `ms`: it builds from when the letter is reached and lets go
/// at once a moment after the whole note ends.
fn halo(letter: &LyricWord, note: &LyricWord, ms: f64) -> f32 {
    let on = ms - letter.start_ms as f64;
    if on < 0. {
        return 0.;
    }
    let up = (on / HALO_IN_MS).min(1.) as f32;
    let off = ms - (note.end_ms as f64 + HALO_HOLD_MS);
    if off <= 0. {
        return up;
    }
    up * (1. - (off / HALO_OUT_MS).min(1.) as f32)
}

/// A held note, letter by letter: each lights on its share of the note and crests as it does,
/// over a halo on dark themes. `active`: the line is being sung; off it only the halo lets go.
fn held(
    note: &LyricWord,
    held: Vec<LyricWord>,
    ms: f64,
    size: f32,
    active: bool,
    glow: bool,
    ink: &Ink,
) -> AnyElement {
    let line_h = size * 1.375;
    div()
        .flex()
        .whitespace_nowrap()
        .children(held.iter().map(|l| {
            let text: SharedString = l.text.clone().into();
            let (lift, scale) = if active { crest(l, ms, ink) } else { (0., 1.) };
            let tone = if active {
                motion::mix(ink.dim, ink.lit, progress(l, ms))
            } else {
                gpui::transparent_black()
            };
            let h = if glow && ink.dark { halo(l, note, ms) } else { 0. };
            let mut cell = div().relative();
            if h > 0. {
                // A soft blob behind the letter, its glyph's height: GPUI has no text shadow.
                let c = ink.lit;
                cell = cell.child(
                    div()
                        .absolute()
                        .left(px(size * 0.04))
                        .right(px(size * 0.04))
                        .top(px(line_h * 0.3))
                        .bottom(px(line_h * 0.28))
                        .rounded_full()
                        .shadow(vec![
                            shadow(c.opacity(0.55 * h), size * 0.18),
                            shadow(c.opacity(0.3 * h), size * 0.55),
                        ]),
                );
            }
            if !active {
                // Off the line being sung the letters take the line's own colour.
                return cell.child(text).into_any_element();
            }
            // The letter holds its place in the word; a copy over it grows and lifts, as a
            // `scale` would, without moving its neighbours.
            let grown = line_h * scale;
            cell.child(div().text_color(gpui::transparent_black()).child(text.clone()))
                .child(
                    div()
                        .absolute()
                        .left(px(-size))
                        .right(px(-size))
                        .top(px(lift * size - (grown - line_h) / 2.))
                        .flex()
                        .justify_center()
                        .text_size(px(size * scale))
                        .line_height(px(grown))
                        .text_color(tone)
                        .child(text),
                )
                .into_any_element()
        }))
        .into_any_element()
}

fn shadow(color: Hsla, blur: f32) -> BoxShadow {
    BoxShadow {
        color,
        offset: gpui::point(px(0.), px(0.)),
        blur_radius: px(blur),
        spread_radius: px(0.),
        inset: false,
    }
}

/// A run of words at `ms`, wrapping only between groups. `active`: the line is being sung, so its
/// words sweep; off it they take the line's colour. `glow`: its held notes keep their halo (the
/// line being sung and the one before, which lets go of it).
pub fn run(
    words: &[&LyricWord],
    ms: f64,
    size: f32,
    active: bool,
    glow: bool,
    far: bool,
    ink: &Ink,
) -> gpui::Div {
    let rtl = words.iter().any(|w| super::is_rtl(&w.text));
    let last = words.last().copied();
    div()
        .flex()
        .flex_wrap()
        .items_baseline()
        .when(rtl, |d| d.flex_row_reverse())
        .when(far && !rtl, |d| d.justify_end())
        .children(groups(words).into_iter().map(|group| {
            let end = *group.last().expect("a group has a word");
            // No gap after the last word: on a far-side line it would hold the text off the edge.
            let gap = !last.is_some_and(|l| std::ptr::eq(l, end)) && end.text.ends_with(' ');
            div()
                .flex()
                .items_baseline()
                .whitespace_nowrap()
                .when(rtl, |d| d.flex_row_reverse())
                .when(gap, |d| if rtl { d.ml(px(size * 0.26)) } else { d.mr(px(size * 0.26)) })
                .children(group.into_iter().map(|w| match letters(w) {
                    Some(l) if active || glow => held(w, l, ms, size, active, glow, ink),
                    _ if active => glyph(w, ms, size, rtl, ink),
                    _ => div().child(w.text.trim_end().to_owned()).into_any_element(),
                }))
        }))
}

/// An instrumental break's note. On the line being played it pulses, larger and brighter and back
/// (`note-pulse`), on the song's clock so a pause holds it.
pub fn note(side: f32, color: Hsla, pulse_since: Option<f64>, ink: &Ink) -> AnyElement {
    let (scale, alpha) = match pulse_since.filter(|_| !ink.still) {
        Some(e) => {
            let t = (e.rem_euclid(PULSE_MS) / PULSE_MS) as f32;
            // ease-in-out, there and back.
            let k = (1. - (t * std::f32::consts::TAU).cos()) / 2.;
            (1. + 0.18 * k, 0.55 + 0.45 * k)
        }
        None => (1., 1.),
    };
    let s = side * scale;
    div()
        .relative()
        .size(px(side))
        .flex_none()
        .child(
            icon("MusicNote01Icon")
                .absolute()
                .left(px((side - s) / 2.))
                .top(px((side - s) / 2.))
                .size(px(s))
                .text_color(color.opacity(alpha)),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crest_and_halo_follow_the_clock() {
        let ink = Ink {
            dim: gpui::black(),
            lit: gpui::white(),
            dark: true,
            still: false,
            crest: Easing::cubic_bezier(0.3, 0.7, 0.4, 1.).unwrap(),
        };
        let l = LyricWord { text: "o".into(), start_ms: 1000, end_ms: 1300, bg: false };
        let note = LyricWord { text: "oh".into(), start_ms: 1000, end_ms: 2000, bg: false };
        assert_eq!(crest(&l, 900., &ink), (0., 1.));
        let (lift, scale) = crest(&l, 1360., &ink);
        assert!((lift + 0.12).abs() < 1e-3 && (scale - 1.12).abs() < 1e-3, "the peak at 40%");
        assert_eq!(crest(&l, 1900., &ink), (0., 1.));
        assert_eq!(halo(&l, &note, 999.), 0.);
        assert_eq!(halo(&l, &note, 1500.), 1.);
        assert!((halo(&l, &note, 2150. + 600.) - 0.5).abs() < 1e-3, "half let go");
        assert!(busy(&[note.clone()], 3000.) && !busy(&[note], 3400.));
    }
}
