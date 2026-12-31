//! The lyrics (`LyricsView.svelte`) and the line under the now-playing cover (`CoverLyric.svelte`).
//!
//! A synced lyric lights the line being sung and sweeps its words as they are sung, from a clock
//! run forward between mpv's position ticks ([`Playback::song_secs`]). Only then does it ask for
//! frames: line-synced lyrics move once a line, and the rest of the time this re-renders on the
//! ticks that change the line.

mod footer;
mod look;
mod moves;
mod sweep;
mod timing;
mod voices;

use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    div, point, prelude::*, px, relative, AnyElement, AnyView, App, Context, ElementId, Entity,
    ExternalPaths, FontWeight, Global, Hsla, MouseButton, Rgba, ScrollEvent, ScrollHandle, Task,
    Window,
};
use gpui_base::{Easing, Interpolate, Transition};
use gpui_component::button::ButtonVariants as _;
use gpui_component::menu::ContextMenuExt as _;
use gpui_component::ActiveTheme as _;
use limusic_core::lyrics::translate::Error;
use limusic_core::lyrics::{LyricLine, LyricWord, Lyrics};
use limusic_core::state::AppState;

use super::motion::{self, LINE_HOVER};
use super::widgets::{icon, selectable};
use super::{engine, Models, Panels};
use crate::i18n::t;
use crate::model::{NowLyrics, Playback, Translating};
use crate::theme;
pub(super) use look::Look;
pub use moves::Anim;
use moves::Clock;
use sweep::{Ink, Was};
use voices::{guess, guess_line, scroll_ms, sides, sung_at, turns, until, Side};

/// Romanization and translations: one switch each, on across every song until turned off
/// (`prefs` in LyricsView.svelte). Translations start on, the way they always showed.
pub(super) const ROMANIZED_KEY: &str = "native_lyrics_romanized";
pub(super) const TRANSLATED_KEY: &str = "native_lyrics_translated";
const TRANSLATED_WORDS_KEY: &str = "native_lyrics_translation_words";
/// The translation's run of words on its line ([`LyricsView::run`]'s key).
const TRANSLATION: u8 = 3;
/// The text size, one of [`SIZES`].
pub(super) const SIZE_KEY: &str = "native_lyrics_size";
/// The display panel ([`Look`]): how the line being sung lights up ([`Fill`]), its colour
/// ([`Tint`]; the key is from when it was the accent or nothing), whether lyrics timed only by line
/// light word by word at a guessed pace, how words move as they are sung ([`Anim`]) and how far, and
/// how strongly every word glows.
pub(super) const FILL_KEY: &str = "native_lyrics_fill";
pub(super) const TINT_KEY: &str = "native_lyrics_accent";
pub(super) const GUESS_KEY: &str = "native_lyrics_guess";
pub(super) const ANIM_KEY: &str = "native_lyrics_anim";
pub(super) const STRENGTH_KEY: &str = "native_lyrics_anim_strength";
pub(super) const GLOW_KEY: &str = "native_lyrics_glow";
/// What the Tauri app's Enhanced Lyrics comes over as (`carry.rs`).
pub(super) const LOOK_KEYS: [&str; 6] =
    [FILL_KEY, TINT_KEY, GUESS_KEY, ANIM_KEY, STRENGTH_KEY, GLOW_KEY];
/// Settings: the line under the cover reads in its romanization (`appearance.coverLyricRomanized`),
/// apart from the footer's switch, which adds a reading under each line of the lyrics.
pub(super) const COVER_ROMAN_KEY: &str = "native_cover_lyric_romanized";
/// This device's own: another one has other speakers, so a backup leaves it out.
const DELAY_KEY: &str = "native_lyrics_delay";
pub const SIZES: [f32; 5] = [0.85, 1., 1.15, 1.3, 1.5];
/// The two sliders' ends, in percent, as the Tauri app had them.
const STRENGTH: (f32, f32) = (25., 200.);
const GLOW: (f32, f32) = (0., 100.);

/// How the line being sung lights up: the Highlight picker (D115, D151), the Tauri app's highlight
/// styles and its whole-line switch (#825) in one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Fill {
    /// Each word fills in as it is sung, a held note letter by letter, cresting and glowing.
    #[default]
    Sweep,
    /// The sweep with a hard edge, as a karaoke screen draws it.
    Crisp,
    /// Each word lights up whole as it is reached, in a short fade.
    Word,
    /// The whole line lights up at once: nothing sweeps, glows or asks for frames.
    Line,
}

impl Fill {
    pub const ALL: [Fill; 4] = [Fill::Sweep, Fill::Crisp, Fill::Word, Fill::Line];

    fn key(self) -> &'static str {
        match self {
            Fill::Sweep => "sweep",
            Fill::Crisp => "crisp",
            Fill::Word => "word",
            Fill::Line => "line",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Fill::Sweep => "lyrics.highlight_sweep",
            Fill::Crisp => "lyrics.highlight_crisp",
            Fill::Word => "lyrics.highlight_word",
            Fill::Line => "lyrics.highlight_line",
        }
    }

    fn hint(self) -> &'static str {
        match self {
            Fill::Sweep => "lyrics.highlight_sweep_hint",
            Fill::Crisp => "lyrics.highlight_crisp_hint",
            Fill::Word => "lyrics.highlight_word_hint",
            Fill::Line => "lyrics.highlight_line_hint",
        }
    }
}

/// The colour of the line being sung.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tint {
    /// The theme's text.
    #[default]
    Text,
    /// The theme's accent, which follows the cover when the theme does.
    Accent,
    /// `0xrrggbb`, one of the accent swatches.
    Own(u32),
}

impl Tint {
    fn key(self) -> String {
        match self {
            Tint::Text => "0".into(),
            Tint::Accent => "1".into(),
            Tint::Own(rgb) => format!("#{rgb:06x}"),
        }
    }

    fn of(key: &str) -> Self {
        match key {
            "1" => Tint::Accent,
            _ => (key.strip_prefix('#').filter(|h| h.len() == 6))
                .and_then(|h| u32::from_str_radix(h, 16).ok())
                .map_or(Tint::Text, Tint::Own),
        }
    }

    /// What the words are lit with: the colour at the brightness the theme's mode needs, a fifth of
    /// the way to the foreground, so it reads on any theme.
    fn ink(self, cx: &App) -> Hsla {
        let theme = cx.theme();
        let color = match self {
            Tint::Text => return theme.foreground,
            Tint::Accent => theme.primary,
            Tint::Own(rgb) => {
                let c = gpui::rgb(rgb);
                let [r, g, b] = theme::to_accent([c.r, c.g, c.b], theme.is_dark());
                Rgba { r, g, b, a: 1. }.into()
            }
        };
        sweep::oklab_mix(color, theme.foreground, 0.2)
    }
}

/// How every lyrics view draws, as the footer's switches and Settings left it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Prefs {
    pub romanized: bool,
    pub translated: bool,
    /// The translation lights up along with the words being sung.
    pub translated_words: bool,
    pub size: f32,
    pub fill: Fill,
    pub tint: Tint,
    pub guess: bool,
    pub anim: Anim,
    /// How far words move, in percent.
    pub strength: f32,
    /// How strongly every word glows, in percent. At 0 only held notes do, on dark themes.
    pub glow: f32,
    pub cover_romanized: bool,
    /// How much later every song's lyrics show, in ms: for speakers that lag behind (#974).
    pub delay: i64,
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs {
            romanized: false,
            translated: true,
            translated_words: true,
            size: 1.,
            fill: Fill::Sweep,
            tint: Tint::Text,
            guess: false,
            anim: Anim::None,
            strength: 100.,
            glow: 0.,
            cover_romanized: false,
            delay: 0,
        }
    }
}

impl Prefs {
    pub(super) fn load(db: &limusic_core::db::Db) -> Self {
        let num = |k: &str| db.get_setting(k).and_then(|v| v.parse::<f32>().ok());
        // A NaN fails both comparisons, so it is out of range too.
        let within = |k: &str, (lo, hi): (f32, f32)| num(k).filter(|v| *v >= lo && *v <= hi);
        let rest = Prefs::default();
        Prefs {
            romanized: db.get_setting(ROMANIZED_KEY).as_deref() == Some("1"),
            translated: db.get_setting(TRANSLATED_KEY).as_deref() != Some("0"),
            translated_words: db.get_setting(TRANSLATED_WORDS_KEY).as_deref() != Some("0"),
            size: num(SIZE_KEY).filter(|s| SIZES.contains(s)).unwrap_or(rest.size),
            fill: db
                .get_setting(FILL_KEY)
                .and_then(|v| Fill::ALL.into_iter().find(|f| f.key() == v))
                .unwrap_or_default(),
            tint: db.get_setting(TINT_KEY).map(|v| Tint::of(&v)).unwrap_or_default(),
            guess: db.get_setting(GUESS_KEY).as_deref() == Some("1"),
            anim: db.get_setting(ANIM_KEY).and_then(|v| Anim::of(&v)).unwrap_or_default(),
            strength: within(STRENGTH_KEY, STRENGTH).unwrap_or(rest.strength),
            glow: within(GLOW_KEY, GLOW).unwrap_or(rest.glow),
            cover_romanized: db.get_setting(COVER_ROMAN_KEY).as_deref() == Some("1"),
            delay: num(DELAY_KEY).map_or(0, |v| timing::clamp(v as i64)),
        }
    }

