//! The lyrics (`LyricsView.svelte`) and the line under the now-playing cover (`CoverLyric.svelte`).
//!
//! A synced lyric lights the line being sung and sweeps its words as they are sung, from a clock
//! run forward between mpv's position ticks ([`Playback::song_secs`]). Only then does it ask for
//! frames: line-synced lyrics move once a line, and the rest of the time this re-renders on the
//! ticks that change the line.

mod sweep;
mod voices;

use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    div, point, prelude::*, px, relative, AnyElement, App, Context, ElementId, Entity, FontWeight,
    Hsla, Pixels, ScrollEvent, ScrollHandle, Window,
};
use gpui_base::Easing;
use gpui_component::ActiveTheme as _;
use limusic_core::lyrics::{LyricLine, LyricWord, Lyrics};
use limusic_core::state::AppState;

use super::motion::{self, LINE_HOVER};
use super::{engine, Models, Panels};
use crate::i18n::t;
use crate::model::{NowLyrics, Playback};
use crate::theme;
use sweep::Ink;
use voices::{scroll_ms, turns, voices};

/// Romanization and translations: one switch each, on across every song until turned off
/// (`prefs` in LyricsView.svelte). Translations start on, the way they always showed.
const ROMANIZED_KEY: &str = "native_lyrics_romanized";
const TRANSLATED_KEY: &str = "native_lyrics_translated";
/// The text size, one of [`SIZES`].
const SIZE_KEY: &str = "native_lyrics_size";
pub const SIZES: [f32; 5] = [0.85, 1., 1.15, 1.3, 1.5];

/// How every lyrics view draws, as the footer's switches left it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Prefs {
    pub romanized: bool,
    pub translated: bool,
    pub size: f32,
}

impl Prefs {
    fn load(db: &limusic_core::db::Db) -> Self {
        let size = db.get_setting(SIZE_KEY).and_then(|v| v.parse::<f32>().ok());
        Prefs {
            romanized: db.get_setting(ROMANIZED_KEY).as_deref() == Some("1"),
            translated: db.get_setting(TRANSLATED_KEY).as_deref() != Some("0"),
            size: size.filter(|s| SIZES.contains(s)).unwrap_or(1.),
        }
    }
}

/// The lyrics on screen are the playing song's and synced, with something to show.
fn synced<'a>(l: &'a NowLyrics, pb: &Playback) -> Option<&'a Lyrics> {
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

/// Text in a right-to-left script: its words run from the right.
fn is_rtl(s: &str) -> bool {
    s.chars().any(|c| matches!(c, '\u{0590}'..='\u{08FF}' | '\u{FB1D}'..='\u{FDFF}' | '\u{FE70}'..='\u{FEFF}'))
}

/// A run of words as one string, for a line that is not being sung.
fn joined(words: &[&LyricWord]) -> String {
    words.iter().map(|w| w.text.as_str()).collect::<String>().trim_end().to_owned()
}

/// The sung and unsung colors: the foreground, and the foreground 55% of the way to the background.
fn sweep_colors(cx: &App) -> (Hsla, Hsla) {
    let theme = cx.theme();
    let (f, b) = (gpui::Rgba::from(theme.foreground), gpui::Rgba::from(theme.background));
    let mix = |x: f32, y: f32| x * 0.55 + y * 0.45;
    let dim = gpui::Rgba { r: mix(f.r, b.r), g: mix(f.g, b.g), b: mix(f.b, b.b), a: 1. };
    (dim.into(), theme.foreground)
}

fn ink(cx: &App, crest: &Easing) -> Ink {
    let (dim, lit) = sweep_colors(cx);
    Ink { dim, lit, dark: cx.theme().is_dark(), still: motion::still(cx), crest: crest.clone() }
}

/// `lyric-held`'s `cubic-bezier(0.3, 0.7, 0.4, 1)`.
fn crest_curve() -> Easing {
    Easing::cubic_bezier(0.3, 0.7, 0.4, 1.).expect("a valid curve")
}

