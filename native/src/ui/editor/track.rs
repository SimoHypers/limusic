//! The word track under the stage (`LyricTimeline.svelte`): a ruler, a block per timed word in
//! its voice's lane, grips on each block's edges, the taps of the pass in progress, and the song
//! map, a strip of the whole song with every line on it.
//!
//! A word held on the track (`Hold`) keeps the track at the scale it had when it was taken: the
//! track's span comes from the line's own times, so a span that followed the drag rescaled the
//! track under the pointer and the word ran away from it.

use gpui::{
    canvas, div, prelude::*, px, relative, AnyElement, App, BoxShadow, Context, CursorStyle,
    DragMoveEvent, FontWeight, MouseButton, MouseDownEvent, Pixels, Render, SharedString, Window,
};
use gpui_component::ActiveTheme as _;

use super::model::{self, Edge, Line, Ms, Range, Word};
use super::{Editor, Spot};
use crate::i18n::{t, tf};
use crate::theme;

/// A word's edge or the whole word, held by the pointer: the drag's payload.
#[derive(Clone, Copy, Debug)]
pub(super) struct Grip;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum GripKind {
    Start,
    End,
    Move,
}

/// How near, in pixels, an edge comes to its neighbour's before it lands on it.
const SNAP_PX: f32 = 7.;

/// A word taken on the track, from the press until it is let go.
pub(super) struct Hold {
    pub line: u32,
    pub word: usize,
    pub kind: GripKind,
    /// The line's words when it was taken: every step of the drag starts from these.
    base: Vec<Word>,
    /// The track's span when it was taken, kept until it is let go.
    pub range: Range,
    /// Where the pointer was in the part it took (its start, or the edge), in song ms: the word
    /// moves by what the pointer moves, never jumping to it.
    offset: f64,
    /// Song ms in `SNAP_PX` at the track's scale.
    snap_ms: f64,
    /// It moved: the drag started.
    pub moved: bool,
}

impl Hold {
    /// The words with the held part at pointer time `t`, landing on a neighbour's edge (or where
    /// it was taken from) when it comes within a few pixels of it.
    pub fn apply(&self, t: f64, max: Ms) -> Vec<Word> {
        let (w, k) = (&self.base, self.word);
        let at = t - self.offset;
        let voice = model::voice_of(w, w[k].bg);
        let pos = voice.iter().position(|&v| v == k);
        let prev = pos.and_then(|p| p.checked_sub(1)).map(|p| voice[p]).filter(|&p| w[p].timed());
        let next = pos.and_then(|p| voice.get(p + 1).copied()).filter(|&n| w[n].timed());
        let near =
            |a: f64, to: Option<Ms>| to.map(|x| x as f64).filter(|x| (a - x).abs() <= self.snap_ms);
        match self.kind {
            GripKind::Start => {
                let to = near(at, prev.and_then(|p| w[p].end)).unwrap_or(at);
                model::move_edge(w, k, Edge::Start, to, max)
            }
            GripKind::End => {
                let to = near(at, next.and_then(|n| w[n].start)).unwrap_or(at);
                model::move_edge(w, k, Edge::End, to, max)
            }
            GripKind::Move => {
                let len = w[k].end.unwrap_or(0).saturating_sub(w[k].start.unwrap_or(0)) as f64;
                let to = near(at, w[k].start)
                    .or_else(|| near(at, prev.and_then(|p| w[p].end)))
                    .or_else(|| near(at + len, next.and_then(|n| w[n].start)).map(|e| e - len))
                    .unwrap_or(at);
                model::move_word(w, k, to, max)
            }
        }
    }
}

/// What a drag draws under the pointer: nothing, the block itself moves.
struct Ghost;

impl Render for Ghost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        gpui::Empty
    }
}

/// "0:16.63": minutes, seconds and hundredths.
pub(super) fn stamp(ms: Ms) -> String {
    let cs = ms / 10;
    format!("{}:{:02}.{:02}", cs / 6000, (cs / 100) % 60, cs % 100)
}

/// "0.42 s"
pub(super) fn length(ms: Ms) -> String {
    tf("lyrics_editor.seconds", &[("value", &format!("{:.2}", ms as f64 / 1000.))])
}

const LANE_H: f32 = 64.;
const TWO_LANES_H: f32 = 88.;

