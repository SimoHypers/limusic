use anyhow::{anyhow, Context, Result};
use flacenc::component::BitRepr;
use flacenc::error::Verify;
use std::fs;
use std::path::Path;

pub const CACHE_EXT: &str = "flac";

/// A prepared song: the music's left and right, then the vocals'. Kept apart so that the level of
/// the vocals can move while it plays. Added together they are the original.
pub struct Pcm {
    pub sample_rate: u32,
    pub channels: [Vec<f32>; 4],
}

/// The samples as FLAC wants them, worked out a block at a time: a copy of the whole song takes
/// four bytes a sample for as long as it is written.
struct Samples<'a> {
    pcm: &'a Pcm,
    len: usize,
    scale: f32,
    at: usize,
}

impl flacenc::source::Source for Samples<'_> {
    fn channels(&self) -> usize {
        self.pcm.channels.len()
    }

    fn bits_per_sample(&self) -> usize {
        16
    }

    fn sample_rate(&self) -> usize {
        self.pcm.sample_rate as usize
    }

    fn read_samples<F: flacenc::source::Fill>(
        &mut self,
        block_size: usize,
        dest: &mut F,
    ) -> Result<usize, flacenc::error::SourceError> {
        let block = self.at..(self.at + block_size).min(self.len);
        let interleaved: Vec<i32> = block
            .clone()
            .flat_map(|i| self.pcm.channels.iter().map(move |c| c[i]))
            .map(|v| ((v * self.scale).clamp(-1.0, 1.0) * 32767.0).round() as i32)
            .collect();
        dest.fill_interleaved(&interleaved)?;
        self.at = block.end;
        Ok(block.len())
    }

    fn len_hint(&self) -> Option<usize> {
        Some(self.len)
    }
}

pub fn write_cached(path: &Path, pcm: &Pcm) -> Result<()> {
    let len = pcm.channels.iter().map(Vec::len).min().unwrap_or(0);
    // One scale for all of them: the vocals keep their place in the mix.
    let peak = pcm.channels.iter().flat_map(|c| &c[..len]).fold(0.0f32, |m, v| m.max(v.abs()));
    let source = Samples { pcm, len, scale: 1.0 / peak.max(1.0), at: 0 };
    let config = flacenc::config::Encoder::default()
        .into_verified()
        .map_err(|e| anyhow!("flacenc config error: {:?}", e))?;
    let stream = flacenc::encode_with_fixed_block_size(&config, source, config.block_size)
        .map_err(|e| anyhow!("flacenc encode error: {:?}", e))?;

    let mut bv = flacenc::bitsink::ByteSink::with_capacity(stream.count_bits());
    stream.write(&mut bv).map_err(|e| anyhow!("flacenc write error: {:?}", e))?;

    if let Some(p) = path.parent() {
        if !p.as_os_str().is_empty() {
            fs::create_dir_all(p)?;
        }
    }

    let tmp_path = match path.file_name() {
        Some(name) => {
            let mut tmp_name = name.to_os_string();
            tmp_name.push(".tmp");
            path.with_file_name(tmp_name)
        }
        None => path.with_extension("tmp"),
    };

    fs::write(&tmp_path, bv.as_slice()).context("Failed to write temporary cache file")?;
    fs::rename(&tmp_path, path).context("Failed to rename temporary cache file to target")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::PI;

    /// Four different tones through the file and back. Past full scale all four come down
    /// together.
    #[test]
    fn four_channels_come_back_in_their_places() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("limusic-codec-{}", std::process::id()));
        fs::create_dir_all(&dir)?;
        for (name, loudest) in [("quiet.flac", 0.5f32), ("loud.flac", 1.2)] {
            let tone = |hz: f32, level: f32| -> Vec<f32> {
                (0..50_000).map(|i| level * (2.0 * PI * hz * i as f32 / 44_100.0).sin()).collect()
            };
            let channels =
                [tone(440.0, 0.3), tone(660.0, 0.2), tone(880.0, loudest), tone(990.0, 0.1)];
            let path = dir.join(name);
            let pcm = Pcm { sample_rate: 44_100, channels };
            write_cached(&path, &pcm)?;
            assert!(!dir.join(format!("{name}.tmp")).exists());
            let (rate, back) = crate::flac_read::read_flac(&path)?;
            assert_eq!((rate, back.len()), (44_100, 4));
            let peak = pcm.channels[2].iter().fold(1.0f32, |m, v| m.max(v.abs()));
            for (was, is) in pcm.channels.iter().zip(&back) {
                assert_eq!(was.len(), is.len());
                let off = was.iter().zip(is).fold(0.0f32, |m, (a, b)| m.max((a / peak - b).abs()));
                assert!(off < 1.0 / 16384.0, "{name}: off by {off}");
            }
        }
        let _ = fs::remove_dir_all(&dir);
        Ok(())
    }
}
