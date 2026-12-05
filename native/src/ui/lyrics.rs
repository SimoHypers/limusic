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
    div, point, prelude::*, px, relative, Anchor, AnyElement, App, Context, Div, ElementId, Empty,
    Entity, FontWeight, Hsla, ScrollEvent, ScrollHandle, StyleRefinement, Window,
};
use gpui_base::Easing;
use gpui_component::button::ButtonVariants as _;
use gpui_component::popover::Popover;
use gpui_component::spinner::Spinner;
use gpui_component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _};
use limusic_core::lyrics::{LyricLine, LyricWord, Lyrics};
use limusic_core::state::AppState;

use super::motion::{self, LINE_HOVER};
use super::tracks::Hi;
use super::{engine, widgets, Models, Panels};
use crate::i18n::{t, tf};
use crate::model::{Answer, Kind, NowLyrics, Playback};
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
/// One step of the footer's timing nudge, a quarter of a second: under what anyone hears as early
/// (`STEP_MS` in LyricsSourcePicker.svelte).
const OFFSET_STEP_MS: i64 = 250;
/// The furthest a nudge goes either way (`MAX_OFFSET_MS`).
const OFFSET_MAX_MS: i64 = 15_000;

/// How every lyrics view draws, as the footer's switches left it. One entity (`Models::prefs`)
/// that the lyrics tab and the cover line both read, so a switch turned in one shows in the other.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Prefs {
    pub romanized: bool,
    pub translated: bool,
    pub size: f32,
}

impl Prefs {
    pub(super) fn load(db: &limusic_core::db::Db) -> Self {
        let size = db.get_setting(SIZE_KEY).and_then(|v| v.parse::<f32>().ok());
        Prefs {
            romanized: db.get_setting(ROMANIZED_KEY).as_deref() == Some("1"),
            translated: db.get_setting(TRANSLATED_KEY).as_deref() != Some("0"),
            size: size.map_or(1., clamped),
        }
    }
}

/// A size held to the range the web UI offers ([`SIZES`]): text never runs off either end
/// whatever a settings file says.
fn clamped(size: f32) -> f32 {
    size.clamp(SIZES[0], SIZES[SIZES.len() - 1])
}

/// The size a nudge lands on (`nudgeSize`): the nearest step of [`SIZES`], and the ends stay put
/// rather than wrap round.
fn nudged(size: f32, delta: isize) -> f32 {
    let at = SIZES
        .iter()
        .enumerate()
        .min_by(|(_, a), (_, b)| (*a - size).abs().total_cmp(&(*b - size).abs()))
        .map_or(0, |(i, _)| i) as isize;
    SIZES[(at + delta).clamp(0, SIZES.len() as isize - 1) as usize]
}

/// The nudge in seconds, its sign kept and two decimals (`offsetLabel`): `+0.25`.
fn offset_text(ms: i64) -> String {
    let secs = ms as f64 / 1000.;
    if ms > 0 {
        format!("+{secs:.2}")
    } else {
        format!("{secs:.2}")
    }
}

/// The nudge as the stepper shows it, in the reader's language: `+0.25 s`.
fn offset_label(ms: i64) -> String {
    tf("lyrics.timing_value", &[("value", &offset_text(ms))])
}

/// The offset a press lands on (`nudge`): a step from `at`, held inside [`OFFSET_MAX_MS`], and
/// `0` for a reset.
fn nudged_offset(at: i64, by: i64) -> i64 {
    if by == 0 {
        0
    } else {
        (at + by).clamp(-OFFSET_MAX_MS, OFFSET_MAX_MS)
    }
}

impl Kind {
    /// The pill's paint: the fill, the ink. The web's classes are the shape, but at 10px its own
    /// inks and washes left the label hard to read on the panel and on the row it highlights, so
    /// the ink is the strongest each kind has and the wash is a tint that stays a chip over both.
    fn ink(self, cx: &App) -> (Hsla, Hsla) {
        let theme = cx.theme();
        match self {
            Kind::Words => (theme.primary.opacity(0.16), theme.primary),
            Kind::Synced => (theme.foreground.opacity(0.12), theme.foreground),
            Kind::Plain | Kind::Instrumental => (theme.foreground.opacity(0.06), theme.foreground),
        }
    }

    fn label(self) -> &'static str {
        match self {
            Kind::Words => "lyrics.kind_words",
            Kind::Synced => "lyrics.kind_synced",
            Kind::Plain => "lyrics.kind_plain",
            Kind::Instrumental => "lyrics.instrumental",
        }
    }
}