impl Editor {
    /// The span the track shows: the held word's, while one is held.
    pub(super) fn track_range(&self, cx: &App) -> Option<Range> {
        let cur = self.lines.get(self.cur)?.id;
        match &self.hold {
            Some(h) if h.line == cur => Some(h.range),
            _ => self.range(cx),
        }
    }

    /// A word block or one of its edges pressed: the word is picked and held.
    fn press(&mut self, k: usize, kind: GripKind, x: Pixels, cx: &mut Context<Self>) {
        let (Some(s), Some(line)) = (self.spot.get(), self.lines.get(self.cur)) else { return };
        let Some(w) = line.words.get(k) else { return };
        let from = match kind {
            GripKind::End => w.end,
            GripKind::Start | GripKind::Move => w.start,
        };
        let Some(from) = from else { return };
        let ppm = f64::from(s.px_per_ms()).max(1e-6);
        self.hold = Some(Hold {
            line: line.id,
            word: k,
            kind,
            base: line.words.clone(),
            range: Range { start: s.start.round() as Ms, end: s.end.round() as Ms },
            offset: s.ms_at(x) - from as f64,
            snap_ms: f64::from(SNAP_PX) / ppm,
            moved: false,
        });
        self.picked = Some(k);
        cx.notify();
    }

    /// The press became a drag: one undo step for all of it.
    fn lift(&mut self, cx: &mut Context<Self>) {
        self.snapshot();
        if let Some(h) = self.hold.as_mut() {
            h.moved = true;
        }
        cx.notify();
    }

    /// Let go: the track takes the line's span again.
    fn let_go(&mut self, cx: &mut Context<Self>) {
        if self.hold.take().is_some() {
            cx.notify();
        }
    }

