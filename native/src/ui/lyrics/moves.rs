//! How a word moves as it is sung (the display panel's Word animation, D151), and when a run of
//! words has to be drawn again. All of it is a function of the song's clock, so a seek or a pause
//! finds every word where it should be.

use std::f32::consts::PI;
use std::time::Duration;

use gpui::{Context, Task, Window};
use limusic_core::lyrics::LyricWord;

/// Float's way up and back down.
const RISE_MS: f64 = 180.;
const SETTLE_MS: f64 = 320.;
/// One letter's part in the Wave.
const RIPPLE_MS: f64 = 300.;

/// The Tauri app's word animations (`LYRICS_ANIMS`), told apart by more than a few pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Anim {
    #[default]
    None,
    /// A hop with two smaller ones after it.
    Bounce,
    /// Up as it is reached, there while it is sung, and back down.
    Float,
    /// The letters lift one after another, a wave running through the word.
    Wave,
    /// The word swells for a moment.
    Pop,
    /// The word leans forward, the way it reads, and settles back.
    Slide,
}

/// How far a letter is from its place: along the way it reads and up, in em, and how much larger.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Place {
    pub along: f32,
    pub up: f32,
    pub grow: f32,
}

impl Anim {
    pub const ALL: [Anim; 6] =
        [Anim::None, Anim::Bounce, Anim::Float, Anim::Wave, Anim::Pop, Anim::Slide];

    /// Its name in the settings, the Tauri app's own.
    pub fn key(self) -> &'static str {
        match self {
            Anim::None => "none",
            Anim::Bounce => "bounce",
            Anim::Float => "float",
            Anim::Wave => "wave",
            Anim::Pop => "pop",
            Anim::Slide => "slide",
        }
    }

    pub fn of(key: &str) -> Option<Self> {
        Anim::ALL.into_iter().find(|a| a.key() == key)
    }

    pub fn label(self) -> &'static str {
        match self {
            Anim::None => "settings.themes.lyrics_anim_none",
            Anim::Bounce => "settings.themes.lyrics_anim_bounce",
            Anim::Float => "settings.themes.lyrics_anim_float",
            Anim::Wave => "settings.themes.lyrics_anim_wave",
            Anim::Pop => "settings.themes.lyrics_anim_pop",
            Anim::Slide => "settings.themes.lyrics_anim_slide",
        }
    }

    /// How long a word sung for `sung` ms moves, from when it is reached.
    pub fn lasts(self, sung: f64) -> f64 {
        match self {
            Anim::None => 0.,
            Anim::Bounce => 560.,
            Anim::Float => sung.max(RISE_MS) + SETTLE_MS,
            Anim::Wave => run_through(sung) + RIPPLE_MS,
            Anim::Pop => 340.,
            Anim::Slide => 380.,
        }
    }

    /// Where a letter is `e` ms after its word was reached. `at`: how far into the word it reads,
    /// 0 to 1, which only the wave asks.
    pub fn place(self, e: f64, sung: f64, at: f32) -> Place {
        if !(0. ..self.lasts(sung)).contains(&e) {
            return Place::default();
        }
        // How far through a stretch of the move.
        let t = |from: f64, to: f64| ((e - from) / (to - from)) as f32;
        // Out quickly, back slowly: 0 at both ends, 1 at `peak`.
        let swell = |peak: f64, end: f64| match e < peak {
            true => (t(0., peak) * PI / 2.).sin(),
            false => 0.5 + 0.5 * (t(peak, end) * PI).cos(),
        };
        let up = |up: f32| Place { up, ..Default::default() };
        match self {
            Anim::None => Place::default(),
            Anim::Bounce => up(match e {
                e if e < 140. => 0.24 * (t(0., 140.) * PI / 2.).sin(),
                e if e < 280. => 0.24 * (1. - t(140., 280.).powi(2)),
                e if e < 430. => 0.10 * (t(280., 430.) * PI).sin(),
                _ => 0.035 * (t(430., 560.) * PI).sin(),
            }),
            Anim::Float => {
                let down = sung.max(RISE_MS);
                up(0.15
                    * match e {
                        e if e < RISE_MS => (t(0., RISE_MS) * PI / 2.).sin(),
                        e if e < down => 1.,
                        _ => 0.5 + 0.5 * (t(down, down + SETTLE_MS) * PI).cos(),
                    })
            }
            Anim::Wave => {
                let from = at as f64 * run_through(sung);
                let k = (t(from, from + RIPPLE_MS).clamp(0., 1.) * PI).sin();
                up(0.2 * k * k)
            }
            Anim::Pop => {
                let k = swell(120., 340.);
                Place { grow: 0.14 * k, up: 0.03 * k, along: 0. }
            }
            Anim::Slide => {
                let k = swell(110., 380.);
                Place { along: 0.13 * k, up: 0.05 * k, grow: 0. }
            }
        }
    }
}