    /// The set the app draws with, read from the settings when no lyrics view has loaded it yet.
    pub(super) fn current(db: &limusic_core::db::Db, cx: &App) -> Self {
        cx.try_global::<Prefs>().copied().unwrap_or_else(|| Prefs::load(db))
    }

    pub(super) fn save(self, db: &limusic_core::db::Db) {
        let flag = |on: bool| if on { "1" } else { "0" };
        db.set_setting(ROMANIZED_KEY, flag(self.romanized));
        db.set_setting(TRANSLATED_KEY, flag(self.translated));
        db.set_setting(TRANSLATED_WORDS_KEY, flag(self.translated_words));
        db.set_setting(SIZE_KEY, &self.size.to_string());
        db.set_setting(FILL_KEY, self.fill.key());
        db.set_setting(TINT_KEY, &self.tint.key());
        db.set_setting(GUESS_KEY, flag(self.guess));
        db.set_setting(ANIM_KEY, self.anim.key());
        db.set_setting(STRENGTH_KEY, &self.strength.to_string());
        db.set_setting(GLOW_KEY, &self.glow.to_string());
        db.set_setting(COVER_ROMAN_KEY, flag(self.cover_romanized));
        db.set_setting(DELAY_KEY, &self.delay.to_string());
    }

    /// These with the display panel's settings back at their defaults.
    fn plain(self) -> Self {
        Prefs {
            romanized: self.romanized,
            translated: self.translated,
            translated_words: self.translated_words,
            cover_romanized: self.cover_romanized,
            delay: self.delay,
            ..Prefs::default()
        }
    }
}

/// One set for the app: every lyrics view follows the footer's switches.
impl Global for Prefs {}

/// How much later than their own times lyrics show, in ms of the song: the nudge saved with them,
/// and the one for every song, which is about the speakers and so lasts longer in a faster song.
fn late(ly: &Lyrics, pb: &Playback, cx: &App) -> i64 {
    let every = cx.try_global::<Prefs>().map_or(0, |p| p.delay);
    ly.offset_ms + (every as f64 * pb.speed) as i64
}

/// The lyrics on screen are the playing song's and synced, with something to show.
pub(super) fn synced<'a>(l: &'a NowLyrics, pb: &Playback) -> Option<&'a Lyrics> {
    let now = pb.now.as_ref()?;
    l.lyrics.as_deref().filter(|ly| l.id == now.video_id && ly.synced && !ly.instrumental)
}

/// The last line whose cue has passed by `ms`, or -1 (lines arrive sorted by time).
fn line_at(lines: &[LyricLine], ms: f64) -> isize {
    let mut at = -1;
    for (i, l) in lines.iter().enumerate() {
        let Some(t) = l.time_ms else { continue };
        if t as f64 > ms {
            break;
        }
        at = i as isize;
    }
    at
}

/// How far down a view `view_h` tall the line about to be sung comes to rest, its top `over` below
/// that of the first line still sung over it. A bit above the middle, where more of what is coming
/// shows than of what has gone; lower, past the middle at most, when the other singer's line would
/// leave a small view (the mini player's). A line too tall for that (large text with a reading and
/// a translation, there too) shows from its top: what is sung is there.
fn rest_at(view_h: f32, h: f32, over: f32) -> f32 {
    let edge = 0.15 * view_h;
    (0.37 * view_h - h / 2.).max(edge).max((edge + over).min(0.6 * view_h - h / 2.))
}

/// A colour that turns into another in Oklab: hue by hue, a blue one would pass through magenta.
#[derive(Clone, PartialEq)]
struct Lit(Hsla);

impl Interpolate for Lit {
    fn interpolate(&self, to: &Self, t: f32) -> Self {
        Lit(sweep::oklab_mix(self.0, to.0, t))
    }
}

/// How the words are drawn: lit in the listener's colour ([`Tint`]), unsung in the foreground 55% of
/// the way to the background, mixed in Oklab (`DIM` in lyricmotion.ts), both opaque; and how they
/// move and glow. Another colour fades in over `normal` in every view.
fn ink(prefs: &Prefs, window: &mut Window, cx: &mut App) -> Ink {
    let color = prefs.tint.ink(cx);
    let fade = Transition::new(motion::normal(cx)).easing(motion::enter(cx));
    let lit = gpui_base::transition("lyrics-lit", Lit(color), fade, window, cx).0;
    let theme = cx.theme();
    let dark = theme.is_dark();
    let dim = sweep::oklab_mix(theme.foreground, theme.background, 0.45);
    Ink {
        feather: feather(prefs.fill),
        anim: prefs.anim,
        strength: prefs.strength / 100.,
        glow: prefs.glow / 100.,
        // A light theme's text is dark, and a dark glow is a smudge: the accent glows there. Never
        // the fading colour, which would make a set of pictures for each step of the fade.
        halo: if dark || prefs.tint != Tint::Text { color } else { theme.primary },
        ..Ink::new(dim, lit, dark, motion::still(cx))
    }
}

/// A guess only matters where words light one by one.
fn guesses(p: &Prefs) -> bool {
    p.guess && p.fill != Fill::Line
}

/// The sweep's soft edge.
fn feather(fill: Fill) -> f32 {
    match fill {
        Fill::Crisp => 0.,
        _ => sweep::FEATHER,
    }
}

/// How long a whole word takes to light: a real word quickly, so fast lines stay word by word; a
/// guessed one slowly, so a guess a little off the singer reads as soft, not wrong.
fn fade_for(fill: Fill, guessed: bool, cx: &App) -> Option<f64> {
    let ms = |d: Duration| d.as_secs_f64() * 1000.;
    match (fill, guessed) {
        (Fill::Line, _) => None,
        (_, true) => Some(ms(motion::slow(cx))),
        (Fill::Word, false) => Some(ms(motion::fast(cx))),
        (Fill::Sweep | Fill::Crisp, false) => None,
    }
}

/// Every line easing from where it was to where the scroll put it, each on its own time
/// ([`scroll_ms`]), Better Lyrics' scroll (`glide` in LyricsView.svelte). Glides that overlap add
/// up, so lines that come fast keep moving instead of restarting from rest. Every line takes part,
/// not only the ones on screen: each glide moves the lines in order (the ones ahead of the motion
/// arrive first), so a sum of them never draws one line over another, where a line left out
/// would jump by the whole scroll while its neighbour glides past it.
struct Glide {
    /// How far the lines start from their place (the scroll's move, a viewport at most).
    shift: f32,
    at: Instant,
    /// The line scrolled to, and whether the view moved down the lyric (lines above it lead).
    target: usize,
    down: bool,
    /// 0 to 1: how much the lines' times spread. A jump of several lines tightens it.
    stagger: f32,
}

impl Glide {
    fn dur(&self, j: usize) -> f32 {
        let rel = j as isize - self.target as isize;
        let ahead = if self.down { rel < 0 } else { rel > 0 };
        let base = scroll_ms(0, false);
        base + (scroll_ms(rel, ahead) - base) * self.stagger
    }

    /// How far line `j` is still drawn from its place at `now`.
    fn left(&self, j: usize, now: Instant, ease: &Easing) -> f32 {
        let t = now.saturating_duration_since(self.at).as_secs_f32() * 1000. / self.dur(j);
        if t >= 1. {
            0.
        } else {
            self.shift * (1. - ease.sample(t))
        }
    }
}

/// What the lines were laid out for: song, enlarged, theater, romanized, translated, guessed words,
/// size, width, height.
/// Another layout places the line again with a jump.
type Placed = (String, bool, bool, bool, bool, bool, u32, u32, u32);

/// Which lyrics view this is, and what comes with it.
enum Place {
    /// The player's: the tab, the side panel, theater.
    Player(Entity<Panels>, Entity<footer::Footer>),
    /// The lyric editor's and the review page's: no footer, whose source picker would act on the
    /// song's own lyrics, and the enlarged size, as the page it fills is wide.
    Preview,
    /// The mini player's column, 240 px wide in a window with no kit root: no footer and no menu.
    Mini,
}

/// What a view last drew with, and what it drew with before the display panel changed how the line
/// being sung lights up: for a moment one turns into the other.
struct Looks {
    now: Prefs,
    was: Option<(Prefs, Instant)>,
}

impl Looks {
    fn new(now: Prefs) -> Self {
        Looks { now, was: None }
    }

    /// Takes this draw's `prefs`. The look they replaced and how much of it still shows, asking for
    /// frames meanwhile.
    fn turn(&mut self, prefs: Prefs, window: &mut Window, cx: &App) -> Option<(Prefs, f32)> {
        let lights = |p: &Prefs| (p.fill, guesses(p));
        if lights(&self.now) != lights(&prefs) {
            self.was = Some((self.now, Instant::now()));
        }
        self.now = prefs;
        let (was, at) = self.was?;
        let t = at.elapsed().as_secs_f32() / motion::normal(cx).as_secs_f32().max(1e-3);
        if t >= 1. {
            self.was = None;
            return None;
        }
        window.request_animation_frame();
        Some((was, 1. - motion::enter(cx).sample(t)))
    }
}

