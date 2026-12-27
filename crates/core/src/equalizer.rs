//! The equalizer the listener sets: ten sliders or free points, a headphone correction under them,
//! and the headroom that keeps both from distorting. The filters themselves are mpv's
//! (`player::eq`); the sums here are the same ones it does, so the curve on screen is the sound.

use std::io::Read as _;
use std::sync::OnceLock;

use player::{Band, BandKind, EqCurve};
use serde::{Deserialize, Serialize};

/// The settings rows: what is heard, and the listener's own presets.
pub const KEY: &str = "equalizer";
pub const PRESETS_KEY: &str = "equalizer_presets";

/// The sliders' frequencies: the ten octaves of hearing.
pub const CENTRES: [f64; 10] =
    [31.25, 62.5, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 16000.0];
/// How far a slider or a point goes, in dB either way.
pub const RANGE: f64 = 12.0;
/// The most points the listener can place.
pub const MAX_POINTS: usize = 12;
/// The most filters a headphone correction may bring: more is a file that is not one.
const MAX_CORRECTION: usize = 20;
/// What YouTube's audio plays at. At 44.1 kHz the curve differs by a hair at the very top.
const RATE: f64 = 48_000.0;

/// The listener's own shape, over whatever the headphones need.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Shape {
    /// The level wanted at each of [`CENTRES`], in dB.
    Sliders([f64; 10]),
    Points(Vec<Band>),
}

impl Shape {
    pub const FLAT: Shape = Shape::Sliders([0.0; 10]);

    /// The filters that make it.
    pub fn bands(&self) -> Vec<Band> {
        match self {
            Shape::Sliders(levels) => sliders(levels),
            Shape::Points(bands) => bands.clone(),
        }
    }

    pub fn is_flat(&self) -> bool {
        match self {
            Shape::Sliders(levels) => levels.iter().all(|l| *l == 0.0),
            Shape::Points(bands) => bands.iter().all(|b| b.gain == 0.0),
        }
    }

    /// Whether every value is one the controls can show and the player will take.
    pub fn valid(&self) -> bool {
        let gain = |g: f64| (-RANGE..=RANGE).contains(&g);
        match self {
            Shape::Sliders(levels) => levels.iter().all(|l| gain(*l)),
            Shape::Points(bands) => {
                bands.len() <= MAX_POINTS && bands.iter().all(|b| b.valid() && gain(b.gain))
            }
        }
    }
}

/// A correction for one pair of headphones.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Headphones {
    pub name: String,
    pub bands: Vec<Band>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Equalizer {
    pub on: bool,
    pub shape: Shape,
    pub headphones: Option<Headphones>,
    /// The level over everything, in dB; `None` for the most that cannot distort.
    pub preamp: Option<f64>,
}

impl Default for Equalizer {
    fn default() -> Self {
        Equalizer { on: false, shape: Shape::FLAT, headphones: None, preamp: None }
    }
}

impl Equalizer {
    /// A stored one, or the default when there is none or it is not one this app could have saved.
    pub fn read(raw: Option<&str>) -> Self {
        raw.and_then(|raw| serde_json::from_str::<Self>(raw).ok())
            .filter(|e| e.shape.valid())
            .filter(|e| e.preamp.is_none_or(|p| (-24.0..=RANGE).contains(&p)))
            .filter(|e| e.headphones.as_ref().is_none_or(|h| correction_ok(&h.bands)))
            .unwrap_or_default()
    }

    /// Everything between the song and the speakers.
    pub fn bands(&self) -> Vec<Band> {
        let mut bands = self.shape.bands();
        bands.extend(self.headphones.iter().flat_map(|h| &h.bands));
        bands
    }

    /// The level over everything, worked out when it is left to the app.
    pub fn level(&self) -> f64 {
        self.preamp.unwrap_or_else(|| headroom(&self.bands()))
    }

    /// What the player should do. `original` lets the song through as it is but keeps the level, so
    /// that comparing the two is not won by the louder one.
    pub fn curve(&self, original: bool) -> EqCurve {
        match self.on {
            false => EqCurve::default(),
            true => EqCurve {
                preamp: self.level(),
                bands: if original { Vec::new() } else { self.bands() },
            },
        }
    }
}

