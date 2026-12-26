//! The equalizer, and the spectrum its window draws, as entries of mpv's filter chain.
//!
//! mpv changes a filter in two ways. New text (`af set`) builds a new filter whose memory is empty,
//! which mid-song is a loud click. A command (`af-command`) moves the running one, which nobody
//! hears; but mpv builds the graph again from its text after a seek and at the end of a file, and
//! what the commands did is gone. So the text never holds a value: `asendcmd` at the head of the
//! graph reads them from a file as the graph starts, and a change goes out as commands in small
//! steps, then into that file. Entries whose text is unchanged are kept as they are by `af set`, so
//! a new track's gain, a tempo or the spectrum coming and going leave the equalizer running.

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use libmpv2::mpv_node::MpvNode;
use libmpv2::Mpv;

use super::{apply_filters, lavfi_path, quoted, validate_lavfi, Decks, Error, Player};

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BandKind {
    LowShelf,
    Peak,
    HighShelf,
}

/// One filter: `gain` dB at (a shelf: beyond) `freq` Hz, `q` its narrowness.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Band {
    pub kind: BandKind,
    pub freq: f64,
    pub gain: f64,
    pub q: f64,
}

impl Band {
    /// What the filters take without a complaint, at every sample rate the chain runs at.
    pub fn valid(&self) -> bool {
        (10.0..=20_000.0).contains(&self.freq)
            && (-30.0..=30.0).contains(&self.gain)
            && (0.05..=20.0).contains(&self.q)
    }
}

/// What the equalizer does to the sound: `preamp` dB over everything, then each band. The default
/// does nothing.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct EqCurve {
    pub preamp: f64,
    pub bands: Vec<Band>,
}

/// FFmpeg's filter for each [`BandKind`], in the order of [`Slots`].
const FILTERS: [&str; 3] = ["lowshelf", "equalizer", "highshelf"];
/// A slot nobody uses, and where a new one starts: no gain, so it passes the sound untouched.
const REST: [f64; 3] = [1000.0, 0.0, 1.0];

/// How many filters of each kind the chain holds. It only grows: one no band uses sits at 0 dB.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Slots([u8; 3]);

impl Slots {
    fn of(bands: &[Band]) -> Self {
        let mut n = [0; 3];
        bands.iter().for_each(|b| n[b.kind as usize] += 1);
        Slots(n)
    }

    fn max(self, other: Self) -> Self {
        Slots(std::array::from_fn(|i| self.0[i].max(other.0[i])))
    }

    pub(crate) fn is_empty(self) -> bool {
        self == Self::default()
    }

    /// Each filter's name in the graph, which is also what a command calls it by.
    fn names(self) -> impl Iterator<Item = String> {
        let kinds = FILTERS.iter().zip(self.0);
        kinds.flat_map(|(f, n)| (0..n).map(move |i| format!("{f}@eq{i}")))
    }

    fn flat(self) -> Vec<[f64; 3]> {
        vec![REST; self.0.iter().map(|&n| n as usize).sum()]
    }
}

/// Where the filters stand: the preamp in dB, and each slot's frequency, gain and Q.
#[derive(Debug, Clone, PartialEq, Default)]
struct Levels {
    preamp: f64,
    slots: Vec<[f64; 3]>,
}

impl Levels {
    /// `curve` over `slots`; one it does not use keeps its place in `was` and loses its gain.
    fn of(curve: &EqCurve, slots: Slots, was: &[[f64; 3]]) -> Self {
        let mut out: Vec<[f64; 3]> = was.iter().map(|s| [s[0], 0.0, s[2]]).collect();
        let mut next = [0, slots.0[0] as usize, (slots.0[0] + slots.0[1]) as usize];
        for b in &curve.bands {
            let at = &mut next[b.kind as usize];
            out[*at] = [b.freq, b.gain, b.q];
            *at += 1;
        }
        Levels { preamp: curve.preamp, slots: out }
    }