/// The kind as the source picker shows it: the web's pill (`shrink-0 rounded-full px-2 py-0.5
/// text-[10px] font-semibold uppercase tracking-wide`), in the kind's own ink. GPUI has no letter
/// spacing, so no `tracking-wide`.
fn kind_pill(kind: Kind, cx: &App) -> Div {
    let (fill, ink) = kind.ink(cx);
    div()
        .flex_none()
        .rounded_full()
        .bg(fill)
        .px(px(8.))
        .py(px(2.))
        .text_size(px(10.))
        .line_height(px(12.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(ink)
        .child(t(kind.label()).to_uppercase())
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

/// How the words are drawn: lit in the foreground, unsung in the foreground 55% of the way to the
/// background, mixed in Oklab (`DIM` in lyricmotion.ts), both opaque.
fn ink(cx: &App) -> Ink {
    let theme = cx.theme();
    let dim = sweep::oklab_mix(theme.foreground, theme.background, 0.45);
    Ink::new(dim, theme.foreground, theme.is_dark(), motion::still(cx))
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

/// What the lines were laid out for: song, enlarged, theater, romanized, translated, size, width,
/// height.
/// Another layout places the line again with a jump.
type Placed = (String, bool, bool, bool, bool, u32, u32, u32);

pub struct LyricsView {
    state: Arc<AppState>,
    playback: Entity<Playback>,
    lyrics: Entity<NowLyrics>,
    panels: Entity<Panels>,
    prefs: Entity<Prefs>,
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
    /// What was last drawn, so a position tick that moves nothing re-renders nothing.
    drawn: (isize, isize, bool),
    /// The size stepper's popover, open while its trigger was the last thing clicked.
    size_open: bool,
    /// The source picker's popover, the same way.
    source_open: bool,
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
        cx.observe(&models.prefs, |_, _, cx| cx.notify()).detach();
        cx.observe(&panels, |_, _, cx| cx.notify()).detach();
        LyricsView {
            prefs: models.prefs.clone(),
            state,
            playback: models.playback.clone(),
            lyrics: models.lyrics.clone(),
            panels,
            scroll: ScrollHandle::new(),
            scrolled: None,
            placed_for: None,
            laid_out: None,
            glides: Vec::new(),
            // `SCROLL_EASE`: a slow start, a quick middle, a long settle.
            scroll_ease: Easing::cubic_bezier(0.86, 0., 0.2, 1.).expect("a valid curve"),
            hands_off_until: Instant::now(),
            drawn: (-2, -2, false),
            size_open: false,
            source_open: false,
        }
    }

    /// Romanized lines on or off (`toggle` in LyricsView.svelte), kept for the next song.
    fn set_romanized(&mut self, on: bool, cx: &mut Context<Self>) {
        self.prefs.update(cx, |p, cx| {
            p.romanized = on;
            cx.notify();
        });
        self.state.db.set_setting(ROMANIZED_KEY, if on { "1" } else { "0" });
    }

    /// Translated lines on or off (`toggle` in LyricsView.svelte), kept for the next song.
    fn set_translated(&mut self, on: bool, cx: &mut Context<Self>) {
        self.prefs.update(cx, |p, cx| {
            p.translated = on;
            cx.notify();
        });
        self.state.db.set_setting(TRANSLATED_KEY, if on { "1" } else { "0" });
    }

    /// The timing nudge (`nudge` in LyricsSourcePicker.svelte): a quarter second a step, held
    /// inside [`OFFSET_MAX_MS`], `by = 0` putting it back. The line on screen moves at once, and
    /// the engine stores the nudge behind it so it outlives the song.
    fn nudge(&mut self, by: i64, cx: &mut Context<Self>) {
        let lyrics = self.lyrics.clone();
        let (id, at, busy) = {
            let l = lyrics.read(cx);
            (l.id.clone(), l.lyrics.as_ref().map(|ly| ly.offset_ms), l.choosing.is_some())
        };
        if busy {
            return;
        }
        let Some(at) = at else { return };
        let ms = nudged_offset(at, by);
        if ms == at {
            return;
        }
        lyrics.update(cx, |l, cx| l.set_offset(ms, cx));
        let st = self.state.clone();
        engine(&st, move |st| {
            Box::pin(async move { limusic_core::lyrics::set_offset(&st, &id, ms).await })
        });
    }

    /// The source picker's choice (`choose` in LyricsSourcePicker.svelte): one provider's lyrics
    /// for this song, or `None` for Automatic.
    fn pick(&mut self, source: Option<String>, cx: &mut Context<Self>) {
        let Some(song) = self.playback.read(cx).now.clone() else { return };
        let lyrics = self.lyrics.clone();
        if lyrics.read(cx).choosing.is_some() {
            return;
        }
        let st = self.state.clone();
        lyrics.update(cx, |l, cx| l.choose(&st, &song, source, cx));
    }

    /// The source picker behind the footer's attribution (`LyricsSourcePicker.svelte`): every
    /// source in the user's order, the one on screen ticked, and the timing stepper under them.
    /// The list is local; a pick asks that one source for this song.
    fn source_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (fg, muted, border, primary) =
            (theme.foreground, theme.muted_foreground, theme.border, theme.primary);
        // Opening the picker is what asks: every provider's answer for this song, once per song
        // and provider (`refresh` in LyricsSourcePicker.svelte). This only draws while it's open.
        if let Some(song) = self.playback.read(cx).now.clone() {
            let st = self.state.clone();
            self.lyrics.update(cx, |l, cx| l.probe(&st, &song, cx));
        }
        let (pinned, showing, offset, synced, kind, choosing, answers) = {
            let l = self.lyrics.read(cx);
            let ly = l.lyrics.as_deref();
            (
                ly.is_some_and(|ly| ly.pinned),
                ly.map(|ly| (ly.provider.clone(), ly.source.clone(), ly.via.clone())),
                ly.map_or(0, |ly| ly.offset_ms),
                ly.is_some_and(|ly| ly.synced),
                ly.map(Kind::of),
                l.choosing.clone(),
                l.answers.clone(),
            )
        };
        let busy = choosing.is_some();
        // Automatic's mark: the wand in its tile (`MagicWand01Icon`).
        let tile = |lit: bool| {
            div()
                .size(px(32.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(theme::radius_lg())
                .bg(if lit { primary.opacity(0.12) } else { muted.opacity(0.5) })
                .child(widgets::icon("MagicWand01Icon").size(px(16.)).text_color(if lit {
                    primary
                } else {
                    fg.opacity(0.75)
                }))
        };
        // A provider's mark: the radio dot the web uses, filled for the one on screen.
        let dot = |on: bool| {
            div()
                .size(px(16.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .border_2()
                .border_color(if on { primary } else { muted.opacity(0.4) })
                .children(on.then(|| div().size(px(6.)).rounded_full().bg(primary)))
        };
        // One row: a mark, the name with a line under it, and what a click does (`next`; none
        // leaves the row alone).
        let choice = |cx: &mut Context<Self>,
                      id: String,
                      title: String,
                      sub: Option<String>,
                      lead: AnyElement,
                      trail: Option<AnyElement>,
                      on: bool,
                      dim: bool,
                      busy_row: bool,
                      next: Option<Option<String>>| {
            let dead = next.is_none() || busy;
            let click = next.filter(|_| !busy);
            div()
                .id(id)
                .flex()
                .w_full()
                .items_center()
                .gap_3()
                .px(px(10.))
                .py_2()
                .rounded(theme::radius_xl())
                .when(on, |d| d.bg(muted.opacity(0.5)))
                .when(!dead, |d| d.cursor_pointer().hover(move |s| s.bg(muted.opacity(0.5))))
                .child(lead)
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .child(
                            div()
                                .truncate()
                                .text_sm()
                                .text_color(if dim && !on { muted } else { fg })
                                .when(on, |d| d.font_weight(FontWeight::MEDIUM))
                                .child(title),
                        )
                        .children(
                            sub.map(|s| div().truncate().text_xs().text_color(muted).child(s)),
                        ),
                )
                .children(
                    busy_row
                        .then(|| Spinner::new().with_size(px(14.)).color(muted).into_any_element()),
                )
                .children(trail.filter(|_| !busy_row))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(next) = click.clone() {
                        this.pick(next, cx);
                    }
                }))
        };
        let auto = choice(
            cx,
            "lyrics-source-auto".to_owned(),
            t("lyrics.automatic"),
            Some(match (&showing, pinned) {
                (Some((_, source, _)), false) => {
                    tf("lyrics.automatic_showing", &[("source", source)])
                }
                _ => t("lyrics.automatic_hint"),
            }),
            tile(!pinned).into_any_element(),
            (!pinned).then(|| {
                widgets::icon("Tick02Icon")
                    .size(px(14.))
                    .flex_none()
                    .text_color(primary)
                    .into_any_element()
            }),
            !pinned,
            false,
            choosing.as_deref() == Some("auto"),
            (!pinned).then_some(None),
        );
        let mut rows = vec![auto];
        for p in limusic_core::lyrics::providers(&self.state) {
            let shown = showing.as_ref().is_some_and(|(provider, _, _)| provider == p.id);
            // Limusic says which provider it mirrored the lyric from (`via`).
            let via = showing
                .as_ref()
                .and_then(|(provider, _, via)| if provider == p.id { via.clone() } else { None });
            let title = match via {
                Some(via) => format!("{} · {}", p.name, tf("lyrics.via", &[("source", &via)])),
                None => p.name.to_owned(),
            };
            // The web badges a row from the answer it fetched (`hit`). A row still waiting, or
            // one whose provider has nothing, stays bare: a spinner per row would animate the
            // whole page for as long as the slowest provider takes (D23). The row on screen keeps
            // its pill from the lyrics themselves until its answer is in the table.
            let trail = match answers.get(p.id) {
                Some(Answer::Kind(k)) => Some(kind_pill(*k, cx).into_any_element()),
                Some(Answer::Asking | Answer::None) => None,
                None if shown => kind.map(|k| kind_pill(k, cx).into_any_element()),
                None => None,
            };
            rows.push(choice(
                cx,
                format!("lyrics-source-{}", p.id),
                title,
                None,
                dot(shown).into_any_element(),
                trail,
                shown,
                !p.on,
                choosing.as_deref() == Some(p.id),
                (!shown).then(|| Some(p.id.to_owned())),
            ));
        }
        let list = div()
            .id("lyrics-sources")
            .flex()
            .flex_col()
            .gap_0p5()
            .p(px(6.))
            .max_h(px(300.))
            .overflow_y_scroll()
            .children(rows);
        let timing = synced.then(|| {
            let step = |cx: &mut Context<Self>,
                        by: i64,
                        id: &'static str,
                        name: &'static str,
                        label: &'static str,
                        dead: bool| {
                widgets::button(id)
                    .custom(widgets::ghost(if dead { muted.opacity(0.4) } else { muted }, cx))
                    .icon(Icon::new(Hi(name)))
                    .with_size(px(14. / 0.75))
                    .size(px(28.))
                    .p_0()
                    .rounded_full()
                    .disabled(dead)
                    .tooltip(t(label))
                    .on_click(cx.listener(move |this, _, _, cx| this.nudge(by, cx)))
            };
            let stepper = div()
                .flex_none()
                .flex()
                .items_center()
                .rounded_full()
                .border_1()
                .border_color(border)
                .bg(muted.opacity(0.15))
                .child(step(
                    cx,
                    -OFFSET_STEP_MS,
                    "lyrics-timing-earlier",
                    "MinusSignIcon",
                    "lyrics.timing_earlier",
                    busy || offset <= -OFFSET_MAX_MS,
                ))
                .child(
                    div()
                        .w(px(56.))
                        .text_center()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .when(offset != 0, |d| d.text_color(primary))
                        .child(offset_label(offset)),
                )
                .child(step(
                    cx,
                    OFFSET_STEP_MS,
                    "lyrics-timing-later",
                    "PlusSignIcon",
                    "lyrics.timing_later",
                    busy || offset >= OFFSET_MAX_MS,
                ));
            div()
                .flex_none()
                .border_t_1()
                .border_color(border)
                .px_4()
                .py_3()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .child(
                            widgets::icon("Timer01Icon")
                                .size(px(16.))
                                .flex_none()
                                .text_color(muted),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .child(
                                    div()
                                        .text_sm()
                                        .font_weight(FontWeight::MEDIUM)
                                        .child(t("lyrics.timing")),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .line_height(relative(1.375))
                                        .text_color(muted)
                                        .child(t("lyrics.timing_hint")),
                                ),
                        ),
                )
                .child(div().flex().items_center().gap_2().child(stepper).child(step(
                    cx,
                    0,
                    "lyrics-timing-reset",
                    "ArrowTurnBackwardIcon",
                    "lyrics.timing_reset",
                    busy || offset == 0,
                )))
        });
        div()
            .flex()
            .flex_col()
            .text_color(fg)
            .child(
                div()
                    .flex_none()
                    .border_b_1()
                    .border_color(border)
                    .px_4()
                    .pt(px(14.))
                    .pb_3()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(t("lyrics.sources_title")),
                    )
                    .child(
                        div()
                            .mt_0p5()
                            .text_xs()
                            .line_height(relative(1.375))
                            .text_color(muted)
                            .child(t("lyrics.sources_hint")),
                    ),
            )
            .child(list)
            .children(timing)
            .into_any_element()
    }

    /// One step up or down the web's sizes (`nudgeSize`), kept the same way.
    fn step_size(&mut self, delta: isize, cx: &mut Context<Self>) {
        let size = nudged(self.prefs.read(cx).size, delta);
        if size != self.prefs.read(cx).size {
            self.prefs.update(cx, |p, cx| {
                p.size = size;
                cx.notify();
            });
            self.state.db.set_setting(SIZE_KEY, &size.to_string());
        }
    }

    /// The stepper behind the footer's font button (`Popover.Content`): `− 115% +`, the ends going
    /// dead rather than wrapping.
    fn size_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (border, muted) = (theme.border, theme.muted_foreground);
        let size = self.prefs.read(cx).size;
        let at_end = |delta: isize| nudged(size, delta) == size;
        let widen = |delta: isize,
                     id: &'static str,
                     name: &'static str,
                     label: &'static str,
                     cx: &mut Context<Self>| {
            let dead = at_end(delta);
            widgets::button(id)
                .custom(widgets::ghost(if dead { muted.opacity(0.4) } else { muted }, cx))
                .icon(Icon::new(Hi(name)))
                .with_size(px(14. / 0.75))
                .size(px(28.))
                .p_0()
                .rounded_full()
                .disabled(dead)
                .tooltip(t(label))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.step_size(delta, cx);
                    cx.notify();
                }))
        };
        let label = format!("{}%", (size * 100.).round() as i32);
        div()
            .flex()
            .items_center()
            .gap_3()
            .child(widgets::icon("TextFontIcon").size(px(16.)).text_color(muted))
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .child(t("lyrics.text_size")),
                    )
                    .child(
                        div()
                            .text_xs()
                            .line_height(relative(1.375))
                            .text_color(muted)
                            .child(t("lyrics.text_size_hint")),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .rounded_full()
                    .border_1()
                    .border_color(border)
                    .bg(muted.opacity(0.15))
                    .child(widen(
                        -1,
                        "lyrics-smaller",
                        "MinusSignIcon",
                        "lyrics.text_size_smaller",
                        cx,
                    ))
                    .child(
                        div()
                            .w(px(48.))
                            .text_center()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .child(label),
                    )
                    .child(widen(
                        1,
                        "lyrics-larger",
                        "PlusSignIcon",
                        "lyrics.text_size_larger",
                        cx,
                    )),
            )
            .into_any_element()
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
    /// after that. `geom` is None until the lines have been laid out for `key`.
    fn follow(
        &mut self,
        key: Placed,
        to: isize,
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
        // A bit above the middle, where more of what is coming shows than of what has gone.
        let max = f32::from(self.scroll.max_offset().y);
        let target = (0.37 * view_h - h / 2. - top).clamp(-max, 0.);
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
        let (fg, muted, border, primary) =
            (theme.foreground, theme.muted_foreground, theme.border, theme.primary);
        let skeleton = theme.muted;
        let dark = theme.is_dark();
        let ink = ink(cx);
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
        let view_handle = cx.entity().downgrade();
        let prefs = *self.prefs.read(cx);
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
            // The theater's column hides every scrollbar in it (`TheaterMode.svelte`): the
            // scroller still takes the wheel, but reserves no bar width, so nothing is drawn
            // beside the lines. The player's own tab keeps its bar.
            .when(theater, |d| d.scrollbar_width(px(0.)))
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
                        )
                        // The web's bordered pill under the hint (`LyricsView.svelte`'s
                        // `none_found` block): the way to the source picker when the song has
                        // nothing to show.
                        .child({
                            // The pill is its own trigger: with no lyrics the footer's source
                            // button is not drawn, so this popover is the only way in.
                            let handle = view_handle.clone();
                            let body = view_handle.clone();
                            let trigger = widgets::button("lyrics-find")
                                .custom(widgets::ghost(fg, cx))
                                .icon(Icon::new(Hi("Search01Icon")))
                                .child(div().text_xs().child(t("lyrics.find")))
                                .with_size(px(14. / 0.75))
                                .h_7()
                                .px_3()
                                .gap_1p5()
                                .rounded_full()
                                .border_1()
                                .border_color(border)
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(fg)
                                .mt_2();
                            Popover::new("lyrics-find-menu")
                                .anchor(Anchor::BottomLeft)
                                .open(self.source_open)
                                .on_open_change(move |open, _, cx| {
                                    let is_open = *open;
                                    let _ = handle.update(cx, |this, cx| {
                                        this.source_open = is_open;
                                        cx.notify();
                                    });
                                })
                                .trigger(trigger)
                                .w(px(300.))
                                .p_0()
                                .rounded(theme::radius_xl())
                                .content(move |_, _, cx| {
                                    body.update(cx, |this, cx| this.source_panel(cx))
                                        .unwrap_or_else(|_| Empty.into_any_element())
                                })
                        }),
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
                let n = ly.lines.len();
                // Theater moves the view into another column, and the size, the width and the
                // romanized or translated lines move every line: place the line again there.
                let view = self.scroll.bounds().size;
                let width = f32::from(view.width).round() as u32;
                // The height too: the line lands at 37% of it.
                let height = f32::from(view.height).round() as u32;
                let size_key = (prefs.size * 100.).round() as u32;
                let key =
                    (id.clone(), expanded, theater, show_rom, show_tr, size_key, width, height);
                let geom = self.geometry(n).filter(|_| self.laid_out.as_ref() == Some(&key));
                self.follow(key.clone(), scroll_to, geom.as_deref(), window, cx);
                self.laid_out = Some(key);
                let dy = self.offsets(geom.as_deref(), n);
                if !self.glides.is_empty() {
                    window.request_animation_frame();
                }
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
                // The line's own size (`text-[1.25em]`, enlarged `1.875em`, theater on a window
                // 1536px or wider `2.25em`, read from the sofa) and row height (`leading-snug`).
                let sofa = theater && f32::from(window.viewport_size().width) >= 1536.;
                let fs = if sofa {
                    36.
                } else if expanded {
                    30.
                } else {
                    20.
                } * prefs.size;
                let mut lines = Vec::with_capacity(n + 1);
                for (ix, line) in ly.lines.iter().enumerate() {
                    let i = ix as isize;
                    let is_active = i == active || i == lingering;
                    // A held note's halo stays a line longer than the sweep, so the note it ends a
                    // line on lets go of its glow after the next line has started.
                    let glow = is_active || i == active - 1;
                    let v = voice.as_ref().and_then(|v| v.get(ix)).copied().unwrap_or_default();
                    let text = line.text.trim();
                    let all_words = line.words.as_deref().unwrap_or_default();
                    let words: Vec<&LyricWord> = all_words.iter().filter(|w| !w.bg).collect();
                    let backing: Vec<&LyricWord> = all_words.iter().filter(|w| w.bg).collect();
                    let rom_all = line.romanized_words.as_deref().unwrap_or_default();
                    let rom_words: Vec<&LyricWord> = rom_all.iter().collect();
                    if playing
                        && glow
                        && (sweep::busy(all_words, ms) || show_rom && sweep::busy(rom_all, ms))
                    {
                        window.request_animation_frame();
                    }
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
                    let far = v.far;
                    let right = far || is_rtl(text);
                    let color = motion::mix(muted, fg, lit_t);
                    let block = |full: f32, leading: f32| {
                        let font = sweep::quantize(full * k);
                        div()
                            .w(relative(font / full))
                            .when(right, |d| d.ml_auto().text_right())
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
                    if !words.is_empty() {
                        col = col.child(block(fs, 1.375).child(sweep::run(
                            &words,
                            ms,
                            is_active,
                            glow,
                            FontWeight::BOLD,
                            &ink,
                        )));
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
                                .child(sweep::note(fs * 1.1, color, k, since, &ink)),
                        );
                    } else if backing.is_empty() {
                        col = col.child(block(fs, 1.375).child(text.to_owned()));
                    }
                    if !backing.is_empty() {
                        // Background vocals: a quieter line of their own under the lead they
                        // answer, on their own timings.
                        let s = fs * 0.72;
                        col = col.child(
                            block(s, 1.375)
                                .py(px(s * 0.1))
                                .font_weight(FontWeight::SEMIBOLD)
                                .opacity(0.65)
                                .child(sweep::run(
                                    &backing,
                                    ms,
                                    is_active,
                                    glow,
                                    FontWeight::SEMIBOLD,
                                    &ink,
                                )),
                        );
                    }
                    if let Some(r) = line.romanized.as_deref().filter(|_| show_rom) {
                        let s = (fs * 0.62).max(11.);
                        let reading = block(s, 1.375).mt(px(2.)).font_weight(FontWeight::SEMIBOLD);
                        col = col.child(if rom_words.is_empty() {
                            reading.child(r.to_owned())
                        } else {
                            reading.child(sweep::run(
                                &rom_words,
                                ms,
                                is_active,
                                glow,
                                FontWeight::SEMIBOLD,
                                &ink,
                            ))
                        });
                    }
                    if let Some(tr) = line.translation.as_deref().filter(|_| show_tr) {
                        // The size switch's 14 px (`text-sm`), scaled with the line.
                        col = col.child(
                            block(14. * prefs.size, 20. / 14.)
                                .mt_1()
                                .font_weight(FontWeight::NORMAL)
                                .italic()
                                .opacity(0.8)
                                .child(tr.to_owned()),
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
                        .text_color(color)
                        // Past lines dim further than the ones to come.
                        .opacity(motion::lerp(rest, 1., lit_t))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.hands_off_until = Instant::now();
                            this.seek(&line_c, offset_ms);
                            cx.notify();
                        }))
                        .child(col);
                    lines.push(
                        div()
                            .w_full()
                            .when(expanded, |d| d.max_w(px(768.)).mx_auto())
                            .child(hover.track(moving)),
                    );
                }
                scroller
                    .flex()
                    .flex_col()
                    .children(lines)
                    // Room under the last line (`pb-[55vh]`), so it too can come up to where the
                    // eye is.
                    .child(div().flex_none().h(window.viewport_size().height * 0.55))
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

        // The footer (`LyricsView.svelte`): the source, then the controls that have something to
        // act on in these lyrics. The size sits behind one icon, as on the web, because the side
        // panel is narrow.
        let can_translate =
            lyrics.as_ref().is_some_and(|ly| ly.lines.iter().any(|l| l.translation.is_some()));
        let can_romanize =
            lyrics.as_ref().is_some_and(|ly| ly.lines.iter().any(|l| l.romanized.is_some()));
        let can_resize = lyrics.as_ref().is_some_and(|ly| !ly.instrumental);
        // The source the panel names, and the nudge it holds: `None` before any lyrics, where the
        // picker still opens, for a song nothing was found for (`find` in LyricsView.svelte).
        let attribution = lyrics.as_ref().map(|ly| ly.source.clone());
        let lyrics_here = attribution.is_some();
        let pinned = lyrics.as_ref().is_some_and(|ly| ly.pinned);
        let offset = lyrics.as_ref().map_or(0, |ly| ly.offset_ms);
        let view = cx.entity().downgrade();
        let footer = (has_song && !loading).then(|| {
            // One switch per kind of line these lyrics carry (`prefToggle`): lit in the accent
            // while on, muted while off.
            let pill = |id: &'static str,
                        name: &'static str,
                        on: bool,
                        label: String,
                        hint: String,
                        set: fn(&mut Self, bool, &mut Context<Self>)| {
                let color = if on { primary } else { muted };
                let at = view.clone();
                widgets::button(id)
                    .custom(widgets::ghost(color, cx))
                    .icon(Icon::new(Hi(name)))
                    .child(div().text_xs().child(label))
                    .with_size(px(14. / 0.75))
                    .h_6()
                    .px_2()
                    .gap_1()
                    .flex_none()
                    .rounded_full()
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .tooltip(hint)
                    .on_click(move |_, _, cx| {
                        let _ = at.update(cx, |this, cx| {
                            set(this, !on, cx);
                            cx.notify();
                        });
                    })
            };
            let translate = can_translate.then(|| {
                pill(
                    "lyrics-translate",
                    "TranslateIcon",
                    prefs.translated,
                    t("lyrics.translation"),
                    t("lyrics.translation_hint"),
                    Self::set_translated,
                )
            });
            let romanize = can_romanize.then(|| {
                pill(
                    "lyrics-romanize",
                    "CharacterPhoneticIcon",
                    prefs.romanized,
                    t("lyrics.romanize"),
                    t("lyrics.romanize_hint"),
                    Self::set_romanized,
                )
            });
            // The source is the switch (#23): the attribution opens the source picker, with the
            // timing stepper under it. A pick or a nudge is marked the way the web marks them.
            let source = lyrics_here.then(|| {
                let label = attribution.clone().unwrap_or_else(|| t("lyrics.find"));
                // An inline pill inside a flexible, left-aligned wrapper, as the web's trigger
                // is: the button itself must not stretch, or its label centres on the whole row.
                let trigger = widgets::button("lyrics-source")
                    .custom(widgets::ghost(muted, cx))
                    .min_w_0()
                    .justify_start()
                    .h_6()
                    .pl_2()
                    .pr_1p5()
                    .gap_1p5()
                    .rounded_full()
                    .tooltip(if pinned { t("lyrics.chosen") } else { label.clone() })
                    .children(
                        (!lyrics_here)
                            .then(|| widgets::icon("Search01Icon").size(px(14.)).flex_none()),
                    )
                    .child(div().min_w_0().truncate().child(label))
                    .children(pinned.then(|| {
                        widgets::icon("PinIcon").size(px(12.)).flex_none().text_color(primary)
                    }))
                    .children((offset != 0).then(|| {
                        div()
                            .flex_none()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(primary)
                            .child(offset_label(offset))
                    }))
                    .child(
                        widgets::icon("ArrowUp01Icon").size(px(12.)).flex_none().text_color(muted),
                    );
                let picker = cx.entity().downgrade();
                let handle = picker.clone();
                Popover::new("lyrics-source-menu")
                    .anchor(Anchor::TopLeft)
                    .open(self.source_open)
                    .on_open_change(move |open, _, cx| {
                        let is_open = *open;
                        let _ = handle.update(cx, |this, cx| {
                            this.source_open = is_open;
                            cx.notify();
                        });
                    })
                    .trigger(trigger)
                    .trigger_style(StyleRefinement::default().min_w_0())
                    .w(px(300.))
                    .p_0()
                    .rounded(theme::radius_xl())
                    .content(move |_, _, cx| {
                        picker
                            .update(cx, |this, cx| this.source_panel(cx))
                            .unwrap_or_else(|_| Empty.into_any_element())
                    })
                    .into_any_element()
            });
            let resize = can_resize.then(|| {
                let color = if (prefs.size - 1.).abs() > f32::EPSILON { primary } else { muted };
                let trigger = widgets::button("lyrics-size")
                    .custom(widgets::ghost(color, cx))
                    .icon(Icon::new(Hi("TextFontIcon")))
                    .with_size(px(14. / 0.75))
                    .size(px(24.))
                    .p_0()
                    .flex_none()
                    .rounded_full()
                    .tooltip(t("lyrics.text_size_hint"));
                let panel = view.clone();
                Popover::new("lyrics-size-menu")
                    .anchor(Anchor::TopRight)
                    .open(self.size_open)
                    .on_open_change(move |open, _, cx| {
                        let open = *open;
                        let _ = view.update(cx, |this, cx| {
                            this.size_open = open;
                            cx.notify();
                        });
                    })
                    .trigger(trigger)
                    .w(px(288.))
                    .p_3()
                    .rounded(theme::radius_xl())
                    .content(move |_, _, cx| {
                        panel
                            .update(cx, |this, cx| this.size_panel(cx))
                            .unwrap_or_else(|_| Empty.into_any_element())
                    })
                    .into_any_element()
            });
            div()
                .flex_none()
                .mt_3()
                .px_4()
                .pt_2()
                .pb_1p5()
                .border_t_1()
                .border_color(border.opacity(0.6))
                .flex()
                .items_center()
                .gap_1()
                .text_xs()
                .text_color(muted)
                .children(source.map(|s| div().flex_1().min_w_0().child(s)))
                .children(translate)
                .children(romanize)
                .children(resize)
        });
        div().size_full().flex().flex_col().child(body).children(footer)
    }
}