/// The moment a line's words are drawn at, for [`LyricsView::words`].
struct Moment<'a> {
    ms: f64,
    offset_ms: i64,
    /// Its line is being sung, or lets go of a glow.
    active: bool,
    glow: bool,
    /// The words' times are a guess.
    guessed: bool,
    prefs: Prefs,
    /// How it lit before and how much of that still shows ([`Looks`]).
    was: Option<(Prefs, f32)>,
    ink: &'a Ink,
}

pub struct LyricsView {
    state: Arc<AppState>,
    playback: Entity<Playback>,
    lyrics: Entity<NowLyrics>,
    place: Place,
    scroll: ScrollHandle,
    /// The line the view was last moved to, and what it was placed for.
    scrolled: Option<isize>,
    placed_for: Option<Placed>,
    /// What the last frame laid out: until it is these lyrics, a line's bounds are another
    /// layout's (the loading skeleton's), and aiming at them would miss.
    laid_out: Option<Placed>,
    glides: Vec<Glide>,
    scroll_ease: Easing,
    /// The user scrolled: the view stays where they put it until then.
    hands_off_until: Instant,
    /// What was last drawn (the lines being sung first), so a position tick that moves nothing
    /// re-renders nothing.
    drawn: (Vec<usize>, isize, bool, i64),
    looks: Looks,
    /// The runs of words that can sweep or glow now (the lines sung and just sung), by line and
    /// part: views of their own, so a sweep's frame redraws them alone, not every line.
    runs: HashMap<(usize, u8), Entity<Run>>,
    /// Wakes this view when the next line starts (or one sung over it ends): between those the
    /// runs animate themselves, and the ticks come only four times a second.
    wake: Option<Task<()>>,
    /// Guessed word timings for the lyric on screen, worked out once per lyric: the view draws
    /// every frame of a glide.
    guessed: Option<(Arc<Lyrics>, Rc<Vec<Vec<LyricWord>>>)>,
    /// The line last right-clicked, for the menu's Copy line.
    menu_line: Rc<Cell<Option<usize>>>,
}

/// A run of words on a line being sung or just sung, drawn by [`sweep::run`] at the song's clock.
/// Its own view: while a word sweeps, moves or glows it asks for frames for itself ([`Clock`]), and
/// gpui-fast splices it into the lyrics' last frame instead of building every line again.
pub(super) struct Run {
    playback: Entity<Playback>,
    words: Vec<LyricWord>,
    offset_ms: i64,
    sung: bool,
    glow: bool,
    weight: FontWeight,
    /// Whole words, lighting over this many ms ([`Ink::fade`]).
    fade: Option<f64>,
    /// A translation: the light runs through it, and nothing in it moves or glows.
    calm: bool,
    /// What the display panel asks for, so a pick while paused still redraws the run.
    prefs: Prefs,
    /// How it lit before the last pick there, while that is still turning into this ([`Looks`]).
    was: Option<Was>,
    clock: Clock,
}

impl Run {
    fn ms(&self, cx: &App) -> f64 {
        self.playback.read(cx).song_secs() * 1000. - self.offset_ms as f64
    }
}

impl Render for Run {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut ink = Ink { fade: self.fade, ..ink(&self.prefs, window, cx) };
        if self.calm {
            (ink.held, ink.anim, ink.glow) = (false, Anim::None, 0.);
        }
        let ms = self.ms(cx);
        let pb = self.playback.read(cx);
        let speed = pb.playing.then_some(pb.speed);
        self.clock.follow(&self.words, |w| ink.lasts(w), ms, speed, window, cx);
        let words: Vec<&LyricWord> = self.words.iter().collect();
        sweep::run(&words, ms, self.sung, self.glow, self.weight, &ink, self.was)
    }
}

impl LyricsView {
    pub(super) fn new(
        state: Arc<AppState>,
        models: &Models,
        panels: Entity<Panels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // Kept when the views are made again for a new language.
        if !cx.has_global::<Prefs>() {
            cx.set_global(Prefs::load(&state.db));
        }
        let footer = cx.new(|cx| {
            footer::Footer::new(
                state.clone(),
                models.playback.clone(),
                models.lyrics.clone(),
                models.queue.clone(),
                window,
                cx,
            )
        });
        cx.observe(&panels, |_, _, cx| cx.notify()).detach();
        Self::at(Place::Player(panels, footer), state, models, cx)
    }

    /// Nothing but the lyrics, enlarged: the lyric editor's preview, the review page's.
    pub(super) fn preview(state: Arc<AppState>, models: &Models, cx: &mut Context<Self>) -> Self {
        Self::at(Place::Preview, state, models, cx)
    }

    /// The mini player's column.
    pub(super) fn mini(state: Arc<AppState>, models: &Models, cx: &mut Context<Self>) -> Self {
        Self::at(Place::Mini, state, models, cx)
    }

    fn at(place: Place, state: Arc<AppState>, models: &Models, cx: &mut Context<Self>) -> Self {
        let prefs = Prefs::current(&state.db, cx);
        if !cx.has_global::<Prefs>() {
            cx.set_global(prefs);
        }
        cx.observe_global::<Prefs>(|_, cx| cx.notify()).detach();
        let follow = |this: &mut Self, cx: &mut Context<Self>| {
            if this.moved(cx) {
                cx.notify();
            }
        };
        cx.observe(&models.playback, move |this, _, cx| follow(this, cx)).detach();
        crate::model::on_tick(&models.playback, cx, follow).detach();
        cx.observe(&models.lyrics, |_, _, cx| cx.notify()).detach();
        LyricsView {
            place,
            state,
            playback: models.playback.clone(),
            lyrics: models.lyrics.clone(),
            scroll: ScrollHandle::new(),
            scrolled: None,
            placed_for: None,
            laid_out: None,
            glides: Vec::new(),
            // `SCROLL_EASE`: a slow start, a quick middle, a long settle.
            scroll_ease: Easing::cubic_bezier(0.86, 0., 0.2, 1.).expect("a valid curve"),
            hands_off_until: Instant::now(),
            drawn: (Vec::new(), -2, false, 0),
            looks: Looks::new(prefs),
            runs: HashMap::new(),
            wake: None,
            guessed: None,
            menu_line: Rc::default(),
        }
    }

    /// One part of a line, drawn by [`sweep::run`]: `words` lit as the display panel has it, or
    /// `plain` in the line's colour when nothing in it is timed. `was` are the words it had before a
    /// change there, still turning into this. A [`Run`] view of their own on a line that sweeps or
    /// glows, inline on any other, which the clock does not move.
    #[allow(clippy::too_many_arguments)]
    fn words(
        &mut self,
        key: (usize, u8),
        words: &[&LyricWord],
        was: &[&LyricWord],
        plain: &str,
        weight: FontWeight,
        at: &Moment,
        used: &mut Vec<(usize, u8)>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // Whole lines (#825): the words keep their markup but take the line's colour, nothing sweeps
        // or glows, and no line asks for frames of its own. So does a guess that was switched off.
        let lights = |p: &Prefs, words: &[&LyricWord]| p.fill != Fill::Line && !words.is_empty();
        let on = lights(&at.prefs, words);
        let (sung, glow) = (at.active && on, at.glow && on);
        // A line neither sung nor just sung looks the same whatever the pick.
        let before = at.was.filter(|_| at.glow).map(|(p, left)| {
            let on = lights(&p, was);
            let fade = fade_for(p.fill, at.guessed, cx);
            Was { sung: at.active && on, glow: on, fade, feather: feather(p.fill), left }
        });
        let words = if words.is_empty() && before.is_some() { was } else { words };
        if words.is_empty() {
            return plain.to_owned().into_any_element();
        }
        if !glow && !before.is_some_and(|w| w.glow) {
            return sweep::run(words, at.ms, false, false, weight, at.ink, None).into_any_element();
        }
        used.push(key);
        let (fade, prefs, offset_ms) =
            (fade_for(at.prefs.fill, at.guessed, cx), at.prefs, at.offset_ms);
        let playback = self.playback.clone();
        let words: Vec<LyricWord> = words.iter().map(|w| (*w).clone()).collect();
        let run = self.runs.entry(key).or_insert_with(|| {
            cx.new(|cx| {
                // A seek inside the line, while the run sleeps between two words.
                crate::model::on_tick(&playback, cx, |this: &mut Run, cx| {
                    if this.clock.stale(this.ms(cx)) {
                        cx.notify();
                    }
                })
                .detach();
                Run {
                    playback,
                    words: Vec::new(),
                    offset_ms,
                    sung,
                    glow,
                    weight,
                    fade,
                    calm: key.1 == TRANSLATION,
                    prefs,
                    was: None,
                    clock: Clock::default(),
                }
            })
        });
        run.update(cx, |r, cx| {
            if (&r.words, r.offset_ms, r.sung, r.glow, r.weight, r.fade, r.prefs, r.was)
                != (&words, offset_ms, sung, glow, weight, fade, prefs, before)
            {
                (r.words, r.offset_ms, r.sung, r.glow, r.weight, r.fade, r.prefs, r.was) =
                    (words, offset_ms, sung, glow, weight, fade, prefs, before);
                cx.notify();
            }
        });
        AnyView::from(run.clone()).into_any_element()
    }