    /// One step of the way to `to`, landing on it once the rest is too small to hear.
    fn toward(&self, to: &Self) -> Self {
        let db = |a: f64, b: f64| match b - a {
            d if d.abs() < 0.02 => b,
            d => a + (d * 0.4).clamp(-1.5, 1.5),
        };
        let ratio = |a: f64, b: f64| match b / a {
            r if (r - 1.0).abs() < 0.005 => b,
            r => a * r.powf(0.4),
        };
        let slots = self.slots.iter().zip(&to.slots);
        Levels {
            // The graph slides this one by itself ([`preamp`]).
            preamp: to.preamp,
            slots: slots
                .map(|(a, b)| [ratio(a[0], b[0]), db(a[1], b[1]), ratio(a[2], b[2])])
                .collect(),
        }
    }

    /// The commands that take the filters from `was` here: filter, command, value. None of the
    /// values holds a quote.
    fn commands(&self, slots: Slots, was: Option<&Self>) -> Vec<(String, &'static str, String)> {
        let mut out = Vec::new();
        if was.is_none_or(|w| w.preamp != self.preamp) {
            out.push((PREAMP.into(), "volume", preamp(self.preamp)));
        }
        for (i, name) in slots.names().enumerate() {
            for (k, command) in ["f", "g", "w"].into_iter().enumerate() {
                let v = self.slots[i][k];
                if was.is_none_or(|w| w.slots[i][k] != v) {
                    out.push((name.clone(), command, format!("{v:.4}")));
                }
            }
        }
        out
    }
}

/// The preamp's filter, which sits in the limiter's graph rather than with the bands.
const PREAMP: &str = "volume@preamp";

/// The preamp as an expression, worked out for every 64 samples: at most 0.13 dB from the last, or
/// straight there from the 0 a graph starts with. mpv takes a command only between two frames of
/// the song, and a level that moved in jumps 20 ms apart was heard as clicks.
fn preamp(db: f64) -> String {
    format!("if(volume,volume*clip({0:.6}/volume,0.985,1.015),{0:.6})", 10f64.powf(db / 20.0))
}

/// The equalizer's state on the decks: both play through the same one.
#[derive(Default)]
pub(crate) struct Eq {
    now: Levels,
    target: Levels,
    /// A thread is walking `now` to `target`.
    gliding: bool,
    /// This libmpv has every filter the equalizer needs.
    checked: bool,
}

fn levels_path(decks: &Decks) -> PathBuf {
    // Beside the reverb's rooms, which `clear_caches` leaves alone.
    Path::new(&decks.cache_dir).join("effects").join("equalizer.cmd")
}

/// Write what a graph starts from. The interval opens on its first frame: mpv counts a graph's time
/// from its own start.
fn write_levels(decks: &Decks, slots: Slots, levels: &Levels) -> std::io::Result<()> {
    let set: Vec<String> = levels
        .commands(slots, None)
        .into_iter()
        .map(|(filter, command, value)| format!("[enter] {filter} {command} '{value}'"))
        .collect();
    let path = levels_path(decks);
    std::fs::create_dir_all(path.parent().unwrap())?;
    let new = path.with_extension("tmp");
    std::fs::write(&new, format!("0-1000000000 {};\n", set.join(", ")))?;
    std::fs::rename(&new, &path)
}

/// The equalizer's two entries. The bands are built again when there are more of them, so nothing
/// that holds sound back may sit with them: what it held would be lost. The preamp and the limiter
/// do, and their entry never changes. The limiter only touches what would clip: boosts with a
/// preamp set by hand, or a peak the headroom's curve cannot foresee.
pub(crate) fn entries(decks: &Decks, slots: Slots) -> String {
    let entry = |label: &str, graph: String| {
        format!("@{label}:lavfi=graph=%{}%{graph}:o=%9%threads=1", graph.len())
    };
    // Each graph takes the lines that name one of its filters and passes over the others.
    let start = format!("asendcmd=f={}", lavfi_path(&levels_path(decks)));
    // A biquad past half the sample rate is an error, and an error here is silence: rates too low
    // for 20 kHz are resampled.
    let mut bands = format!("aformat=sample_rates=44100|48000|88200|96000|176400|192000,{start}");
    for name in slots.names() {
        // Doubles: at 31 Hz a single's rounding is audible as noise. `tdii` keeps its memory
        // through a change of coefficients; `zdf` clicked (measured, mpv 0.42).
        bands.push_str(&format!(",{name}=f={}:t=q:w={}:g=0:a=tdii:r=f64", REST[0], REST[2]));
    }
    let level = format!(
        "{start},asetnsamples=n=64:p=0,{PREAMP}=volume=0:eval=frame:precision=double,\
         asetnsamples=n=1024:p=0,alimiter=limit=1:level=disabled:latency=1"
    );
    format!("{},{}", entry("eq", bands), entry("eqlevel", level))
}