/// Every line on screen easing from where it was to where the scroll put it, each on its own time
/// ([`scroll_ms`]), Better Lyrics' scroll (`glide` in LyricsView.svelte). Glides that overlap add
/// up, so lines that come fast keep moving instead of restarting from rest.
struct Glide {
    /// How far the lines start from their place (the scroll's move, a viewport at most).
    shift: f32,
    at: Instant,
    /// The line scrolled to, and whether the column moves up (lines above it lead).
    target: usize,
    up: bool,
    /// 0 to 1: how much the lines' times spread. A jump of several lines tightens it.
    stagger: f32,
    /// The lines that take part: on screen before or after, or still moving from a glide before.
    rows: (usize, usize),
    /// When the slowest of them lands, in ms.
    ends: f32,
}

impl Glide {
    fn dur(&self, j: usize) -> f32 {
        let rel = j as isize - self.target as isize;
        let ahead = if self.up { rel < 0 } else { rel > 0 };
        let base = scroll_ms(0, false);
        base + (scroll_ms(rel, ahead) - base) * self.stagger
    }

    /// Where line `j` is drawn from its place, `now`.
    fn offset(&self, j: usize, now: Instant, ease: &Easing) -> f32 {
        if j < self.rows.0 || j > self.rows.1 {
            return 0.;
        }
        let t = now.duration_since(self.at).as_secs_f32() * 1000. / self.dur(j);
        if t >= 1. {
            0.
        } else {
            self.shift * (1. - ease.sample(t))
        }
    }
}

/// What the lines were laid out for: a new song, size or set of lines under them jumps instead of
/// gliding.
type Placed = (String, bool, bool, bool, u32);

pub struct LyricsView {
    state: Arc<AppState>,
    playback: Entity<Playback>,
    lyrics: Entity<NowLyrics>,
    panels: Entity<Panels>,
    pub(super) prefs: Prefs,
    scroll: ScrollHandle,
    /// The line the view was last moved to, and what it was placed for.
    scrolled: Option<isize>,
    placed_for: Option<Placed>,
    /// What the last frame laid out: until it is these lyrics, a line's bounds are another
    /// layout's (the loading skeleton's), and aiming at them would miss.
    laid_out: Option<Placed>,
    glides: Vec<Glide>,
    /// How far each line was drawn from its place last frame: its bounds include it, and where the
    /// lines sit is worked out without.
    drawn_at: Vec<f32>,
    scroll_ease: Easing,
    crest: Easing,
    /// The user scrolled: the view stays where they put it until then.
    hands_off_until: Instant,
    /// What was last drawn, so a position tick that moves nothing re-renders nothing.
    drawn: (isize, isize, bool),
}

