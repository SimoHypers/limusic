//! How much of the vocals stays in a song prepared for karaoke. Such a file holds four channels:
//! the music, then the vocals, which add up to the original. An entry of mpv's filter chain mixes
//! them down to stereo. Its level moves the way the equalizer's preamp does (`eq.rs`): by command
//! while it runs, from a file when mpv builds the graph again, and never through the chain's text.

use std::path::{Path, PathBuf};

use super::{apply_filters, lavfi_path, quoted, validate_lavfi, Decks, Error, Player};

const LEVEL: &str = "volume@vocals";

/// The level as an expression, worked out for every 64 samples: a hundredth from the last, so the
/// whole way takes a seventh of a second and nobody hears a step. A graph starts at -1, from where
/// it goes straight there.
fn level_expr(level: f64) -> String {
    format!("if(lt(volume,0),{level:.4},volume+clip({level:.4}-volume,-0.01,0.01))")
}

fn level_path(decks: &Decks) -> PathBuf {
    Path::new(&decks.cache_dir).join("effects").join("vocals.cmd")
}

/// Anything mono or stereo comes out as mpv would play it, in stereo. The formats are named because a
/// file of one channel can call it "left", and it would stay there.
// shortcut: a song of more channels is taken for a prepared one, so a 5.1 file of the listener's own
// has its back channels at the level of the vocals until karaoke goes off. A flag per deck, set by
// `load`, would tell them apart.
pub(crate) fn entry(decks: &Decks) -> String {
    let graph = format!(
        "aformat=channel_layouts=mono|stereo|quad,asendcmd=f={},asplit[m][v];\
         [m]pan=stereo|FL=FL+FC|FR=FR+FC[music];\
         [v]pan=stereo|FL=BL|FR=BR,asetnsamples=n=64:p=0,{LEVEL}=volume=-1:eval=frame:precision=double,\
         asetnsamples=n=1024:p=0[voice];[music][voice]amix=inputs=2:normalize=0",
        lavfi_path(&level_path(decks))
    );
    format!("@vocals:lavfi=graph=%{}%{graph}:o=%9%threads=1", graph.len())
}

fn write_level(decks: &Decks, level: f64) -> std::io::Result<()> {
    let path = level_path(decks);
    std::fs::create_dir_all(path.parent().unwrap())?;
    let new = path.with_extension("tmp");
    let set = format!("0-1000000000 [enter] {LEVEL} volume '{}';\n", level_expr(level));
    std::fs::write(&new, set)?;
    std::fs::rename(&new, &path)
}

impl Player {
    /// How much of the vocals to mix into the songs prepared for karaoke: 0 for none, 1 for the
    /// original. The first call puts the filter in, which has to be there before such a song loads:
    /// without it the vocals would play in full. A later one glides, without a gap. Blocks on mpv,
    /// so not for the window's thread.
    pub fn set_vocals(&self, level: f64) -> Result<(), Error> {
        if !(0.0..=1.0).contains(&level) {
            return Err(Error::InvalidParams);
        }
        let failed = |e: String| Error::Vocals(e);
        let mut af = self.decks.af.lock().unwrap();
        write_level(&self.decks, level).map_err(|e| failed(e.to_string()))?;
        if af.vocals {
            for mpv in (0..2).filter_map(|d| self.decks.mpv(d)) {
                // Refused while a deck has no graph yet, which will start from the file.
                let _ = mpv.command(
                    "af-command",
                    &["vocals", "volume", &quoted(&level_expr(level)), LEVEL],
                );
            }
            return Ok(());
        }
        validate_lavfi(&entry(&self.decks)).map_err(|e| failed(e.to_string()))?;
        af.vocals = true;
        for deck in 0..2 {
            if let Err(e) = apply_filters(&self.decks, deck, &af) {
                af.vocals = false;
                for deck in 0..2 {
                    let _ = apply_filters(&self.decks, deck, &af);
                }
                return Err(e);
            }
        }
        Ok(())
    }

