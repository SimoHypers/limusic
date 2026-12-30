//! Real libmpv regressions: fixtures end in signal, not the silence used by the tail tests.
use super::*;
use std::{collections::HashMap, path::Path, time::Instant};

const RATE: usize = 48_000;

fn wait_for(label: &str, timeout: f64, mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs_f64(timeout);
    while !ready() {
        assert!(Instant::now() < deadline, "timed out: {label}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn wav(path: &Path, seconds: f64, signal: impl Fn(f64) -> f64) {
    let frames = (seconds * RATE as f64).round() as u32;
    let bytes = frames * 4;
    let mut data = Vec::with_capacity(bytes as usize + 44);
    data.extend_from_slice(b"RIFF");
    data.extend_from_slice(&(bytes + 36).to_le_bytes());
    data.extend_from_slice(b"WAVEfmt \x10\0\0\0\x01\0\x02\0");
    data.extend_from_slice(&(RATE as u32).to_le_bytes());
    data.extend_from_slice(&(RATE as u32 * 4).to_le_bytes());
    data.extend_from_slice(b"\x04\0\x10\0data");
    data.extend_from_slice(&bytes.to_le_bytes());
    for frame in 0..frames {
        let value = (signal(frame as f64 / RATE as f64) * 8000.0) as i16;
        data.extend_from_slice(&value.to_le_bytes());
        data.extend_from_slice(&value.to_le_bytes());
    }
    std::fs::write(path, data).unwrap();
}

fn tone(hz: f64, t: f64) -> f64 {
    (std::f64::consts::TAU * hz * t).sin()
}

fn effects() -> Reverb {
    Reverb { enabled: true, preset: 3, decay: REVERB_DECAYS[2], wet: 25, ..Reverb::default() }
}

fn pcm(mpv: &Mpv, output: &Path) {
    mpv.set_property("ao", "pcm").unwrap();
    mpv.set_property("ao-pcm-file", output.to_str().unwrap()).unwrap();
    mpv.set_property("ao-pcm-waveheader", false).unwrap();
    mpv.set_property("audio-format", "s16").unwrap();
    mpv.set_property("audio-samplerate", RATE as i64).unwrap();
    mpv.set_property("audio-channels", "stereo").unwrap();
    mpv.set_property("pause", true).unwrap();
}

fn samples(path: &Path) -> Vec<f64> {
    std::fs::read(path)
        .unwrap()
        .chunks_exact(4)
        .map(|s| i16::from_le_bytes([s[0], s[1]]) as f64 / 32768.0)
        .collect()
}

fn render(dir: &Path, input: &Path, speed: f64, pitch: i32, room: Reverb) -> Vec<f64> {
    let p = Player::new(dir.to_str().unwrap()).unwrap();
    let output = dir.join("render.pcm");
    pcm(p.mpv(), &output);
    p.mpv().set_property("keep-open", true).unwrap();
    p.set_playback_params(speed, pitch, room).unwrap();
    p.load(input.to_str().unwrap(), &HashMap::new(), None, None, false).unwrap();
    p.play().unwrap();
    wait_for("render EOF", 10.0, || p.mpv().get_property::<bool>("eof-reached").unwrap_or(false));
    p.stop().unwrap();
    wait_for("render unload", 2.0, || p.mpv().get_property::<String>("path").is_err());
    samples(&output)
}

// Energy in a narrow band. Hann windows reject the other tracks' tones; 75% overlap keeps a
// short note's energy independent of its alignment with the analysis windows.
fn band_energy(samples: &[f64], hz: f64) -> f64 {
    let kernel: Vec<_> = (0..480)
        .map(|i| {
            let weight = 0.5 - 0.5 * (std::f64::consts::TAU * i as f64 / 480.0).cos();
            let phase = std::f64::consts::TAU * hz * i as f64 / RATE as f64;
            (weight * phase.cos(), weight * phase.sin())
        })
        .collect();
    samples
        .windows(480)
        .step_by(120)
        .map(|window| {
            let (mut re, mut im) = (0.0, 0.0);
            for (value, (cos, sin)) in window.iter().zip(&kernel) {
                re += value * cos;
                im += value * sin;
            }
            (re * re + im * im) / 480.0
        })
        .sum()
}

#[test]
fn reverb_and_speed_adapter_preserve_rubberband_sample_count() {
    let dir = tempfile::tempdir().unwrap();
    let source = "av://lavfi:anoisesrc=color=pink:amplitude=0.05:seed=42:d=0.4,apad=pad_dur=4";
    for speed in [0.5, 0.8, 1.2, 2.0] {
        let mut lengths = [0; 2];
        for (index, room) in [false, true].into_iter().enumerate() {
            let p = Player::new(dir.path().to_str().unwrap()).unwrap();
            let output = dir.path().join(format!("duration-{speed}-{room}.pcm"));
            pcm(p.mpv(), &output);
            p.mpv().set_property("gapless-audio", "no").unwrap();
            p.mpv().set_property("keep-open", true).unwrap();
            if room {
                p.set_playback_params(speed, 0, effects()).unwrap();
            } else {
                // Run exactly the same FFmpeg stretcher alone, at mpv speed 1 so its
                // automatic pitch correction cannot stretch the reference a second time.
                let chain = format!("lavfi=[{}anull]", lavfi_stretch(speed, 0));
                set_filter_chain(p.mpv(), &chain).unwrap();
            }
            // Player::load reapplies the session filters; load the reference directly.
            p.mpv().command("loadfile", &[&quoted(source), "replace"]).unwrap();
            p.play().unwrap();
            wait_for("duration render EOF", 5.0, || {
                p.mpv().get_property::<bool>("eof-reached").unwrap_or(false)
            });
            p.stop().unwrap();
            wait_for("duration render unload", 2.0, || {
                p.mpv().get_property::<String>("path").is_err()
            });
            lengths[index] = samples(&output).len();
        }
        let [bare, room] = lengths;
        eprintln!("tempo {speed}: Rubber Band={bare} frames, reverb/adapter={room} frames");
        assert!(
            bare.abs_diff(room) <= 1,
            "reverb or the speed adapter added/lost samples at {speed}x: {bare} -> {room}"
        );
    }
}

#[test]
fn final_note_survives_unpadded_eof() {
    let dir = tempfile::tempdir().unwrap();
    let short = dir.path().join("eof.wav");
    let padded = dir.path().join("reference.wav");
    for note_length in [0.02, 0.08] {
        let signal = |t: f64| {
            if t < 0.1 {
                tone(440.0, t)
            } else if ((2.0 - note_length)..2.0).contains(&t) {
                tone(1760.0, t)
            } else {
                0.0
            }
        };
        wav(&short, 2.0, signal);
        wav(&padded, 3.0, signal);
        for speed in [0.5, 0.8, 1.0, 1.2, 2.0] {
            for room in [Reverb::default(), effects()] {
                let pitch = 3;
                let actual = render(dir.path(), &short, speed, pitch, room);
                let reference = render(dir.path(), &padded, speed, pitch, room);
                let frequency = 1760.0 * 2f64.powf(pitch as f64 / 12.0);
                let energy = band_energy(&actual, frequency);
                // Compare only the common output interval: a padded file can emit a longer reverb
                // tail, which is a different question from losing the note before EOF.
                let expected =
                    band_energy(&reference[..actual.len().min(reference.len())], frequency);
                let ratio = energy / expected;
                let seconds = actual.len() as f64 / RATE as f64;
                eprintln!("EOF note={note_length}s, speed={speed}, reverb={}: duration={seconds:.4}, final note={ratio:.3}", room.enabled);
                assert!(expected > 0.01, "reference marker is inaudible");
                assert!(
                    (0.9..1.1).contains(&ratio),
                    "lost/distorted EOF marker at {speed}x: {ratio}"
                );
                assert!(
                    (seconds * speed - 2.0).abs() < 0.12,
                    "truncated or duplicated audio: {seconds}s at {speed}x"
                );
            }
        }
    }
}

#[test]
fn consecutive_gapless_tracks_keep_their_boundary_notes() {
    let dir = tempfile::tempdir().unwrap();
    let paths: Vec<_> = (0..3).map(|i| dir.path().join(format!("track-{i}.wav"))).collect();
    let frequencies = [400.0, 800.0, 1200.0];
    let signal = |i: usize, t: f64| {
        let hz = if t < 0.04 {
            600.0 + 400.0 * i as f64
        } else if t >= 0.96 {
            1800.0 + 800.0 * i as f64
        } else {
            frequencies[i]
        };
        tone(hz, t)
    };
    for (i, path) in paths.iter().enumerate() {
        wav(path, 1.0, |t| signal(i, t));
    }
    for speed in [0.8, 1.0, 1.2] {
        let mut p = Player::new(dir.path().to_str().unwrap()).unwrap();
        let mut events = p.take_events().unwrap();
        let output = dir.path().join("gapless.pcm");
        pcm(p.mpv(), &output);
        p.set_playback_params(speed, 3, effects()).unwrap();
        p.load(paths[0].to_str().unwrap(), &HashMap::new(), None, None, false).unwrap();
        for path in &paths[1..] {
            p.enqueue(path.to_str().unwrap()).unwrap();
        }
        let mut ended = 0;
        p.play().unwrap();
        wait_for("three gapless EOF events", 10.0, || {
            while let Ok(event) = events.try_recv() {
                match event {
                    PlayerEvent::TrackEnded => ended += 1,
                    PlayerEvent::Error(error)
                    | PlayerEvent::TrackFailed(error)
                    | PlayerEvent::LookaheadFailed(error) => panic!("gapless playback: {error}"),
                    PlayerEvent::AudioDeviceLost => panic!("gapless audio output lost"),
                    _ => {}
                }
            }
            ended >= 3
        });
        assert_eq!(ended, 3, "one queue advance per track");
        p.stop().unwrap();
        wait_for("gapless unload", 2.0, || p.mpv().get_property::<String>("path").is_err());
        let audio = samples(&output);
        let duration = audio.len() as f64 / RATE as f64;
        eprintln!("gapless {speed}x: {duration:.4}s");
        assert!((duration * speed - 3.0).abs() < 0.15, "gapless duration: {duration}");
        for (i, hz) in frequencies.iter().enumerate() {
            let start = ((i as f64 + 0.15) / speed * RATE as f64) as usize;
            let end = ((i as f64 + 0.85) / speed * RATE as f64) as usize;
            assert!(
                band_energy(&audio[start..end], hz * 2f64.powf(3.0 / 12.0)) > 0.1,
                "missing track {i}"
            );
        }
        // Compare against separately rendered tracks. A continuous source has different Rubber
        // Band history at each join; it cannot be a sample/energy reference for decoder startup.
        for (i, path) in paths.iter().enumerate() {
            let reference = render(dir.path(), path, speed, 3, effects());
            for marker in [600.0 + 400.0 * i as f64, 1800.0 + 800.0 * i as f64] {
                let hz = marker * 2f64.powf(3.0 / 12.0);
                let expected = band_energy(&reference, hz);
                let ratio = band_energy(&audio, hz) / expected;
                eprintln!("gapless {speed}x, marker {marker}: energy ratio={ratio:.3}");
                assert!(
                    expected > 0.01 && (0.9..1.1).contains(&ratio),
                    "missing/distorted boundary marker {marker} on track {i}: {ratio}"
                );
            }
        }
        // No artificial silence at either join. Use short RMS windows rather than individual
        // samples (sine zero crossings are expected); tolerate at most 30 ms of filter startup.
        for boundary in [1.0, 2.0] {
            let center = (boundary / speed * RATE as f64) as usize;
            let mut silent = 0;
            for chunk in audio[center - 9600..(center + 9600).min(audio.len())].chunks(240) {
                let rms = (chunk.iter().map(|v| v * v).sum::<f64>() / chunk.len() as f64).sqrt();
                silent = if rms < 0.002 { silent + 1 } else { 0 };
                assert!(silent <= 6, "gap at boundary {boundary}, speed {speed}");
            }
        }
    }
}

#[test]
fn automatic_crossfade_runs_both_effected_decks_in_real_time() {
    let dir = tempfile::tempdir().unwrap();
    let first = dir.path().join("outgoing.wav");
    let second = dir.path().join("incoming.wav");
    wav(&first, 5.0, |t| tone(440.0, t));
    wav(&second, 5.0, |t| tone(880.0, t));
    for speed in [0.8, 1.0, 1.2] {
        let mut p = Player::new(dir.path().to_str().unwrap()).unwrap();
        let mut events = p.take_events().unwrap();
        let incoming = p.idle_mpv().unwrap();
        for m in [p.mpv(), incoming.as_ref()] {
            m.set_property("ao", "null").unwrap();
            m.set_property("ao-null-untimed", false).unwrap();
            m.set_property("pause", true).unwrap();
        }
        p.set_volume(100).unwrap();
        p.set_playback_params(speed, 3, effects()).unwrap();
        p.set_crossfade(Some(1.5));
        p.load(first.to_str().unwrap(), &HashMap::new(), None, None, false).unwrap();
        p.enqueue(second.to_str().unwrap()).unwrap();
        wait_for("incoming preload", 5.0, || p.decks.preloaded.load(Ordering::Acquire));
        p.play().unwrap();
        wait_for("natural crossfade start", 9.0, || p.decks.fading.load(Ordering::Acquire));
        let started = Instant::now();
        let out = p.decks.mpv(0).unwrap();
        let remaining = (5.0 - out.get_property::<f64>("time-pos").unwrap()) / speed;
        eprintln!("crossfade {speed}x: remaining listening seconds {remaining:.3}");
        assert!((1.1..1.7).contains(&remaining), "fade scheduled in source time: {remaining}");
        assert_eq!(p.decks.active.load(Ordering::Acquire), 1);
        let mut overlap_samples = 0;
        let mut first_positions = None;
        let mut last_positions = None;
        while p.decks.fading.load(Ordering::Acquire) {
            assert!(started.elapsed().as_secs_f64() < 2.0, "fade did not finish");
            let a = out.get_property::<f64>("volume").unwrap();
            let b = incoming.get_property::<f64>("volume").unwrap();
            let outputs_ready = [out.as_ref(), incoming.as_ref()]
                .iter()
                .all(|m| m.get_property::<MpvNode>("audio-out-params").is_ok());
            let positions = out
                .get_property::<f64>("time-pos")
                .ok()
                .zip(incoming.get_property::<f64>("time-pos").ok());
            // At the final ramp step the outgoing deck is asynchronously unloaded. Only count
            // samples where both decoders still report an output and a position.
            if let Some(positions) = positions.filter(|_| a > 10.0 && b > 10.0 && outputs_ready) {
                let power = (a / 100.0).powi(6) + (b / 100.0).powi(6);
                assert!((power - 1.0).abs() < 0.12, "unequal fade power: {power}");
                first_positions.get_or_insert(positions);
                last_positions = Some(positions);
                overlap_samples += 1;
                for m in [out.as_ref(), incoming.as_ref()] {
                    assert!(!m.get_property::<bool>("pause").unwrap());
                    assert!(
                        !m.get_property::<bool>("eof-reached").unwrap_or(false),
                        "deck ended during overlap"
                    );
                    let chain = m.get_property::<String>("af").unwrap();
                    assert!(
                        chain.contains("afir") && chain.contains("rubberband"),
                        "effects dropped during fade: {chain}"
                    );
                }
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(overlap_samples >= 20, "no sustained actual overlap");
        let (first_a, first_b) = first_positions.unwrap();
        let (last_a, last_b) = last_positions.unwrap();
        assert!(
            last_a - first_a > 0.3 * speed && last_b - first_b > 0.3 * speed,
            "both decoders must advance while their outputs overlap"
        );
        assert!(started.elapsed().as_secs_f64() > 1.0, "fade ended too early");
        wait_for("outgoing deck unloaded", 2.0, || out.get_property::<String>("path").is_err());
        assert!((incoming.get_property::<f64>("volume").unwrap() - 100.0).abs() < 0.01);
        let mut advances = 0;
        while let Ok(event) = events.try_recv() {
            match event {
                PlayerEvent::TrackEnded => advances += 1,
                PlayerEvent::Error(error)
                | PlayerEvent::TrackFailed(error)
                | PlayerEvent::LookaheadFailed(error) => panic!("crossfade playback: {error}"),
                PlayerEvent::AudioDeviceLost => panic!("crossfade audio output lost"),
                _ => {}
            }
        }
        assert_eq!(advances, 1, "queue must advance once at fade start");
        p.stop().unwrap();
    }
}

/// A skip with crossfade on plays both tracks at once for the fade length, and the app's queue
/// is left alone: a manual change has already moved it.
#[test]
fn manual_crossfade_overlaps_the_track_the_user_skipped_to() {
    let dir = tempfile::tempdir().unwrap();
    let first = dir.path().join("outgoing.wav");
    let second = dir.path().join("incoming.wav");
    wav(&first, 30.0, |t| tone(440.0, t));
    wav(&second, 30.0, |t| tone(880.0, t));
    let mut p = Player::new(dir.path().to_str().unwrap()).unwrap();
    let mut events = p.take_events().unwrap();
    let incoming = p.idle_mpv().unwrap();
    for m in [p.mpv(), incoming.as_ref()] {
        m.set_property("ao", "null").unwrap();
        m.set_property("ao-null-untimed", false).unwrap();
        m.set_property("pause", true).unwrap();
    }
    p.set_volume(100).unwrap();
    p.set_crossfade(Some(1.5));
    p.load_fading(first.to_str().unwrap(), &HashMap::new(), None, None, false).unwrap();
    p.play().unwrap();
    wait_for("first track playing", 5.0, || {
        p.mpv().get_property::<f64>("time-pos").unwrap_or(0.0) > 0.2
    });

    // The skip itself. Nothing changes hands until mpv has the new file open, so the outgoing
    // track keeps playing through the resolve.
    p.load_fading(second.to_str().unwrap(), &HashMap::new(), None, None, false).unwrap();
    wait_for("manual crossfade start", 5.0, || p.decks.fading.load(Ordering::Acquire));
    assert_eq!(p.decks.active.load(Ordering::Acquire), 1, "the new deck takes over");
    let (out, in_use) = (p.decks.mpv(0).unwrap(), p.decks.mpv(1).unwrap());
    let started = Instant::now();
    let mut overlap = 0;
    while p.decks.fading.load(Ordering::Acquire) {
        assert!(started.elapsed().as_secs_f64() < 2.0, "fade did not finish");
        let a = out.get_property::<f64>("volume").unwrap();
        let b = in_use.get_property::<f64>("volume").unwrap();
        if a > 10.0 && b > 10.0 {
            assert!(!out.get_property::<bool>("pause").unwrap(), "outgoing track stopped");
            assert!(!in_use.get_property::<bool>("pause").unwrap(), "incoming track paused");
            overlap += 1;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(overlap >= 5, "the two tracks never actually overlapped");
    assert!(started.elapsed().as_secs_f64() > 1.0, "fade ended too early");
    wait_for("outgoing deck unloaded", 2.0, || out.get_property::<String>("path").is_err());
    assert!((in_use.get_property::<f64>("volume").unwrap() - 100.0).abs() < 0.01);
    assert!(
        in_use.get_property::<f64>("time-pos").unwrap() > 0.5,
        "the track the user picked never played"
    );
    let mut advances = 0;
    while let Ok(event) = events.try_recv() {
        if matches!(event, PlayerEvent::TrackEnded) {
            advances += 1;
        }
    }
    assert_eq!(advances, 0, "a manual change must not advance the app's queue");
    p.stop().unwrap();
}

/// A plain load cuts straight over with crossfade on: a reload of the same song (karaoke, the
/// song/video switch) must not overlap the song with itself.
#[test]
fn a_plain_load_still_cuts_straight_over() {
    let dir = tempfile::tempdir().unwrap();
    let first = dir.path().join("outgoing.wav");
    let second = dir.path().join("incoming.wav");
    wav(&first, 30.0, |t| tone(440.0, t));
    wav(&second, 30.0, |t| tone(880.0, t));
    let p = Player::new(dir.path().to_str().unwrap()).unwrap();
    let other = p.idle_mpv().unwrap();
    for m in [p.mpv(), other.as_ref()] {
        m.set_property("ao", "null").unwrap();
        m.set_property("pause", true).unwrap();
    }
    p.set_crossfade(Some(1.5));
    p.load(first.to_str().unwrap(), &HashMap::new(), None, None, false).unwrap();
    p.play().unwrap();
    wait_for("first track playing", 5.0, || {
        p.mpv().get_property::<f64>("time-pos").unwrap_or(0.0) > 0.2
    });
    p.load(second.to_str().unwrap(), &HashMap::new(), None, None, false).unwrap();
    // The new track is on the deck that is playing, and no second deck joined in.
    wait_for("second track loaded", 5.0, || {
        p.mpv().get_property::<String>("path").unwrap_or_default().ends_with("incoming.wav")
    });
    assert_eq!(p.decks.active.load(Ordering::Acquire), 0);
    assert!(!p.decks.fading.load(Ordering::Acquire), "a plain load never overlaps");
    assert!(!p.decks.preloaded.load(Ordering::Acquire), "nothing was primed either");
    p.stop().unwrap();
}

/// A second skip landing mid-fade ends that fade and starts another from the track being heard,
/// instead of cutting.
#[test]
fn manual_crossfade_survives_a_second_skip() {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("a.wav");
    let b = dir.path().join("b.wav");
    let c = dir.path().join("c.wav");
    for (path, hz) in [(&a, 220.0), (&b, 440.0), (&c, 880.0)] {
        wav(path, 30.0, |t| tone(hz, t));
    }
    let mut p = Player::new(dir.path().to_str().unwrap()).unwrap();
    let mut events = p.take_events().unwrap();
    let other = p.idle_mpv().unwrap();
    for m in [p.mpv(), other.as_ref()] {
        m.set_property("ao", "null").unwrap();
        m.set_property("ao-null-untimed", false).unwrap();
        m.set_property("pause", true).unwrap();
    }
    p.set_volume(100).unwrap();
    p.set_crossfade(Some(3.0));
    p.load_fading(a.to_str().unwrap(), &HashMap::new(), None, None, false).unwrap();
    p.play().unwrap();
    wait_for("a playing", 5.0, || p.mpv().get_property::<f64>("time-pos").unwrap_or(0.0) > 0.2);

    p.load_fading(b.to_str().unwrap(), &HashMap::new(), None, None, false).unwrap();
    wait_for("first fade", 5.0, || p.is_crossfading());
    // Skip again while the first fade is still running. That fade must end, and a *new* one must
    // start from whatever is being heard by then.
    let fading = p.load_fading(c.to_str().unwrap(), &HashMap::new(), None, None, false).unwrap();
    assert!(fading, "the second skip cut instead of fading");
    wait_for("second fade", 6.0, || p.is_crossfading());
    let mut samples = 0;
    while p.is_crossfading() {
        let out = p.decks.mpv(0).unwrap();
        let inc = p.decks.mpv(1).unwrap();
        let (a, b) = (
            out.get_property::<f64>("volume").unwrap_or(0.0),
            inc.get_property::<f64>("volume").unwrap_or(0.0),
        );
        if a > 10.0 && b > 10.0 {
            assert!(!out.get_property::<bool>("pause").unwrap(), "outgoing deck paused");
            assert!(!inc.get_property::<bool>("pause").unwrap(), "incoming deck paused");
            samples += 1;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(samples >= 5, "the second skip cut instead of fading: {samples} overlap samples");
    let playing = p.mpv().get_property::<String>("path").unwrap_or_default();
    assert!(playing.ends_with("c.wav"), "expected the third track, got {playing}");
    while let Ok(event) = events.try_recv() {
        assert!(!matches!(event, PlayerEvent::TrackEnded), "a manual skip advanced the queue");
    }
    p.stop().unwrap();
}

/// Two skips before the first one's file is open fade in the *last* track picked: the abandoned
/// load's `FileLoaded` must not start the overlap.
#[test]
fn a_skip_during_the_deck_swap_still_wants_a_fade() {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("a.wav");
    wav(&a, 30.0, |t| tone(220.0, t));
    let p = Player::new(dir.path().to_str().unwrap()).unwrap();
    two_null_decks(&p);
    p.set_crossfade(Some(3.0));
    p.load(a.to_str().unwrap(), &HashMap::new(), None, None, false).unwrap();
    p.play().unwrap();
    wait_for("a playing", 5.0, || p.mpv().get_property::<f64>("time-pos").unwrap_or(0.0) > 0.2);

    // What `start_crossfade` holds the lock for: the live deck is paused until the end of the swap.
    std::thread::scope(|s| {
        let swap = p.decks.pending.lock().unwrap();
        p.mpv().set_property("pause", true).unwrap();
        let skip = s.spawn(|| p.wants_manual_fade());
        std::thread::sleep(Duration::from_millis(50));
        p.mpv().set_property("pause", false).unwrap();
        drop(swap);
        assert!(skip.join().unwrap(), "a skip during the swap took the player for paused");
    });
    p.stop().unwrap();
}

#[test]
fn manual_crossfade_survives_a_double_skip_before_the_fade_starts() {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("a.wav");
    let b = dir.path().join("b.wav");
    let c = dir.path().join("c.wav");
    for (path, hz) in [(&a, 220.0), (&b, 440.0), (&c, 880.0)] {
        wav(path, 30.0, |t| tone(hz, t));
    }
    let p = Player::new(dir.path().to_str().unwrap()).unwrap();
    let other = p.idle_mpv().unwrap();
    for m in [p.mpv(), other.as_ref()] {
        m.set_property("ao", "null").unwrap();
        m.set_property("pause", true).unwrap();
    }
    p.set_volume(100).unwrap();
    p.set_crossfade(Some(3.0));
    p.load_fading(a.to_str().unwrap(), &HashMap::new(), None, None, false).unwrap();
    p.play().unwrap();
    wait_for("a playing", 5.0, || p.mpv().get_property::<f64>("time-pos").unwrap_or(0.0) > 0.2);

    // Two skips back to back, before the first one's file is open. The overlap that follows has
    // to be the one for the *last* skip: a `FileLoaded` from the abandoned load must not start it.
    p.load_fading(b.to_str().unwrap(), &HashMap::new(), None, None, false).unwrap();
    p.load_fading(c.to_str().unwrap(), &HashMap::new(), None, None, false).unwrap();
    wait_for("fade starts", 6.0, || p.is_crossfading());
    let incoming = p.decks.mpv(1).unwrap().get_property::<String>("path").unwrap_or_default();
    assert!(incoming.ends_with("c.wav"), "faded in the wrong track: {incoming}");
    wait_for("fade done", 8.0, || !p.is_crossfading());
    let playing = p.mpv().get_property::<String>("path").unwrap_or_default();
    assert!(playing.ends_with("c.wav"), "expected the last track, got {playing}");
    p.stop().unwrap();
}

/// `loop-file` is per mpv instance, so repeat-one has to reach the deck the fade moves to, in both
/// directions.
#[test]
fn manual_crossfade_carries_repeat_one_over_to_the_new_deck() {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("a.wav");
    let b = dir.path().join("b.wav");
    let c = dir.path().join("c.wav");
    for (path, hz) in [(&a, 220.0), (&b, 440.0), (&c, 880.0)] {
        wav(path, 30.0, |t| tone(hz, t));
    }
    let p = Player::new(dir.path().to_str().unwrap()).unwrap();
    let other = p.idle_mpv().unwrap();
    for m in [p.mpv(), other.as_ref()] {
        m.set_property("ao", "null").unwrap();
        m.set_property("ao-null-untimed", false).unwrap();
        m.set_property("pause", true).unwrap();
    }
    p.set_volume(100).unwrap();
    p.set_crossfade(Some(1.0));
    p.set_loop_file(true).unwrap();
    p.load_fading(a.to_str().unwrap(), &HashMap::new(), None, None, false).unwrap();
    p.play().unwrap();
    wait_for("a playing", 5.0, || p.mpv().get_property::<f64>("time-pos").unwrap_or(0.0) > 0.2);

    // `loop-file` lives on the deck, so the track the user skipped to has to be told about
    // repeat-one as well: otherwise it plays straight through a mode the app still reports as on.
    p.load_fading(b.to_str().unwrap(), &HashMap::new(), None, None, false).unwrap();
    wait_for("first fade", 5.0, || p.is_crossfading());
    wait_for("first fade done", 6.0, || !p.is_crossfading());
    let second = p.mpv().get_property::<String>("loop-file").unwrap_or_default();
    assert_eq!(second, "inf", "repeat-one was lost on the deck that took over");

    // And off again: the deck holding an old `inf` from the track it faded out must not keep it.
    p.set_loop_file(false).unwrap();
    p.load_fading(c.to_str().unwrap(), &HashMap::new(), None, None, false).unwrap();
    wait_for("second fade", 5.0, || p.is_crossfading());
    wait_for("second fade done", 6.0, || !p.is_crossfading());
    let third = p.mpv().get_property::<String>("loop-file").unwrap_or_default();
    assert_eq!(third, "no", "the new deck kept looping with repeat-one off");
    p.stop().unwrap();
}

/// A repeat change made while the picked track is still opening is honoured by the swap, not lost
/// on the deck that fades out.
#[test]
fn manual_crossfade_honours_a_repeat_change_made_while_the_track_opens() {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("a.wav");
    let b = dir.path().join("b.wav");
    for (path, hz) in [(&a, 220.0), (&b, 880.0)] {
        wav(path, 30.0, |t| tone(hz, t));
    }
    let p = Player::new(dir.path().to_str().unwrap()).unwrap();
    let other = p.idle_mpv().unwrap();
    for m in [p.mpv(), other.as_ref()] {
        m.set_property("ao", "null").unwrap();
        m.set_property("ao-null-untimed", false).unwrap();
        m.set_property("pause", true).unwrap();
    }
    p.set_volume(100).unwrap();
    p.set_crossfade(Some(1.0));
    p.set_loop_file(true).unwrap();
    p.load_fading(a.to_str().unwrap(), &HashMap::new(), None, None, false).unwrap();
    p.play().unwrap();
    wait_for("a playing", 5.0, || p.mpv().get_property::<f64>("time-pos").unwrap_or(0.0) > 0.2);

    // Repeat-one goes off while the picked track is still opening: the deck it lands on was set up
    // under the old value, so the swap has to write it again before that deck is heard.
    p.load_fading(b.to_str().unwrap(), &HashMap::new(), None, None, false).unwrap();
    p.set_loop_file(false).unwrap();
    wait_for("fade starts", 6.0, || p.is_crossfading());
    wait_for("fade done", 6.0, || !p.is_crossfading());
    let playing = p.mpv().get_property::<String>("path").unwrap_or_default();
    assert!(playing.ends_with("b.wav"), "expected the picked track, got {playing}");
    let looped = p.mpv().get_property::<String>("loop-file").unwrap_or_default();
    assert_eq!(looped, "no", "the deck kept the repeat-one it was loaded with");
    p.stop().unwrap();
}

/// A queue edit drops the primed lookahead; it must not drop a change the user already made while
/// that change is still opening.
#[test]
fn manual_crossfade_survives_a_queue_edit_while_the_track_is_opening() {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("a.wav");
    let b = dir.path().join("b.wav");
    for (path, hz) in [(&a, 220.0), (&b, 880.0)] {
        wav(path, 30.0, |t| tone(hz, t));
    }
    let p = Player::new(dir.path().to_str().unwrap()).unwrap();
    let other = p.idle_mpv().unwrap();
    for m in [p.mpv(), other.as_ref()] {
        m.set_property("ao", "null").unwrap();
        m.set_property("ao-null-untimed", false).unwrap();
        m.set_property("pause", true).unwrap();
    }
    p.set_volume(100).unwrap();
    p.set_crossfade(Some(1.0));
    p.load_fading(a.to_str().unwrap(), &HashMap::new(), None, None, false).unwrap();
    p.play().unwrap();
    wait_for("a playing", 5.0, || p.mpv().get_property::<f64>("time-pos").unwrap_or(0.0) > 0.2);

    // A queue edit drops the primed lookahead while the change the user already made is still
    // opening. That one is not a lookahead: dropping it would leave the app playing a track the
    // user never picked.
    p.load_fading(b.to_str().unwrap(), &HashMap::new(), None, None, false).unwrap();
    p.clear_playlist().unwrap();
    wait_for("fade starts", 6.0, || p.is_crossfading());
    wait_for("fade done", 6.0, || !p.is_crossfading());
    let playing = p.mpv().get_property::<String>("path").unwrap_or_default();
    assert!(playing.ends_with("b.wav"), "the queue edit dropped the picked track: {playing}");
    p.stop().unwrap();
}

/// Null output in real time, paused, on both decks (the idle one is built here).
fn two_null_decks(p: &Player) {
    let idle = p.idle_mpv().unwrap();
    for m in [p.mpv(), idle.as_ref()] {
        m.set_property("ao", "null").unwrap();
        m.set_property("ao-null-untimed", false).unwrap();
        m.set_property("pause", true).unwrap();
    }
    p.set_volume(100).unwrap();
}

fn ended(events: &mut UnboundedReceiver<PlayerEvent>, count: &mut usize) {
    while let Ok(event) = events.try_recv() {
        match event {
            PlayerEvent::TrackEnded => *count += 1,
            PlayerEvent::Error(error)
            | PlayerEvent::TrackFailed(error)
            | PlayerEvent::LookaheadFailed(error) => panic!("playback: {error}"),
            PlayerEvent::AudioDeviceLost => panic!("audio output lost"),
            _ => {}
        }
    }
}

/// Crossfade turned off mid-song with the next track already preloaded on the other deck (the
/// lyric editor opening, #694). `set_crossfade(None)` drops that preload, and the app re-primes:
/// `clear_playlist` then `enqueue`, which must now append to the deck playing. The song then ends
/// with no fade and mpv goes straight into the next one on the same deck, never idle.
#[test]
fn crossfade_turned_off_mid_song_reprimes_as_a_gapless_append() {
    let dir = tempfile::tempdir().unwrap();
    let first = dir.path().join("first.wav");
    let second = dir.path().join("second.wav");
    wav(&first, 2.5, |t| tone(440.0, t));
    wav(&second, 2.5, |t| tone(880.0, t));
    let mut p = Player::new(dir.path().to_str().unwrap()).unwrap();
    let mut events = p.take_events().unwrap();
    two_null_decks(&p);
    p.set_crossfade(Some(1.5));
    p.load(first.to_str().unwrap(), &HashMap::new(), None, None, false).unwrap();
    p.enqueue(second.to_str().unwrap()).unwrap();
    wait_for("incoming preload", 5.0, || p.decks.preloaded.load(Ordering::Acquire));

    assert!(p.set_crossfade(None), "turning crossfade off is a flip");
    assert!(!p.decks.preloaded.load(Ordering::Acquire), "the preload is dropped");
    p.clear_playlist().unwrap();
    p.enqueue(second.to_str().unwrap()).unwrap();
    assert_eq!(p.mpv().get_property::<i64>("playlist-count").unwrap(), 2, "appended");

    p.play().unwrap();
    let (mut count, mut started) = (0, false);
    wait_for("gapless advance into the second track", 6.0, || {
        assert!(!p.decks.fading.load(Ordering::Acquire), "faded with crossfade off");
        assert_eq!(p.decks.active.load(Ordering::Acquire), 0, "switched decks");
        started |= p.mpv().get_property::<f64>("time-pos").is_ok();
        assert!(!started || !p.is_idle(), "went idle instead of playing the appended track");
        ended(&mut events, &mut count);
        let on_second =
            p.mpv().get_property::<String>("path").is_ok_and(|path| path.ends_with("second.wav"));
        if count == 0 || !on_second {
            return false;
        }
        p.mpv().get_property::<f64>("time-pos").is_ok_and(|t| t > 0.1)
    });
    assert_eq!(count, 1, "one queue advance");
    assert!(!p.is_idle(), "went idle instead of playing the appended track");
    assert!(!p.decks.preloaded.load(Ordering::Acquire));
    p.stop().unwrap();
}

/// The reverse (leaving the editor mid-song): the next track was appended to mpv's playlist, and
/// after the flip the re-prime puts it on the other deck, so the song fades into it.
#[test]
fn crossfade_turned_on_mid_song_reprimes_as_a_preload() {
    let dir = tempfile::tempdir().unwrap();
    let first = dir.path().join("first.wav");
    let second = dir.path().join("second.wav");
    wav(&first, 4.0, |t| tone(440.0, t));
    wav(&second, 4.0, |t| tone(880.0, t));
    let mut p = Player::new(dir.path().to_str().unwrap()).unwrap();
    let mut events = p.take_events().unwrap();
    two_null_decks(&p);
    p.load(first.to_str().unwrap(), &HashMap::new(), None, None, false).unwrap();
    p.enqueue(second.to_str().unwrap()).unwrap();
    assert_eq!(p.mpv().get_property::<i64>("playlist-count").unwrap(), 2, "appended");

    assert!(p.set_crossfade(Some(1.5)), "turning crossfade on is a flip");
    p.clear_playlist().unwrap();
    assert_eq!(p.mpv().get_property::<i64>("playlist-count").unwrap(), 1, "append dropped");
    p.enqueue(second.to_str().unwrap()).unwrap();
    wait_for("incoming preload", 5.0, || p.decks.preloaded.load(Ordering::Acquire));
    assert_eq!(p.mpv().get_property::<i64>("playlist-count").unwrap(), 1, "not appended");

    p.play().unwrap();
    wait_for("crossfade start", 6.0, || p.decks.fading.load(Ordering::Acquire));
    assert_eq!(p.decks.active.load(Ordering::Acquire), 1, "the preloaded deck took over");
    let mut count = 0;
    wait_for("fade start advance", 2.0, || {
        ended(&mut events, &mut count);
        count > 0
    });
    assert_eq!(count, 1, "one queue advance");
    p.stop().unwrap();
}

/// A queue of one on repeat: the song plays to its end and the other deck takes it from the top at
/// once, never idle, where a crossfade would play its last seconds under its first ones. The song
/// after it fades in full again.
#[test]
fn a_song_coming_round_again_is_joined_not_faded() {
    let dir = tempfile::tempdir().unwrap();
    let song = dir.path().join("song.wav");
    let next = dir.path().join("next.wav");
    wav(&song, 4.0, |t| tone(440.0, t));
    wav(&next, 4.0, |t| tone(880.0, t));
    let mut p = Player::new(dir.path().to_str().unwrap()).unwrap();
    let mut events = p.take_events().unwrap();
    two_null_decks(&p);
    p.set_crossfade(Some(1.5));
    p.load(song.to_str().unwrap(), &HashMap::new(), None, None, false).unwrap();
    p.enqueue_again(song.to_str().unwrap()).unwrap();
    wait_for("its own preload", 5.0, || p.decks.preloaded.load(Ordering::Acquire));
    p.play().unwrap();

    // The deck going out, and how much of its file it had left when the other one took over.
    let left_at_swap = |out: usize| {
        let mut left = f64::INFINITY;
        wait_for("the other deck", 8.0, || {
            if p.decks.active.load(Ordering::Acquire) != out {
                return true;
            }
            if let Ok(pos) = p.decks.mpv(out).unwrap().get_property::<f64>("time-pos") {
                left = 4.0 - pos;
            }
            false
        });
        left
    };
    // The last position mpv has for a file is a few tenths short of its end.
    let left = left_at_swap(0);
    assert!(left < 0.6, "the song faded into itself {left} s early");
    assert!(!p.is_idle(), "stopped instead of coming round again");
    p.enqueue(next.to_str().unwrap()).unwrap();
    let left = left_at_swap(1);
    assert!((1.0..1.8).contains(&left), "the next song faded {left} s from the end");
    let mut count = 0;
    wait_for("both advances", 2.0, || {
        ended(&mut events, &mut count);
        count == 2
    });
    p.stop().unwrap();
}

/// "Keep albums continuous": with crossfade on, a song that carries on where the last one stopped is
/// appended behind it, also when it was handed over during a fade, so the deck runs straight into
/// it. The song after the album fades in again.
#[test]
fn a_joined_song_follows_on_the_same_deck_with_crossfade_on() {
    let dir = tempfile::tempdir().unwrap();
    let path = |name: &str| dir.path().join(name).to_str().unwrap().to_owned();
    let names = ["before.wav", "one.wav", "two.wav", "after.wav"].map(path);
    for (i, name) in names.iter().enumerate() {
        wav(Path::new(name), 3.0, |t| tone(440.0 + 110.0 * i as f64, t));
    }
    let mut p = Player::new(dir.path().to_str().unwrap()).unwrap();
    let mut events = p.take_events().unwrap();
    two_null_decks(&p);
    p.set_crossfade(Some(1.0));
    p.load(&names[0], &HashMap::new(), None, None, false).unwrap();
    p.enqueue(&names[1]).unwrap();
    wait_for("incoming preload", 5.0, || p.decks.preloaded.load(Ordering::Acquire));
    p.play().unwrap();
    wait_for("the fade into the album", 6.0, || p.decks.fading.load(Ordering::Acquire));
    p.enqueue_joined(&names[2]).unwrap();
    assert!(p.decks.pending.lock().unwrap().is_some(), "waits for the fade");
    wait_for("the end of the fade", 3.0, || !p.decks.fading.load(Ordering::Acquire));
    assert_eq!(p.mpv().get_property::<i64>("playlist-count").unwrap(), 2, "appended");

    let mut count = 0;
    wait_for("the second song of the album", 6.0, || {
        assert!(!p.decks.fading.load(Ordering::Acquire), "faded inside the album");
        assert!(!p.is_idle(), "stopped between the two");
        ended(&mut events, &mut count);
        let on_it = p.mpv().get_property::<String>("path").is_ok_and(|path| path == names[2]);
        on_it && count == 2
    });
    assert_eq!(p.decks.active.load(Ordering::Acquire), 1, "switched decks inside the album");

    p.enqueue(&names[3]).unwrap();
    wait_for("the fade out of the album", 6.0, || p.decks.fading.load(Ordering::Acquire));
    assert_eq!(p.decks.active.load(Ordering::Acquire), 0);

    // An edit of the queue drops an appended song like a preloaded one.
    wait_for("the end of the last fade", 3.0, || !p.decks.fading.load(Ordering::Acquire));
    p.enqueue_joined(&names[0]).unwrap();
    assert_eq!(p.mpv().get_property::<i64>("playlist-count").unwrap(), 2);
    p.clear_playlist().unwrap();
    assert_eq!(p.mpv().get_property::<i64>("playlist-count").unwrap(), 1);
    p.stop().unwrap();
}

/// The lyric editor stamps a tap with `clock()`, so a read has to be the position at that instant
/// at any tempo: read at uneven intervals, it must stay on one straight line against the wall
/// clock. 20 ms is the editor's whole budget; a fresh read strays well under one.
#[test]
fn clock_reads_follow_the_wall_clock_at_any_tempo() {
    let dir = std::env::temp_dir().join("limusic-clock-test");
    std::fs::create_dir_all(&dir).unwrap();
    let track = dir.join("tone.wav");
    wav(&track, 30.0, |t| tone(440.0, t));
    let p = Player::new(dir.to_str().unwrap()).unwrap();
    p.mpv().set_property("ao", "null").unwrap();
    p.mpv().set_property("ao-null-untimed", false).unwrap();
    assert_eq!(p.clock(), None, "nothing loaded has no position");
    p.load(track.to_str().unwrap(), &HashMap::new(), None, None, false).unwrap();
    p.play().unwrap();
    wait_for("playback", 5.0, || p.clock().is_some_and(|c| c > 0.1));
    let t0 = Instant::now();
    for speed in [1.0, 0.75] {
        p.set_speed(speed).unwrap();
        p.seek(5.0).unwrap();
        std::thread::sleep(Duration::from_millis(1000)); // the output buffer settles after a seek
        let (mut lo, mut hi) = (f64::MAX, f64::MIN);
        for i in 0..60 {
            std::thread::sleep(Duration::from_millis(13 + (i * 7 % 11)));
            let before = Instant::now();
            let pos = p.clock().unwrap();
            let at = (before.duration_since(t0) + before.elapsed() / 2).as_secs_f64();
            let off = pos - speed * at;
            (lo, hi) = (lo.min(off), hi.max(off));
        }
        let spread = (hi - lo) * 1000.0;
        assert!(spread < 20.0, "clock reads at {speed}x spread over {spread:.1} ms");
    }
    p.stop().unwrap();
}

/// Serves `body` over loopback HTTP, `rate` bytes a second (`None` for as fast as it goes), the way
/// a googlevideo link that only just keeps up does (#956). The first MiB goes at full speed, as the
/// first piece did in that log; trickled, ffmpeg's probe alone takes seconds. Honours
/// `Range: bytes=X-`, which is how mpv seeks, and stops writing when mpv hangs up.
fn trickle_server(body: Vec<u8>, rate: Option<usize>) -> String {
    use std::io::{BufRead, BufReader, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/song.wav", listener.local_addr().unwrap());
    let body = Arc::new(body);
    std::thread::spawn(move || {
        for conn in listener.incoming() {
            let (Ok(mut conn), body) = (conn, body.clone()) else { return };
            std::thread::spawn(move || {
                let mut reader = BufReader::new(conn.try_clone().unwrap());
                let mut from = None;
                let mut line = String::new();
                while reader.read_line(&mut line).unwrap_or(0) > 0 && line.trim() != "" {
                    let lower = line.trim().to_ascii_lowercase();
                    if let Some(r) = lower.strip_prefix("range: bytes=") {
                        from = r.split('-').next().and_then(|n| n.parse::<usize>().ok());
                    }
                    line.clear();
                }
                let start = from.unwrap_or(0).min(body.len());
                let (total, last) = (body.len(), body.len() - 1);
                let head = match from {
                    Some(_) => format!(
                        "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{last}/{total}\r\n"
                    ),
                    None => "HTTP/1.1 200 OK\r\n".to_owned(),
                };
                let head = format!(
                    "{head}Content-Type: audio/wav\r\nAccept-Ranges: bytes\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    total - start
                );
                if conn.write_all(head.as_bytes()).is_err() {
                    return;
                }
                let piece = rate.map_or(total, |r| r / 20);
                let mut at = start;
                for chunk in body[start..].chunks(piece) {
                    if conn.write_all(chunk).is_err() {
                        return; // mpv hung up: a seek, or another file
                    }
                    at += chunk.len();
                    if rate.is_some() && at > 1 << 20 {
                        std::thread::sleep(Duration::from_millis(50));
                    }
                }
            });
        }
    });
    url
}

fn tone_wav(name: &str, seconds: f64) -> Vec<u8> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(name);
    wav(&path, seconds, |t| tone(440.0, t));
    std::fs::read(path).unwrap()
}

/// Every event until `deadline`, without blocking the caller past it.
fn drain(rx: &mut UnboundedReceiver<PlayerEvent>, until: Instant) -> Vec<PlayerEvent> {
    let mut seen = Vec::new();
    while Instant::now() < until {
        match rx.try_recv() {
            Ok(e) => seen.push(e),
            Err(_) => std::thread::sleep(Duration::from_millis(10)),
        }
    }
    seen
}

fn starving(seen: &[PlayerEvent]) -> usize {
    seen.iter().filter(|e| matches!(e, PlayerEvent::Starving(_))).count()
}

/// #956 against the real player: a link trickling below the bitrate keeps mpv running dry. It is
/// reported once, naming the file, and the app's recovery (the same track from a fresh link, at
/// the position it had reached) carries on from there without another report.
#[test]
fn a_stream_slower_than_playback_is_reported_once() {
    // 48 kHz stereo s16 is 192 KB/s, so 110 KB/s runs dry every second or so.
    let song = tone_wav("slow.wav", 60.0);
    let slow = trickle_server(song.clone(), Some(110_000));
    let fresh = trickle_server(song, None);
    let dir = tempfile::tempdir().unwrap();
    let mut p = Player::new(dir.path().to_str().unwrap()).unwrap();
    p.mpv().set_property("ao", "null").unwrap();
    let mut rx = p.take_events().unwrap();
    p.load(&slow, &HashMap::new(), None, None, false).unwrap();
    p.play().unwrap();

    let t0 = Instant::now();
    let mut seen = Vec::new();
    let path = loop {
        assert!(t0.elapsed() < Duration::from_secs(25), "never reported, saw {seen:?}");
        if let Ok(e) = rx.try_recv() {
            if let PlayerEvent::Starving(path) = &e {
                break path.clone();
            }
            seen.push(e);
        } else {
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    assert_eq!(path, slow, "the report names the file mpv was given");
    // Not before the grace after the load, where buffering is the connection filling.
    assert!(t0.elapsed() >= super::starve::GRACE, "reported after {:?}", t0.elapsed());
    // Still the same starving stream, but it has been said once already.
    assert_eq!(starving(&drain(&mut rx, Instant::now() + Duration::from_secs(3))), 0);

    let pos = p.clock().expect("a position to resume at");
    p.load(&fresh, &HashMap::new(), None, Some(pos), false).unwrap();
    p.play().unwrap();
    wait_for("the fresh link plays", 5.0, || p.clock().is_some_and(|c| c > pos + 0.5));
    let resumed = p.mpv().get_property::<f64>("time-pos").unwrap();
    assert!((pos..pos + 3.0).contains(&resumed), "resumed at {resumed}, left at {pos}");
    // Past the grace on a link that keeps up: nothing more to report.
    let after = drain(&mut rx, Instant::now() + super::starve::GRACE + Duration::from_secs(3));
    assert_eq!(starving(&after), 0, "{after:?}");
    assert!(p.clock().is_some_and(|c| c > pos + 5.0), "fresh link stalled");
}

/// The buffering a seek causes is expected, even on a slow link: a listener scrubbing through a
/// song must not have it reloaded under them.
#[test]
fn buffering_after_seeks_is_not_starving() {
    let slow = trickle_server(tone_wav("seek.wav", 60.0), Some(110_000));
    let dir = tempfile::tempdir().unwrap();
    let mut p = Player::new(dir.path().to_str().unwrap()).unwrap();
    p.mpv().set_property("ao", "null").unwrap();
    let mut rx = p.take_events().unwrap();
    p.load(&slow, &HashMap::new(), None, None, false).unwrap();
    p.play().unwrap();
    // A seek before the file is open is refused.
    wait_for("playback", 10.0, || p.clock().is_some_and(|c| c > 0.1));
    let (mut seen, mut dry_outs, mut dry) = (Vec::new(), 0, false);
    // Longer than the slow link above takes to be reported, one seek inside every grace.
    for target in [10.0, 20.0, 30.0, 15.0, 25.0, 35.0, 5.0] {
        let until = Instant::now() + Duration::from_secs(3);
        while Instant::now() < until {
            seen.extend(drain(&mut rx, Instant::now() + Duration::from_millis(20)));
            let now = p.mpv().get_property::<bool>("paused-for-cache").unwrap_or(false);
            dry_outs += usize::from(now && !dry);
            dry = now;
        }
        p.seek(target).unwrap();
    }
    // Otherwise this passes on a link that never ran dry at all.
    assert!(dry_outs >= 2 * super::starve::COUNT, "only {dry_outs} dry-outs");
    assert_eq!(starving(&seen), 0, "{seen:?}");
}