    /// Renders this view again when the next line starts or comes up to be scrolled to, or a line
    /// sung over the last one ends: the moments the lines' state changes between ticks.
    fn wake_at_next(&mut self, ly: &Lyrics, ms: f64, speed: f64, cx: &mut Context<Self>) {
        let ahead = |t: f64| (t > ms).then_some(t - ms);
        let next = ly
            .lines
            .iter()
            .filter_map(|l| l.time_ms)
            .flat_map(|t| [ahead(t as f64), ahead(t as f64 - 500.)])
            // The last to start stays lit until the next one does.
            .chain(self.drawn.0.iter().rev().skip(1).map(|&i| ahead(until(&ly.lines[i]) as f64)))
            .flatten()
            .fold(f64::INFINITY, f64::min);
        self.wake = next.is_finite().then(|| {
            let wait = Duration::from_secs_f64((next / speed.max(0.01) + 1.) / 1000.);
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(wait).await;
                let _ = this.update(cx, |_, cx| cx.notify());
            })
        });
    }

    /// Why the song has no translation, over the foot of the lyrics: it moves no line.
    fn translation_failed(
        &self,
        e: Error,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let why = super::settings::translate::why(e);
        // Asking again changes nothing before the key or the model does.
        let settings = matches!(e, Error::Key | Error::Setup);
        let ease = motion::enter(cx);
        let shown =
            motion::arrive("lyrics-translate-failed", true, motion::normal(cx), &ease, window, cx);
        let theme = cx.theme();
        let act = super::widgets::button("lyrics-translate-again")
            .ghost()
            .h(px(24.))
            .px_2()
            .flex_none()
            // A label takes the button's own size, over the line beside it.
            .child(div().text_xs().child(t(if settings {
                "lyrics.translate_settings"
            } else {
                "common.retry"
            })))
            .on_click(cx.listener(move |this, _, window, cx| {
                if settings {
                    footer::open_translation_settings(window, cx);
                } else {
                    let state = this.state.clone();
                    this.lyrics.update(cx, |l, cx| l.translate(&state, true, true, cx));
                }
            }));
        div()
            .absolute()
            .left_0()
            .right_0()
            .bottom(px(43.))
            .px_4()
            .flex()
            .justify_center()
            .opacity(shown)
            .child(
                div()
                    .id("lyrics-translate-failed")
                    .occlude()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap_2()
                    .pl_3()
                    .pr_1()
                    .py_1()
                    .rounded(theme::radius_xl())
                    .border_1()
                    .border_color(theme.border)
                    .bg(Hsla { a: 1., ..theme.popover })
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(div().min_w_0().child(t(why)))
                    .child(act),
            )
    }

    /// The lines sung, the line to scroll to, playing, or how late the lyrics show (it grows with the
    /// speed) changed since the last render.
    fn moved(&self, cx: &App) -> bool {
        let pb = self.playback.read(cx);
        let l = self.lyrics.read(cx);
        // Nothing timed on screen: the lyrics' own changes re-render it.
        let Some(ly) = synced(l, pb) else { return false };
        let late = late(ly, pb, cx);
        let ms = pb.song_secs() * 1000. - late as f64;
        let sung = sung_at(&ly.lines, line_at(&ly.lines, ms), ms);
        (sung, line_at(&ly.lines, ms + 500.), pb.playing, late) != self.drawn
    }

    /// Each line's top in the view at scroll offset 0 and its height, from the last layout. The
    /// lines are the scroller's children and never move in its layout: a glide moves what is
    /// inside them, so these are always where the lines rest.
    fn geometry(&self, lines: usize) -> Option<Vec<(f32, f32)>> {
        let view = self.scroll.bounds();
        (0..lines)
            .map(|j| {
                let b = self.scroll.bounds_for_item(j)?;
                Some((f32::from(b.top() - view.top()), f32::from(b.size.height)))
            })
            .collect()
    }

    /// Move the view to the line about to be sung: a jump the first time on a layout, a glide
    /// after that. `first` is the first line still sung over it. `geom` is None until the lines
    /// have been laid out for `key`.
    fn follow(
        &mut self,
        key: Placed,
        to: isize,
        first: usize,
        geom: Option<&[(f32, f32)]>,
        window: &mut Window,
        cx: &App,
    ) {
        if self.placed_for.as_ref() != Some(&key) {
            // A new song starts at the top; a new size or width keeps the view where it was
            // until the line is found in the new layout, so a resize never flashes the top.
            if self.placed_for.as_ref().map(|k| &k.0) != Some(&key.0) {
                self.scroll.set_offset(point(px(0.), px(0.)));
            }
            self.placed_for = Some(key);
            self.scrolled = None;
            self.glides.clear();
        }
        if to < 0 || self.scrolled == Some(to) || Instant::now() < self.hands_off_until {
            return;
        }
        let view_h = f32::from(self.scroll.bounds().size.height);
        let Some(geom) = geom.filter(|_| view_h > 0.) else {
            // Not laid out yet: place it next frame.
            window.request_animation_frame();
            return;
        };
        let i = to as usize;
        let Some(&(top, h)) = geom.get(i) else { return };
        let over = geom.get(first).map_or(0., |&(t, _)| top - t);
        let max = f32::from(self.scroll.max_offset().y);
        let target = (rest_at(view_h, h, over) - top).clamp(-max, 0.);
        let from = f32::from(self.scroll.offset().y);
        self.scroll.set_offset(point(px(0.), px(target)));
        let smooth = self.scrolled.is_some();
        self.scrolled = Some(to);
        // How far the lyric moved up the view: every line starts that far below its place.
        let delta = from - target;
        if !smooth {
            self.glides.clear();
            return;
        }
        if delta.abs() < 1. {
            return;
        }
        // From a viewport away at most, so a long way back after a seek or a manual scroll moves
        // what will be on screen, not every line in between.
        let shift = delta.clamp(-view_h, view_h);
        // A jump of several lines tightens the stagger, so the lines don't run into each other.
        let step = [i.checked_sub(1), Some(i + 1)]
            .into_iter()
            .flatten()
            .filter_map(|j| geom.get(j))
            .map(|&(t, _)| (t - top).abs())
            .fold(f32::INFINITY, f32::min);
        let step = if step.is_finite() { step } else { h };
        let stagger = if motion::still(cx) { 0. } else { (step / delta.abs()).min(1.) };
        self.glides.push(Glide { shift, at: Instant::now(), target: i, down: delta > 0., stagger });
    }

    /// How far each line is drawn from its place this frame. A glide ends once no line that is
    /// on screen, or would land on it, is still moving by it: the lines it drops then are off
    /// screen, where their snap is never seen.
    fn offsets(&mut self, geom: Option<&[(f32, f32)]>, lines: usize) -> Vec<f32> {
        let now = Instant::now();
        let ease = &self.scroll_ease;
        let sum = |glides: &[Glide]| -> Vec<f32> {
            (0..lines).map(|j| glides.iter().map(|g| g.left(j, now, ease)).sum()).collect()
        };
        let dy = sum(&self.glides);
        let off = f32::from(self.scroll.offset().y);
        let view_h = f32::from(self.scroll.bounds().size.height);
        self.glides.retain(|g| {
            (0..lines).any(|j| {
                let r = g.left(j, now, ease);
                match geom.and_then(|geom| geom.get(j)) {
                    _ if r == 0. => false,
                    // Where the line is drawn, and where it is drawn without what is left of g.
                    Some(&(top, h)) => {
                        let v = top + off + dy[j];
                        v.max(v - r) + h > 0. && v.min(v - r) < view_h
                    }
                    None => true,
                }
            })
        });
        sum(&self.glides)
    }

    fn seek(&self, line: &LyricLine, offset_ms: i64) {
        let Some(t) = line.time_ms else { return };
        let secs = ((t as i64 + offset_ms) as f64 / 1000.).max(0.);
        engine(&self.state, move |st| {
            Box::pin(async move {
                let _ = st.user_seek(secs).await;
            })
        });
    }
}