fn send(decks: &Decks, slots: Slots, levels: &Levels, was: Option<&Levels>) {
    for (filter, command, value) in levels.commands(slots, was) {
        for mpv in (0..2).filter_map(|d| decks.mpv(d)) {
            // Refused while a deck has no graph yet, which will start from the file.
            let entry = if filter == PREAMP { "eqlevel" } else { "eq" };
            let _ = mpv.command("af-command", &[entry, command, &quoted(&value), &filter]);
        }
    }
}

const STEP: Duration = Duration::from_millis(12);

fn glide(decks: &Decks) {
    loop {
        let slots = decks.af.lock().unwrap().eq;
        let mut eq = decks.eq.lock().unwrap();
        if eq.now == eq.target {
            if let Err(e) = write_levels(decks, slots, &eq.now) {
                tracing::warn!(error = %e, "could not keep the equalizer's values for the next seek");
            }
            // All of them again: a graph may have started from the older file on the way here.
            send(decks, slots, &eq.now, None);
            eq.gliding = false;
            return;
        }
        let next = eq.now.toward(&eq.target);
        send(decks, slots, &next, Some(&eq.now));
        eq.now = next;
        drop(eq);
        std::thread::sleep(STEP);
    }
}

fn glide_to(decks: &Arc<Decks>, target: impl FnOnce(&Levels) -> Levels) {
    let mut eq = decks.eq.lock().unwrap();
    eq.target = target(&eq.now);
    if !eq.gliding && eq.now != eq.target {
        let decks = decks.clone();
        let thread = std::thread::Builder::new().name("mpv-equalizer".into());
        eq.gliding = thread.spawn(move || glide(&decks)).is_ok();
    }
}

/// Put `slots` in the chain. Filters already there are brought to 0 dB first, where one can be
/// swapped for another without a sound.
fn grow(decks: &Arc<Decks>, slots: Slots) -> Result<(), Error> {
    if !decks.af.lock().unwrap().eq.is_empty() {
        glide_to(decks, |now| Levels {
            preamp: now.preamp,
            slots: now.slots.iter().map(|s| [s[0], 0.0, s[2]]).collect(),
        });
        while decks.eq.lock().unwrap().gliding {
            std::thread::sleep(STEP);
        }
        // Until the last of the old gain has left the filters' memory.
        std::thread::sleep(Duration::from_millis(80));
    }
    let mut af = decks.af.lock().unwrap();
    let mut eq = decks.eq.lock().unwrap();
    let flat = Levels { preamp: eq.now.preamp, slots: slots.flat() };
    let failed = |e: String| Error::Equalizer(e);
    write_levels(decks, slots, &flat).map_err(|e| failed(e.to_string()))?;
    if !eq.checked {
        validate_lavfi(&entries(decks, slots)).map_err(|e| failed(e.to_string()))?;
        eq.checked = true;
    }
    let previous = *af;
    af.eq = slots;
    for deck in 0..2 {
        if let Err(e) = apply_filters(decks, deck, &af) {
            *af = previous;
            let _ = write_levels(decks, previous.eq, &eq.now);
            for deck in 0..2 {
                let _ = apply_filters(decks, deck, &previous);
            }
            return Err(e);
        }
    }
    eq.now = flat.clone();
    eq.target = flat;
    Ok(())
}

/// How many bands [`Player::spectrum`] measures, spread evenly (by ear) between its ends.
pub const SPECTRUM_BANDS: usize = 24;
const SPECTRUM_ENDS: (f64, f64) = (25.0, 18_000.0);
/// What `aspectralstats` reads a full-scale tone's power as, in dB.
const SPECTRUM_REF: f64 = -37.4;

/// The middle of a spectrum band, in Hz.
pub fn spectrum_hz(band: usize) -> f64 {
    let (lo, hi) = SPECTRUM_ENDS;
    lo * (hi / lo).powf(band as f64 / (SPECTRUM_BANDS - 1) as f64)
}

