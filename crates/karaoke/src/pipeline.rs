use crate::cache::InstrumentalCache;
use crate::cache_codec::{write_cached, Pcm};
use crate::mdx::MdxModel;
use crate::models::PrimaryStem;
use anyhow::{Context, Result};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

pub trait Separator {
    /// The primary stem for `mix`. Work follows `focus`, the frame being played (see
    /// [`MdxModel::separate_cancellable`]), and `emit` gets each stretch as soon as it is final.
    fn separate_pcm(
        &mut self,
        mix: [&[f32]; 2],
        focus: &dyn Fn() -> usize,
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(usize, usize),
        emit: Option<&mut dyn FnMut(usize, &[f32], &[f32])>,
    ) -> Result<[Vec<f32>; 2]>;
}

impl Separator for MdxModel {
    fn separate_pcm(
        &mut self,
        mix: [&[f32]; 2],
        focus: &dyn Fn() -> usize,
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(usize, usize),
        emit: Option<&mut dyn FnMut(usize, &[f32], &[f32])>,
    ) -> Result<[Vec<f32>; 2]> {
        let overlap = self.params().uvr_overlap();
        self.separate_cancellable(mix, overlap, false, focus, cancel, progress, emit)
    }
}

/// Where the instrumental of the song that is playing goes while it is still being prepared, so
/// playback can switch to it long before the whole song is done (the app's `KaraokeStream`).
pub trait StreamSink {
    /// The song is decoded, `frames` long. Returns where it is playing, as a frame: asked before
    /// each piece of work, which goes there first.
    fn begin(&mut self, frames: usize) -> Box<dyn Fn() -> usize>;
    /// Final samples from frame `at` on, music and vocals, each left and right. Called in no
    /// particular order, each frame once.
    fn write(&mut self, at: usize, music: [&[f32]; 2], vocals: [&[f32]; 2]);
}

struct TmpWavGuard(PathBuf);
impl Drop for TmpWavGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// [`prepare_instrumental_with_limit`] with the standard [`crate::jobs::MAX_TRACK_SECS`] cap.
// Pipeline requires multiple configuration and dependency parameters.
#[allow(clippy::too_many_arguments)]
pub fn prepare_instrumental(
    cache: &InstrumentalCache,
    track_id: &str,
    primary_stem: PrimaryStem,
    separator: &mut dyn Separator,
    decode_to_wav: &mut dyn FnMut(&Path) -> Result<()>,
    expected_secs: Option<f64>,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(usize, usize),
) -> Result<PathBuf> {
    prepare_instrumental_with_limit(
        cache,
        track_id,
        primary_stem,
        separator,
        decode_to_wav,
        expected_secs,
        crate::jobs::MAX_TRACK_SECS,
        cancel,
        progress,
        None,
    )
}

/// [`prepare_instrumental`] for the song that is playing: its instrumental also goes to `stream`
/// as it is made, from where the song is now.
#[allow(clippy::too_many_arguments)]
pub fn prepare_instrumental_streaming(
    cache: &InstrumentalCache,
    track_id: &str,
    primary_stem: PrimaryStem,
    separator: &mut dyn Separator,
    decode_to_wav: &mut dyn FnMut(&Path) -> Result<()>,
    expected_secs: Option<f64>,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(usize, usize),
    stream: &mut dyn StreamSink,
) -> Result<PathBuf> {
    prepare_instrumental_with_limit(
        cache,
        track_id,
        primary_stem,
        separator,
        decode_to_wav,
        expected_secs,
        crate::jobs::MAX_TRACK_SECS,
        cancel,
        progress,
        Some(stream),
    )
}