impl Render for LyricsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (fg, muted) = (theme.foreground, theme.muted_foreground);
        let skeleton = theme.muted;
        let dark = theme.is_dark();
        let prefs = *cx.global::<Prefs>();
        let ink = ink(&prefs, window, cx);
        let was = self.looks.turn(prefs, window, cx);
        // Theater shows them at the enlarged size, read from across the room; the editor's
        // preview fills a page, so it does too.
        let (expanded, theater, mini) = match &self.place {
            Place::Player(panels, _) => {
                let p = panels.read(cx);
                (p.big || p.theater, p.theater, false)
            }
            Place::Preview => (true, false, false),
            Place::Mini => (false, false, true),
        };
        let preview = matches!(self.place, Place::Preview);
        let footer = match &self.place {
            Place::Player(_, footer) => Some(footer.clone()),
            _ => None,
        };
        let pb = self.playback.read(cx);
        let playing = pb.playing;
        let speed = pb.speed;
        let song_secs = pb.song_secs();
        let has_song = pb.now.is_some();
        let l = self.lyrics.read(cx);
        let offset_ms = l.lyrics.as_ref().map_or(0, |ly| late(ly, pb, cx));
        let (loading, id) = (l.loading, l.id.clone());
        let lyrics = l.lyrics.clone().filter(|_| pb.now.as_ref().is_some_and(|n| n.video_id == id));
        let show_rom = prefs.romanized
            && lyrics.as_ref().is_some_and(|ly| ly.lines.iter().any(|l| l.romanized.is_some()));
        let (translating, ask) = (l.translating, l.untranslated(prefs.translated));
        if !preview && ask {
            // Only once a view shows them: a song nobody reads along to is never sent.
            let (lyrics, state) = (self.lyrics.clone(), self.state.clone());
            cx.defer(move |cx| {
                lyrics.update(cx, |l, cx| l.translate(&state, prefs.translated, false, cx))
            });
        }
        let failed = match translating {
            // shortcut: the mini player has no room for the reason, the app shows it.
            Translating::Failed(e) if prefs.translated && footer.is_some() => Some(e),
            _ => None,
        };
        let show_tr = prefs.translated
            && lyrics.as_ref().is_some_and(|ly| ly.lines.iter().any(|l| l.translation.is_some()));
        // One that lands while its song is on screen fades in under the lines.
        let tr_in = motion::arrive(
            "lyrics-translation",
            show_tr,
            motion::normal(cx),
            &motion::enter(cx),
            window,
            cx,
        );
        let guessing = guesses(&prefs);
        let guessed_before = was.is_some_and(|(p, _)| guesses(&p));

        let note = |text: String, size: f32| {
            div().py_8().text_center().text_size(px(size)).text_color(muted).child(text)
        };
        let scroller = div()
            .id("lyrics")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            // The theater's column hides every scrollbar in it (`TheaterMode.svelte`): the
            // scroller still takes the wheel, but reserves no bar width, so nothing is drawn
            // beside the lines. The player's own tab keeps its bar.
            .when(theater || mini, |d| d.scrollbar_width(px(0.)))
            .when(expanded, |d| d.px_10())
            .when(!expanded && !mini, |d| d.px_5())
            .when(mini, |d| d.px_2())
            .when(!mini, |d| d.py_6())
            .on_scroll(cx.listener(|this, _: &ScrollEvent, _, _| {
                // Auto-scroll waits three seconds after the user scrolls. Lines still gliding
                // land where they were going.
                this.hands_off_until = Instant::now() + Duration::from_secs(3);
            }));

        // Lyrics with no timing.
        let plain = if expanded {
            20.
        } else if mini {
            12.
        } else {
            15.
        };
        let body = match &lyrics {
            _ if loading => scroller
                .gap_3()
                .flex()
                .flex_col()
                .children((0..8).map(|i| {
                    div()
                        .h_5()
                        .w(relative((55 + (i * 17) % 40) as f32 / 100.))
                        .rounded(theme::radius_md())
                        .bg(skeleton)
                }))
                .into_any_element(),
            None if has_song => scroller
                .child(
                    div()
                        .py_8()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap_1p5()
                        .text_center()
                        .child(div().text_sm().text_color(muted).child(t("lyrics.none_found")))
                        .when_some(footer.clone(), |d, footer| {
                            d.child(
                                div()
                                    .max_w(px(256.))
                                    .text_xs()
                                    .text_color(muted.opacity(0.8))
                                    .child(t("lyrics.none_found_hint")),
                            )
                            .child(find_lyrics(footer))
                        }),
                )
                .into_any_element(),
            None => scroller.into_any_element(),
            Some(ly) if ly.instrumental => scroller
                .child(note(
                    format!("{} ♪", t("lyrics.instrumental")),
                    if mini { 14. } else { 18. },
                ))
                .into_any_element(),
            Some(ly) if ly.synced => {
                let ms = song_secs * 1000. - offset_ms as f64;
                let active = line_at(&ly.lines, ms);
                // The view moves to a line before it is sung, so it lands as the singer reaches it.
                let scroll_to = line_at(&ly.lines, ms + 500.);
                let sung = sung_at(&ly.lines, active, ms);
                self.drawn = (sung.clone(), scroll_to, playing, offset_ms);
                let n = ly.lines.len();
                // Theater moves the view into another column, and the size, the width and the
                // romanized or translated lines move every line: place the line again there.
                let view = self.scroll.bounds().size;
                let width = f32::from(view.width).round() as u32;
                // The height too: the line lands at 37% of it.
                let height = f32::from(view.height).round() as u32;
                let size_key = (prefs.size * 100.).round() as u32;
                // Guessed words lay a wordless line out as a run of words: place it again.
                let key = (
                    id.clone(),
                    expanded,
                    theater,
                    show_rom,
                    show_tr,
                    guessing,
                    size_key,
                    width,
                    height,
                );
                let guessed = match &self.guessed {
                    _ if !guessing && !guessed_before => Rc::default(),
                    Some((of, g)) if Arc::ptr_eq(of, ly) => g.clone(),
                    _ => {
                        let g = Rc::new(guess(&ly.lines));
                        self.guessed = Some((ly.clone(), g.clone()));
                        g
                    }
                };
                let geom = self.geometry(n).filter(|_| self.laid_out.as_ref() == Some(&key));
                // Still sung half a second into that line: less is a last word running over.
                let first = sung_at(&ly.lines, scroll_to, ms + 1000.).first().copied();
                let first = first.unwrap_or_default();
                self.follow(key.clone(), scroll_to, first, geom.as_deref(), window, cx);
                self.laid_out = Some(key);
                let dy = self.offsets(geom.as_deref(), n);
                if !self.glides.is_empty() {
                    window.request_animation_frame();
                }
                // A click plays from where the line is sung, however late the speakers are.
                let own_ms = ly.offset_ms;
                let line_curve = motion::line_curve();
                let sides = sides(&ly.lines);
                let duet = sides.is_some();
                let turn = turns(&ly.lines, &ly.singers);
                // Dark themes dim further: 70% on white is too faint to read.
                let (past_rest, next_rest) = if dark { (0.4, 0.7) } else { (0.55, 0.9) };
                let still = ink.still;
                // The line's own size (`text-[1.25em]`, enlarged `1.875em`, theater on a window
                // 1536px or wider `2.25em`, read from the sofa) and row height (`leading-snug`).
                let sofa = theater && f32::from(super::page_size(window).width) >= 1536.;
                let fs = if sofa {
                    36.
                } else if expanded {
                    30.
                } else if mini {
                    14.
                } else {
                    20.
                } * prefs.size;
                // Singers on different sides need the room to be apart.
                let column = if duet { fs * 40. } else { 768. };
                let mut lines = Vec::with_capacity(n + 1);
                let mut used = Vec::new();
                for (ix, line) in ly.lines.iter().enumerate() {
                    let i = ix as isize;
                    let is_active = sung.contains(&ix);
                    // A held note's halo stays longer than the sweep, so the note a line ends on
                    // lets go of its glow after the next line has started.
                    let glow = is_active
                        || i == active - 1
                        || i < active && ms < until(line) as f64 + sweep::HALO_MS;
                    let side = sides.as_ref().map_or(Side::Near, |s| s[ix]);
                    let text = line.text.trim();
                    let own = line.words.as_deref().filter(|w| !w.is_empty());
                    // A line timed only as a whole lights word by word at a guessed pace, always
                    // whole words: a sweep would claim a timing nobody gave it.
                    let guess = guessed.get(ix).map(Vec::as_slice);
                    let of = |guessing: bool, bg: bool| -> Vec<&LyricWord> {
                        let all = own.or(guess.filter(|_| guessing)).unwrap_or_default();
                        all.iter().filter(|w| w.bg == bg).collect()
                    };
                    let (words, words_was) = (of(guessing, false), of(guessed_before, false));
                    let backing = of(guessing, true);
                    let at = Moment {
                        ms,
                        offset_ms,
                        active: is_active,
                        glow,
                        guessed: false,
                        prefs,
                        was,
                        ink: &ink,
                    };
                    let at_lead = Moment { guessed: own.is_none(), ..at };
                    let rom_all = line.romanized_words.as_deref().unwrap_or_default();
                    let rom_words: Vec<&LyricWord> = rom_all.iter().collect();
                    let id = ElementId::from(("line", ix));
                    // The line being sung grows to full size and takes its colour and opacity,
                    // over 500 ms; lit under the pointer the same way. In place: this view is
                    // small and above the page (D24).
                    let on = motion::follow(
                        ("line-on", ix),
                        is_active,
                        LINE_HOVER,
                        line_curve.clone(),
                        false,
                        window,
                        cx,
                    );
                    let hover = motion::Hover::new(&id, window, cx);
                    let h = hover.follow("lit", LINE_HOVER, line_curve.clone(), false, window, cx);
                    let lit_t = on.max(h);
                    let rest = if i < active { past_rest } else { next_rest };
                    // The rest are a step smaller (`scale-[0.96]`) from the side they read from.
                    // GPUI scales no text, so it is the font size, on rows of the full size's
                    // height, in a box that narrows with it so the words wrap where the full
                    // size's do: growing, a line moves nothing around it.
                    let k = if still { 1. } else { motion::lerp(0.96, 1., on) };
                    let middle = side == Side::Middle;
                    let right = side == Side::Far || !middle && gpui::reads_right_to_left(text);
                    // The line being sung takes the accent; a line lit by the pointer stays plain.
                    let plain = motion::mix(muted, fg, lit_t);
                    let color = if on > 0. && ink.lit != fg {
                        sweep::oklab_mix(plain, ink.lit, on)
                    } else {
                        plain
                    };
                    let block = |full: f32, leading: f32| {
                        let font = sweep::quantize(full * k);
                        div()
                            .w(relative(font / full))
                            .when(right, |d| d.ml_auto().text_right())
                            .when(middle, |d| d.mx_auto().text_center())
                            .text_size(px(font))
                            .line_height(px(full * leading))
                    };
                    let mut col = div().flex().flex_col();
                    if let Some(name) = turn.as_ref().and_then(|t| t.get(ix).cloned().flatten()) {
                        // Whose turn it is, part of the line: on its side, dimmed and scaled with it.
                        let s = (fs * 0.5).max(10.);
                        col = col.child(
                            block(s, 1.375)
                                .mb(px(s * 0.15))
                                .font_weight(FontWeight::SEMIBOLD)
                                .opacity(0.75)
                                .child(name),
                        );
                    }
                    if !words.is_empty() || (!words_was.is_empty() && glow) {
                        let (now, was) = (&words, &words_was);
                        let bold = FontWeight::BOLD;
                        let run =
                            self.words((ix, 0), now, was, text, bold, &at_lead, &mut used, cx);
                        col = col.child(block(fs, 1.375).child(run));
                    } else if backing.is_empty() && (text.is_empty() || text == "♪") {
                        // An instrumental break: a timed line with no words. It pulses while the
                        // break plays.
                        let since = is_active.then(|| ms - line.time_ms.unwrap_or(0) as f64);
                        if since.is_some() && playing && !still {
                            window.request_animation_frame();
                        }
                        col = col.child(
                            div()
                                .h(px(fs * 1.375))
                                .flex()
                                .items_center()
                                .when(right, |d| d.justify_end())
                                .when(middle, |d| d.justify_center())
                                .child(sweep::note(fs * 1.1, color, k, since, &ink)),
                        );
                    } else if backing.is_empty() {
                        col = col.child(block(fs, 1.375).child(text.to_owned()));
                    }
                    if !backing.is_empty() {
                        // Background vocals: a quieter line of their own under the lead they
                        // answer, on their own timings.
                        let s = fs * 0.72;
                        let semi = FontWeight::SEMIBOLD;
                        let run =
                            self.words((ix, 1), &backing, &backing, "", semi, &at, &mut used, cx);
                        col = col.child(
                            block(s, 1.375)
                                .py(px(s * 0.1))
                                .font_weight(FontWeight::SEMIBOLD)
                                .opacity(0.65)
                                .child(run),
                        );
                    }
                    if let Some(r) = line.romanized.as_deref().filter(|_| show_rom) {
                        let s = (fs * 0.62).max(11.);
                        let reading = block(s, 1.375).mt(px(2.)).font_weight(FontWeight::SEMIBOLD);
                        let (rom, semi) = (&rom_words, FontWeight::SEMIBOLD);
                        let run = self.words((ix, 2), rom, rom, r, semi, &at, &mut used, cx);
                        col = col.child(reading.child(run));
                    }
                    if let Some(tr) = line.translation.as_deref().filter(|_| show_tr) {
                        // Off, or a line nobody timed by the word: the line's colour, whole.
                        let lit = |lead: &[&LyricWord]| match prefs.translated_words {
                            true => spread(tr, if lead.is_empty() { &backing } else { lead }),
                            false => Vec::new(),
                        };
                        let (now, before) = (lit(&words), was.map(|_| lit(&words_was)));
                        let now: Vec<&LyricWord> = now.iter().collect();
                        let before: Vec<&LyricWord> = before.iter().flatten().collect();
                        let (key, thin) = ((ix, TRANSLATION), FontWeight::NORMAL);
                        let tr = self.words(key, &now, &before, tr, thin, &at_lead, &mut used, cx);
                        // The size switch's 14 px (`text-sm`), scaled with the line.
                        let s = if mini { 11. } else { 14. };
                        col = col.child(
                            block(s * prefs.size, 20. / 14.)
                                .mt_1()
                                .font_weight(FontWeight::NORMAL)
                                .italic()
                                .opacity(0.8 * tr_in)
                                .child(tr),
                        );
                    }
                    let line_c = line.clone();
                    // What moves: everything inside the row, never the row itself.
                    let moving = div()
                        .id(id)
                        .relative()
                        .top(px(dy[ix]))
                        .w_full()
                        .when(expanded, |d| d.py_3())
                        .when(!expanded && !mini, |d| d.py_2())
                        .when(mini, |d| {
                            // A press on a line is its own: the card behind it moves the window.
                            d.py_1()
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        })
                        // Two singers: each keeps off the other's edge where there is room, in a
                        // box of the line's own that sits left, right or in the middle.
                        .when(duet && expanded, |d| {
                            let d = d.w(relative(0.86)).max_w(px(fs * 28.));
                            match side {
                                Side::Near => d,
                                Side::Far => d.ml_auto(),
                                Side::Middle => d.w_full().mx_auto(),
                            }
                        })
                        .cursor_pointer()
                        .font_family(theme::heading())
                        .font_weight(FontWeight::BOLD)
                        .text_color(color)
                        // Past lines dim further than the ones to come.
                        .opacity(motion::lerp(rest, 1., lit_t))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.hands_off_until = Instant::now();
                            this.seek(&line_c, own_ms);
                            cx.notify();
                        }))
                        .on_mouse_down(MouseButton::Right, {
                            let at = self.menu_line.clone();
                            move |_, _, _| at.set(Some(ix))
                        })
                        .child(col);
                    lines.push(
                        div()
                            .w_full()
                            .when(expanded, |d| d.max_w(px(column)).mx_auto())
                            .child(hover.track(moving)),
                    );
                }
                self.runs.retain(|k, _| used.contains(k));
                if playing {
                    self.wake_at_next(ly, ms, speed, cx);
                } else {
                    self.wake = None;
                }
                let scroller = scroller
                    .flex()
                    .flex_col()
                    .children(lines)
                    // Room under the last line (`pb-[55vh]`), so it too can come up to where the
                    // eye is.
                    .child(div().flex_none().h(super::page_size(window).height * 0.55));
                // The mini player's window has no kit root to open a menu in.
                if mini {
                    scroller.into_any_element()
                } else {
                    // A click on a line seeks and the lines move by themselves, so they are copied
                    // from a menu instead of marked. One menu for all of them: they redraw often.
                    let (at, words) = (self.menu_line.clone(), ly.clone());
                    scroller
                        .context_menu(move |menu, _, _| {
                            let line = at.take().and_then(|ix| words.lines.get(ix));
                            let line = line.map(|l| l.text.trim()).filter(|l| !l.is_empty());
                            let item = super::share::copy_text_item;
                            menu.when_some(line, |m, l| {
                                m.item(item(t("lyrics.copy_line"), l.to_owned()))
                            })
                            .item(item(t("lyrics.copy_all"), all_text(&words)))
                        })
                        .into_any_element()
                }
            }
            Some(ly) => scroller
                .flex()
                .flex_col()
                .gap_2()
                .text_size(px(plain * prefs.size))
                .line_height(relative(1.625))
                .text_color(fg.opacity(0.9))
                .children(ly.lines.iter().enumerate().map(|(ix, line)| {
                    let text = line.text.trim();
                    if text.is_empty() {
                        return div().h_4();
                    }
                    // Nothing to seek to, so the words can be marked and copied. Not in the mini
                    // player, whose card takes a drag to move the window.
                    let words = |part, text: &str| match mini {
                        true => text.to_owned().into_any_element(),
                        false => selectable((part, ix), text.to_owned()).into_any_element(),
                    };
                    div()
                        .w_full()
                        .when(expanded, |d| d.max_w(px(768.)).mx_auto())
                        .when(gpui::reads_right_to_left(text), |d| d.text_right())
                        .child(words("lyric", text))
                        .children(line.romanized.as_deref().filter(|_| show_rom).map(|r| {
                            div()
                                .text_size(px((plain * 0.85).max(11.) * prefs.size))
                                .text_color(muted)
                                .child(words("reading", r))
                        }))
                        .children(line.translation.as_deref().filter(|_| show_tr).map(|tr| {
                            div()
                                .text_size(px(if mini { 11. } else { 12. } * prefs.size))
                                .italic()
                                .text_color(muted)
                                .opacity(tr_in)
                                .child(words("translation", tr))
                        }))
                }))
                .into_any_element(),
        };

        // Its own view: the lyrics redraw every frame of a sweep, the footer only when it changes.
        let shown_footer = footer.clone().filter(|_| has_song && !loading).map(|footer| {
            let failed = failed.map(|e| self.translation_failed(e, window, cx));
            div()
                .relative()
                .flex_none()
                .mt_3()
                .h(px(35.))
                .child(AnyView::from(footer).cached(gpui::StyleRefinement::default().size_full()))
                .children(failed)
        });
        let drop_wash = cx.theme().primary.opacity(0.06);
        div()
            .size_full()
            .flex()
            .flex_col()
            // A lyric file dropped here is this song's; any other file is the window's.
            .when_some(footer, |d, footer| {
                d.drag_over::<ExternalPaths>(move |s, paths, _, _| {
                    match footer::lyric_file(paths) {
                        Some(_) => s.bg(drop_wash),
                        None => s,
                    }
                })
                .on_drop(move |paths: &ExternalPaths, window, cx| {
                    match footer::lyric_file(paths) {
                        Some(path) => footer.update(cx, |f, cx| f.load_file(path, cx)),
                        None => super::files_dropped(paths, window, cx),
                    }
                })
            })
            .child(body)
            .children(shown_footer)
    }
}

