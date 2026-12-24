//! The sums behind the equalizer's graph: where a frequency and a level sit on it, a curve as
//! samples, which thumb the pointer has, and what the listener's typing means. No drawing here.

use std::rc::Rc;

use limusic_core::equalizer::{response, Shape, CENTRES, MAX_POINTS, RANGE};
use player::{Band, BandKind};

/// The graph's ends, in Hz.
const LO: f64 = 20.;
const HI: f64 = 20_000.;
/// The level at the graph's top edge, and at its foot below zero: a slider's range and room for its
/// thumb at the end of it.
pub const TOP: f64 = 15.;
/// A curve's samples, evenly spread by ear: 48 to an octave, so a narrow peak keeps its tip.
const SAMPLES: usize = 481;
/// How far from a thumb a press still takes it, in pixels.
const REACH: f32 = 16.;
/// The widths a point takes: under one it is a hill, over ten a needle.
pub const Q: std::ops::RangeInclusive<f64> = 0.1..=12.;

/// Levels in dB at [`SAMPLES`] places from the graph's left to its right.
pub type Curve = Rc<[f32]>;

pub fn x_of(hz: f64) -> f32 {
    ((hz / LO).ln() / (HI / LO).ln()) as f32
}

pub fn hz_at(x: f32) -> f64 {
    LO * (HI / LO).powf(f64::from(x.clamp(0., 1.)))
}

/// 0 at the graph's top, 1 at its foot.
pub fn y_of(db: f64) -> f32 {
    (0.5 - db / (2. * TOP)) as f32
}

pub fn db_at(y: f32) -> f64 {
    (0.5 - f64::from(y)) * 2. * TOP
}

pub fn curve(bands: &[Band]) -> Curve {
    (0..SAMPLES).map(|i| response(bands, hz_at(place(i))) as f32).collect()
}

/// A preset's curve, small: a tenth of the samples is more than its tile has pixels.
pub fn sketch(shape: &Shape) -> Curve {
    let bands = shape.bands();
    (0..=48).map(|i| response(&bands, hz_at(i as f32 / 48.)) as f32).collect()
}

/// Where sample `i` sits across the graph.
fn place(i: usize) -> f32 {
    i as f32 / (SAMPLES - 1) as f32
}

/// The level of `curve` at `x`, between its samples.
pub fn level_at(curve: &[f32], x: f32) -> f32 {
    let at = x.clamp(0., 1.) * (curve.len() - 1) as f32;
    let i = (at as usize).min(curve.len() - 2);
    curve[i] + (curve[i + 1] - curve[i]) * (at - i as f32)
}

/// Where each thumb is: across the graph, and its level.
pub fn thumbs(shape: &Shape) -> Vec<(f32, f64)> {
    match shape {
        Shape::Sliders(levels) => {
            CENTRES.iter().zip(levels).map(|(hz, l)| (x_of(*hz), *l)).collect()
        }
        Shape::Points(bands) => bands.iter().map(|b| (x_of(b.freq), b.gain)).collect(),
    }
}

/// The thumb within reach of `(x, y)`, in pixels of a graph `w` by `h`; the nearest of two.
pub fn hit(shape: &Shape, (x, y): (f32, f32), (w, h): (f32, f32)) -> Option<usize> {
    thumbs(shape)
        .iter()
        .map(|(tx, db)| (tx * w - x).hypot(y_of(*db) * h - y))
        .enumerate()
        .filter(|(_, far)| *far <= REACH)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(i, _)| i)
}

/// A level as the controls keep it: in range, to a tenth. `snap` lets it rest at 0 when it is all
/// but there, which a hand cannot find by itself.
pub fn tidy_db(db: f64, snap: bool) -> f64 {
    if snap && db.abs() < 0.35 {
        return 0.;
    }
    // `+ 0.` so that a hair under zero is 0, not -0.
    (db.clamp(-RANGE, RANGE) * 10.).round() / 10. + 0.
}

/// A frequency in range, to three figures.
pub fn tidy_hz(hz: f64) -> f64 {
    let hz = hz.clamp(LO, HI);
    let step = 10f64.powf(hz.log10().floor() - 2.);
    (hz / step).round() * step
}

pub fn tidy_q(q: f64) -> f64 {
    (q.clamp(*Q.start(), *Q.end()) * 100.).round() / 100.
}

/// The slider whose column `x` is in.
pub fn column(x: f32) -> usize {
    let far = |i: &usize| (x_of(CENTRES[*i]) - x).abs();
    (0..CENTRES.len()).min_by(|a, b| far(a).total_cmp(&far(b))).unwrap_or(0)
}

