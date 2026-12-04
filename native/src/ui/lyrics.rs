//! The lyrics (`LyricsView.svelte`) and the line under the now-playing cover (`CoverLyric.svelte`).
//!
//! A synced lyric lights the line being sung and sweeps its words as they are sung, from a clock
//! run forward between mpv's position ticks ([`Playback::song_secs`]). Only then does it ask for
//! frames: line-synced lyrics move once a line, and the rest of the time this re-renders on the
//! ticks that change the line.

use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    div, point, prelude::*, px, relative, AnyElement, App, Context, ElementId, Entity, FontWeight,
    Hsla, Pixels, ScrollEvent, ScrollHandle, SharedString, Window,
};
use gpui_component::ActiveTheme as _;
use limusic_core::lyrics::{LyricLine, LyricWord, Lyrics};
use limusic_core::state::AppState;

use super::motion::{self, LINE_HOVER};
use super::widgets::*;
use super::{engine, Models, Panels};
use crate::i18n::t;
use crate::model::{NowLyrics, Playback};
use crate::theme;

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

/// How far through `w` the singer is at `ms`, 0 to 1.
fn progress(w: &LyricWord, ms: f64) -> f32 {
    let (start, end) = (w.start_ms as f64, w.end_ms as f64);
    if end <= start {
        return if ms >= start { 1. } else { 0. };
    }
    ((ms - start) / (end - start)).clamp(0., 1.) as f32
}

/// The line's words are being sung at `ms`: the sweep needs every frame.
fn sweeping(words: &[LyricWord], ms: f64) -> bool {
    match (words.first(), words.last()) {
        (Some(a), Some(b)) => ms >= a.start_ms as f64 - 50. && ms <= b.end_ms as f64 + 50.,
        _ => false,
    }
}

/// Text in a right-to-left script: its words run from the right.
fn is_rtl(s: &str) -> bool {
    s.chars().any(|c| matches!(c, '\u{0590}'..='\u{08FF}' | '\u{FB1D}'..='\u{FDFF}' | '\u{FE70}'..='\u{FEFF}'))
}

/// A word that fills with `lit` as it is sung: the dim word, and a lit copy over it clipped to the
/// part sung. A right-to-left word fills from the right.
// shortcut: a hard edge; the web UI feathers it over half an em, which needs a gradient text fill.
fn sweep_word(text: SharedString, fill: f32, rtl: bool, dim: Hsla, lit: Hsla) -> AnyElement {
    if fill <= 0. {
        return div().whitespace_nowrap().text_color(dim).child(text).into_any_element();
    }
    if fill >= 1. {
        return div().whitespace_nowrap().text_color(lit).child(text).into_any_element();
    }
    let copy = div().absolute().top_0().whitespace_nowrap().text_color(lit).child(text.clone());
    let clip = div().absolute().top_0().h_full().w(relative(fill)).overflow_hidden();
    let (copy, clip) =
        if rtl { (copy.right_0(), clip.right_0()) } else { (copy.left_0(), clip.left_0()) };
    div()
        .relative()
        .whitespace_nowrap()
        .text_color(dim)
        .child(text)
        .child(clip.child(copy))
        .into_any_element()
}