/// The spectrum's entry, for a song of `channels`. A copy of the song is split into bands which ride
/// beside it as extra channels, are measured, and are dropped again: the song's own channels come
/// out bit for bit as they went in. `aspectralstats` gives a band's mean and variance, so its
/// power, at half the cost of `astats`.
pub(crate) fn meter_entry(channels: u8) -> String {
    let n = SPECTRUM_BANDS;
    let step = (spectrum_hz(1) / spectrum_hz(0)).sqrt();
    let q = 1.0 / (step - 1.0 / step);
    let (mix, back) = match channels {
        1 => ("mono|c0=c0", "mono|c0=c0"),
        _ => ("mono|c0=0.5*c0+0.5*c1", "stereo|c0=c0|c1=c1"),
    };
    let pads = |p: &str| (0..n).map(|i| format!("[{p}{i}]")).collect::<String>();
    let bands: String = (0..n)
        .map(|i| format!("[t{i}]bandpass=f={:.1}:t=q:w={q:.3}[b{i}];", spectrum_hz(i)))
        .collect();
    let graph = format!(
        "asplit[song][copy];[copy]pan={mix},asplit={n}{};{bands}[song]{}amerge=inputs={},\
         aspectralstats=win_size=1024:overlap=0:measure=mean+variance,pan={back}",
        pads("t"),
        pads("b"),
        n + 1
    );
    format!("@meter:lavfi=graph=%{}%{graph}:o=%9%threads=1", graph.len())
}

/// The channels a deck's song has when the spectrum can ride beside them, else 0: past stereo they
/// would come back in the wrong places, and a low sample rate has no room for the top bands. `None`
/// with nothing playing. The filter that mixes the vocals in hands on stereo, whatever the song is.
fn meterable(mpv: &Mpv, vocals: bool) -> Option<u8> {
    let channels = match vocals {
        true => 2,
        false => mpv.get_property::<i64>("audio-params/channel-count").ok()?,
    };
    let rate = mpv.get_property::<i64>("audio-params/samplerate").ok()?;
    Some(if (1..=2).contains(&channels) && rate >= 40_000 { channels as u8 } else { 0 })
}

/// Put the spectrum in each deck's chain, for as many channels as its sound has, or take it out
/// with 0. One this libmpv cannot build is left out: the equalizer works without a picture.
fn set_meter(decks: &Decks, channels: [u8; 2]) -> bool {
    let mut af = decks.af.lock().unwrap();
    // Asked with `af` held: a reading still under way as the spectrum is turned off would put it
    // back, with nobody left to take it out.
    let channels = if decks.metering.load(Ordering::Relaxed) { channels } else { [0; 2] };
    if af.meter == channels {
        return true;
    }
    af.meter = channels;
    let done = (0..2).try_for_each(|deck| apply_filters(decks, deck, &af));
    if let Err(e) = &done {
        tracing::warn!(error = %e, "no spectrum in this libmpv");
        af.meter = [0; 2];
        for deck in 0..2 {
            let _ = apply_filters(decks, deck, &af);
        }
    }
    done.is_ok()
}

impl Player {
    /// Shape the sound, from now on and for every track. Glides there from what is heard, without
    /// a click; the first call of a session, and one that needs more filters than the chain holds,
    /// take up to a third of a second first, so call it off the window's thread. One call at a time,
    /// the latest last.
    pub fn set_equalizer(&self, curve: &EqCurve) -> Result<(), Error> {
        let preamp_ok = (-60.0..=30.0).contains(&curve.preamp);
        if !preamp_ok || curve.bands.len() > 60 || !curve.bands.iter().all(Band::valid) {
            return Err(Error::InvalidParams);
        }
        let have = self.decks.af.lock().unwrap().eq;
        // Never used: nothing goes in the chain, and the sound stays exactly as it was.
        if have.is_empty() && *curve == EqCurve::default() {
            return Ok(());
        }
        // One peak at least, so that a preamp alone has a graph to live in.
        let want = have.max(Slots::of(&curve.bands)).max(Slots([0, 1, 0]));
        if want != have {
            grow(&self.decks, want)?;
        }
        glide_to(&self.decks, |now| Levels::of(curve, want, &now.slots));
        Ok(())
    }

    /// Measure what is heard, for [`Self::spectrum`]. It costs about 2% of a core while on.
    pub fn set_spectrum(&self, on: bool) {
        self.decks.metering.store(on, Ordering::Relaxed);
        if !on {
            set_meter(&self.decks, [0; 2]);
        }
    }