/// The lyrics as text, a line each; a break (♪) is an empty one.
fn all_text(ly: &Lyrics) -> String {
    let lines: Vec<&str> = ly.lines.iter().map(|l| l.text.trim().trim_matches('♪')).collect();
    lines.join("\n").trim().to_owned()
}

/// "Find lyrics" on a song nothing was found for: the source picker, opened on its title search.
fn find_lyrics(footer: Entity<footer::Footer>) -> impl IntoElement {
    motion::hovered("lyrics-find", move |h, _, cx| {
        let theme = cx.theme();
        let el = div()
            .id("lyrics-find")
            .mt_2()
            .flex()
            .items_center()
            .gap_1p5()
            .rounded(theme::radius_4xl())
            .border_1()
            .border_color(theme.border)
            .px_3()
            .py_1p5()
            .bg(theme.foreground.opacity(0.05 * h.t))
            .text_xs()
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.foreground)
            .cursor_pointer()
            .on_click(move |_, window, cx| {
                footer.update(cx, |f, cx| f.set_open(true, window, cx));
            })
            .child(icon("Search01Icon").size(px(14.)).text_color(theme.foreground))
            .child(t("lyrics.find"));
        h.track(el).into_any_element()
    })
}

/// A line's reading or translation, which nobody timed, in step with the words sung: a word as far
/// into it by length as one of the singer's is lit with that one, so it waits where the singer waits
/// and runs where they run. Which word means which is not known.
fn spread(text: &str, sung: &[&LyricWord]) -> Vec<LyricWord> {
    let count = |s: &str| s.trim().chars().count() as f64;
    let (parts, whole) = (pieces(text), sung.iter().map(|w| count(&w.text)).sum::<f64>());
    let total: f64 = parts.iter().map(|p| count(p)).sum();
    if total == 0. || whole == 0. {
        return Vec::new();
    }
    // When the singer is `at` letters into the line. Between two words, `after` the pause or before.
    let when = |at: f64, after: bool| {
        let mut from = 0.;
        for (i, w) in sung.iter().enumerate() {
            let n = count(&w.text);
            let to = from + n;
            let inside = if after { at < to - 1e-6 } else { at <= to + 1e-6 };
            if n > 0. && (inside || i + 1 == sung.len()) {
                let span = w.end_ms.saturating_sub(w.start_ms) as f64;
                let part = ((at - from) / n).clamp(0., 1.);
                return (w.start_ms as f64 + span * part).round() as u64;
            }
            from = to;
        }
        sung.last().map_or(0, |w| w.end_ms)
    };
    let mut at = 0.;
    parts
        .into_iter()
        .map(|text| {
            let start_ms = when(at / total * whole, true);
            at += count(&text);
            // Two singers' words can overlap: never back in time.
            let end_ms = when(at / total * whole, false).max(start_ms);
            LyricWord { text, start_ms, end_ms, bg: false }
        })
        .collect()
}