/// A shape the listener saved under a name.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Preset {
    pub name: String,
    pub shape: Shape,
}

/// The saved presets, or `None` when what is stored cannot be read whole: saving is then off, so
/// that it can never overwrite them.
pub fn read_presets(raw: Option<&str>) -> Option<Vec<Preset>> {
    let Some(raw) = raw else { return Some(Vec::new()) };
    serde_json::from_str::<Vec<Preset>>(raw).ok().filter(|l| l.iter().all(|p| p.shape.valid()))
}

/// A filter's level at `hz`, in dB: the Audio EQ Cookbook's, as FFmpeg's filters compute it.
pub fn band_db(band: &Band, hz: f64) -> f64 {
    let w = std::f64::consts::TAU * band.freq / RATE;
    let (sin, cos) = w.sin_cos();
    let alpha = sin / (2.0 * band.q);
    let a = 10f64.powf(band.gain / 40.0);
    let (up, down, slope) = (a + 1.0, a - 1.0, 2.0 * a.sqrt() * alpha);
    let (b, d) = match band.kind {
        BandKind::Peak => (
            [1.0 + alpha * a, -2.0 * cos, 1.0 - alpha * a],
            [1.0 + alpha / a, -2.0 * cos, 1.0 - alpha / a],
        ),
        BandKind::LowShelf => (
            [
                a * (up - down * cos + slope),
                2.0 * a * (down - up * cos),
                a * (up - down * cos - slope),
            ],
            [up + down * cos + slope, -2.0 * (down + up * cos), up + down * cos - slope],
        ),
        BandKind::HighShelf => (
            [
                a * (up + down * cos + slope),
                -2.0 * a * (down + up * cos),
                a * (up + down * cos - slope),
            ],
            [up - down * cos + slope, 2.0 * (down - up * cos), up - down * cos - slope],
        ),
    };
    // |H|² by sin²(w/2): the plain form loses its digits in the bass, where cos is all but 1.
    let phi = (std::f64::consts::PI * hz / RATE).sin().powi(2);
    let power = |c: [f64; 3]| {
        let sum = c[0] + c[1] + c[2];
        sum * sum - 4.0 * (c[0] * c[1] + 4.0 * c[0] * c[2] + c[1] * c[2]) * phi
            + 16.0 * c[0] * c[2] * phi * phi
    };
    10.0 * (power(b) / power(d)).log10()
}

/// The level of `bands` together at `hz`, in dB.
pub fn response(bands: &[Band], hz: f64) -> f64 {
    bands.iter().map(|b| band_db(b, hz)).sum()
}

/// A slider's filter: a fifth wider than the octave it has to itself, which leaves the least of a
/// dip between two (0.6 dB with every slider at +6, where the usual octave leaves 1.1). The Q is the
/// Audio EQ Cookbook's for that width: one Q for all of them narrows the top filters as they near
/// the end of what a sample rate can carry, and left a 3 dB hole at 12 kHz.
fn slider(i: usize, gain: f64) -> Band {
    const OCTAVES: f64 = 1.2;
    let w = std::f64::consts::TAU * CENTRES[i] / RATE;
    let q = 0.5 / (std::f64::consts::LN_2 / 2.0 * OCTAVES * w / w.sin()).sinh();
    Band { kind: BandKind::Peak, freq: CENTRES[i], gain, q }
}

/// The filters whose sound together is `levels` at the sliders' frequencies.
///
/// Neighbouring filters overlap: ten of them all at +6 dB would make 10. So their gains are solved
/// for, and what a slider shows is what is heard there, where most equalizers only set each
/// filter to its slider and let the sum land where it may.
fn sliders(levels: &[f64; 10]) -> Vec<Band> {
    // How much of its gain filter j gives at centre i, turned around. It hardly depends on the
    // gain, and the rounds below make up for what it does.
    static BACK: OnceLock<[[f64; 10]; 10]> = OnceLock::new();
    let back = BACK.get_or_init(|| {
        invert(std::array::from_fn(|i| {
            std::array::from_fn(|j| band_db(&slider(j, RANGE / 2.0), CENTRES[i]) / (RANGE / 2.0))
        }))
    });
    let mut bands: Vec<Band> = (0..10).map(|i| slider(i, 0.0)).collect();
    if levels.iter().all(|l| *l == 0.0) {
        return bands;
    }
    for _ in 0..12 {
        let off: [f64; 10] = std::array::from_fn(|i| levels[i] - response(&bands, CENTRES[i]));
        for (band, row) in bands.iter_mut().zip(back) {
            let step: f64 = row.iter().zip(&off).map(|(m, e)| m * e).sum();
            band.gain = (band.gain + step).clamp(-30.0, 30.0);
        }
    }
    bands
}