    /// How loud each band is now, after the equalizer, in dB of a full-scale tone: ahead of the
    /// speakers by what mpv keeps ready for them, about a fifth of a second. `None` while nothing
    /// can be measured. Blocks on mpv, so not for the window's thread.
    pub fn spectrum(&self) -> Option<[f32; SPECTRUM_BANDS]> {
        if !self.decks.metering.load(Ordering::Relaxed) {
            return None;
        }
        let deck = self.decks.active.load(Ordering::SeqCst);
        let mpv = self.decks.mpv(deck)?;
        let (meter, reverb, vocals) = {
            let af = self.decks.af.lock().unwrap();
            (af.meter, af.reverb, af.vocals)
        };
        // The room comes before the spectrum and hands on stereo at 48 kHz, whatever the song is.
        let channels = match meterable(mpv, vocals)? {
            _ if reverb.enabled && reverb.wet != 0 => 2,
            channels => channels,
        };
        // On the deck that is heard alone: the other's song may have other channels.
        let mut want = [0; 2];
        want[deck] = channels;
        if meter != want {
            if !set_meter(&self.decks, want) {
                self.decks.metering.store(false, Ordering::Relaxed);
            }
            return None;
        }
        let read = mpv.get_property::<MpvNode>("af-metadata/meter").ok()?.map()?;
        let mut power = [0f64; SPECTRUM_BANDS];
        let mut seen = 0;
        for (key, value) in read {
            let Some((channel, what)) =
                key.strip_prefix("lavfi.aspectralstats.").and_then(|k| k.split_once('.'))
            else {
                continue;
            };
            let band = channel.parse::<usize>().ok()?.checked_sub(1 + channels as usize);
            let v = value.str().and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0);
            if let Some(p) = band.and_then(|b| power.get_mut(b)) {
                *p += if what == "mean" { v * v } else { v };
                seen += 1;
            }
        }
        (seen == 2 * SPECTRUM_BANDS)
            .then(|| power.map(|p| (10.0 * p.max(1e-14).log10() - SPECTRUM_REF) as f32))
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::time::Instant;

    fn peak(freq: f64, gain: f64) -> Band {
        Band { kind: BandKind::Peak, freq, gain, q: 1.4 }
    }

    pub(crate) fn player(dir: &tempfile::TempDir) -> Player {
        // The characters a cache folder can hold that both of the graph's parsers trip over.
        let dir = dir.path().join("it's, [a] folder; really");
        std::fs::create_dir_all(&dir).unwrap();
        Player::new(dir.to_str().unwrap()).unwrap()
    }

    pub(crate) fn tone(path: &Path, hz: f64, rate: u32, seconds: u32, channels: u16) {
        let spec = hound::WavSpec {
            channels,
            sample_rate: rate,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        };
        let mut w = hound::WavWriter::create(path, spec).unwrap();
        for i in 0..rate * seconds {
            let v = 0.25 * (std::f64::consts::TAU * hz * i as f64 / rate as f64).sin();
            (0..channels).for_each(|_| w.write_sample(v as f32).unwrap());
        }
        w.finalize().unwrap();
    }

    /// The level of the band at `hz`, once two readings in a row agree.
    pub(crate) fn level(p: &Player, hz: f64) -> f32 {
        let near = |i: &usize| (spectrum_hz(*i) / hz).ln().abs();
        let band = (0..SPECTRUM_BANDS).min_by(|a, b| near(a).total_cmp(&near(b))).unwrap();
        let end = Instant::now() + Duration::from_secs(5);
        let mut last = f32::NAN;
        while Instant::now() < end {
            std::thread::sleep(Duration::from_millis(130));
            let Some(now) = p.spectrum().map(|s| s[band]) else { continue };
            if (now - last).abs() < 0.05 {
                return now;
            }
            last = now;
        }
        panic!("the level at {hz} Hz never settled (last {last})");
    }