    /// Karaoke is off and the songs play as they are. The filter leaves with the next change of the
    /// chain, which every track brings: taken out now, the 20 ms it holds would be skipped.
    pub fn drop_vocals(&self) {
        self.decks.af.lock().unwrap().vocals = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::eq::tests::{level, player, tone};
    use crate::spectrum_hz;

    /// A prepared song as the karaoke cache keeps it: one tone for the music, another for the
    /// vocals, each a quarter of full scale.
    fn prepared(path: &Path, music: f64, vocals: f64, seconds: u32) {
        let (rate, data) = (44_100u32, 44_100 * seconds * 8);
        let mut wav = Vec::with_capacity(68 + data as usize);
        wav.extend(b"RIFF".iter().copied().chain((60 + data).to_le_bytes()));
        wav.extend(b"WAVEfmt \x28\0\0\0\xfe\xff\x04\0");
        wav.extend(rate.to_le_bytes().into_iter().chain((rate * 8).to_le_bytes()));
        wav.extend(b"\x08\0\x10\0\x16\0\x10\0\x33\0\0\0");
        wav.extend(b"\x01\0\0\0\0\0\x10\0\x80\0\0\xaa\0\x38\x9b\x71data");
        wav.extend(data.to_le_bytes());
        for i in 0..rate * seconds {
            let at = |hz: f64| {
                let v = 0.25 * (std::f64::consts::TAU * hz * i as f64 / rate as f64).sin();
                ((v * 32767.0) as i16).to_le_bytes()
            };
            let (m, v) = (at(music), at(vocals));
            wav.extend([m, m, v, v].concat());
        }
        std::fs::write(path, wav).unwrap();
    }

    /// The slider reaches the vocals alone, holds through a seek and the next song, and leaves
    /// songs that are not prepared as they are.
    #[test]
    fn the_vocals_sit_at_the_level_that_was_set() {
        let dir = tempfile::tempdir().unwrap();
        let (music, vocals) = (spectrum_hz(11), spectrum_hz(17));
        let [song, stereo, mono] =
            ["song.wav", "stereo.wav", "mono.wav"].map(|f| dir.path().join(f));
        prepared(&song, music, vocals, 40);
        tone(&stereo, vocals, 48_000, 40, 2);
        tone(&mono, vocals, 48_000, 40, 1);
        let p = player(&dir);
        p.mpv().set_property("ao", "null").unwrap();
        let load = |path: &Path| {
            p.load(path.to_str().unwrap(), &Default::default(), None, None, false).unwrap();
            p.play().unwrap();
        };
        let near = |got: f32, want: f32, what: &str| {
            assert!((got - want).abs() < 0.4, "{what}: {got} dB, not {want}");
        };
        let flat = -12.04;
        // Silence there still reads the music's tone, 25 dB down.
        p.set_vocals(0.0).unwrap();
        p.set_spectrum(true);
        load(&song);
        near(level(&p, music), flat, "the music");
        assert!(level(&p, vocals) < -34.0, "vocals at 0");
        p.set_vocals(0.5).unwrap();
        near(level(&p, vocals), flat - 6.02, "half the vocals");
        near(level(&p, music), flat, "the music under them");
        p.seek(20.0).unwrap();
        near(level(&p, vocals), flat - 6.02, "after a seek");
        load(&stereo);
        near(level(&p, vocals), flat, "a song that is not prepared");
        load(&mono);
        // Its one channel is called "left": both sides get it, 3 dB down, as without the filter.
        near(level(&p, vocals), flat - 3.01, "a mono one");
        load(&song);
        near(level(&p, vocals), flat - 6.02, "the next prepared song");
        p.set_vocals(1.0).unwrap();
        near(level(&p, vocals), flat, "all of the vocals");
        p.set_vocals(0.0).unwrap();
        assert!(level(&p, vocals) < -34.0, "back to 0");
        // A quiet song is lifted after its two halves are one, so the limiter sees their peaks.
        p.set_gain(Some(6.0)).unwrap();
        let af = p.mpv().get_property::<String>("af").unwrap();
        assert!(af.contains("@vocals") && af.find("@vocals") < af.find("alimiter"), "{af}");
        p.set_gain(None).unwrap();
        p.drop_vocals();
        load(&stereo);
        near(level(&p, vocals), flat, "karaoke off");
        assert!(!p.mpv().get_property::<String>("af").unwrap().contains("@vocals"));
        for bad in [-0.1, 1.1, f64::NAN] {
            assert!(p.set_vocals(bad).is_err());
        }
    }
}