/// Gauss and Jordan. The filters overlap little enough that no pivot comes near zero.
fn invert(mut m: [[f64; 10]; 10]) -> [[f64; 10]; 10] {
    let mut out: [[f64; 10]; 10] =
        std::array::from_fn(|i| std::array::from_fn(|j| f64::from(i == j)));
    for i in 0..10 {
        let pivot = m[i][i];
        for j in 0..10 {
            m[i][j] /= pivot;
            out[i][j] /= pivot;
        }
        for r in (0..10).filter(|r| *r != i) {
            let f = m[r][i];
            for j in 0..10 {
                m[r][j] -= f * m[i][j];
                out[r][j] -= f * out[i][j];
            }
        }
    }
    out
}

/// The level that brings the loudest point of `bands` back to where it was: 0 when nothing is
/// boosted, else as far down as the highest boost goes up, to the next tenth.
pub fn headroom(bands: &[Band]) -> f64 {
    const POINTS: i32 = 240;
    let step = |i: f64| 1000f64.powf(i / f64::from(POINTS));
    let at = |hz: f64| (hz, response(bands, hz));
    let top = |a: (f64, f64), b: (f64, f64)| if b.1 > a.1 { b } else { a };
    let near = (0..=POINTS)
        .map(|i| 20.0 * step(f64::from(i)))
        // A narrow peak can stand between two of them.
        .chain(bands.iter().map(|b| b.freq))
        .map(at)
        .fold((1000.0, 0.0), top);
    // Two that overlap are highest between their centres: a closer look, a step to either side.
    let (_, peak) = (-8..=8).map(|i| at(near.0 * step(f64::from(i) / 8.0))).fold(near, top);
    // A hair under a tenth is that tenth, not the next.
    0.0 - (peak * 10.0 - 0.01).ceil().max(0.0) / 10.0
}

fn correction_ok(bands: &[Band]) -> bool {
    !bands.is_empty() && bands.len() <= MAX_CORRECTION && bands.iter().all(Band::valid)
}

/// The filters of a parametric equalizer file (Equalizer APO's words, which AutoEq, Peace, Squiglink
/// and oratory1990's lists all write), or `None` when it holds none, or one this cannot play: half a
/// correction is worse than none. Its preamp is left out: [`headroom`] works out its own.
pub fn parse_filters(text: &str) -> Option<Vec<Band>> {
    let mut bands = Vec::new();
    for line in text.lines() {
        // `Filter 1: ON PK Fc 105 Hz Gain 5.5 dB Q 0.70`, the number and the Q optional.
        let Some((head, rest)) = line.split_once(':') else { continue };
        if !head.trim().to_ascii_lowercase().starts_with("filter") {
            continue;
        }
        let words: Vec<String> =
            rest.split_whitespace().map(|w| w.to_ascii_uppercase().replace(',', ".")).collect();
        if words.first().map(String::as_str) != Some("ON") {
            continue;
        }
        let after = |word: &str| {
            words.iter().position(|w| w == word).and_then(|i| words.get(i + 1)?.parse::<f64>().ok())
        };
        let kind = match words.get(1)?.as_str() {
            "PK" | "PEQ" => BandKind::Peak,
            "LSC" | "LS" | "LSQ" => BandKind::LowShelf,
            "HSC" | "HS" | "HSQ" => BandKind::HighShelf,
            // An empty row of the editor that wrote it.
            "NONE" => continue,
            _ => return None,
        };
        // `LS 6dB Fc`, `LSC 10.8 dB Fc`: a slope, which is none of these filters.
        if words.get(2)? != "FC" {
            return None;
        }
        let freq = after("FC")?;
        let q = match (after("Q"), after("OCT"), kind) {
            (Some(q), ..) => q,
            // `BW Oct 0.167`, the cookbook's bandwidth.
            (None, Some(octaves), _) => {
                let w = std::f64::consts::TAU * freq / RATE;
                0.5 / (std::f64::consts::LN_2 / 2.0 * octaves * w / w.sin()).sinh()
            }
            // A peak has to say how wide it is.
            (None, None, BandKind::Peak) => return None,
            _ => std::f64::consts::FRAC_1_SQRT_2,
        };
        bands.push(Band { kind, freq, gain: after("GAIN")?, q });
    }
    correction_ok(&bands).then_some(bands)
}