/// The pointer went from one place to another with the button down: every slider it passed is left
/// on its line, however fast it went.
pub fn draw(levels: &mut [f64; 10], from: (f32, f64), to: (f32, f64), snap: bool) {
    let (lo, hi) = (from.0.min(to.0), from.0.max(to.0));
    for (level, hz) in levels.iter_mut().zip(CENTRES) {
        let x = x_of(hz);
        if (lo..=hi).contains(&x) && hi > lo {
            let t = f64::from((x - from.0) / (to.0 - from.0));
            *level = tidy_db(from.1 + (to.1 - from.1) * t, snap);
        }
    }
    levels[column(to.0)] = tidy_db(to.1, snap);
}

/// The sliders' sound as points, one for each slider that does something.
pub fn to_points(shape: &Shape) -> Vec<Band> {
    let bands = shape.bands().into_iter().filter(|b| b.gain.abs() >= 0.05);
    bands.map(|b| Band { gain: tidy_db(b.gain, false), q: tidy_q(b.q), ..b }).collect()
}

/// The points' sound at each slider.
pub fn to_sliders(shape: &Shape) -> [f64; 10] {
    let bands = shape.bands();
    CENTRES.map(|hz| tidy_db(response(&bands, hz), false))
}

/// Where a point asked for by a button goes: the middle of the widest stretch without one.
pub fn gap(bands: &[Band]) -> Option<f64> {
    if bands.len() >= MAX_POINTS {
        return None;
    }
    let mut at: Vec<f32> = bands.iter().map(|b| x_of(b.freq)).collect();
    at.extend([0., 1.]);
    at.sort_by(f32::total_cmp);
    let wide = at.windows(2).max_by(|a, b| (a[1] - a[0]).total_cmp(&(b[1] - b[0])))?;
    Some(tidy_hz(hz_at((wide[0] + wide[1]) / 2.)))
}

/// A new point at `hz`: broad enough to hear at once.
pub fn point(hz: f64, gain: f64) -> Band {
    Band { kind: BandKind::Peak, freq: tidy_hz(hz), gain: tidy_db(gain, true), q: 1. }
}

/// "+3.5", with a real minus sign, and no sign at 0.
pub fn db_text(db: f64) -> String {
    match (db * 10.).round() / 10. {
        d if d > 0. => format!("+{d:.1}"),
        d if d < 0. => format!("\u{2212}{:.1}", -d),
        _ => "0".to_owned(),
    }
}

/// "105 Hz", "1.25 kHz".
pub fn hz_text(hz: f64) -> String {
    match hz >= 1000. {
        true => format!("{} kHz", figure(hz / 1000., 2)),
        false => format!("{} Hz", figure(hz, 1)),
    }
}

/// The same for a label with no room: "105", "1.2k".
pub fn hz_label(hz: f64) -> String {
    match hz >= 1000. {
        true => format!("{}k", figure(hz / 1000., 1)),
        false => format!("{hz:.0}"),
    }
}

/// `n` with at most `places` decimals and no trailing zeros.
pub fn figure(n: f64, places: usize) -> String {
    let s = format!("{n:.places$}");
    match s.contains('.') {
        true => s.trim_end_matches('0').trim_end_matches('.').to_owned(),
        false => s,
    }
}

