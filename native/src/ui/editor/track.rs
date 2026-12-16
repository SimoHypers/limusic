//! The word track under the big line (`LyricTimeline.svelte`): a ruler, a block per timed word in
//! its voice's lane, grips on each block's edges, the taps of the pass in progress, and the song
//! map, a strip of the whole song with every line on it.

use gpui::{
    canvas, div, prelude::*, px, relative, AnyElement, App, Context, CursorStyle, DragMoveEvent,
    FontWeight, MouseButton, MouseDownEvent, Render, SharedString, Window,
};
use gpui_component::ActiveTheme as _;

use super::model::{self, Line, Ms, Range};
use super::{Editor, Spot};
use crate::i18n::{t, tf};
use crate::theme;

/// A word's edge or the whole word, held by the pointer.
#[derive(Clone, Copy, Debug)]
pub(super) struct Grip {
    pub line: u32,
    pub word: usize,
    pub kind: GripKind,
    /// For a move: how far into the word it was taken, in song ms.
    pub grab_ms: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum GripKind {
    Start,
    End,
    Move,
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

const LANE_H: f32 = 52.;
const TWO_LANES_H: f32 = 76.;

impl Editor {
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

        // The ruler: a tick every half second, a label every second.
        let mut ruler = div().relative().h(px(18.)).text_size(px(10.5)).text_color(muted);
        let first = range.start.div_ceil(500) * 500;
        for at in (first..=range.end).step_by(500) {
            let labelled = at % 1000 == 0;
            ruler = ruler.child(
                div()
                    .absolute()
                    .bottom_0()
                    .left(relative(frac(at)))
                    .w(px(1.))
                    .h(px(if labelled { 9. } else { 5. }))
                    .bg(if labelled { muted } else { border }),
            );
            if labelled {
                ruler = ruler.child(
                    div()
                        .absolute()
                        .top(px(-2.))
                        .left(relative(frac(at)))
                        .ml(px(4.))
                        .child(clock_label(at)),
                );
            }
        }

        // The stretch before the line starts and after it ends: lead-in and lead-out, shaded.
        let (ls, le) = (
            model::start_of(line).unwrap_or(range.start),
            model::line_end(line).unwrap_or(range.end),
        );
        let shade = fg.opacity(0.04);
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

        let ppm = self.spot.get().map(|s| s.px_per_ms()).unwrap_or(0.);
        let lit = self.lit;
        let picked = self.picked;
        let mut blocks = Vec::new();
        for (k, w) in line.words.iter().enumerate() {
            let (Some(s), Some(e)) = (w.start, w.end) else { continue };
            let left = frac(s);
            let width = (frac(e) - left).max(0.002);
            let on = picked == Some(k);
            let playing = lit == Some(k);
            let label = if on && (e - s) as f32 * ppm > 70. {
                format!("{} · {}", w.label(), length(e - s))
            } else {
                w.label().to_string()
            };
            let lane = |d: gpui::Stateful<gpui::Div>| {
                if !lanes {
                    d.top(px(8.)).bottom(px(8.))
                } else if w.bg {
                    d.bottom(px(7.)).h(px(24.))
                } else {
                    d.top(px(7.)).h(px(30.))
                }
            };
            let id = line.id;
            let grip = |kind: GripKind| Grip { line: id, word: k, kind, grab_ms: 0. };
            let edge = |kind: GripKind| {
                let me = me.clone();
                let left_side = kind == GripKind::Start;
                div()
                    .id(SharedString::from(format!("edge-{id}-{k}-{left_side}")))
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .w(px(10.))
                    .when(left_side, |d| d.left(px(-1.)))
                    .when(!left_side, |d| d.right(px(-1.)))
                    .cursor(CursorStyle::ResizeLeftRight)
                    .occlude()
                    .child(
                        div()
                            .absolute()
                            .top(px(9.))
                            .bottom(px(9.))
                            .w(px(3.))
                            .rounded_full()
                            .when(left_side, |d| d.left(px(3.)))
                            .when(!left_side, |d| d.right(px(3.)))
                            .bg(fg.opacity(if on { 0.9 } else { 0.45 })),
                    )
                    .on_drag(grip(kind), move |_, _, _, cx| {
                        let _ = me.update(cx, |e, cx| e.grab(k, 0., cx));
                        cx.new(|_| Ghost)
                    })
            };
            let bg = if playing {
                primary.opacity(0.35)
            } else if on {
                primary.opacity(0.2)
            } else {
                theme.background
            };
            let me2 = me.clone();
            let me3 = me.clone();
            blocks.push(
                lane(
                    div()
                        .id(SharedString::from(format!("word-{id}-{k}")))
                        .absolute()
                        .left(relative(left))
                        .w(relative(width))
                        .flex()
                        .items_center()
                        .justify_center()
                        .overflow_hidden()
                        .rounded(px(7.))
                        .border_1()
                        .border_color(if on { primary } else { border })
                        .bg(bg)
                        .text_size(px(11.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .when(w.bg, |d| d.italic())
                        .cursor(CursorStyle::OpenHand)
                        .occlude()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(move |_, _, cx| {
                            let _ = me2.update(cx, |e, cx| e.pick_word(k, true, cx));
                        })
                        .on_drag(grip(GripKind::Move), move |_, offset, _, cx| {
                            let grab =
                                if ppm > 0. { f64::from(f32::from(offset.x) / ppm) } else { 0. };
                            let _ = me3.update(cx, |e, cx| e.grab(k, grab, cx));
                            cx.new(|_| Ghost)
                        })
                        .child(
                            div()
                                .min_w_0()
                                .overflow_hidden()
                                .px_2()
                                .whitespace_nowrap()
                                .child(label),
                        )
                        .when(width * span * ppm.max(0.01) > 24. || ppm == 0., |d| {
                            d.child(edge(GripKind::Start)).child(edge(GripKind::End))
                        }),
                )
                .into_any_element(),
            );
        }

        // Where each tap of the pass in progress fell.
        let marks = self.marks.iter().map(|&m| {
            div()
                .absolute()
                .top(px(8.))
                .bottom(px(8.))
                .left(relative(frac(m)))
                .w(px(3.))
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
            .rounded(px(10.))
            .border_1()
            .border_color(border)
            .bg(theme.muted.opacity(0.45))
            .cursor_pointer()
            .children(pads)
            .children(blocks)
            .children(marks)
            .child(
                canvas(
                    move |b, _, _| spot.set(Some(Spot { bounds: b, start: r0, end: r1 })),
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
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
                let f = (f32::from(ev.event.position.x - b.left()) / w).clamp(0., 1.) as f64;
                let t = r0 + f * (r1 - r0);
                let mut g = *ev.drag(cx);
                g.grab_ms = this.grab_ms;
                this.drag_word(&g, t, cx);
            }));

        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(ruler)
            .child(lane_box)
            .child(self.track_hint(line, cx))
            .into_any_element()
    }

    /// Under the track: the picked word's times and length (#897), else how to use it.
    fn track_hint(&self, line: &Line, cx: &App) -> gpui::Div {
        let theme = cx.theme();
        let row = div()
            .flex()
            .items_center()
            .gap_3()
            .min_h(px(26.))
            .text_size(px(13.))
            .text_color(theme.muted_foreground);
        match self.picked.and_then(|k| line.words.get(k)) {
            Some(w) if w.timed() => {
                let (s, e) = (w.start.unwrap_or(0), w.end.unwrap_or(0));
                row.child(
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.foreground)
                        .child(w.label().to_string()),
                )
                .child(format!("{} → {}", stamp(s), stamp(e)))
                .child(
                    div()
                        .px_2()
                        .rounded(theme::radius_sm())
                        .bg(theme.foreground.opacity(0.06))
                        .text_color(theme.foreground)
                        .child(length(e.saturating_sub(s))),
                )
            }
            _ => row.child(t("lyrics_editor.drag_hint")),
        }
    }

    /// A block's grip taken: one undo step for the whole drag.
    pub(super) fn grab(&mut self, k: usize, grab_ms: f64, cx: &mut Context<Self>) {
        self.snapshot();
        self.grab_ms = grab_ms;
        self.picked = Some(k);
        cx.notify();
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

    /// The word the next tap lands on, in the pass in progress or the one a tap would start.
    pub(super) fn next_word(&self) -> Option<usize> {
        let line = self.lines.get(self.cur)?;
        let pass = self.pass.clone().unwrap_or_else(|| model::pass_of(&line.words, self.tap_bg));
        pass.get(self.tap_count()).copied()
    }

    /// The whole song in one strip, every line with a start on it: where the song is, what is
    /// timed and what is still owed. A click picks the line.
    pub(super) fn song_map(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let (fg, primary, muted) = (theme.foreground, theme.primary, theme.muted_foreground);
        let dur = self.duration_ms(cx).max(1) as f32;
        let mut strip =
            div().relative().h(px(22.)).rounded(px(6.)).bg(fg.opacity(0.05)).overflow_hidden();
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
                muted.opacity(0.35)
            } else if model::words_timed(l) {
                fg.opacity(0.4)
            } else {
                theme.danger.opacity(0.55)
            };
            strip = strip.child(
                div()
                    .id(("map", i))
                    .absolute()
                    .top(px(4.))
                    .bottom(px(4.))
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
            .flex_col()
            .gap_1()
            .child(
                div()
                    .flex()
                    .justify_between()
                    .text_xs()
                    .text_color(muted)
                    .child(t("lyrics_editor.map"))
                    .when(unplaced > 0, |d| {
                        d.child(if unplaced == 1 {
                            t("lyrics_editor.map_unplaced_one")
                        } else {
                            tf("lyrics_editor.map_unplaced", &[("count", &unplaced.to_string())])
                        })
                    }),
            )
            .child(strip)
            .into_any_element()
    }
}

/// A ruler label: "0:16".
fn clock_label(ms: Ms) -> String {
    let s = ms / 1000;
    format!("{}:{:02}", s / 60, s % 60)
}