    /// Every way the filters are changed or built again, heard through the spectrum itself.
    #[test]
    fn the_sound_follows_the_curve_through_seeks_tracks_and_new_filters() {
        let dir = tempfile::tempdir().unwrap();
        let hz = spectrum_hz(13);
        let [song, next, low, mono] =
            ["a.wav", "b.wav", "low.wav", "mono.wav"].map(|f| dir.path().join(f));
        tone(&song, hz, 48_000, 40, 2);
        tone(&next, hz, 44_100, 40, 2);
        tone(&low, hz, 22_050, 40, 2);
        tone(&mono, hz, 48_000, 40, 1);
        let p = player(&dir);
        p.mpv().set_property("ao", "null").unwrap();
        let load = |path: &Path, gain| {
            p.load(path.to_str().unwrap(), &Default::default(), gain, None, false).unwrap();
            p.play().unwrap();
        };
        let near = |got: f32, want: f32, what: &str| {
            assert!((got - want).abs() < 0.3, "{what}: {got} dB, not {want}");
        };
        load(&song, None);
        p.set_spectrum(true);
        // A quarter of full scale.
        let flat = level(&p, hz);
        near(flat, -12.04, "untouched");
        assert!(!p.mpv().get_property::<String>("af").unwrap().contains("@eq"));

        let set = |preamp, bands: &[Band]| {
            p.set_equalizer(&EqCurve { preamp, bands: bands.to_vec() }).unwrap()
        };
        set(0.0, &[peak(hz, 6.0)]);
        near(level(&p, hz), flat + 6.0, "a boost");
        set(-4.0, &[peak(hz, 6.0)]);
        near(level(&p, hz), flat + 2.0, "a preamp");
        p.seek(20.0).unwrap();
        near(level(&p, hz), flat + 2.0, "after a seek");
        // A shelf needs a filter the chain does not hold; at its corner it does half its gain.
        let shelf = Band { kind: BandKind::HighShelf, freq: hz, gain: -8.0, q: 0.7 };
        set(-4.0, &[peak(hz, 6.0), shelf]);
        near(level(&p, hz), flat - 2.0, "with a shelf");
        // Fewer bands: the filters left over fall silent, and the chain's text does not change.
        let text = p.mpv().get_property::<String>("af").unwrap();
        set(0.0, &[peak(hz, -3.0)]);
        near(level(&p, hz), flat - 3.0, "fewer bands");
        assert_eq!(p.mpv().get_property::<String>("af").unwrap(), text);

        load(&next, Some(-2.0));
        near(level(&p, hz), flat - 5.0, "the next track, with a gain of its own");
        load(&mono, None);
        near(level(&p, hz), flat - 3.0, "a mono track");
        // A room makes it stereo, and the spectrum must not fold that back.
        let room = crate::Reverb { enabled: true, preset: 3, ..Default::default() };
        p.set_playback_params(1.0, 0, room).unwrap();
        level(&p, hz);
        assert!(p.mpv().get_property::<String>("af").unwrap().contains("stereo|c0=c0|c1=c1"));
        p.set_playback_params(1.0, 0, Default::default()).unwrap();
        // Too low a rate for the spectrum, and for a filter at 20 kHz: it must still play.
        set(0.0, &[peak(20_000.0, 3.0)]);
        load(&low, None);
        std::thread::sleep(Duration::from_millis(400));
        assert_eq!(p.spectrum(), None);
        let at = p.clock().unwrap();
        std::thread::sleep(Duration::from_millis(400));
        assert!(p.clock().unwrap() > at, "a low sample rate stopped the song");

        load(&song, None);
        p.set_equalizer(&EqCurve::default()).unwrap();
        near(level(&p, hz), flat, "switched off");
        p.set_spectrum(false);
        assert!(!p.mpv().get_property::<String>("af").unwrap().contains("@meter"));
        assert_eq!(p.spectrum(), None);
        // A reading that was under way as it was turned off.
        set_meter(&p.decks, [2, 0]);
        assert!(!p.mpv().get_property::<String>("af").unwrap().contains("@meter"));
        for bad in [peak(5.0, 1.0), peak(100.0, f64::NAN), peak(100.0, 60.0)] {
            assert!(p.set_equalizer(&EqCurve { preamp: 0.0, bands: vec![bad] }).is_err());
        }
    }