/// A number as someone types it: either decimal mark, either minus, a unit or none, and `k` for a
/// thousand.
pub fn typed(text: &str) -> Option<f64> {
    let text: String = text
        .to_lowercase()
        .chars()
        .filter(|c| !c.is_whitespace())
        .map(|c| match c {
            ',' => '.',
            '\u{2212}' | '\u{2013}' => '-',
            c => c,
        })
        .collect();
    let end = text.find(|c: char| !matches!(c, '0'..='9' | '.' | '-' | '+')).unwrap_or(text.len());
    let n: f64 = text[..end].parse().ok()?;
    Some(if text[end..].starts_with('k') { n * 1000. } else { n })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_go_there_and_back() {
        assert_eq!((x_of(20.), x_of(20_000.)), (0., 1.));
        for hz in [20., 31.25, 440., 1000., 16_000.] {
            assert!((hz_at(x_of(hz)) / hz - 1.).abs() < 1e-5, "{hz}");
        }
        for db in [-12., 0., 3.5, 12.] {
            assert!((db_at(y_of(db)) - db).abs() < 1e-5);
        }
        assert_eq!((y_of(TOP), y_of(-TOP)), (0., 1.));
    }

    #[test]
    fn a_thumb_sits_on_the_curve() {
        let shape = Shape::Sliders([6., 0., -4., 0., 0., 9., 0., 0., 0., -12.]);
        let curve = curve(&shape.bands());
        for (x, db) in thumbs(&shape) {
            assert!((f64::from(level_at(&curve, x)) - db).abs() < 0.1, "{x} {db}");
        }
        // The ends read without stepping past the last sample.
        assert_eq!(level_at(&curve, 1.), *curve.last().unwrap());
        assert_eq!(level_at(&curve, -3.), curve[0]);
    }

    #[test]
    fn a_press_takes_the_nearest_thumb_in_reach() {
        let size = (700., 230.);
        let flat = Shape::FLAT;
        let x = x_of(1000.) * 700.;
        assert_eq!(hit(&flat, (x + 5., 115.), size), Some(5));
        assert_eq!(hit(&flat, (x, 115. + REACH + 1.), size), None);
        let near = Shape::Points(vec![point(1000., 0.), point(1050., 0.)]);
        assert_eq!(hit(&near, (x_of(1050.) * 700., 115.), size), Some(1));
        assert_eq!(hit(&Shape::Points(vec![]), (x, 115.), size), None);
    }

    #[test]
    fn a_fast_stroke_leaves_no_slider_behind() {
        let mut levels = [0.; 10];
        // One mouse step across the whole graph, rising from -10 to 10.
        draw(&mut levels, (0., -10.), (1., 10.), true);
        assert!(levels.windows(2).all(|w| w[1] > w[0]), "{levels:?}");
        assert!(levels[0] < -8. && levels[9] == 10.);
        // Back over half of them the other way.
        draw(&mut levels, (1., 5.), (0.5, 5.), true);
        assert_eq!(levels[5..], [5.; 5]);
        assert!(levels[3] < 0.);
        // A press alone moves the one under it.
        let mut one = [0.; 10];
        draw(&mut one, (x_of(500.), 40.), (x_of(500.), 40.), true);
        assert_eq!(one, [0., 0., 0., 0., 12., 0., 0., 0., 0., 0.]);
    }

    #[test]
    fn values_are_tidy() {
        assert_eq!((tidy_db(0.3, true), tidy_db(0.3, false), tidy_db(99., true)), (0., 0.3, 12.));
        assert!(tidy_db(-0.01, false).is_sign_positive());
        assert_eq!((tidy_hz(1234.), tidy_hz(5.), tidy_hz(99_999.)), (1230., 20., 20_000.));
        assert_eq!((tidy_hz(31.25), tidy_q(0.), tidy_q(40.)), (31.3, 0.1, 12.));
        assert_eq!((column(0.), column(1.), column(x_of(1000.))), (0, 9, 5));
    }

    #[test]
    fn switching_kinds_keeps_the_sound() {
        let sliders = Shape::Sliders([6., 4., 2., 0., -3., -3., 0., 2., 4., 6.]);
        let points = Shape::Points(to_points(&sliders));
        assert!(points.valid());
        let back = to_sliders(&points);
        let Shape::Sliders(was) = sliders else { unreachable!() };
        assert!(was.iter().zip(back).all(|(a, b)| (a - b).abs() <= 0.2), "{back:?}");
        assert_eq!(to_points(&Shape::FLAT), vec![]);
        // The steepest shape there is still makes points the controls can hold.
        let steep = Shape::Sliders([12., -12., 12., -12., 12., -12., 12., -12., 12., -12.]);
        assert!(Shape::Points(to_points(&steep)).valid());
    }

    #[test]
    fn a_new_point_goes_where_there_is_room() {
        assert_eq!(gap(&[]), Some(632.));
        let next = gap(&[point(632., 0.)]).unwrap();
        assert!((100. ..130.).contains(&next) || (3000. ..4000.).contains(&next), "{next}");
        assert_eq!(gap(&[point(632., 0.); MAX_POINTS]), None);
    }

    #[test]
    fn words_and_numbers() {
        assert_eq!(
            (db_text(3.5), db_text(-0.04), db_text(-12.)),
            ("+3.5".into(), "0".into(), "\u{2212}12.0".into())
        );
        assert_eq!(
            (hz_text(105.), hz_text(1250.), hz_text(31.3)),
            ("105 Hz".into(), "1.25 kHz".into(), "31.3 Hz".into())
        );
        assert_eq!((hz_label(16_000.), hz_label(31.25)), ("16k".to_owned(), "31".to_owned()));
        for (text, want) in [
            ("+3.5 dB", 3.5),
            ("\u{2212}3,5", -3.5),
            ("1.2 kHz", 1200.),
            ("1k", 1000.),
            ("440hz", 440.),
            (" 20 000 ", 20_000.),
        ] {
            assert_eq!(typed(text), Some(want), "{text}");
        }
        for text in ["", "loud", "-", "1.2.3"] {
            assert_eq!(typed(text), None, "{text}");
        }
        // What a field shows is what it reads back.
        assert_eq!(typed(&db_text(-3.5)), Some(-3.5));
        assert_eq!(typed(&hz_text(1250.)), Some(1250.));
    }
}