/// A reading with no timings of its own (only Apple's is timed) shares the line's sung span out
/// by length, so a romanized line still sweeps (`words` in CoverLyric.svelte).
fn spread(roman: &str, sung: &[&LyricWord]) -> Vec<LyricWord> {
    let (Some(first), Some(last)) = (sung.first(), sung.last()) else { return Vec::new() };
    let parts: Vec<&str> = roman.split_whitespace().collect();
    let total: u64 = parts.iter().map(|p| p.chars().count() as u64).sum();
    if total == 0 {
        return Vec::new();
    }
    let span = last.end_ms.saturating_sub(first.start_ms);
    let per = span as f64 / total as f64;
    let mut at = first.start_ms as f64;
    parts
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let start_ms = at.round() as u64;
            at += p.chars().count() as f64 * per;
            LyricWord {
                text: if i + 1 < parts.len() { format!("{p} ") } else { (*p).to_owned() },
                start_ms,
                end_ms: at.round() as u64,
                bg: false,
            }
        })
        .collect()
}

/// The line being sung, under the now-playing cover. Clicking it opens the enlarged lyrics.
pub struct CoverLyric {
    playback: Entity<Playback>,
    lyrics: Entity<NowLyrics>,
    panels: Entity<Panels>,
    prefs: Entity<Prefs>,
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
        cx.observe(&models.prefs, |_, _, cx| cx.notify()).detach();
        CoverLyric {
            playback: models.playback.clone(),
            lyrics: models.lyrics.clone(),
            panels,
            prefs: models.prefs.clone(),
            drawn: (-2, false),
        }
    }
}