    /// A tone has no edges, so any in the output were made by a change: each sample of a sine is
    /// given by the two before it, and what is left over is a click.
    #[test]
    fn no_change_clicks() {
        let dir = tempfile::tempdir().unwrap();
        let hz = 100.0;
        let out = dir.path().join("out.pcm");
        let p = player(&dir);
        let mpv = p.mpv();
        mpv.set_property("ao", "pcm").unwrap();
        mpv.set_property("ao-pcm-file", out.to_str().unwrap()).unwrap();
        mpv.set_property("ao-pcm-waveheader", false).unwrap();
        mpv.set_property("audio-format", "float").unwrap();
        mpv.set_property("audio-channels", "stereo").unwrap();
        // The file output takes sound as fast as it comes; this lets it out at twice the pace of a
        // listener.
        let source = format!(
            "av://lavfi:sine=f={hz}:r=48000:d=60,volume=2,aformat=channel_layouts=stereo,\
             arealtime=speed=2"
        );
        mpv.command("loadfile", &[&crate::quoted(&source), "replace"]).unwrap();
        p.play().unwrap();
        let wait = |ms| std::thread::sleep(Duration::from_millis(ms));
        while p.clock().is_none() {
            wait(5);
        }
        let set = |preamp, bands: &[Band]| {
            p.set_equalizer(&EqCurve { preamp, bands: bands.to_vec() }).unwrap();
            wait(350);
        };
        set(-9.0, &[peak(100.0, 9.0), peak(1000.0, -6.0)]);
        set(-3.0, &[peak(60.0, -9.0), peak(8000.0, 6.0)]);
        set(-9.0, &[Band { kind: BandKind::LowShelf, freq: 105.0, gain: 9.0, q: 0.7 }]);
        p.set_spectrum(true);
        p.spectrum();
        wait(200);
        p.set_spectrum(false);
        p.set_equalizer(&EqCurve::default()).unwrap();
        wait(400);
        // Karaoke's filter coming in under a song that is not prepared yet, and its slider.
        p.set_vocals(0.0).unwrap();
        wait(200);
        p.set_vocals(1.0).unwrap();
        wait(400);
        p.stop().unwrap();
        drop(p);

        let raw = std::fs::read(&out).unwrap();
        let x: Vec<f64> = raw
            .chunks_exact(8)
            .map(|s| f32::from_le_bytes(s[..4].try_into().unwrap()) as f64)
            .collect();
        assert!(x.len() > 48_000 * 2, "only {} samples came out", x.len());
        let loudest = x.iter().fold(0.0, |m: f64, v| m.max(v.abs()));
        assert!(loudest > 0.15 && loudest < 0.5, "the tone peaked at {loudest}");
        let turn = 2.0 * (std::f64::consts::TAU * hz / 48_000.0).cos();
        let (at, click) = x
            .windows(3)
            .map(|w| (w[2] - turn * w[1] + w[0]).abs())
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .unwrap();
        // A filter swapped at once measures 0.2 and up here.
        assert!(click < 0.01, "a click of {click} at {:.3} s", at as f64 / 48_000.0);
    }

    #[test]
    fn a_curve_fills_the_slots_of_its_kind() {
        let shelf = Band { kind: BandKind::LowShelf, freq: 80.0, gain: 2.0, q: 0.7 };
        let bands = vec![peak(500.0, 1.0), shelf, peak(900.0, -1.0)];
        let slots = Slots::of(&bands).max(Slots([0, 3, 1]));
        assert_eq!(slots, Slots([1, 3, 1]));
        let names: Vec<_> = slots.names().collect();
        assert_eq!(names[0], "lowshelf@eq0");
        assert_eq!(names[3], "equalizer@eq2");
        assert_eq!(names[4], "highshelf@eq0");
        let l = Levels::of(&EqCurve { preamp: -1.0, bands }, slots, &slots.flat());
        assert_eq!(l.slots[0], [80.0, 2.0, 0.7]);
        assert_eq!(l.slots[1..3], [[500.0, 1.0, 1.4], [900.0, -1.0, 1.4]]);
        assert_eq!(l.slots[3..], [REST, REST]);
        // It gets there, in steps no larger than 1.5 dB.
        let mut now = Levels { preamp: 0.0, slots: slots.flat() };
        let mut steps = 0;
        while now != l {
            let next = now.toward(&l);
            assert!(next.slots.iter().zip(&now.slots).all(|(a, b)| (a[1] - b[1]).abs() <= 1.5));
            now = next;
            steps += 1;
            assert!(steps < 40);
        }
    }
}