/// `eq` as that file: its bands, the headphones' correction among them, and its level.
/// Equalizer APO, Peace, EasyEffects and Poweramp read it, and so does [`parse_filters`] up to the
/// [`MAX_CORRECTION`] bands a pair of headphones may have.
pub fn write_filters(eq: &Equalizer) -> String {
    let mut out = format!("Preamp: {:.1} dB\n", eq.level());
    let bands = eq.bands();
    // A band that changes nothing would only fill the list.
    for (i, b) in bands.iter().filter(|b| b.gain.abs() >= 0.005).enumerate() {
        let kind = match b.kind {
            BandKind::Peak => "PK",
            BandKind::LowShelf => "LSC",
            BandKind::HighShelf => "HSC",
        };
        let (n, freq, gain, q) = (i + 1, b.freq, b.gain, b.q);
        out += &format!("Filter {n}: ON {kind} Fc {freq:.1} Hz Gain {gain:.2} dB Q {q:.3}\n");
    }
    out
}

/// Corrections for some 6,000 headphones: AutoEq's recommended ones (MIT, THIRD-PARTY-NOTICES.md),
/// packed by `scripts/headphones.py`. About a megabyte unpacked: hold it only while it is searched.
pub struct Catalogue {
    text: String,
    /// Each line, and its name as it is searched: letters and digits only, in lower case.
    rows: Vec<(std::ops::Range<usize>, String)>,
}