/// `text` in the pieces that light one after another: its words, and the letters of Chinese and
/// Japanese, which put no spaces between words. Each keeps the space after it.
fn pieces(text: &str) -> Vec<String> {
    let letter = |c: char| matches!(c, '\u{3041}'..='\u{30FF}' | '\u{3400}'..='\u{9FFF}');
    let mut out: Vec<String> = Vec::new();
    for word in text.split_whitespace() {
        let mut last = None;
        for c in word.chars() {
            match out.last_mut() {
                // Punctuation stays with the letter it follows.
                Some(piece)
                    if last.is_some_and(|l| !letter(c) && (!letter(l) || !c.is_alphanumeric())) =>
                {
                    piece.push(c)
                }
                _ => out.push(c.to_string()),
            }
            last = Some(c);
        }
        if let Some(piece) = out.last_mut() {
            piece.push(' ');
        }
    }
    out
}

/// The line being sung, under the now-playing cover. Clicking it opens the enlarged lyrics.
pub struct CoverLyric {
    playback: Entity<Playback>,
    lyrics: Entity<NowLyrics>,
    panels: Entity<Panels>,
    drawn: (isize, bool, i64),
    clock: Clock,
    looks: Looks,
}

impl CoverLyric {
    pub(super) fn new(models: &Models, panels: Entity<Panels>, cx: &mut Context<Self>) -> Self {
        let follow = |this: &mut Self, cx: &mut Context<Self>| {
            let pb = this.playback.read(cx);
            let l = this.lyrics.read(cx);
            let ly = synced(l, pb);
            let late = ly.map_or(0, |ly| late(ly, pb, cx));
            let ms = pb.song_secs() * 1000. - late as f64;
            let at = ly.map_or(-1, |ly| line_at(&ly.lines, ms));
            if (at, pb.playing, late) != this.drawn || this.clock.stale(ms) {
                cx.notify();
            }
        };
        cx.observe(&models.playback, move |this, _, cx| follow(this, cx)).detach();
        crate::model::on_tick(&models.playback, cx, follow).detach();
        cx.observe(&models.lyrics, |_, _, cx| cx.notify()).detach();
        // Its romanized and whole-line switches live with the lyrics' own (Settings).
        cx.observe_global::<Prefs>(|_, cx| cx.notify()).detach();
        CoverLyric {
            playback: models.playback.clone(),
            lyrics: models.lyrics.clone(),
            panels,
            drawn: (-2, false, 0),
            clock: Clock::default(),
            looks: Looks::new(cx.try_global::<Prefs>().copied().unwrap_or_default()),
        }
    }
}

/// The cover lyric's text size, and its height: open, the padding and two lines; closed, the
/// padding alone. The player view lays it out at that height as a cached view, so the line's
/// sweep redraws the line alone and not the view around it.
pub(super) fn cover_lyric_size(window: &Window, p: &Panels, open: bool) -> (f32, gpui::Pixels) {
    let size = (super::now::art_side(window, p) * 0.032).clamp(15., 18.);
    (size, if open { px(size * 2.7 + 12.) } else { px(12.) })
}

