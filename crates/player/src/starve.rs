//! Spots a stream that downloads slower than it plays (#956): mpv keeps running its buffer dry in
//! the middle of a song, waits a second for bytes, plays half a second, and runs dry again. Nothing
//! fails, so no end-file error ever reaches the app, and without this nothing reacts at all.
//!
//! The signal is mpv's `paused-for-cache` going true, which mpv only does after the audio output
//! actually underran on an empty demuxer cache ("Enter buffering" in its log). A healthy stream
//! never does that mid-song: the audio proxy fetches at full speed and the forward cache holds
//! minutes. Right after a load or a seek it is expected, the new connection is still filling, so
//! those dry-outs are not counted.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// After a playback restart (a load, a seek, a gapless start), dry-outs this soon are the new
/// connection filling, not a slow stream. A seek on a healthy stream buffers once within a second.
pub(crate) const GRACE: Duration = Duration::from_secs(5);
/// This many dry-outs inside [`WINDOW`] is a stream slower than playback, not a network blip. One
/// slow chunk boundary or a dropped Wi-Fi beacon costs one; the #956 log ran dry every 1.5-2.5 s,
/// so three are reached about five seconds after the grace.
pub(crate) const COUNT: usize = 3;
pub(crate) const WINDOW: Duration = Duration::from_secs(30);

#[derive(Default)]
pub(crate) struct Starve {
    restart: Option<Instant>,
    dry: VecDeque<Instant>,
    fired: bool,
}

impl Starve {
    /// Playback (re)started: a load, a seek, or a gapless advance. Earlier dry-outs belonged to the
    /// connection that is now gone, and a report already sent belongs to it too.
    pub(crate) fn restart(&mut self, now: Instant) {
        *self = Self { restart: Some(now), ..Self::default() };
    }

    /// mpv ran dry. True exactly once per playback stretch, when the stream counts as starving.
    pub(crate) fn dry(&mut self, now: Instant) -> bool {
        let Some(restart) = self.restart else { return false };
        if self.fired || now.duration_since(restart) < GRACE {
            return false;
        }
        self.dry.push_back(now);
        while self.dry.front().is_some_and(|t| now.duration_since(*t) > WINDOW) {
            self.dry.pop_front();
        }
        self.fired = self.dry.len() >= COUNT;
        self.fired
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(start: Instant, secs: f64) -> Instant {
        start + Duration::from_secs_f64(secs)
    }

    #[test]
    fn three_dry_outs_after_the_grace_fire_once() {
        let t0 = Instant::now();
        let mut s = Starve::default();
        s.restart(t0);
        // The #956 pattern: dry every couple of seconds.
        assert!(!s.dry(at(t0, 6.0)));
        assert!(!s.dry(at(t0, 8.0)));
        assert!(s.dry(at(t0, 10.0)), "third dry-out inside the window is starving");
        // Latched: the app has been told, it decides what to do.
        assert!(!s.dry(at(t0, 12.0)));
        assert!(!s.dry(at(t0, 14.0)));
        assert!(!s.dry(at(t0, 16.0)));
    }

    #[test]
    fn dry_outs_right_after_a_load_or_seek_do_not_count() {
        let t0 = Instant::now();
        let mut s = Starve::default();
        s.restart(t0);
        for secs in [0.5, 1.5, 2.5, 3.5, 4.5] {
            assert!(!s.dry(at(t0, secs)), "inside the grace at {secs}s");
        }
        // Only the ones after the grace count, so two more are not enough.
        assert!(!s.dry(at(t0, 5.5)));
        assert!(!s.dry(at(t0, 6.5)));
        assert!(s.dry(at(t0, 7.5)));
    }

    #[test]
    fn a_seek_starts_the_count_over_and_rearms() {
        let t0 = Instant::now();
        let mut s = Starve::default();
        s.restart(t0);
        assert!(!s.dry(at(t0, 6.0)));
        assert!(!s.dry(at(t0, 7.0)));
        // The user seeks: a fresh connection, a fresh grace, nothing carried over.
        s.restart(at(t0, 7.5));
        assert!(!s.dry(at(t0, 8.0)));
        assert!(!s.dry(at(t0, 13.0)));
        assert!(!s.dry(at(t0, 14.0)));
        assert!(s.dry(at(t0, 15.0)));
        // A reload after the report is a restart too, and its stream gets its own report.
        s.restart(at(t0, 16.0));
        assert!(!s.dry(at(t0, 22.0)));
        assert!(!s.dry(at(t0, 23.0)));
        assert!(s.dry(at(t0, 24.0)));
    }

    #[test]
    fn scattered_blips_never_add_up() {
        let t0 = Instant::now();
        let mut s = Starve::default();
        s.restart(t0);
        // One dry-out every 20 s for ten minutes: never three inside 30 s.
        for i in 1..30 {
            assert!(!s.dry(at(t0, 20.0 * i as f64)), "blip {i}");
        }
    }

    #[test]
    fn nothing_counts_before_playback_ever_started() {
        let t0 = Instant::now();
        let mut s = Starve::default();
        for secs in [10.0, 11.0, 12.0, 13.0] {
            assert!(!s.dry(at(t0, secs)));
        }
    }
}