/// How long the wave takes from a word's first letter to its last.
fn run_through(sung: f64) -> f64 {
    (sung * 0.7).clamp(140., 600.)
}

/// When a run of words has to be drawn: every frame while one of them changes, and nothing between
/// two of them or once the last has settled. The position ticks draw nothing by themselves (D95),
/// so it wakes its view itself.
#[derive(Default)]
pub struct Clock {
    /// When each word starts to change and when it stands still again, in song ms.
    spans: Vec<(f64, f64)>,
    /// The song ms last drawn, and what was next from there.
    drawn: f64,
    next: Option<f64>,
    wake: Option<Task<()>>,
}

impl Clock {
    /// `words` were drawn at `ms`: ask for the next frame, or sleep until there is something new to
    /// draw. `speed` is None while the song is paused. `lasts`: how long a word changes for.
    pub fn follow<'a, V: 'static>(
        &mut self,
        words: impl IntoIterator<Item = &'a LyricWord>,
        lasts: impl Fn(&LyricWord) -> f64,
        ms: f64,
        speed: Option<f64>,
        window: &mut Window,
        cx: &mut Context<V>,
    ) {
        self.spans.clear();
        self.spans.extend(words.into_iter().map(|w| {
            let from = w.start_ms as f64;
            (from - 50., from + lasts(w))
        }));
        self.drawn = ms;
        self.next = next_in(&self.spans, ms);
        self.wake = None;
        let (Some(next), Some(speed)) = (self.next, speed) else { return };
        if next <= ms {
            window.request_animation_frame();
            return;
        }
        let wait = Duration::from_secs_f64(((next - ms) / speed.max(0.01) + 1.) / 1000.);
        self.wake = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let _ = this.update(cx, |_, cx| cx.notify());
        }));
    }

    /// The words drawn are not what they are at `ms`: a seek past a word or back before one, or,
    /// while paused, to another place in it or out of it.
    pub fn stale(&self, ms: f64) -> bool {
        let last = ms.max(self.drawn);
        next_in(&self.spans, ms) != self.next || self.next.is_some_and(|next| next <= last)
    }
}

/// When the first word not done by `ms` starts to change: now, if that is past.
fn next_in(spans: &[(f64, f64)], ms: f64) -> Option<f64> {
    spans.iter().filter(|(_, to)| ms <= *to).map(|(from, _)| *from).reduce(f64::min)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every animation starts and ends at rest and never jumps: a word is part of the text before
    /// and after, so a step there would show.
    #[test]
    fn a_word_leaves_its_place_and_comes_back_to_it() {
        for anim in Anim::ALL {
            for sung in [60., 400., 2500.] {
                for at in [0., 0.5, 1.] {
                    let end = anim.lasts(sung);
                    assert_eq!(anim.place(-1., sung, at), Place::default());
                    assert_eq!(anim.place(end + 1., sung, at), Place::default());
                    let mut was = Place::default();
                    for e in 0..=(end as usize + 1) {
                        let p = anim.place(e as f64, sung, at);
                        let step = (p.up - was.up).abs().max((p.along - was.along).abs());
                        assert!(step.max((p.grow - was.grow).abs()) < 0.02, "{anim:?} {sung} {e}");
                        was = p;
                    }
                }
            }
            assert_eq!(Anim::of(anim.key()), Some(anim));
        }
        let wave = |at| Anim::Wave.place(150., 500., at).up;
        assert!(wave(0.) > 0.19 && wave(1.) == 0., "the last letter waits for the wave");
    }

    #[test]
    fn a_run_sleeps_between_its_words() {
        let spans = [(950., 1450.), (1950., 2450.)];
        assert_eq!(next_in(&spans, 0.), Some(950.), "wakes for the first word");
        assert_eq!(next_in(&spans, 1200.), Some(950.), "due already: draw every frame");
        assert_eq!(next_in(&spans, 1500.), Some(1950.), "nothing to draw until the second");
        assert_eq!(next_in(&spans, 2500.), None, "all done");
        let at = |drawn, next| Clock { spans: spans.to_vec(), drawn, next: Some(next), wake: None };
        let clock = at(1500., 1950.);
        assert!(!clock.stale(1700.) && clock.stale(1200.) && clock.stale(2500.));
        assert!(clock.stale(2000.), "inside a word, where a paused seek still moves the sweep");
        assert!(at(1200., 950.).stale(900.), "a paused seek back out of the word drawn half sung");
        assert!(!at(900., 950.).stale(920.), "at rest before it");
    }
}