    /// The track for the line on the stage over `range`.
    pub(super) fn word_track(
        &mut self,
        line: &Line,
        range: Range,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let (fg, muted, primary, border) =
            (theme.foreground, theme.muted_foreground, theme.primary, theme.border);
        let span = (range.end - range.start).max(1) as f32;
        let frac = |ms: Ms| (ms.saturating_sub(range.start) as f32 / span).clamp(0., 1.);
        let lanes = model::two_voices(&line.words);
        let h = if lanes { TWO_LANES_H } else { LANE_H };
        let me = cx.entity().downgrade();
        let ppm = self.spot.get().map(|s| s.px_per_ms()).unwrap_or(0.);

        // The ruler: a tick every half second, a time every second (every two when tight).
        let label_every = if ppm > 0. && ppm * 1000. < 56. { 2000 } else { 1000 };
        let mut ruler = div().relative().h(px(16.)).text_size(px(10.5)).text_color(muted);
        let first = range.start.div_ceil(500) * 500;
        for at in (first..=range.end).step_by(500) {
            let labelled = at % label_every == 0;
            ruler = ruler.child(
                div()
                    .absolute()
                    .bottom_0()
                    .left(relative(frac(at)))
                    .w(px(1.))
                    .h(px(if labelled { 6. } else { 3. }))
                    .bg(if labelled { muted.opacity(0.7) } else { border }),
            );
            if labelled && frac(at) < 0.97 {
                ruler = ruler.child(
                    div()
                        .absolute()
                        .top_0()
                        .left(relative(frac(at)))
                        .ml(px(4.))
                        .child(clock_label(at)),
                );
            }
        }

        // Before the line starts and after it ends: lead-in and lead-out, shaded.
        let (ls, le) = (
            model::start_of(line).unwrap_or(range.start),
            model::line_end(line).unwrap_or(range.end),
        );
        let shade = fg.opacity(0.035);
        let pads = [
            div().absolute().top_0().bottom_0().left_0().w(relative(frac(ls))).bg(shade),
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .right_0()
                .w(relative(1. - frac(le.max(ls))))
                .bg(shade),
        ];

        let (lit, picked) = (self.lit, self.picked);
        let held = self.hold.as_ref().filter(|h| h.line == line.id && h.moved);
        let held_word = held.map(|h| (h.word, h.kind));
        let mut blocks = Vec::new();
        let mut lifted = None;
        for (k, w) in line.words.iter().enumerate() {
            let (Some(s), Some(e)) = (w.start, w.end) else { continue };
            let left = frac(s);
            let width = (frac(e) - left).max(0.002);
            let wide_px = width * span * ppm;
            let on = picked == Some(k);
            let playing = lit.contains(&Some(k));
            let moving = held_word == Some((k, GripKind::Move));
            let label = if on && wide_px > 96. {
                format!("{} · {}", w.label(), length(e - s))
            } else {
                w.label().to_string()
            };
            let lane = |d: gpui::Stateful<gpui::Div>| {
                if !lanes {
                    d.top(px(10.)).bottom(px(10.))
                } else if w.bg {
                    d.bottom(px(8.)).h(px(28.))
                } else {
                    d.top(px(8.)).h(px(36.))
                }
            };
            let id = line.id;
            let edge = |kind: GripKind| {
                let (me, me2) = (me.clone(), me.clone());
                let left_side = kind == GripKind::Start;
                let grabbed = held_word == Some((k, kind));
                div()
                    .id(SharedString::from(format!("edge-{id}-{k}-{left_side}")))
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .w(px(12.))
                    .when(left_side, |d| d.left(px(-2.)))
                    .when(!left_side, |d| d.right(px(-2.)))
                    .cursor(CursorStyle::ResizeLeftRight)
                    .occlude()
                    .on_mouse_down(MouseButton::Left, move |ev: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        let _ = me.update(cx, |e, cx| e.press(k, kind, ev.position.x, cx));
                    })
                    .child(
                        div()
                            .absolute()
                            .top(px(10.))
                            .bottom(px(10.))
                            .w(px(3.))
                            .rounded_full()
                            .when(left_side, |d| d.left(px(4.)))
                            .when(!left_side, |d| d.right(px(4.)))
                            .bg(if grabbed || moving {
                                theme.primary_foreground
                            } else if on {
                                primary
                            } else {
                                fg.opacity(0.3)
                            }),
                    )
                    .on_drag(Grip, move |_, _, _, cx| {
                        let _ = me2.update(cx, |e, cx| e.lift(cx));
                        cx.new(|_| Ghost)
                    })
            };
            let (bg, ink, rim) = if moving {
                (primary, theme.primary_foreground, primary)
            } else if playing {
                (primary.opacity(0.28), fg, primary.opacity(0.6))
            } else if on {
                (primary.opacity(0.14), fg, primary)
            } else {
                (theme.background, fg, border)
            };
            let (me2, me3, me4) = (me.clone(), me.clone(), me.clone());
            let block = lane(
                div()
                    .id(SharedString::from(format!("word-{id}-{k}")))
                    .absolute()
                    .left(relative(left))
                    .w(relative(width))
                    .flex()
                    .items_center()
                    .justify_center()
                    .overflow_hidden()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(rim)
                    .bg(bg)
                    .when(moving, |d| {
                        d.shadow(vec![BoxShadow {
                            color: gpui::black().opacity(0.25),
                            offset: gpui::point(px(0.), px(4.)),
                            blur_radius: px(12.),
                            spread_radius: px(0.),
                            inset: false,
                        }])
                    })
                    .text_size(px(12.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(ink)
                    .when(w.bg, |d| d.italic())
                    .cursor(if moving { CursorStyle::ClosedHand } else { CursorStyle::OpenHand })
                    .occlude()
                    .on_mouse_down(MouseButton::Left, move |ev: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        let _ =
                            me4.update(cx, |e, cx| e.press(k, GripKind::Move, ev.position.x, cx));
                    })
                    .on_click(move |_, _, cx| {
                        let _ = me2.update(cx, |e, cx| e.pick_word(k, true, cx));
                    })
                    .on_drag(Grip, move |_, _, _, cx| {
                        let _ = me3.update(cx, |e, cx| e.lift(cx));
                        cx.new(|_| Ghost)
                    })
                    .child(
                        div().min_w_0().overflow_hidden().px_2().whitespace_nowrap().child(label),
                    )
                    .when(wide_px > 28. || ppm == 0., |d| {
                        d.child(edge(GripKind::Start)).child(edge(GripKind::End))
                    }),
            )
            .into_any_element();
            // The word in flight is drawn last, over the ones it passes.
            if moving {
                lifted = Some(block);
            } else {
                blocks.push(block);
            }
        }
        blocks.extend(lifted);

        // Where each tap of the pass in progress fell.
        let marks = self.marks.iter().map(|&m| {
            div()
                .absolute()
                .top(px(6.))
                .bottom(px(6.))
                .left(relative(frac(m)))
                .w(px(2.))
                .rounded_full()
                .bg(primary)
        });

        let spot = self.spot.clone();
        let (r0, r1) = (range.start as f64, range.end as f64);
        let lane_box = div()
            .id("word-track")
            .relative()
            .h(px(h))
            .overflow_hidden()
            .rounded(theme::radius_lg())
            .bg(theme.muted.opacity(0.55))
            .cursor(CursorStyle::IBeam)
            .children(pads)
            .when(lanes, |d| {
                // The background vocals' lane, under the lead's.
                d.child(div().absolute().left_0().right_0().top(px(48.)).h(px(1.)).bg(border))
            })
            .children(blocks)
            .children(marks)
            .child(
                canvas(
                    move |b, _, _| spot.set(Some(Spot { bounds: b, start: r0, end: r1 })),
                    |_, _, _, _| {},
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            )
            // The border over everything, so a block at the edge never covers it.
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(theme::radius_lg())
                    .border_1()
                    .border_color(border),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    // A click on the track: play from there, and drop the pick.
                    let Some(s) = this.spot.get() else { return };
                    this.picked = None;
                    let at = s.ms_at(ev.position.x).max(0.) as Ms;
                    this.jump(at, cx);
                    cx.notify();
                }),
            )
            .on_drag_move(cx.listener(move |this, ev: &DragMoveEvent<Grip>, _, cx| {
                let b = ev.bounds;
                let w = f32::from(b.size.width).max(1.);
                let f = (f32::from(ev.event.position.x - b.left()) / w) as f64;
                // Past the ends the word stops at the track's edge, not short of it.
                let t = r0 + f.clamp(-0.05, 1.05) * (r1 - r0);
                this.drag_word(t, cx);
            }))
            .on_drop(cx.listener(|this, _: &Grip, _, cx| this.let_go(cx)))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| this.let_go(cx)))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, cx| this.let_go(cx)));

        div().flex().flex_col().gap_1p5().child(ruler).child(lane_box).into_any_element()
    }

    /// Over the track: the picked word's times and length (#897), else how to use the track.
    pub(super) fn track_info(&self, line: &Line, cx: &App) -> gpui::Div {
        let theme = cx.theme();
        let row = div()
            .flex()
            .items_center()
            .gap_2()
            .min_w_0()
            .text_size(px(12.5))
            .text_color(theme.muted_foreground);
        match self.picked.and_then(|k| line.words.get(k)) {
            Some(w) if w.timed() => {
                let (s, e) = (w.start.unwrap_or(0), w.end.unwrap_or(0));
                row.child(
                    div()
                        .min_w_0()
                        .truncate()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.foreground)
                        .child(w.label().trim().to_string()),
                )
                .child(div().flex_none().child(format!("{} → {}", stamp(s), stamp(e))))
                .child(
                    div()
                        .flex_none()
                        .px(px(6.))
                        .rounded(theme::radius_sm())
                        .bg(theme.foreground.opacity(0.07))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.foreground)
                        .child(length(e.saturating_sub(s))),
                )
            }
            // A word has no grips until it has its times.
            _ => row.child(div().min_w_0().truncate().child(t(
                match line.words.iter().any(|w| w.timed()) {
                    true => "lyrics_editor.drag_hint",
                    false => "lyrics_editor.drag_hint_untimed",
                },
            ))),
        }
    }

    /// The word picked on the track or the stage, and the song played from it.
    pub(super) fn pick_word(&mut self, k: usize, seek: bool, cx: &mut Context<Self>) {
        let Some(line) = self.lines.get(self.cur) else { return };
        let start = line.words.get(k).and_then(|w| w.start);
        self.picked = Some(k);
        if seek && self.active(cx) {
            if let Some(s) = start {
                self.jump(s, cx);
            }
        }
        cx.notify();
    }

    /// The word the next tap lands on, in the pass in progress or the one a tap would start. A
    /// timed line marks none until a retake begins: the loop's wrap clears a finished pass, and
    /// the first word stayed marked as if still owed (#1014).
    pub(super) fn next_word(&self) -> Option<usize> {
        let line = self.lines.get(self.cur)?;
        if self.tap_count() == 0 && model::words_timed(line) {
            return None;
        }
        let pass = self.pass.clone().unwrap_or_else(|| model::pass_of(&line.words, self.tap_bg));
        pass.get(self.tap_count()).copied()
    }

    /// The whole song in one strip, every line with a start on it: where the song is, what is
    /// timed and what is still owed. A click picks the line.
    pub(super) fn song_map(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let (fg, primary, muted) = (theme.foreground, theme.primary, theme.muted_foreground);
        let dur = self.duration_ms(cx).max(1) as f32;
        let mut strip = div()
            .relative()
            .flex_1()
            .min_w_0()
            .h(px(12.))
            .rounded(px(4.))
            .bg(fg.opacity(0.05))
            .overflow_hidden();
        let n = self.lines.len();
        let mut unplaced = 0;
        for (i, l) in self.lines.iter().enumerate() {
            let Some(s) = model::start_of(l) else {
                if !l.words.is_empty() || l.gap {
                    unplaced += 1;
                }
                continue;
            };
            let end = model::line_end(l)
                .or_else(|| self.lines[i + 1..n].iter().find_map(model::start_of))
                .unwrap_or(s + 2000)
                .max(s + 200);
            let color = if i == self.cur {
                primary
            } else if l.gap {
                muted.opacity(0.2)
            } else if model::words_timed(l) {
                fg.opacity(0.3)
            } else {
                theme.warning.opacity(0.7)
            };
            strip = strip.child(
                div()
                    .id(("map", i))
                    .absolute()
                    .top(px(2.))
                    .bottom(px(2.))
                    .left(relative(s as f32 / dur))
                    .w(relative(((end - s) as f32 / dur).max(0.003)))
                    .rounded(px(2.))
                    .bg(color)
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| this.select(i, true, cx))),
            );
        }
        if self.on_track(cx) {
            let at = (self.position_ms(cx) as f32 / dur).clamp(0., 1.);
            strip = strip
                .child(div().absolute().top_0().bottom_0().left(relative(at)).w(px(2.)).bg(fg));
        }
        div()
            .flex()
            .items_center()
            .gap_3()
            .text_size(px(11.5))
            .text_color(muted)
            .child(div().flex_none().child(t("lyrics_editor.map")))
            .child(strip)
            .when(unplaced > 0, |d| {
                d.child(div().flex_none().child(if unplaced == 1 {
                    t("lyrics_editor.map_unplaced_one")
                } else {
                    tf("lyrics_editor.map_unplaced", &[("count", &unplaced.to_string())])
                }))
            })
            .into_any_element()
    }
}