impl Render for CoverLyric {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let prefs = cx.try_global::<Prefs>().copied().unwrap_or_default();
        let ink = ink(&prefs, window, cx);
        let was = self.looks.turn(prefs, window, cx);
        let pb = self.playback.read(cx);
        let (playing, speed) = (pb.playing, pb.speed);
        let l = self.lyrics.read(cx).lyrics.clone();
        let lyric = synced(self.lyrics.read(cx), pb).and(l.as_deref());
        let late = lyric.map_or(0, |ly| late(ly, pb, cx));
        let ms = pb.song_secs() * 1000. - late as f64;
        let at = lyric.map_or(-1, |ly| line_at(&ly.lines, ms));
        self.drawn = (at, playing, late);
        let open = lyric.is_some();
        let (size, h) = cover_lyric_size(window, self.panels.read(cx), open);
        let line = lyric.and_then(|ly| ly.lines.get(at.max(0) as usize).filter(|_| at >= 0));
        // Background vocals stay in the lyrics tab: here they'd read as part of the lead line.
        // A line that is nothing but them sweeps them, or it would show flat.
        let own = line.and_then(|l| l.words.as_deref()).filter(|w| !w.is_empty());
        // The reading, under its own switch in Settings (the footer's adds a reading under each
        // line instead), from the same answer's `romanized` lines. The slot holds one script.
        let roman = line
            .and_then(|l| l.romanized.as_deref())
            .map(str::trim)
            .filter(|_| prefs.cover_romanized)
            .filter(|r| !r.is_empty());
        let lead = |words: &[LyricWord]| -> Vec<LyricWord> {
            let lead: Vec<LyricWord> = words.iter().filter(|w| !w.bg).cloned().collect();
            if lead.is_empty() {
                words.to_vec()
            } else {
                lead
            }
        };
        let words = |p: &Prefs| -> Vec<LyricWord> {
            let sung = match (own, lyric) {
                (Some(own), _) => lead(own),
                // A line timed only as a whole lights word by word at a guessed pace, as in the
                // lyrics.
                (None, Some(ly)) if guesses(p) && at >= 0 => guess_line(&ly.lines, at as usize),
                _ => Vec::new(),
            };
            let Some(r) = roman else { return sung };
            match line.and_then(|l| l.romanized_words.as_deref()).filter(|w| !w.is_empty()) {
                Some(timed) => lead(timed),
                None => spread(r, &sung.iter().collect::<Vec<_>>()),
            }
        };
        let text = line.map(|l| l.text.trim()).unwrap_or_default();
        let text = if text == "♪" { "" } else { text };
        let whole = roman.unwrap_or(text);
        let sung = words(&prefs);
        // A guess that was just switched off lights up its last moment.
        let past = was.map(|(p, left)| (p, words(&p), left));
        let on = |p: &Prefs, words: &[LyricWord]| p.fill != Fill::Line && !words.is_empty();
        let ink = Ink { fade: fade_for(prefs.fill, own.is_none(), cx), ..ink };
        let content = match lyric {
            None => None,
            Some(_) if !sung.is_empty() || !whole.is_empty() => {
                let was = past.as_ref().map(|(p, words, left)| Was {
                    sung: on(p, words),
                    glow: on(p, words),
                    fade: fade_for(p.fill, own.is_none(), cx),
                    feather: feather(p.fill),
                    left: *left,
                });
                let drawn = match &past {
                    Some((_, words, _)) if sung.is_empty() => words,
                    _ => &sung,
                };
                let line = div().line_clamp(2).text_color(ink.lit);
                Some(if drawn.is_empty() {
                    line.child(whole.to_owned()).into_any_element()
                } else {
                    let (words, on): (Vec<&LyricWord>, _) =
                        (drawn.iter().collect(), on(&prefs, &sung));
                    line.child(sweep::run(&words, ms, on, on, FontWeight::SEMIBOLD, &ink, was))
                        .into_any_element()
                })
            }
            // Before the first line and in a break, a pulsing note, so an intro reads as neither
            // a song without lyrics nor lyrics still loading.
            Some(_) => {
                if playing && !ink.still {
                    window.request_animation_frame();
                }
                let since = ms - line.and_then(|l| l.time_ms).unwrap_or(0) as f64;
                Some(sweep::note(size * 1.1, ink.lit, 1., Some(since), &ink).into_any_element())
            }
        };
        let drawn = sung.iter().filter(|_| prefs.fill != Fill::Line);
        self.clock.follow(drawn, |w| ink.lasts(w), ms, playing.then_some(speed), window, cx);
        let panels = self.panels.clone();
        div()
            .id("cover-lyric")
            .aria_label(t("player.lyrics"))
            .w_full()
            .pt_3()
            .h(h)
            .overflow_hidden()
            .font_family(theme::heading())
            .font_weight(FontWeight::SEMIBOLD)
            .text_size(px(size))
            .line_height(relative(1.35))
            .when(open, |d| {
                d.cursor_pointer().on_click(move |_, _, cx| {
                    panels.update(cx, |p, cx| {
                        p.open_lyrics();
                        cx.notify();
                    })
                })
            })
            .child(div().h(px(size * 2.7)).flex().flex_col().justify_center().children(content))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reading_without_timings_sweeps_over_the_sung_span() {
        let sung = [LyricWord { text: "か".into(), start_ms: 1000, end_ms: 3000, bg: false }];
        let refs: Vec<&LyricWord> = sung.iter().collect();
        let read = spread("ka ki ku ke", &refs);
        assert_eq!(read.len(), 4);
        assert_eq!((read[0].start_ms, read[3].end_ms), (1000, 3000));
        assert!(read.windows(2).all(|w| w[0].end_ms == w[1].start_ms));
        assert_eq!(read[0].text, "ka ");
        assert_eq!(read[3].text, "ke ");
        assert!(spread("ka", &[]).is_empty(), "nothing sung, nothing to share out");
    }

    #[test]
    fn a_translation_waits_and_runs_with_the_singer() {
        let word = |text: &str, start_ms, end_ms| LyricWord {
            text: text.into(),
            start_ms,
            end_ms,
            bg: false,
        };
        // Four letters held, a pause, four quick ones.
        let sung = [word("lama ", 0, 4000), word("azul", 6000, 6400)];
        let refs: Vec<&LyricWord> = sung.iter().collect();
        let times = |text: &str| -> Vec<(u64, u64)> {
            spread(text, &refs).iter().map(|w| (w.start_ms, w.end_ms)).collect()
        };
        assert_eq!(times("blue lamp"), [(0, 4000), (6000, 6400)], "the pause stays a pause");
        assert_eq!(times("a blue bird"), [(0, 889), (889, 6044), (6044, 6400)]);
        assert_eq!(times("lamp"), [(0, 6400)], "one word lasts the line");
        assert!(spread("  ", &refs).is_empty());
    }

    #[test]
    fn chinese_lights_letter_by_letter_and_latin_word_by_word() {
        assert_eq!(pieces("绿灯，在 OK吗"), ["绿", "灯，", "在 ", "OK", "吗 "]);
        assert_eq!(pieces("it's  late, now"), ["it's ", "late, ", "now "]);
    }

    #[test]
    fn copied_lyrics_keep_their_breaks_and_drop_the_notes() {
        let lines = ["♪", "One line ", "♪", "another", ""];
        let lines = lines.map(|l| LyricLine { text: l.into(), ..Default::default() }).to_vec();
        let ly = Lyrics { lines, ..Default::default() };
        assert_eq!(all_text(&ly), "One line\n\nanother");
    }

    fn line(t: Option<u64>) -> LyricLine {
        LyricLine { time_ms: t, text: "x".into(), ..Default::default() }
    }

    #[test]
    fn finds_the_line_and_the_word() {
        let lines = [line(Some(1000)), line(None), line(Some(3000)), line(Some(5000))];
        assert_eq!(line_at(&lines, 500.), -1);
        assert_eq!(line_at(&lines, 1000.), 0);
        assert_eq!(line_at(&lines, 4999.), 2);
        assert_eq!(line_at(&lines, 9000.), 3);
        let w = LyricWord { text: "a ".into(), start_ms: 1000, end_ms: 2000, bg: false };
        assert_eq!(sweep::progress(&w, 1500.), 0.5);
        assert_eq!(sweep::progress(&w, 0.), 0.);
    }

    /// The colour's key was the accent switch's, so what a listener chose before still holds.
    #[test]
    fn the_look_is_kept_and_reads_the_old_accent_switch() {
        let db = limusic_core::db::Db::open(std::path::Path::new(":memory:")).unwrap();
        assert_eq!(Prefs::load(&db), Prefs::default());
        db.set_setting(TINT_KEY, "1");
        db.set_setting(GLOW_KEY, "NaN");
        db.set_setting(STRENGTH_KEY, "900");
        let old = Prefs::load(&db);
        assert_eq!((old.tint, old.glow, old.strength), (Tint::Accent, 0., 100.));
        let mine = Prefs {
            romanized: true,
            size: 1.3,
            fill: Fill::Crisp,
            tint: Tint::Own(0x0d9488),
            anim: Anim::Wave,
            strength: 150.,
            glow: 40.,
            delay: 350,
            ..Prefs::default()
        };
        mine.save(&db);
        assert_eq!(Prefs::load(&db), mine);
        let plain = Prefs { romanized: true, delay: 350, ..Prefs::default() };
        assert_eq!(mine.plain(), plain, "the speakers lag no less once the look is reset");
    }

    /// Two singers' lines both show where there is room for both, and a line held under many others
    /// never pushes the one being sung far down.
    #[test]
    fn the_line_rests_where_what_is_sung_over_it_shows() {
        assert_eq!(rest_at(800., 40., 0.), 276.);
        assert_eq!(rest_at(800., 40., 60.), 276., "the line above is in sight already");
        assert_eq!(rest_at(120., 26., 36.), 54., "the mini player makes room for it");
        assert_eq!(rest_at(120., 26., 400.), 59., "a little past the middle at most");
        assert_eq!(rest_at(120., 140., 36.), 18., "a tall line from its top");
    }

    /// Lines 48 px apart, glides started one after another as fast lines come: at every moment
    /// of every glide, no line is drawn over the next by more than the gap their padding leaves.
    #[test]
    fn glides_never_draw_a_line_over_the_next() {
        let ease = Easing::cubic_bezier(0.86, 0., 0.2, 1.).unwrap();
        let pitch = 48.;
        let at = Instant::now();
        for (shift, every) in [(48., 400), (48., 900), (96., 300), (-48., 500), (400., 700)] {
            let glides: Vec<Glide> = (0..3)
                .map(|n| Glide {
                    shift,
                    at: at + Duration::from_millis(n * every),
                    target: 10 + n as usize,
                    down: shift > 0.,
                    stagger: (pitch / f32::abs(shift)).min(1.),
                })
                .collect();
            for ms in (0..4000).step_by(8) {
                let now = at + Duration::from_millis(ms);
                let y: Vec<f32> = (0..40)
                    .map(|j| {
                        j as f32 * pitch + glides.iter().map(|g| g.left(j, now, &ease)).sum::<f32>()
                    })
                    .collect();
                for j in 0..39 {
                    // The text sits inside 8 px of padding top and bottom.
                    assert!(y[j + 1] - y[j] > pitch - 12., "{shift} every {every} at {ms}: {j}");
                }
            }
        }
        let g = Glide { shift: 100., at, target: 5, down: true, stagger: 1. };
        assert_eq!(g.left(5, at, &ease), 100., "every line starts where it was");
        assert!(g.dur(3) < g.dur(7), "lines ahead of the motion arrive first");
        let later = at + Duration::from_millis(g.dur(30) as u64 + 1);
        assert_eq!(g.left(30, later, &ease), 0.);
    }
}