impl LyricsView {
    pub(super) fn new(
        state: Arc<AppState>,
        models: &Models,
        panels: Entity<Panels>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&models.playback, |this, _, cx| {
            if this.moved(cx) {
                cx.notify();
            }
        })
        .detach();
        cx.observe(&models.lyrics, |_, _, cx| cx.notify()).detach();
        cx.observe(&panels, |_, _, cx| cx.notify()).detach();
        LyricsView {
            prefs: Prefs::load(&state.db),
            state,
            playback: models.playback.clone(),
            lyrics: models.lyrics.clone(),
            panels,
            scroll: ScrollHandle::new(),
            scrolled: None,
            placed_for: None,
            laid_out: None,
            glides: Vec::new(),
            drawn_at: Vec::new(),
            // `SCROLL_EASE`: a slow start, a quick middle, a long settle.
            scroll_ease: Easing::cubic_bezier(0.86, 0., 0.2, 1.).expect("a valid curve"),
            crest: crest_curve(),
            hands_off_until: Instant::now(),
            drawn: (-2, -2, false),
        }
    }

    /// The line sung, the line to scroll to, or playing, changed since the last render.
    fn moved(&self, cx: &App) -> bool {
        let pb = self.playback.read(cx);
        let l = self.lyrics.read(cx);
        // Nothing timed on screen: the lyrics' own changes re-render it.
        let Some(ly) = synced(l, pb) else { return false };
        let ms = pb.song_secs() * 1000. - ly.offset_ms as f64;
        (line_at(&ly.lines, ms), line_at(&ly.lines, ms + 500.), pb.playing) != self.drawn
    }

    /// Line `j`'s top in the column and its height, without the glide it is drawn at. `at` is
    /// the scroll offset of the last layout.
    fn place(&self, j: usize, at: Pixels) -> Option<(f32, f32)> {
        let view = self.scroll.bounds();
        let line = self.scroll.bounds_for_item(j)?;
        let drawn = self.drawn_at.get(j).copied().unwrap_or(0.);
        Some((f32::from(line.top() - view.top() - at) - drawn, f32::from(line.size.height)))
    }

    /// The scroll offset that puts line `i` a bit above the middle, where more of what is coming
    /// shows than of what has gone. None until the lines have been laid out once.
    fn target(&self, i: usize) -> Option<Pixels> {
        let view_h = f32::from(self.scroll.bounds().size.height);
        if view_h <= 0. {
            return None;
        }
        let (top, h) = self.place(i, self.scroll.offset().y)?;
        let y = top + h / 2. - view_h * 0.37;
        Some(px(-y).clamp(-self.scroll.max_offset().y, px(0.)))
    }

    /// Move the view to the line about to be sung: a jump on a new song, a glide after that.
    fn follow(&mut self, key: Placed, to: isize, lines: usize, window: &mut Window, cx: &App) {
        let ready = self.laid_out.as_ref() == Some(&key);
        if self.placed_for.as_ref() != Some(&key) {
            self.placed_for = Some(key);
            self.scrolled = None;
            self.glides.clear();
            self.scroll.set_offset(point(px(0.), px(0.)));
        }
        if to >= 0 && self.scrolled != Some(to) && Instant::now() >= self.hands_off_until {
            match self.target(to as usize).filter(|_| ready) {
                Some(y) => {
                    let smooth = self.scrolled.is_some();
                    self.glide_to(to as usize, y, smooth, lines, cx);
                    self.scrolled = Some(to);
                }
                // Not laid out yet: place it next frame.
                None => window.request_animation_frame(),
            }
        }
        let now = Instant::now();
        self.glides.retain(|g| now.duration_since(g.at).as_secs_f32() * 1000. < g.ends);
        if !self.glides.is_empty() {
            window.request_animation_frame();
        }
    }

    /// Jump the scroll to `y` and, when `smooth`, start the lines on screen from where they were.
    fn glide_to(&mut self, i: usize, y: Pixels, smooth: bool, lines: usize, cx: &App) {
        let from = self.scroll.offset().y;
        let delta = f32::from(from - y);
        if delta.abs() < 1. {
            return;
        }
        let view_h = f32::from(self.scroll.bounds().size.height);
        // Where the lines sit, read before the jump moves them.
        let places: Vec<Option<(f32, f32)>> = (0..lines).map(|j| self.place(j, from)).collect();
        self.scroll.set_offset(point(px(0.), y));
        if !smooth {
            self.glides.clear();
            return;
        }
        // From a viewport away at most, so a long way back after a seek or a manual scroll moves
        // what will be on screen, not every line in between.
        let shift = delta.clamp(-view_h, view_h);
        let to = f32::from(y);
        let mut rows: Option<(usize, usize)> = None;
        for (j, p) in places.iter().enumerate() {
            let Some((top, h)) = *p else { continue };
            let top = top + to;
            let off = top.max(top + shift) + h < 0. || top.min(top + shift) > view_h;
            if !off {
                rows = Some(rows.map_or((j, j), |(a, b)| (a.min(j), b.max(j))));
            }
        }
        // A line still gliding may be on screen only by its glide: it takes this one too.
        for g in &self.glides {
            rows = Some(rows.map_or(g.rows, |(a, b)| (a.min(g.rows.0), b.max(g.rows.1))));
        }
        let Some(rows) = rows else { return };
        let place = |j: usize| places.get(j).copied().flatten();
        let step = [i.checked_sub(1), Some(i + 1)]
            .into_iter()
            .flatten()
            .filter_map(|j| Some((place(j)?.0 - place(i)?.0).abs()))
            .fold(f32::INFINITY, f32::min);
        let step = if step.is_finite() { step } else { place(i).map_or(0., |p| p.1) };
        let stagger = if motion::still(cx) { 0. } else { (step / delta.abs()).min(1.) };
        let mut g =
            Glide { shift, at: Instant::now(), target: i, up: delta > 0., stagger, rows, ends: 0. };
        g.ends = (rows.0..=rows.1).map(|j| g.dur(j)).fold(0., f32::max);
        self.glides.push(g);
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
        let (fg, muted, border) = (theme.foreground, theme.muted_foreground, theme.border);
        let skeleton = theme.muted;
        let dark = theme.is_dark();
        let ink = ink(cx, &self.crest);
        let p = self.panels.read(cx);
        // Theater shows them at the enlarged size, read from across the room.
        let (expanded, theater) = (p.big || p.theater, p.theater);
        let pb = self.playback.read(cx);
        let playing = pb.playing;
        let song_secs = pb.song_secs();
        let has_song = pb.now.is_some();
        let l = self.lyrics.read(cx);
        let (loading, id) = (l.loading, l.id.clone());
        let lyrics = l.lyrics.clone().filter(|_| pb.now.as_ref().is_some_and(|n| n.video_id == id));
        let prefs = self.prefs;
        let show_rom = prefs.romanized
            && lyrics.as_ref().is_some_and(|ly| ly.lines.iter().any(|l| l.romanized.is_some()));
        let show_tr = prefs.translated;

        let note = |text: String, size: f32| {
            div().py_8().text_center().text_size(px(size)).text_color(muted).child(text)
        };
        let scroller = div()
            .id("lyrics")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .when(expanded, |d| d.px_10())
            .when(!expanded, |d| d.px_5())
            .py_6()
            .on_scroll(cx.listener(|this, _: &ScrollEvent, _, _| {
                // Auto-scroll waits three seconds after the user scrolls. Lines still gliding
                // land where they were going.
                this.hands_off_until = Instant::now() + Duration::from_secs(3);
            }));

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
                        .child(
                            div()
                                .max_w(px(256.))
                                .text_xs()
                                .text_color(muted.opacity(0.8))
                                .child(t("lyrics.none_found_hint")),
                        ),
                )
                .into_any_element(),
            None => scroller.into_any_element(),
            Some(ly) if ly.instrumental => scroller
                .child(note(format!("{} ♪", t("lyrics.instrumental")), 18.))
                .into_any_element(),
            Some(ly) if ly.synced => {
                let ms = song_secs * 1000. - ly.offset_ms as f64;
                let active = line_at(&ly.lines, ms);
                // The view moves to a line before it is sung, so it lands as the singer reaches it.
                let scroll_to = line_at(&ly.lines, ms + 500.);
                self.drawn = (active, scroll_to, playing);
                // Theater moves the view into another column, and the size and the romanized lines
                // move every line: place the line again there.
                let key = (id.clone(), expanded, theater, show_rom, (prefs.size * 100.) as u32);
                self.follow(key.clone(), scroll_to, ly.lines.len(), window, cx);
                self.laid_out = Some(key);
                let size = if expanded { 30. } else { 20. } * prefs.size;
                let view_h =
                    self.scroll.bounds().size.height.max(window.viewport_size().height * 0.5);
                let offset_ms = ly.offset_ms;
                let line_curve = motion::line_curve();
                let voice = voices(&ly.lines);
                let duet = voice.as_ref().is_some_and(|v| v.iter().any(|v| v.far));
                let turn = turns(&ly.lines, &ly.singers);
                // A line before the one sung whose background vocals still run stays lit, so an
                // answer sung over the next line's start keeps sweeping.
                // shortcut: the nearest such line only, as the web; two at once would need a set.
                let lingering = match &voice {
                    Some(v) if active > 0 => {
                        let a = active as usize;
                        (a.saturating_sub(3)..a)
                            .rev()
                            .find(|&j| ms < v[j].until as f64)
                            .map_or(-1, |j| j as isize)
                    }
                    _ => -1,
                };
                // Dark themes dim further: 70% on white is too faint to read.
                let (past_rest, next_rest) = if dark { (0.4, 0.7) } else { (0.55, 0.9) };
                let still = ink.still;
                let now = Instant::now();
                let mut drawn_at = Vec::with_capacity(ly.lines.len());
                let mut lines = Vec::with_capacity(ly.lines.len());
                for (ix, line) in ly.lines.iter().enumerate() {
                    let i = ix as isize;
                    let is_active = i == active || i == lingering;
                    // A held note's halo stays a line longer than the sweep, so the note it ends a
                    // line on lets go of its glow after the next line has started.
                    let glow = is_active || i == active - 1;
                    let v = voice.as_ref().and_then(|v| v.get(ix)).copied().unwrap_or_default();
                    let text = line.text.trim();
                    let rtl = is_rtl(text);
                    let all_words = line.words.as_deref().unwrap_or_default();
                    let words: Vec<&LyricWord> = all_words.iter().filter(|w| !w.bg).collect();
                    let backing: Vec<&LyricWord> = all_words.iter().filter(|w| w.bg).collect();
                    let rom_words = line.romanized_words.as_deref().unwrap_or_default();
                    if playing
                        && glow
                        && (sweep::busy(all_words, ms) || show_rom && sweep::busy(rom_words, ms))
                    {
                        window.request_animation_frame();
                    }
                    let id = ElementId::from(("line", ix));
                    // The line being sung is full size and the rest a step smaller, from the side it
                    // reads from; colour and dimming follow it over 500 ms.
                    let on = motion::follow(
                        ("line-on", ix),
                        is_active,
                        LINE_HOVER,
                        line_curve.clone(),
                        false,
                        window,
                        cx,
                    );
                    // Lit under the pointer as the web's line is: full colour and opacity. In
                    // place: this view is small and above the page (D24).
                    let hover = motion::Hover::new(&id, window, cx);
                    let h = hover.follow("lit", LINE_HOVER, line_curve.clone(), false, window, cx);
                    let lit_t = on.max(h);
                    let rest = if i < active { past_rest } else { next_rest };
                    let scale = if still { 1. } else { motion::lerp(0.96, 1., on) };
                    let fs = size * scale;
                    let color = motion::mix(muted, fg, lit_t);
                    let far = v.far;
                    // Words: the lead, then any background vocals as a quieter run under it. A line
                    // not being sung is one string, unless a held note in it still glows.
                    let draw = |ws: &[&LyricWord], at: f32| -> AnyElement {
                        let held = glow && ws.iter().any(|w| voices::letters(w).is_some());
                        if is_active || held {
                            sweep::run(ws, ms, at, is_active, glow, far, &ink).into_any_element()
                        } else {
                            div().child(joined(ws)).into_any_element()
                        }
                    };
                    let content = if !words.is_empty() || !backing.is_empty() {
                        div()
                            .flex()
                            .flex_col()
                            .when(far, |d| d.items_end())
                            .when(!words.is_empty(), |d| d.child(draw(&words, fs)))
                            .when(!backing.is_empty(), |d| {
                                d.child(
                                    div()
                                        .py(px(fs * 0.1))
                                        .text_size(px(fs * 0.72))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .opacity(0.65)
                                        .child(draw(&backing, fs * 0.72)),
                                )
                            })
                            .into_any_element()
                    } else if text.is_empty() || text == "♪" {
                        // An instrumental break: a timed line with no words. It pulses while the
                        // break plays.
                        let since = is_active.then(|| ms - line.time_ms.unwrap_or(0) as f64);
                        if since.is_some() && playing && !still {
                            window.request_animation_frame();
                        }
                        sweep::note(fs * 1.1, if is_active { fg } else { muted }, since, &ink)
                    } else {
                        div().child(text.to_owned()).into_any_element()
                    };
                    let romanized = line.romanized.as_deref().filter(|_| show_rom).map(|r| {
                        let at = (fs * 0.62).max(11.);
                        let rw: Vec<&LyricWord> = rom_words.iter().collect();
                        div().mt_0p5().text_size(px(at)).font_weight(FontWeight::SEMIBOLD).child(
                            if rw.is_empty() {
                                div().child(r.to_owned()).into_any_element()
                            } else {
                                draw(&rw, at)
                            },
                        )
                    });
                    let translation = line.translation.as_deref().filter(|_| show_tr).map(|tr| {
                        // The size switch's, never the line's own scale.
                        div()
                            .mt_1()
                            .text_size(px(14. * prefs.size))
                            .font_weight(FontWeight::NORMAL)
                            .italic()
                            .opacity(0.8)
                            .child(tr.to_owned())
                    });
                    let name = turn.as_ref().and_then(|t| t.get(ix).cloned().flatten()).map(|n| {
                        div()
                            .mb(px(fs * 0.15))
                            .text_size(px((fs * 0.5).max(10.)))
                            .font_weight(FontWeight::SEMIBOLD)
                            .opacity(0.75)
                            .child(n)
                    });
                    let line_c = line.clone();
                    let dy = self
                        .glides
                        .iter()
                        .map(|g| g.offset(ix, now, &self.scroll_ease))
                        .sum::<f32>();
                    drawn_at.push(dy);
                    // The box is `scale` of the line's width at `scale` of its size, so the words
                    // wrap where they would at full size, as a `scale` would draw them.
                    let inner = div()
                        .w(relative(scale))
                        .when(far || rtl, |d| d.ml_auto())
                        .flex()
                        .flex_col()
                        .when(far || rtl, |d| d.items_end().text_right())
                        .text_size(px(fs))
                        .children(name)
                        .child(content)
                        .children(romanized)
                        .children(translation);
                    let el = div()
                        .id(id)
                        .relative()
                        .top(px(dy))
                        .w_full()
                        .when(expanded, |d| d.max_w(px(768.)).mx_auto())
                        .when(expanded, |d| d.py_3())
                        .when(!expanded, |d| d.py_2())
                        // Two singers: each keeps off the other's edge where there is room.
                        .when(duet && expanded, |d| {
                            if far {
                                d.pl(relative(0.14))
                            } else {
                                d.pr(relative(0.14))
                            }
                        })
                        .cursor_pointer()
                        .font_family(theme::heading())
                        .font_weight(FontWeight::BOLD)
                        .line_height(relative(1.375))
                        .text_color(color)
                        // Past lines dim further than the ones to come.
                        .opacity(motion::lerp(rest, 1., lit_t))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.hands_off_until = Instant::now();
                            this.seek(&line_c, offset_ms);
                            cx.notify();
                        }))
                        .child(inner);
                    lines.push(hover.track(el));
                }
                self.drawn_at = drawn_at;
                scroller
                    .flex()
                    .flex_col()
                    .children(lines)
                    // Room under the last line, so it too can come up to where the eye is.
                    .child(div().flex_none().h(view_h * 0.55))
                    .into_any_element()
            }
            Some(ly) => scroller
                .flex()
                .flex_col()
                .gap_2()
                .text_size(px(if expanded { 20. } else { 15. } * prefs.size))
                .line_height(relative(1.625))
                .text_color(fg.opacity(0.9))
                .children(ly.lines.iter().map(|line| {
                    let text = line.text.trim();
                    if text.is_empty() {
                        return div().h_4();
                    }
                    div()
                        .w_full()
                        .when(expanded, |d| d.max_w(px(768.)).mx_auto())
                        .when(is_rtl(text), |d| d.text_right())
                        .child(text.to_owned())
                        .children(line.romanized.as_deref().filter(|_| show_rom).map(|r| {
                            div()
                                .text_size(px(if expanded { 17. } else { 12.75 } * prefs.size))
                                .text_color(muted)
                                .child(r.to_owned())
                        }))
                        .children(line.translation.as_deref().filter(|_| show_tr).map(|tr| {
                            div()
                                .text_size(px(12. * prefs.size))
                                .italic()
                                .text_color(muted)
                                .child(tr.to_owned())
                        }))
                }))
                .into_any_element(),
        };

        // shortcut: the attribution only; the source picker, the switches and the size control
        // come with the footer.
        let footer = lyrics.filter(|_| !loading).map(|ly| {
            div()
                .flex_none()
                .mt_3()
                .px_4()
                .pt_2()
                .pb_1p5()
                .border_t_1()
                .border_color(border.opacity(0.6))
                .text_xs()
                .text_color(muted)
                .truncate()
                .child(ly.source.clone())
        });
        div().size_full().flex().flex_col().child(body).children(footer)
    }
}