/// Decodes, separates and caches `track_id`. Refuses with [`crate::jobs::TOO_LONG`] decoded audio
/// longer than `max_secs` (the decoder is told to stop just past it, so this holds when the
/// metadata duration was missing too).
// Pipeline requires multiple configuration and dependency parameters.
#[allow(clippy::too_many_arguments)]
pub fn prepare_instrumental_with_limit(
    cache: &InstrumentalCache,
    track_id: &str,
    primary_stem: PrimaryStem,
    separator: &mut dyn Separator,
    decode_to_wav: &mut dyn FnMut(&Path) -> Result<()>,
    expected_secs: Option<f64>,
    max_secs: f64,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(usize, usize),
    mut stream: Option<&mut dyn StreamSink>,
) -> Result<PathBuf> {
    if let Some(cached_path) = cache.get(track_id) {
        tracing::info!(target: "karaoke::pipeline", video_id = %track_id, "karaoke cache hit");
        return Ok(cached_path);
    }

    if cancel.load(std::sync::atomic::Ordering::Relaxed) {
        anyhow::bail!("cancelled");
    }

    let start_total = std::time::Instant::now();

    let wav_path = cache.tmp_wav_path(track_id);
    if let Some(p) = wav_path.parent() {
        fs::create_dir_all(p)?;
    }
    let _guard = TmpWavGuard(wav_path.clone());

    let start_decode = std::time::Instant::now();
    decode_to_wav(&wav_path)?;
    let decode_ms = start_decode.elapsed().as_millis();
    tracing::debug!(target: "karaoke::pipeline", video_id = %track_id, decode_ms, "karaoke stage decode");

    if cancel.load(std::sync::atomic::Ordering::Relaxed) {
        anyhow::bail!("cancelled");
    }

    let mut reader =
        hound::WavReader::open(&wav_path).context("Failed to open temporary WAV file")?;
    let spec = reader.spec();
    if spec.sample_rate != 44100 {
        anyhow::bail!("Required sample rate 44100 Hz, got {} Hz", spec.sample_rate);
    }
    let channels = spec.channels;
    if channels < 1 {
        anyhow::bail!("Invalid channel count: {}", channels);
    }

    let mut left = Vec::new();
    let mut right = Vec::new();

    match spec.sample_format {
        hound::SampleFormat::Float => {
            let samples: Result<Vec<f32>, _> = reader.samples::<f32>().collect();
            let samples = samples.context("Failed to read float samples from WAV")?;
            if channels == 1 {
                for &s in &samples {
                    left.push(s);
                    right.push(s);
                }
            } else {
                for chunk in samples.chunks(channels as usize) {
                    left.push(chunk[0]);
                    right.push(chunk[1]);
                }
            }
        }
        hound::SampleFormat::Int => {
            let max_val = (1u32 << (spec.bits_per_sample - 1)) as f32;
            let samples: Result<Vec<i32>, _> = reader.samples::<i32>().collect();
            let samples = samples.context("Failed to read integer samples from WAV")?;
            if channels == 1 {
                for &s in &samples {
                    let f = s as f32 / max_val;
                    left.push(f);
                    right.push(f);
                }
            } else {
                for chunk in samples.chunks(channels as usize) {
                    let l = chunk[0] as f32 / max_val;
                    let r = chunk[1] as f32 / max_val;
                    left.push(l);
                    right.push(r);
                }
            }
        }
    }

    if cancel.load(std::sync::atomic::Ordering::Relaxed) {
        anyhow::bail!("cancelled");
    }

    let audio_seconds = left.len() as f64 / 44100.0;

    if audio_seconds > max_secs {
        tracing::info!(target: "karaoke::pipeline", video_id = %track_id, audio_seconds, max_secs, "karaoke skipped: track too long");
        anyhow::bail!(crate::jobs::TOO_LONG);
    }

    if let Some(e) = expected_secs {
        if e > 20.0 && audio_seconds < e * 0.9 && (e - audio_seconds) > 5.0 {
            tracing::warn!(
                target: "karaoke::pipeline",
                video_id = %track_id,
                audio_seconds,
                expected_secs = e,
                "decoded audio is shorter than expected (incomplete download)"
            );
            anyhow::bail!("decoded audio is shorter than expected (incomplete download)");
        }
    }

    let start_separate = std::time::Instant::now();
    let focus: Box<dyn Fn() -> usize> = match stream.as_mut() {
        Some(s) => s.begin(left.len()),
        None => Box::new(|| 0),
    };
    let streaming = stream.is_some();
    let vocals = primary_stem == PrimaryStem::Vocals;
    let mut to_stream = |at: usize, sl: &[f32], sr: &[f32]| {
        let Some(sink) = stream.as_mut() else { return };
        // The model makes one of the two: the other is the mix without it.
        let rest = |mix: &[f32], s: &[f32]| -> Vec<f32> {
            mix[at..].iter().zip(s).map(|(m, s)| m - s).collect()
        };
        let (rl, rr) = (rest(&left, sl), rest(&right, sr));
        let (made, other) = ([sl, sr], [&rl[..], &rr[..]]);
        let (music, voice) = if vocals { (other, made) } else { (made, other) };
        sink.write(at, music, voice);
    };
    let emit: Option<&mut dyn FnMut(usize, &[f32], &[f32])> =
        if streaming { Some(&mut to_stream) } else { None };
    let [sep_l, sep_r] =
        separator.separate_pcm([&left, &right], &*focus, cancel, progress, emit)?;
    // The other stem, in the place of the mix it comes from: a song is 40 MB a channel pair.
    for (mix, sep) in [(&mut left, &sep_l), (&mut right, &sep_r)] {
        mix.iter_mut().zip(sep).for_each(|(m, s)| *m -= s);
    }
    let channels = if vocals { [left, right, sep_l, sep_r] } else { [sep_l, sep_r, left, right] };
    let separate_ms = start_separate.elapsed().as_millis();
    tracing::debug!(target: "karaoke::pipeline", video_id = %track_id, separate_ms, "karaoke stage separate");

    if cancel.load(std::sync::atomic::Ordering::Relaxed) {
        anyhow::bail!("cancelled");
    }

    let start_encode = std::time::Instant::now();
    let result_path = cache.path_for(track_id);
    let write_res = write_cached(&result_path, &Pcm { sample_rate: 44100, channels });
    let encode_ms = start_encode.elapsed().as_millis();
    tracing::debug!(target: "karaoke::pipeline", video_id = %track_id, encode_ms, "karaoke stage encode");

    if let Err(e) = write_res {
        let tmp_res_path = match result_path.file_name() {
            Some(name) => {
                let mut t = name.to_os_string();
                t.push(".tmp");
                result_path.with_file_name(t)
            }
            None => result_path.with_extension("tmp"),
        };
        let _ = fs::remove_file(&tmp_res_path);
        let _ = fs::remove_file(&result_path);
        return Err(e);
    }

    let _ = cache.evict(std::slice::from_ref(&result_path));

    let total_ms = start_total.elapsed().as_millis();
    let rtf = if audio_seconds > 0.0 { (total_ms as f64 / 1000.0) / audio_seconds } else { 0.0 };
    let bytes = std::fs::metadata(&result_path).map(|m| m.len()).unwrap_or(0);

    tracing::info!(
        target: "karaoke::pipeline",
        video_id = %track_id,
        decode_ms,
        separate_ms,
        encode_ms,
        total_ms,
        audio_seconds,
        rtf,
        bytes,
        "karaoke prepare done"
    );

    Ok(result_path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cache::InstrumentalCache;
    use hound::{SampleFormat, WavSpec, WavWriter};
    use std::cell::Cell;

    struct FakeSeparator {
        calls: usize,
    }

    impl Separator for FakeSeparator {
        fn separate_pcm(
            &mut self,
            mix: [&[f32]; 2],
            _focus: &dyn Fn() -> usize,
            _cancel: &AtomicBool,
            progress: &mut dyn FnMut(usize, usize),
            emit: Option<&mut dyn FnMut(usize, &[f32], &[f32])>,
        ) -> Result<[Vec<f32>; 2]> {
            self.calls += 1;
            progress(1, 1);
            if let Some(emit) = emit {
                emit(0, mix[0], mix[1]);
            }
            Ok([mix[0].to_vec(), mix[1].to_vec()])
        }
    }

    #[test]
    fn test_pipeline_workflow() -> Result<()> {
        let tmp = std::env::temp_dir().join("limusic_pipeline_test");
        if tmp.exists() {
            let _ = fs::remove_dir_all(&tmp);
        }

        let cache = InstrumentalCache::new(tmp.clone(), 1024 * 1024);
        cache.prepare()?;
        let track_id = "test_track_1";
        let cancel = AtomicBool::new(false);
        let mut separator = FakeSeparator { calls: 0 };
        let decode_calls = Cell::new(0);

        let mut decode_to_wav = |wav_path: &Path| -> Result<()> {
            decode_calls.set(decode_calls.get() + 1);
            let spec = WavSpec {
                channels: 2,
                sample_rate: 44100,
                bits_per_sample: 32,
                sample_format: SampleFormat::Float,
            };
            let mut writer = WavWriter::create(wav_path, spec)?;
            for i in 0..44100 {
                let t = i as f32 / 44100.0;
                writer.write_sample(t.sin())?;
                writer.write_sample(-t.sin())?;
            }
            writer.finalize()?;
            Ok(())
        };

        let mut progress_calls = 0;
        let mut progress = |_, _| {
            progress_calls += 1;
        };

        let p1 = prepare_instrumental(
            &cache,
            track_id,
            PrimaryStem::Instrumental,
            &mut separator,
            &mut decode_to_wav,
            None,
            &cancel,
            &mut progress,
        )?;
        assert!(p1.exists());
        assert_eq!(decode_calls.get(), 1);
        assert_eq!(separator.calls, 1);
        assert!(!cache.tmp_wav_path(track_id).exists());

        let p2 = prepare_instrumental(
            &cache,
            track_id,
            PrimaryStem::Instrumental,
            &mut separator,
            &mut decode_to_wav,
            None,
            &cancel,
            &mut progress,
        )?;
        assert_eq!(p1, p2);
        assert_eq!(decode_calls.get(), 1);
        assert_eq!(separator.calls, 1);

        let _ = fs::remove_dir_all(&tmp);
        Ok(())
    }

    /// Whichever of the two the model makes, music and vocals land in their own places, in the
    /// stream and in the file.
    #[test]
    fn music_and_vocals_are_kept_apart() -> Result<()> {
        #[derive(Default)]
        struct Sink([Vec<f32>; 2]);
        impl StreamSink for Sink {
            fn begin(&mut self, _frames: usize) -> Box<dyn Fn() -> usize> {
                Box::new(|| 0)
            }
            fn write(&mut self, _at: usize, music: [&[f32]; 2], vocals: [&[f32]; 2]) {
                self.0[0].extend(music[1]);
                self.0[1].extend(vocals[1]);
            }
        }
        let tmp = std::env::temp_dir().join(format!("limusic-stems-{}", std::process::id()));
        let cache = InstrumentalCache::new(tmp.clone(), 1024 * 1024);
        cache.prepare()?;
        let mut decode_to_wav = |wav_path: &Path| -> Result<()> {
            let spec = WavSpec {
                channels: 2,
                sample_rate: 44100,
                bits_per_sample: 32,
                sample_format: SampleFormat::Float,
            };
            let mut writer = WavWriter::create(wav_path, spec)?;
            (0..8000).try_for_each(|_| {
                writer.write_sample(0.25f32)?;
                writer.write_sample(0.5f32)
            })?;
            Ok(writer.finalize()?)
        };
        // The fake model answers the whole mix, so the other of the two is silence.
        for (id, stem, music, vocals) in
            [("i", PrimaryStem::Instrumental, 0.5, 0.0), ("v", PrimaryStem::Vocals, 0.0, 0.5)]
        {
            let mut sink = Sink::default();
            let path = prepare_instrumental_streaming(
                &cache,
                id,
                stem,
                &mut FakeSeparator { calls: 0 },
                &mut decode_to_wav,
                None,
                &AtomicBool::new(false),
                &mut |_, _| {},
                &mut sink,
            )?;
            let (_, kept) = crate::flac_read::read_flac(&path)?;
            for (got, want) in
                [(&sink.0[0], music), (&sink.0[1], vocals), (&kept[1], music), (&kept[3], vocals)]
            {
                assert_eq!(got.len(), 8000);
                assert!(got.iter().all(|v| (v - want).abs() < 1e-4), "{id}: not {want}");
            }
        }
        let _ = fs::remove_dir_all(&tmp);
        Ok(())
    }

    #[test]
    fn test_pipeline_cancellation() -> Result<()> {
        let tmp = std::env::temp_dir().join("limusic_pipeline_cancel");
        if tmp.exists() {
            let _ = fs::remove_dir_all(&tmp);
        }

        let cache = InstrumentalCache::new(tmp.clone(), 1024 * 1024);
        cache.prepare()?;
        let track_id = "test_cancel";
        let cancel = AtomicBool::new(true);
        let mut separator = FakeSeparator { calls: 0 };
        let mut decode_to_wav = |_wav_path: &Path| -> Result<()> { Ok(()) };
        let mut progress = |_, _| {};

        let res = prepare_instrumental(
            &cache,
            track_id,
            PrimaryStem::Instrumental,
            &mut separator,
            &mut decode_to_wav,
            None,
            &cancel,
            &mut progress,
        );
        assert!(res.is_err());
        assert!(res.unwrap_err().to_string().contains("cancelled"));

        assert!(!cache.path_for(track_id).exists());
        let tmp_dir = tmp.join("tmp");
        if tmp_dir.exists() {
            let entries: Vec<_> = fs::read_dir(&tmp_dir)?.flatten().collect();
            assert!(entries.is_empty(), "tmp dir must be empty after cancellation");
        }

        let _ = fs::remove_dir_all(&tmp);
        Ok(())
    }

    #[test]
    fn test_pipeline_decode_error() -> Result<()> {
        let tmp = std::env::temp_dir().join("limusic_pipeline_err");
        if tmp.exists() {
            let _ = fs::remove_dir_all(&tmp);
        }

        let cache = InstrumentalCache::new(tmp.clone(), 1024 * 1024);
        cache.prepare()?;
        let track_id = "test_err";
        let cancel = AtomicBool::new(false);
        let mut separator = FakeSeparator { calls: 0 };
        let mut decode_to_wav = |_wav_path: &Path| -> Result<()> {
            anyhow::bail!("decode error");
        };
        let mut progress = |_, _| {};

        let res = prepare_instrumental(
            &cache,
            track_id,
            PrimaryStem::Instrumental,
            &mut separator,
            &mut decode_to_wav,
            None,
            &cancel,
            &mut progress,
        );
        assert!(res.is_err());
        assert!(res.unwrap_err().to_string().contains("decode error"));

        assert!(!cache.path_for(track_id).exists());
        let tmp_dir = tmp.join("tmp");
        if tmp_dir.exists() {
            let entries: Vec<_> = fs::read_dir(&tmp_dir)?.flatten().collect();
            assert!(entries.is_empty(), "tmp dir must be empty after error");
        }

        let _ = fs::remove_dir_all(&tmp);
        Ok(())
    }

    #[test]
    fn test_pipeline_incomplete_download() -> Result<()> {
        let tmp = std::env::temp_dir().join("limusic_pipeline_incomplete");
        if tmp.exists() {
            let _ = fs::remove_dir_all(&tmp);
        }

        let cache = InstrumentalCache::new(tmp.clone(), 1024 * 1024);
        cache.prepare()?;
        let track_id = "test_incomplete";
        let cancel = AtomicBool::new(false);
        let mut separator = FakeSeparator { calls: 0 };
        let mut decode_to_wav = |wav_path: &Path| -> Result<()> {
            let spec = WavSpec {
                channels: 2,
                sample_rate: 44100,
                bits_per_sample: 32,
                sample_format: SampleFormat::Float,
            };
            let mut writer = WavWriter::create(wav_path, spec)?;
            for i in 0..(30 * 44100) {
                let t = i as f32 / 44100.0;
                writer.write_sample(t.sin())?;
                writer.write_sample(-t.sin())?;
            }
            writer.finalize()?;
            Ok(())
        };
        let mut progress = |_, _| {};

        let res = prepare_instrumental(
            &cache,
            track_id,
            PrimaryStem::Instrumental,
            &mut separator,
            &mut decode_to_wav,
            Some(100.0),
            &cancel,
            &mut progress,
        );
        assert!(res.is_err());
        assert!(res.unwrap_err().to_string().contains("incomplete"));
        assert!(!cache.path_for(track_id).exists());

        let track_id_ok = "test_ok";
        let mut decode_to_wav_ok = |wav_path: &Path| -> Result<()> {
            let spec = WavSpec {
                channels: 2,
                sample_rate: 44100,
                bits_per_sample: 32,
                sample_format: SampleFormat::Float,
            };
            let mut writer = WavWriter::create(wav_path, spec)?;
            for i in 0..(98 * 44100) {
                let t = i as f32 / 44100.0;
                writer.write_sample(t.sin())?;
                writer.write_sample(-t.sin())?;
            }
            writer.finalize()?;
            Ok(())
        };
        let res_ok = prepare_instrumental(
            &cache,
            track_id_ok,
            PrimaryStem::Instrumental,
            &mut separator,
            &mut decode_to_wav_ok,
            Some(100.0),
            &cancel,
            &mut progress,
        );
        assert!(res_ok.is_ok());
        assert!(cache.path_for(track_id_ok).exists());

        let _ = fs::remove_dir_all(&tmp);
        Ok(())
    }

    /// Audio past the cap is refused before separation (no model work, nothing cached), with the
    /// error the app recognises as "too long". The cap is 1 s here instead of 15 min.
    #[test]
    fn test_pipeline_refuses_a_track_over_the_cap() -> Result<()> {
        let tmp = std::env::temp_dir().join("limusic_pipeline_too_long");
        if tmp.exists() {
            let _ = fs::remove_dir_all(&tmp);
        }
        let cache = InstrumentalCache::new(tmp.clone(), 1024 * 1024);
        cache.prepare()?;
        let mut separator = FakeSeparator { calls: 0 };
        let mut decode_to_wav = |wav_path: &Path| -> Result<()> {
            let spec = WavSpec {
                channels: 2,
                sample_rate: 44100,
                bits_per_sample: 32,
                sample_format: SampleFormat::Float,
            };
            let mut writer = WavWriter::create(wav_path, spec)?;
            for _ in 0..(2 * 44100) {
                writer.write_sample(0.0f32)?;
                writer.write_sample(0.0f32)?;
            }
            writer.finalize()?;
            Ok(())
        };
        let res = prepare_instrumental_with_limit(
            &cache,
            "long",
            PrimaryStem::Instrumental,
            &mut separator,
            &mut decode_to_wav,
            None,
            1.0,
            &AtomicBool::new(false),
            &mut |_, _| {},
            None,
        );
        assert_eq!(res.unwrap_err().to_string(), crate::jobs::TOO_LONG);
        assert_eq!(separator.calls, 0, "no separation for a refused track");
        assert!(!cache.path_for("long").exists());

        assert!(crate::jobs::too_long(Some(crate::jobs::MAX_TRACK_SECS + 1.0)));
        assert!(!crate::jobs::too_long(Some(crate::jobs::MAX_TRACK_SECS)));
        assert!(!crate::jobs::too_long(None), "unknown length: the decoder cap decides");

        let _ = fs::remove_dir_all(&tmp);
        Ok(())
    }
}