/// A run of words sweeping at `ms`, wrapping like the line would.
fn sweep(words: &[&LyricWord], ms: f64, size: f32, dim: Hsla, lit: Hsla) -> gpui::Div {
    let rtl = words.iter().any(|w| is_rtl(&w.text));
    div().flex().flex_wrap().when(rtl, |d| d.flex_row_reverse().justify_start()).children(
        words.iter().enumerate().map(|(i, w)| {
            // The gap after a word that ends with one, but none after the last.
            let gap = w.text.ends_with(' ') && i + 1 < words.len();
            div()
                .when(gap, |d| if rtl { d.ml(px(size * 0.26)) } else { d.mr(px(size * 0.26)) })
                .child(sweep_word(
                    w.text.trim_end().to_owned().into(),
                    progress(w, ms),
                    rtl,
                    dim,
                    lit,
                ))
        }),
    )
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

/// A glide from one scroll position to another (`glide` in the web UI, as one block).
struct Glide {
    from: Pixels,
    to: Pixels,
    at: Instant,
}

const GLIDE: Duration = Duration::from_millis(750);

/// `cubic-bezier(0.86, 0, 0.2, 1)`'s feel: slow out, fast through, slow in.
fn ease(t: f32) -> f32 {
    let t = t.clamp(0., 1.);
    if t < 0.5 {
        4. * t * t * t
    } else {
        1. - (-2. * t + 2.).powi(3) / 2.
    }
}

pub struct LyricsView {
    state: Arc<AppState>,
    playback: Entity<Playback>,
    lyrics: Entity<NowLyrics>,
    panels: Entity<Panels>,
    scroll: ScrollHandle,
    /// The line the view was last moved to, and what it was placed for (song, enlarged): a new
    /// song or a new size jumps instead of gliding.
    scrolled: Option<isize>,
    placed_for: Option<(String, bool, bool)>,
    /// What the last frame laid out: until it is these lyrics, a line's bounds are another
    /// layout's (the loading skeleton's), and aiming at them would miss.
    laid_out: Option<(String, bool, bool)>,
    glide: Option<Glide>,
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
            state,
            playback: models.playback.clone(),
            lyrics: models.lyrics.clone(),
            panels,
            scroll: ScrollHandle::new(),
            scrolled: None,
            placed_for: None,
            laid_out: None,
            glide: None,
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

    /// The scroll offset that puts line `i` a bit above the middle, where more of what is coming
    /// shows than of what has gone. None until the lines have been laid out once.
    fn target(&self, i: usize) -> Option<Pixels> {
        let view = self.scroll.bounds();
        let line = self.scroll.bounds_for_item(i)?;
        if view.size.height <= px(0.) {
            return None;
        }
        let y = line.top() - view.top() + line.size.height / 2. - view.size.height * 0.37;
        Some((-y).clamp(-self.scroll.max_offset().y, px(0.)))
    }

    /// Move the view to the line about to be sung: a jump on a new song, a glide after that.
    fn follow(&mut self, key: (String, bool, bool), to: isize, window: &mut Window) {
        let ready = self.laid_out.as_ref() == Some(&key);
        if self.placed_for.as_ref() != Some(&key) {
            self.placed_for = Some(key);
            self.scrolled = None;
            self.glide = None;
            self.scroll.set_offset(point(px(0.), px(0.)));
        }
        if to >= 0 && self.scrolled != Some(to) && Instant::now() >= self.hands_off_until {
            match self.target(to as usize).filter(|_| ready) {
                Some(y) => {
                    let from = self.scroll.offset().y;
                    if self.scrolled.is_none() {
                        self.scroll.set_offset(point(px(0.), y));
                    } else if (y - from).abs() >= px(1.) {
                        self.glide = Some(Glide { from, to: y, at: Instant::now() });
                    }
                    self.scrolled = Some(to);
                }
                // Not laid out yet: place it next frame.
                None => window.request_animation_frame(),
            }
        }
        if let Some(g) = &self.glide {
            let t = g.at.elapsed().as_secs_f32() / GLIDE.as_secs_f32();
            let y = g.from + (g.to - g.from) * ease(t);
            self.scroll.set_offset(point(px(0.), y));
            if t >= 1. {
                self.glide = None;
            } else {
                window.request_animation_frame();
            }
        }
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
        let (dim, lit) = sweep_colors(cx);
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
                // Auto-scroll waits three seconds after the user scrolls.
                this.hands_off_until = Instant::now() + Duration::from_secs(3);
                this.glide = None;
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
                // Theater moves the view into another column: place the line again there.
                self.follow((id.clone(), expanded, theater), scroll_to, window);
                self.laid_out = Some((id.clone(), expanded, theater));
                let size = if expanded { 30. } else { 20. };
                let view_h =
                    self.scroll.bounds().size.height.max(window.viewport_size().height * 0.5);
                let offset_ms = ly.offset_ms;
                let line_curve = motion::line_curve();
                let lines = ly.lines.iter().enumerate().map(|(i, line)| {
                    let i = i as isize;
                    let is_active = i == active;
                    let text = line.text.trim();
                    let rtl = is_rtl(text);
                    let words: Vec<&LyricWord> =
                        line.words.iter().flatten().filter(|w| !w.bg).collect();
                    let backing: Vec<&LyricWord> =
                        line.words.iter().flatten().filter(|w| w.bg).collect();
                    if is_active
                        && playing
                        && sweeping(line.words.as_deref().unwrap_or_default(), ms)
                    {
                        window.request_animation_frame();
                    }
                    // A worded line is drawn from its words, sung or not: the lead, then any
                    // background vocals as a quieter run under it. Its `text` runs the two together.
                    let content = if !words.is_empty() {
                        let lead = if is_active {
                            sweep(&words, ms, size, dim, lit).into_any_element()
                        } else {
                            div().child(joined(&words)).into_any_element()
                        };
                        div()
                            .flex()
                            .flex_col()
                            .child(lead)
                            .when(!backing.is_empty(), |d| {
                                let run = if is_active {
                                    sweep(&backing, ms, size * 0.72, dim, lit).into_any_element()
                                } else {
                                    div().child(joined(&backing)).into_any_element()
                                };
                                d.child(
                                    div()
                                        .py(px(size * 0.1))
                                        .text_size(px(size * 0.72))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .opacity(0.65)
                                        .child(run),
                                )
                            })
                            .into_any_element()
                    } else if text.is_empty() || text == "♪" {
                        // An instrumental break: a timed line with no words.
                        icon("MusicNote01Icon")
                            .size(px(size * 1.1))
                            .text_color(if is_active { fg } else { muted })
                            .into_any_element()
                    } else {
                        div().child(text.to_owned()).into_any_element()
                    };
                    let line_c = line.clone();
                    // Lit under the pointer as the web's line is: full colour and opacity, over
                    // its 500 ms. In place: this view is small and above the page (D24).
                    let id = ElementId::from(("line", i as usize));
                    let hover = motion::Hover::new(&id, window, cx);
                    let h = hover.follow("lit", LINE_HOVER, line_curve.clone(), false, window, cx);
                    let rest = if is_active {
                        1.
                    } else if i < active {
                        0.4
                    } else {
                        0.7
                    };
                    let el = div()
                        .id(id)
                        .w_full()
                        .when(expanded, |d| d.max_w(px(768.)).mx_auto())
                        .when(expanded, |d| d.py_3())
                        .when(!expanded, |d| d.py_2())
                        .flex()
                        .flex_col()
                        .when(rtl, |d| d.text_right())
                        .cursor_pointer()
                        .font_family(theme::heading())
                        .font_weight(FontWeight::BOLD)
                        .text_size(px(size))
                        .line_height(relative(1.375))
                        .text_color(if is_active { fg } else { motion::mix(muted, fg, h) })
                        // Past lines dim further than the ones to come.
                        .when(!is_active, |d| d.opacity(motion::lerp(rest, 1., h)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.hands_off_until = Instant::now();
                            this.seek(&line_c, offset_ms);
                            cx.notify();
                        }))
                        .child(content);
                    hover.track(el)
                });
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
                .text_size(px(if expanded { 20. } else { 15. }))
                .line_height(relative(1.625))
                .text_color(fg.opacity(0.9))
                .children(ly.lines.iter().map(|line| {
                    let text = line.text.trim();
                    if text.is_empty() {
                        div().h_4()
                    } else {
                        div()
                            .w_full()
                            .when(expanded, |d| d.max_w(px(768.)).mx_auto())
                            .when(is_rtl(text), |d| d.text_right())
                            .child(text.to_owned())
                    }
                }))
                .into_any_element(),
        };

        // shortcut: the attribution only; the source picker, translation, romanization and the
        // size control come with M3.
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
            drawn: (-2, false),
        }
    }
}

impl Render for CoverLyric {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let fg = cx.theme().foreground;
        let (dim, lit) = sweep_colors(cx);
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
        if playing && line.is_some_and(|l| sweeping(l.words.as_deref().unwrap_or_default(), ms)) {
            window.request_animation_frame();
        }
        let text = line.map(|l| l.text.trim()).unwrap_or_default();
        let content = match line {
            None => None,
            Some(_) if text.is_empty() || text == "♪" => {
                Some(icon("MusicNote01Icon").size(px(size * 1.1)).text_color(fg).into_any_element())
            }
            Some(_) if !words.is_empty() => {
                Some(sweep(&words, ms, size, dim, lit).line_clamp(2).into_any_element())
            }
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
        assert_eq!(progress(&w, 1500.), 0.5);
        assert_eq!(progress(&w, 0.), 0.);
        assert!(sweeping(&[w.clone()], 1999.) && !sweeping(&[w], 2100.));
        assert!(is_rtl("نمشي معًا") && !is_rtl("Morning light"));
        assert_eq!(ease(0.), 0.);
        assert_eq!(ease(1.), 1.);
    }
}