/// The line being sung, under the now-playing cover. Clicking it opens the enlarged lyrics.
pub struct CoverLyric {
    playback: Entity<Playback>,
    lyrics: Entity<NowLyrics>,
    panels: Entity<Panels>,
    crest: Easing,
    drawn: (isize, bool),
}

impl CoverLyric {
    pub(super) fn new(models: &Models, panels: Entity<Panels>, cx: &mut Context<Self>) -> Self {
        cx.observe(&models.playback, |this, _, cx| {
            let pb = this.playback.read(cx);
            let l = this.lyrics.read(cx);
            let at = synced(l, pb)
                .map_or(-1, |ly| line_at(&ly.lines, pb.song_secs() * 1000. - ly.offset_ms as f64));
            if (at, pb.playing) != this.drawn {
                cx.notify();
            }
        })
        .detach();
        cx.observe(&models.lyrics, |_, _, cx| cx.notify()).detach();
        CoverLyric {
            playback: models.playback.clone(),
            lyrics: models.lyrics.clone(),
            panels,
            crest: crest_curve(),
            drawn: (-2, false),
        }
    }
}

impl Render for CoverLyric {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let fg = cx.theme().foreground;
        let ink = ink(cx, &self.crest);
        let size = (super::now::art_side(window, self.panels.read(cx)) * 0.032).clamp(15., 18.);
        let pb = self.playback.read(cx);
        let playing = pb.playing;
        let l = self.lyrics.read(cx);
        let lyric = synced(l, pb);
        let ms = lyric.map_or(0., |ly| pb.song_secs() * 1000. - ly.offset_ms as f64);
        let at = lyric.map_or(-1, |ly| line_at(&ly.lines, ms));
        self.drawn = (at, playing);
        // Open, the padding and two lines; closed, the padding alone.
        let open = lyric.is_some();
        let line = lyric.and_then(|ly| ly.lines.get(at.max(0) as usize).filter(|_| at >= 0));
        let words: Vec<&LyricWord> =
            line.map_or(Vec::new(), |l| l.words.iter().flatten().filter(|w| !w.bg).collect());
        if playing && line.is_some_and(|l| sweep::busy(l.words.as_deref().unwrap_or_default(), ms))
        {
            window.request_animation_frame();
        }
        let text = line.map(|l| l.text.trim()).unwrap_or_default();
        let content = match line {
            None => None,
            Some(l) if text.is_empty() || text == "♪" => {
                if playing && !ink.still {
                    window.request_animation_frame();
                }
                let since = ms - l.time_ms.unwrap_or(0) as f64;
                Some(sweep::note(size * 1.1, fg, Some(since), &ink))
            }
            Some(_) if !words.is_empty() => Some(
                sweep::run(&words, ms, size, true, true, false, &ink)
                    .line_clamp(2)
                    .into_any_element(),
            ),
            Some(_) => {
                Some(div().line_clamp(2).text_color(fg).child(text.to_owned()).into_any_element())
            }
        };
        let panels = self.panels.clone();
        div()
            .id("cover-lyric")
            .w_full()
            .pt_3()
            .h(if open { px(size * 2.7 + 12.) } else { px(12.) })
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
        assert!(sweep::busy(&[w.clone()], 1999.) && !sweep::busy(&[w], 2100.));
        assert!(is_rtl("نمشي معًا") && !is_rtl("Morning light"));
    }

    #[test]
    fn a_glide_lands_and_its_lines_spread() {
        let ease = Easing::cubic_bezier(0.86, 0., 0.2, 1.).unwrap();
        let at = Instant::now();
        let g = Glide { shift: 100., at, target: 5, up: true, stagger: 1., rows: (2, 8), ends: 0. };
        assert_eq!(g.offset(5, at, &ease), 100., "every line starts where it was");
        assert_eq!(g.offset(0, at, &ease), 0., "a line off screen takes no part");
        assert!(g.dur(3) < g.dur(7), "lines ahead of the motion arrive first");
        let later = at + Duration::from_millis(g.dur(8) as u64 + 1);
        assert_eq!(g.offset(8, later, &ease), 0.);
    }
}