/// A ruler label: "0:16".
fn clock_label(ms: Ms) -> String {
    let s = ms / 1000;
    format!("{}:{:02}", s / 60, s % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn word(text: &str, s: Ms, e: Ms) -> Word {
        Word { text: text.into(), start: Some(s), end: Some(e), bg: false }
    }

    fn hold(kind: GripKind, at: usize, offset: f64) -> Hold {
        Hold {
            line: 1,
            word: at,
            kind,
            base: vec![word("a ", 0, 500), word("b ", 600, 900), word("c", 1000, 1300)],
            range: Range { start: 0, end: 2000 },
            offset,
            snap_ms: 40.,
            moved: true,
        }
    }

    #[test]
    fn a_held_word_moves_by_the_pointer_and_lands_on_its_neighbour() {
        // Taken 100 ms into "b": the pointer at 750 puts its start at 650.
        let h = hold(GripKind::Move, 1, 100.);
        assert_eq!(h.apply(750., 5000)[1], word("b ", 650, 950));
        // Its end within reach of the next word's start, it ends there.
        assert_eq!(h.apply(780., 5000)[1], word("b ", 700, 1000));
        // Within reach of the word before's end, it lands on it.
        assert_eq!(h.apply(630., 5000)[1], word("b ", 500, 800));
        // Every step starts from the words as taken: a neighbour crossed and left is whole again.
        let _ = h.apply(300., 5000);
        assert_eq!(h.apply(820., 5000)[0], word("a ", 0, 500));
    }

    #[test]
    fn a_held_edge_lands_on_the_next_word() {
        let h = hold(GripKind::End, 1, 0.);
        assert_eq!(h.apply(975., 5000)[1], word("b ", 600, 1000));
        assert_eq!(h.apply(950., 5000)[1], word("b ", 600, 950));
    }
}