fn plain(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

impl Catalogue {
    #[allow(clippy::new_without_default)]
    pub fn new() -> Self {
        let mut text = String::new();
        flate2::read::GzDecoder::new(&include_bytes!("../assets/headphones.tsv.gz")[..])
            .read_to_string(&mut text)
            .expect("the bundled headphones unpack");
        let mut at = 0;
        let rows = text
            .split_inclusive('\n')
            .map(|line| {
                let row = at..at + line.trim_end().len();
                at += line.len();
                (row, plain(line.split('\t').next().unwrap_or_default()))
            })
            .collect();
        Catalogue { text, rows }
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    pub fn name(&self, row: usize) -> &str {
        self.text[self.rows[row].0.clone()].split('\t').next().unwrap_or_default()
    }

    pub fn get(&self, row: usize) -> Option<Headphones> {
        let (name, filters) = self.text[self.rows.get(row)?.0.clone()].split_once('\t')?;
        let bands = filters
            .split(' ')
            .map(|f| {
                let (kind, rest) = match f.as_bytes().first()? {
                    b'l' => (BandKind::LowShelf, &f[1..]),
                    b'h' => (BandKind::HighShelf, &f[1..]),
                    _ => (BandKind::Peak, f),
                };
                let mut n = rest.split(',').map(|v| v.parse::<f64>().ok());
                let (freq, gain, q) = (n.next()??, n.next()?? / 10.0, n.next()?? / 100.0);
                Some(Band { kind, freq, gain, q })
            })
            .collect::<Option<_>>()?;
        Some(Headphones { name: name.to_owned(), bands })
    }

    /// The rows whose names hold every word of `query`, however it is spaced or hyphened
    /// ("wh1000xm4" finds the WH-1000XM4). Names with a word that starts it come first ("hd 600" is
    /// the HD 600, not the AH-D600), then the shorter: the headphones before their variants.
    pub fn search(&self, query: &str) -> Vec<usize> {
        let words: Vec<String> =
            query.split_whitespace().map(plain).filter(|w| !w.is_empty()).collect();
        let whole = plain(query);
        let mut hits: Vec<usize> = (0..self.rows.len())
            .filter(|&r| words.iter().all(|w| self.rows[r].1.contains(w)))
            .collect();
        if !words.is_empty() {
            let starts = |name: &str| {
                let words = name.char_indices().filter(|(i, c)| {
                    c.is_alphanumeric() && !name[..*i].ends_with(char::is_alphanumeric)
                });
                words.map(|(i, _)| plain(&name[i..])).any(|rest| rest.starts_with(&whole))
            };
            hits.sort_by_cached_key(|&r| {
                let name = &self.rows[r].1;
                (!starts(self.name(r)), !name.contains(&whole), name.len(), r)
            });
        }
        hits
    }

    /// The headphones among this computer's sound outputs, by what the system calls each
    /// ("WH-1000XM4", "Headphones (AirPods Pro Stereo)"). The longest name wins, so a Pro is not
    /// taken for the plain model; a name without its maker, which is how they announce themselves,
    /// counts from five letters on.
    pub fn worn(&self, outputs: &[String]) -> Vec<usize> {
        let mut found: Vec<usize> = outputs
            .iter()
            .map(|o| plain(o))
            .filter_map(|output| {
                (0..self.rows.len())
                    .filter_map(|r| {
                        let model = plain(self.name(r).split_once(' ')?.1);
                        (model.len() >= 5 && output.contains(&model)).then_some((model.len(), r))
                    })
                    // Of two as long, the first: they are in order of name.
                    .max_by_key(|(len, r)| (*len, std::cmp::Reverse(*r)))
            })
            .map(|(_, r)| r)
            .collect();
        found.sort_unstable();
        found.dedup();
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn peak(freq: f64, gain: f64, q: f64) -> Band {
        Band { kind: BandKind::Peak, freq, gain, q }
    }

    #[test]
    fn a_slider_is_heard_at_what_it_shows() {
        let ends: [f64; 10] = std::array::from_fn(|i| if i % 2 == 0 { RANGE } else { -RANGE });
        let steep = [12.0, 12.0, 12.0, 0.0, 0.0, -12.0, -12.0, 0.0, 12.0, 12.0];
        for levels in [[6.0; 10], [RANGE; 10], [-RANGE; 10], ends, steep, [0.0; 10]] {
            let bands = Shape::Sliders(levels).bands();
            for (hz, want) in CENTRES.iter().zip(levels) {
                let got = response(&bands, *hz);
                assert!((got - want).abs() < 0.05, "{levels:?} at {hz}: {got}");
            }
            assert!(bands.iter().all(Band::valid));
        }
        // All of them up is a level, not a comb: little is lost or gained between two of them.
        let up = Shape::Sliders([6.0; 10]).bands();
        for step in 0..=450 {
            let hz = CENTRES[0] * 2f64.powf(f64::from(step) / 50.0);
            assert!((response(&up, hz) - 6.0).abs() < 0.7, "{hz}: {}", response(&up, hz));
        }
    }

    #[test]
    fn a_written_file_reads_back_as_the_same_sound() {
        let mut levels = [0.0; 10];
        (levels[0], levels[3], levels[9]) = (6.0, -4.5, 3.0);
        let pair = Headphones {
            name: "A pair".into(),
            bands: vec![Band { kind: BandKind::LowShelf, freq: 105.0, gain: -2.5, q: 0.7 }],
        };
        let eq = Equalizer {
            on: true,
            shape: Shape::Sliders(levels),
            headphones: Some(pair),
            preamp: None,
        };
        let text = write_filters(&eq);
        assert!(
            text.starts_with(&format!("Preamp: {:.1} dB\nFilter 1: ON ", eq.level())),
            "{text}"
        );
        assert!(text.contains("ON LSC Fc 105.0 Hz Gain -2.50 dB Q 0.700"), "{text}");
        let back = parse_filters(&text).expect("our own file");
        for hz in [30.0, 105.0, 250.0, 1000.0, 5000.0, 16000.0] {
            let (a, b) = (response(&eq.bands(), hz), response(&back, hz));
            assert!((a - b).abs() < 0.05, "{hz} Hz: {a} became {b}");
        }
    }

    #[test]
    fn filters_are_what_they_say() {
        assert!((band_db(&peak(1000.0, 6.0, 1.4), 1000.0) - 6.0).abs() < 1e-9);
        assert!((band_db(&peak(31.25, -9.0, 1.4), 31.25) + 9.0).abs() < 1e-6);
        assert!(band_db(&peak(1000.0, 6.0, 1.4), 20.0).abs() < 0.01);
        for (kind, full, none) in
            [(BandKind::LowShelf, 20.0, 18_000.0), (BandKind::HighShelf, 20_000.0, 20.0)]
        {
            let shelf = Band { kind, freq: 600.0, gain: 8.0, q: 0.7 };
            assert!((band_db(&shelf, full) - 8.0).abs() < 0.05);
            assert!((band_db(&shelf, 600.0) - 4.0).abs() < 1e-6);
            assert!(band_db(&shelf, none).abs() < 0.05);
        }
    }

    /// Against a number this did not work out itself: AutoEq writes a preamp into each correction,
    /// here the 1Custom SA02's.
    #[test]
    fn headroom_covers_the_highest_boost_and_no_more() {
        assert_eq!(headroom(&[]), 0.0);
        assert_eq!(headroom(&[peak(100.0, -6.0, 1.0)]), 0.0);
        assert_eq!(headroom(&[peak(1234.0, 6.0, 18.0)]), -6.0);
        // Highest between the two, where neither has its centre.
        let two = [peak(1005.0, 6.0, 18.0), peak(1029.0, 6.0, 18.0)];
        assert!(response(&two, 1017.0) + headroom(&two) <= 0.0, "{}", headroom(&two));
        let one = parse_filters(
            "Preamp: -6.0 dB\nFilter 1: ON LSC Fc 105 Hz Gain 5.5 dB Q 0.70\n\
             Filter 2: ON PK Fc 180 Hz Gain -3.3 dB Q 0.57\n\
             Filter 3: ON PK Fc 9140 Hz Gain 5.6 dB Q 3.46\n\
             Filter 4: ON PK Fc 3842 Hz Gain 6.4 dB Q 3.05\n\
             Filter 5: ON PK Fc 2458 Hz Gain -5.3 dB Q 4.04\n\
             Filter 6: ON HSC Fc 10000 Hz Gain -1.1 dB Q 0.70\n\
             Filter 7: ON PK Fc 893 Hz Gain 1.6 dB Q 2.04\n\
             Filter 8: ON PK Fc 5939 Hz Gain -3.1 dB Q 6.00\n\
             Filter 9: ON PK Fc 368 Hz Gain -0.6 dB Q 1.31\n\
             Filter 10: ON PK Fc 166 Hz Gain 0.4 dB Q 1.76\n",
        )
        .unwrap();
        assert_eq!(one.len(), 10);
        assert!((headroom(&one) + 6.0).abs() < 0.25, "{}", headroom(&one));
    }

    #[test]
    fn files_are_read_whole_or_refused() {
        let one = |s| parse_filters(s);
        assert_eq!(one("Filter: ON PK Fc 100 Hz Gain 3 dB Q 1"), Some(vec![peak(100.0, 3.0, 1.0)]));
        // A decimal comma, a filter switched off, an empty one, Windows line ends.
        let odd = "# mine\r\nFilter 1: ON PK Fc 100,5 Hz Gain -3,5 dB Q 1,41\r\n\
                   Filter 2: OFF PK Fc 5 Hz Gain 90 dB Q 1\r\nFilter 3: ON None\r\n";
        assert_eq!(one(odd), Some(vec![peak(100.5, -3.5, 1.41)]));
        let shelf = one("Filter 1: ON LS Fc 100 Hz Gain 3 dB").unwrap();
        assert_eq!((shelf[0].kind, shelf[0].q), (BandKind::LowShelf, 0.5f64.sqrt()));
        let octave = one("Filter 1: ON PEQ Fc 100 Hz Gain 1.0 dB BW Oct 1").unwrap();
        assert!((octave[0].q - 2f64.sqrt()).abs() < 1e-3, "{}", octave[0].q);
        for bad in [
            "",
            "just a note",
            "GraphicEQ: 20 -6.1; 21 -6.0",
            "Filter 1: ON PK Fc 100 Hz Gain 3 dB Q 1\nFilter 2: ON LP Fc 90 Hz",
            "Filter 1: ON PK Fc 100 Hz Gain 300 dB Q 1",
            "Filter 1: ON PK Fc 100 Hz Gain 3 dB",
            "Filter 1: ON LS 6dB Fc 100 Hz Gain 3 dB",
            "Filter 1: ON LSC 10.8 dB Fc 100 Hz Gain 3 dB",
            "Filter 1: ON PK Fc NaN Hz Gain 3 dB Q 1",
        ] {
            assert_eq!(one(bad), None, "{bad}");
        }
        let many = "Filter: ON PK Fc 100 Hz Gain 3 dB Q 1\n".repeat(MAX_CORRECTION + 1);
        assert_eq!(one(&many), None);
    }

    #[test]
    fn every_bundled_pair_reads_and_is_found() {
        let all = Catalogue::new();
        assert!(all.len() > 6000);
        for row in 0..all.len() {
            let h = all.get(row).unwrap_or_else(|| panic!("row {row}: {}", all.name(row)));
            assert!(correction_ok(&h.bands), "{h:?}");
        }
        for query in ["wh1000xm4", "Sony WH-1000XM4", "sony wh 1000 xm4"] {
            assert_eq!(all.name(all.search(query)[0]), "Sony WH-1000XM4", "{query}");
        }
        assert_eq!(all.name(all.search("hd 600")[0]), "Sennheiser HD 600");
        assert!(all.search("no such headphones").is_empty());
        assert_eq!(all.search("  ").len(), all.len());
    }

    #[test]
    fn a_connected_pair_is_recognised() {
        let all = Catalogue::new();
        let worn =
            |o: &str| all.worn(&[o.to_owned()]).iter().map(|r| all.name(*r)).collect::<Vec<_>>();
        assert_eq!(worn("WH-1000XM4"), ["Sony WH-1000XM4"]);
        assert_eq!(worn("Headphones (WH-1000XM4 Stereo)"), ["Sony WH-1000XM4"]);
        assert_eq!(worn("Someone's AirPods Pro"), ["Apple AirPods Pro"]);
        for other in ["Built-in Audio Analog Stereo", "HDMI / DisplayPort - USB Audio", "Speakers"]
        {
            assert!(worn(other).is_empty(), "{other}: {:?}", worn(other));
        }
    }

    #[test]
    fn saved_presets_read_whole_or_not_at_all() {
        assert_eq!(read_presets(None), Some(vec![]));
        let mine = Preset { name: "Mine".into(), shape: Shape::Sliders([1.5; 10]) };
        let raw = serde_json::to_string(&[&mine]).unwrap();
        assert_eq!(read_presets(Some(&raw)), Some(vec![mine]));
        assert_eq!(read_presets(Some("nonsense")), None);
        assert_eq!(read_presets(Some(&raw.replacen("1.5", "99", 1))), None);
    }

    #[test]
    fn what_is_saved_reads_back_and_nonsense_does_not() {
        let eq = Equalizer {
            on: true,
            shape: Shape::Points(vec![peak(100.0, 3.0, 1.0)]),
            headphones: Catalogue::new().get(0),
            preamp: Some(-3.0),
        };
        let raw = serde_json::to_string(&eq).unwrap();
        assert_eq!(Equalizer::read(Some(&raw)), eq);
        let off = Equalizer::default();
        for bad in [None, Some("{}"), Some("nonsense"), Some(&*raw.replace("100.0", "1.0"))] {
            assert_eq!(Equalizer::read(bad), off);
        }
        // Compared at one level: the song as it is keeps the preamp, and off keeps nothing.
        assert_eq!(eq.curve(true), EqCurve { preamp: -3.0, bands: vec![] });
        assert_eq!(eq.curve(false).bands.len(), 11);
        assert_eq!(Equalizer { on: false, ..eq }.curve(false), EqCurve::default());
    }
}