impl Render for CoverLyric {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let fg: Hsla = cx.theme().foreground;
        let ink = ink(cx);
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
        // Background vocals stay in the lyrics tab: here they'd read as part of the lead line.
        // A line that is nothing but them sweeps them, or it would show flat.
        let all = line.and_then(|l| l.words.as_deref()).unwrap_or_default();
        let lead: Vec<&LyricWord> = all.iter().filter(|w| !w.bg).collect();
        let sung: Vec<&LyricWord> = if lead.is_empty() { all.iter().collect() } else { lead };
        // The reading, under the lyrics tab's own switch and from the same answer's `romanized`
        // lines, so the two never disagree. The slot holds one script, not both.
        let roman = line
            .and_then(|l| l.romanized.as_deref())
            .map(str::trim)
            .filter(|_| self.prefs.read(cx).romanized)
            .filter(|r| !r.is_empty());
        let read: Vec<LyricWord> = match roman {
            Some(r) => {
                let rom = line.and_then(|l| l.romanized_words.as_deref()).unwrap_or_default();
                let lead: Vec<LyricWord> = rom.iter().filter(|w| !w.bg).cloned().collect();
                if !lead.is_empty() {
                    lead
                } else if rom.is_empty() {
                    spread(r, &sung)
                } else {
                    rom.to_vec()
                }
            }
            None => Vec::new(),
        };
        let words: Vec<&LyricWord> = if roman.is_some() { read.iter().collect() } else { sung };
        if playing && (sweep::busy(all, ms) || roman.is_some() && sweep::busy(&read, ms)) {
            window.request_animation_frame();
        }
        let text = line.map(|l| l.text.trim()).unwrap_or_default();
        let text = if text == "♪" { "" } else { text };
        let whole = roman.unwrap_or(text);
        let content = match lyric {
            None => None,
            Some(_) if !words.is_empty() => Some(
                div()
                    .line_clamp(2)
                    .child(sweep::run(&words, ms, true, true, FontWeight::SEMIBOLD, &ink))
                    .into_any_element(),
            ),
            Some(_) if !whole.is_empty() => {
                Some(div().line_clamp(2).text_color(fg).child(whole.to_owned()).into_any_element())
            }
            // Before the first line and in a break, a pulsing note, so an intro reads as neither
            // a song without lyrics nor lyrics still loading.
            Some(_) => {
                if playing && !ink.still {
                    window.request_animation_frame();
                }
                let since = ms - line.and_then(|l| l.time_ms).unwrap_or(0) as f64;
                Some(sweep::note(size * 1.1, fg, 1., Some(since), &ink).into_any_element())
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
    fn a_size_stays_inside_the_web_range() {
        assert_eq!(clamped(0.4), SIZES[0]);
        assert_eq!(clamped(3.), SIZES[SIZES.len() - 1]);
        assert_eq!(clamped(1.15), 1.15);
        assert_eq!(nudged(1., 1), 1.15);
        assert_eq!(nudged(1., -1), 0.85);
        assert_eq!(nudged(SIZES[0], -1), SIZES[0], "the smallest stays put");
        assert_eq!(nudged(SIZES[SIZES.len() - 1], 1), 1.5, "the largest stays put");
        assert_eq!(nudged(1.2, 1), 1.3, "a size from nowhere steps from the nearest");
        assert_eq!(nudged(1.2, -1), 1.);
    }

    #[test]
    fn a_nudge_steps_a_quarter_second_inside_fifteen() {
        assert_eq!(nudged_offset(0, OFFSET_STEP_MS), 250);
        assert_eq!(nudged_offset(250, -OFFSET_STEP_MS), 0);
        assert_eq!(nudged_offset(14_900, OFFSET_STEP_MS), OFFSET_MAX_MS, "the end holds");
        assert_eq!(nudged_offset(-14_900, -OFFSET_STEP_MS), -OFFSET_MAX_MS);
        assert_eq!(nudged_offset(750, 0), 0, "a press on reset puts it back");
        assert_eq!(offset_text(250), "+0.25");
        assert_eq!(offset_text(-1500), "-1.50");
        assert_eq!(offset_text(0), "0.00");
    }

    #[test]
    fn a_lyric_is_named_by_what_it_carries() {
        let plain = Lyrics { lines: vec![line(None)], ..Default::default() };
        assert_eq!(Kind::of(&plain), Kind::Plain, "no timing is plain text");
        let timed = Lyrics { synced: true, lines: vec![line(Some(1000))], ..Default::default() };
        assert_eq!(Kind::of(&timed), Kind::Synced, "timed lines, no word timing");
        let mut worded = timed.clone();
        worded.lines[0].words =
            Some(vec![LyricWord { text: "x".into(), start_ms: 1000, end_ms: 2000, bg: false }]);
        assert_eq!(Kind::of(&worded), Kind::Words, "a timed word names it");
        // An empty word list is no word timing (the web checks `length`).
        let mut empty = timed.clone();
        empty.lines[0].words = Some(Vec::new());
        assert_eq!(Kind::of(&empty), Kind::Synced);
        let instrumental = Lyrics { instrumental: true, lines: vec![], ..Default::default() };
        assert_eq!(Kind::of(&instrumental), Kind::Instrumental, "instrumental outranks the rest");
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
    fn a_reading_without_timings_sweeps_over_the_sung_span() {
        let sung = [LyricWord { text: "か".into(), start_ms: 1000, end_ms: 3000, bg: false }];
        let refs: Vec<&LyricWord> = sung.iter().collect();
        let read = spread("ka ki ku ke", &refs);
        assert_eq!(read.len(), 4);
        assert_eq!((read[0].start_ms, read[3].end_ms), (1000, 3000));
        assert!(read.windows(2).all(|w| w[0].end_ms == w[1].start_ms));
        assert_eq!(read[0].text, "ka ");
        assert_eq!(read[3].text, "ke");
        assert!(spread("ka", &[]).is_empty(), "nothing sung, nothing to share out");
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
